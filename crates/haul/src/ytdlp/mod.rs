//! yt-dlp, the program that downloads from video sites: finds it, keeps Haul's own copy
//! current, and reports its version for the settings page.
//!
//! Which program, first that applies:
//! 1. `HAUL_YTDLP`: used as it is, never updated.
//! 2. Haul's own copy `<config>/bin/yt-dlp`, installed on the first start from the image's copy
//!    (`HAUL_YTDLP_BUNDLED`) or else downloaded from yt-dlp's releases; updated with `-U`
//!    on every start and once a day.
//! 3. `yt-dlp` on `PATH` (a package of the system), never updated.

pub mod args;
mod install;
mod probe;
#[cfg(test)]
mod tests;

pub use probe::{is_offline, Detected};

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tokio::process::Command;

use crate::config::Config;
use crate::engine::extract::find_program;
use crate::util::now_ms;

/// yt-dlp's extractors without its catch-all one, which would take any web page or file: a
/// link goes to yt-dlp only when one of its sites knows it.
const NO_GENERIC: &str = "default,-generic";

/// How long `yt-dlp -U` may take, a download of the new version included.
const UPDATE_TIMEOUT: Duration = Duration::from_secs(180);
/// How often a running Haul looks for a new version.
const UPDATE_EVERY: Duration = Duration::from_secs(24 * 3600);
/// When it looks again while a video was loading.
const UPDATE_LATER: Duration = Duration::from_secs(3600);
/// How long `yt-dlp --version` may take.
const VERSION_TIMEOUT: Duration = Duration::from_secs(30);

/// What the settings page shows.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    /// The program in use; none: yt-dlp is missing.
    pub path: Option<String>,
    pub version: Option<String>,
    /// Whether Haul updates this program (its own copy).
    pub managed: bool,
    /// When the last update check succeeded (ms).
    pub checked_at: Option<i64>,
    /// Why the last install, update or version check failed.
    pub error: Option<String>,
    /// An install or update is running.
    pub busy: bool,
    /// ffmpeg, which merges video and audio; none: missing.
    pub ffmpeg: Option<String>,
    /// Deno, the JavaScript runtime yt-dlp needs for YouTube; none: missing.
    pub deno: Option<String>,
}

pub struct Ytdlp {
    fixed: Option<PathBuf>,
    managed: PathBuf,
    bundled: Option<PathBuf>,
    release: Option<String>,
    client: reqwest::Client,
    state: Mutex<State>,
    /// One install or update at a time.
    busy: tokio::sync::Mutex<()>,
    /// Shared by every [`Program`] in use.
    in_use: Arc<()>,
    /// The downloads `video::sort_out` already showed to yt-dlp; locked while it does.
    pub(crate) sorted: tokio::sync::Mutex<HashSet<i64>>,
}

/// The program, not updated by the daily check while this is held.
pub struct Program {
    pub path: PathBuf,
    _in_use: Arc<()>,
}

impl Ytdlp {
    pub fn new(cfg: &Config, client: reqwest::Client) -> Self {
        Self {
            fixed: cfg.ytdlp.clone(),
            managed: cfg.config_dir.join("bin").join("yt-dlp"),
            bundled: cfg.ytdlp_bundled.clone(),
            release: cfg.ytdlp_release.clone(),
            client,
            state: Mutex::new(State::default()),
            busy: tokio::sync::Mutex::new(()),
            in_use: Arc::default(),
            sorted: tokio::sync::Mutex::default(),
        }
    }

    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    /// The program to run, once the install or update on start is done; none: missing.
    pub async fn program(&self) -> Option<Program> {
        let _wait = self.busy.lock().await;
        Some(Program {
            path: self.state().path?.into(),
            _in_use: self.in_use.clone(),
        })
    }

    /// Whether yt-dlp takes `url`, and what is there; `None` while yt-dlp is missing or
    /// cannot run.
    pub async fn probe(&self, url: &str) -> Option<Detected> {
        probe::probe(&self.program().await?.path, url).await
    }

    /// Those of `urls` that none of yt-dlp's sites takes, from one start of yt-dlp. The others
    /// may be videos, or yt-dlp did not run: [`Self::probe`] tells.
    pub async fn no_videos(&self, urls: &[&str]) -> HashSet<String> {
        match self.program().await {
            Some(program) => probe::no_videos(&program.path, urls).await,
            None => HashSet::new(),
        }
    }

    /// Runs as long as Haul: [`Self::refresh`] on the start, then once a day.
    pub async fn keep_current(&self) {
        self.keep_current_every(UPDATE_EVERY, UPDATE_LATER).await;
    }

    async fn keep_current_every(&self, every: Duration, later: Duration) {
        self.refresh().await;
        loop {
            tokio::time::sleep(every).await;
            while !self.refresh_unused().await {
                tokio::time::sleep(later).await;
            }
        }
    }

    /// `false` while yt-dlp is in use: replacing the program would break a video that loads.
    async fn refresh_unused(&self) -> bool {
        let _guard = self.busy.lock().await;
        if Arc::strong_count(&self.in_use) > 1 {
            return false;
        }
        self.renew().await;
        true
    }

