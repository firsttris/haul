//! Post-processing scripts: executable files in `<config>/scripts` that Haul starts when a
//! download or package ends.
//!
//! The files are the only place a command comes from. The settings page enables, disables and
//! assigns scripts that exist on disk; it never creates one and never takes a command line, so
//! reaching the web UI does not mean running commands on the host. A script runs in the
//! background (never holding up the queue), directly without a shell, in the package's folder,
//! with the event as JSON on stdin and `HAUL_*` variables. How it ends is recorded and shown,
//! and never changes the state of a download.

mod api;
pub(crate) mod hooks;
mod payload;
mod run;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod tests_languages;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use serde::Serialize;
use sqlx::FromRow;
use tokio::sync::{mpsc, Semaphore};
use tokio::task::JoinSet;

pub use api::routes;
pub use payload::Payload;

use crate::db::Db;
use crate::events::{Events, Topic};
use crate::util::now_ms;

/// Version of the JSON a script gets. New fields do not raise it; a changed one does.
pub const PAYLOAD_VERSION: u32 = 1;
/// Scripts running at the same time; the others wait for their turn.
const CONCURRENT: usize = 2;
/// Runs kept per script.
const KEEP_RUNS: i64 = 10;

/// What a script can listen to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The queue was idle and a download starts.
    QueueStarted,
    /// The first file of a package starts.
    PackageStarted,
    /// Haul starts working on a file: resolving its link, then loading it. Also again after a
    /// retry, a wait or a resume.
    DownloadStarted,
    /// A file is complete and its checksum was checked.
    DownloadFinished,
    /// A download failed for good; a retry is not an event.
    DownloadFailed,
    /// A captcha waits for the person; the solving service, if any, did not answer it.
    CaptchaWaiting,
    /// Extracting a package starts.
    ExtractStarted,
    /// Extracting a package failed.
    ExtractFailed,
    /// All files of a package are done, after its extraction when that runs.
    PackageFinished,
    /// Nothing is loading, waiting or paused any more, and no extraction is running.
    QueueFinished,
}

impl Event {
    /// In the order of a package's life; the settings page lists them like this.
    pub const ALL: [Event; 10] = [
        Event::QueueStarted,
        Event::PackageStarted,
        Event::DownloadStarted,
        Event::DownloadFinished,
        Event::DownloadFailed,
        Event::CaptchaWaiting,
        Event::ExtractStarted,
        Event::ExtractFailed,
        Event::PackageFinished,
        Event::QueueFinished,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::QueueStarted => "queue.started",
            Self::PackageStarted => "package.started",
            Self::DownloadStarted => "download.started",
            Self::DownloadFinished => "download.finished",
            Self::DownloadFailed => "download.failed",
            Self::CaptchaWaiting => "captcha.waiting",
            Self::ExtractStarted => "extract.started",
            Self::ExtractFailed => "extract.failed",
            Self::PackageFinished => "package.finished",
            Self::QueueFinished => "queue.finished",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.name() == name)
    }
}

/// A file in the scripts folder.
#[derive(Debug, Clone)]
pub struct Found {
    pub name: String,
    pub path: PathBuf,
    /// Without the execute bit Haul does not start it (and says so in the settings).
    pub executable: bool,
}

/// One recorded run, as the settings page shows it.
#[derive(Debug, Serialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct RunView {
    pub id: i64,
    pub event: String,
    pub started_at: i64,
    pub duration_ms: i64,
    /// `ok`, `failed` (non-zero exit), `timeout` or `error` (could not be started).
    pub outcome: String,
    pub exit_code: Option<i64>,
    pub output: String,
    pub test: bool,
}

#[derive(Clone)]
pub struct Scripts(Arc<Inner>);

struct Inner {
    db: Db,
    events: Events,
    dir: PathBuf,
    slots: Semaphore,
    queue: mpsc::UnboundedSender<Job>,
}

/// An event waiting for its scripts to run.
struct Job {
    payload: Payload,
    timeout: Duration,
}

/// Takes the queued events one at a time: the scripts of one event (at most [`CONCURRENT`] at
/// once) all end before the next event starts. It stops once the `Scripts` are gone.
async fn sequence(scripts: Weak<Inner>, mut jobs: mpsc::UnboundedReceiver<Job>) {
    while let Some(Job { payload, timeout }) = jobs.recv().await {
        let Some(inner) = scripts.upgrade() else {
            return;
        };
        let this = Scripts(inner);
        let mut running = JoinSet::new();
        for script in this.listeners(payload.event).await {
            running.spawn(this.clone().run(script, payload.clone(), timeout));
        }
        while running.join_next().await.is_some() {}
    }
}