    /// Finds or installs yt-dlp, updates Haul's own copy and reads the version. Runs on every
    /// start and from **Update now**; a second call while one runs waits for it and returns
    /// its result.
    pub async fn refresh(&self) -> State {
        let Ok(_guard) = self.busy.try_lock() else {
            let _wait = self.busy.lock().await;
            return self.state();
        };
        self.renew().await
    }

    /// [`Self::refresh`] for the holder of `busy`.
    async fn renew(&self) -> State {
        self.state.lock().unwrap().busy = true;
        // Dropped mid-way (a closed tab cancels **Update now**): no longer busy.
        let _idle = Idle(&self.state);
        let mut next = State {
            ffmpeg: ffmpeg().map(|p| p.display().to_string()),
            deno: find_program("deno").map(|p| p.display().to_string()),
            ..State::default()
        };
        match self.locate().await {
            Ok((path, managed)) => {
                next.managed = managed;
                if managed {
                    match update(&path).await {
                        Ok(()) => next.checked_at = Some(now_ms()),
                        Err(e) => next.error = Some(e),
                    }
                }
                match version(&path).await {
                    Ok(v) => next.version = Some(v),
                    Err(e) => next.error = next.error.or(Some(e)),
                }
                next.path = Some(path.display().to_string());
            }
            Err(e) => next.error = Some(e),
        }
        if let Some(e) = &next.error {
            tracing::warn!("yt-dlp: {}", crate::i18n::plain(e));
        } else {
            tracing::info!(version = ?next.version, "yt-dlp ready");
        }
        *self.state.lock().unwrap() = next.clone();
        next
    }

    /// The program and whether it is Haul's own copy; installs that copy when it is missing.
    async fn locate(&self) -> Result<(PathBuf, bool), String> {
        if let Some(fixed) = &self.fixed {
            return find_program(&fixed.display().to_string())
                .map(|p| (p, false))
                .ok_or_else(|| crate::msg!("server_ytdlp_notFound", path = fixed.display()));
        }
        if self.managed.is_file() {
            return Ok((self.managed.clone(), true));
        }
        let installed = match &self.bundled {
            Some(b) if b.is_file() => install::copy(b, &self.managed).await,
            _ => match &self.release {
                Some(base) => install::download(&self.client, base, &self.managed).await,
                None => Err(crate::msg!("server_ytdlp_missing")),
            },
        };
        match installed {
            Ok(()) => Ok((self.managed.clone(), true)),
            // A system package still serves when Haul's own copy could not be installed.
            Err(e) => find_program("yt-dlp").map(|p| (p, false)).ok_or(e),
        }
    }
}

/// Clears `busy` when `refresh` ends, also when it is cancelled.
struct Idle<'a>(&'a Mutex<State>);

impl Drop for Idle<'_> {
    fn drop(&mut self) {
        if let Ok(mut s) = self.0.lock() {
            s.busy = false;
        }
    }
}

/// ffmpeg, from `HAUL_FFMPEG` or `PATH`.
pub fn ffmpeg() -> Option<PathBuf> {
    match std::env::var("HAUL_FFMPEG").ok().filter(|v| !v.is_empty()) {
        Some(v) => find_program(&v),
        None => find_program("ffmpeg"),
    }
}

/// `yt-dlp -U`: replaces the program with the latest release.
async fn update(path: &Path) -> Result<(), String> {
    let out = run(path, &["-U", "--no-config"], UPDATE_TIMEOUT).await?;
    if out.status.success() {
        tracing::info!("yt-dlp -U: {}", last_line(&out.stdout).unwrap_or_default());
        return Ok(());
    }
    Err(crate::msg!(
        "server_ytdlp_updateFailed",
        detail = failure(&out)
    ))
}

async fn version(path: &Path) -> Result<String, String> {
    let out = run(path, &["--version", "--no-config"], VERSION_TIMEOUT).await?;
    match last_line(&out.stdout) {
        Some(v) if out.status.success() => Ok(v),
        _ => Err(crate::msg!(
            "server_ytdlp_versionFailed",
            detail = failure(&out)
        )),
    }
}

async fn run(path: &Path, args: &[&str], limit: Duration) -> Result<std::process::Output, String> {
    let mut cmd = Command::new(path);
    cmd.args(args)
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null());
    match tokio::time::timeout(limit, cmd.output()).await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => Err(crate::msg!("server_ytdlp_startFailed", detail = e)),
        Err(_) => Err(crate::msg!("server_ytdlp_timeout", secs = limit.as_secs())),
    }
}

/// The last line with text, trimmed.
fn last_line(bytes: &[u8]) -> Option<String> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .map(str::to_string)
}

/// What a failed run said: its last `ERROR:` line, else its last line, else the exit code.
fn failure(out: &std::process::Output) -> String {
    let text = String::from_utf8_lossy(&out.stderr);
    let error = text
        .lines()
        .rfind(|l| l.starts_with("ERROR:"))
        .map(|l| l.trim_start_matches("ERROR:").trim().to_string());
    let said = error
        .or_else(|| last_line(&out.stderr))
        .or_else(|| last_line(&out.stdout))
        .unwrap_or_else(|| out.status.to_string());
    crate::cloudflare::only_sites(&said, "")
}