impl Scripts {
    pub fn new(db: Db, events: Events, dir: PathBuf) -> Self {
        // So the folder is there to put scripts into (a volume mounted at /config shows it).
        let _ = std::fs::create_dir_all(&dir);
        let (queue, jobs) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            db,
            events,
            dir,
            slots: Semaphore::new(CONCURRENT),
            queue,
        });
        tokio::spawn(sequence(Arc::downgrade(&inner), jobs));
        Self(inner)
    }

    pub fn dir(&self) -> &Path {
        &self.0.dir
    }

    /// The files of the scripts folder, sorted. Hidden files and folders are not scripts.
    pub fn discover(&self) -> Vec<Found> {
        let Ok(entries) = std::fs::read_dir(&self.0.dir) else {
            return Vec::new();
        };
        let mut found: Vec<Found> = entries
            .filter_map(Result::ok)
            .filter_map(|e| {
                let name = e.file_name().to_str()?.to_string();
                // `metadata` follows a symlink: a link to a script is a script.
                let meta = std::fs::metadata(e.path()).ok()?;
                (!name.starts_with('.') && meta.is_file()).then(|| Found {
                    executable: is_executable(&meta),
                    path: e.path(),
                    name,
                })
            })
            .collect();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        found
    }

    /// A script by name. The name only picks from what is in the folder, it never becomes a
    /// path itself.
    pub fn find(&self, name: &str) -> Option<Found> {
        self.discover().into_iter().find(|f| f.name == name)
    }

    /// Queues an event for every enabled script that listens to it. Never waits, never fails the
    /// caller. Events are handled one after the other in the order they were queued, so a
    /// script sees `queue.started` before `package.started` and `download.started` before
    /// `download.finished`.
    pub fn dispatch(&self, payload: Payload, timeout: Duration) {
        let _ = self.0.queue.send(Job { payload, timeout });
    }

    /// The scripts that are enabled and listen to an event, in the folder's order.
    async fn listeners(&self, event: &str) -> Vec<Found> {
        let names: Vec<String> = match sqlx::query_scalar(
            "SELECT name FROM scripts WHERE enabled = 1 AND ',' || events || ',' LIKE ?
             ORDER BY name",
        )
        .bind(format!("%,{event},%"))
        .fetch_all(&self.0.db)
        .await
        {
            Ok(n) => n,
            Err(e) => {
                tracing::warn!("scripts: {e:#}");
                return Vec::new();
            }
        };
        names
            .into_iter()
            .filter_map(|name| match self.find(&name) {
                Some(script) if script.executable => Some(script),
                _ => {
                    tracing::warn!(script = %name, "scripts: not in the folder or not executable");
                    None
                }
            })
            .collect()
    }

    /// Runs a script once the others ahead of it are done, and records how it went.
    pub async fn run(self, script: Found, payload: Payload, timeout: Duration) {
        let Ok(_slot) = self.0.slots.acquire().await else {
            return;
        };
        let started = now_ms();
        // Nothing may have been downloaded yet, so the done folder may not be there.
        let _ = tokio::fs::create_dir_all(&payload.cwd).await;
        let outcome = run::execute(&script.path, &payload, timeout).await;
        if outcome.ended == run::Ended::Ok {
            tracing::info!(script = %script.name, event = payload.event, "script finished");
        } else {
            tracing::warn!(
                script = %script.name,
                event = payload.event,
                outcome = outcome.ended.as_str(),
                exit_code = ?outcome.exit_code,
                "script failed: {}",
                outcome.output.lines().last().unwrap_or_default()
            );
        }
        if let Err(e) = self.record(&script.name, &payload, started, &outcome).await {
            tracing::warn!("scripts: recording a run: {e:#}");
        }
        self.0.events.changed(Topic::Scripts);
    }

    async fn record(
        &self,
        script: &str,
        payload: &Payload,
        started: i64,
        outcome: &run::Outcome,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO script_runs(script, event, started_at, duration_ms, outcome, exit_code, output, test)
             VALUES(?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(script)
        .bind(payload.event)
        .bind(started)
        .bind(outcome.duration_ms)
        .bind(outcome.ended.as_str())
        .bind(outcome.exit_code)
        .bind(&outcome.output)
        .bind(payload.test)
        .execute(&self.0.db)
        .await?;
        sqlx::query(
            "DELETE FROM script_runs WHERE script = ?1 AND id NOT IN
             (SELECT id FROM script_runs WHERE script = ?1 ORDER BY id DESC LIMIT ?2)",
        )
        .bind(script)
        .bind(KEEP_RUNS)
        .execute(&self.0.db)
        .await?;
        Ok(())
    }

    pub async fn runs(&self, script: &str) -> Result<Vec<RunView>, sqlx::Error> {
        sqlx::query_as(
            "SELECT id, event, started_at, duration_ms, outcome, exit_code, output, test
             FROM script_runs WHERE script = ? ORDER BY id DESC",
        )
        .bind(script)
        .fetch_all(&self.0.db)
        .await
    }
}

#[cfg(unix)]
fn is_executable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_: &std::fs::Metadata) -> bool {
    true
}
