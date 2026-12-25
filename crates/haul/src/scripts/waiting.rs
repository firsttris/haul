//! The events that wait for their scripts: in order, and across a restart.

use std::sync::atomic::Ordering;
use std::sync::Weak;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;

use super::{Event, Inner, Payload, Scripts};

/// How long a stop waits until the events are saved.
const SAVE_TIME: Duration = Duration::from_secs(5);
/// Kept over a restart: what happened to a file or a package. Not what only describes a moment
/// (a start, a waiting captcha), and not `queue.finished`: a script that turns the machine off would
/// do so right after its start.
const KEPT: [Event; 4] = [
    Event::DownloadFinished,
    Event::DownloadFailed,
    Event::ExtractFailed,
    Event::PackageFinished,
];

pub(super) enum Incoming {
    Event(Box<Payload>, Duration),
    /// Answered once all events before it are saved.
    Saved(oneshot::Sender<()>),
}

/// An event waiting for its scripts to run.
struct Job {
    payload: Payload,
    timeout: Duration,
    /// Its row in `script_events`.
    saved: Option<i64>,
}

pub(super) fn start(scripts: Weak<Inner>, incoming: mpsc::UnboundedReceiver<Incoming>) {
    let (queue, jobs) = mpsc::unbounded_channel();
    tokio::spawn(save(scripts.clone(), incoming, queue));
    tokio::spawn(sequence(scripts, jobs));
}

/// Saves the events as they come and hands them on, those of the last run first.
async fn save(
    scripts: Weak<Inner>,
    mut incoming: mpsc::UnboundedReceiver<Incoming>,
    queue: mpsc::UnboundedSender<Job>,
) {
    if let Some(inner) = scripts.upgrade() {
        for job in Scripts(inner).left_over().await {
            let _ = queue.send(job);
        }
    }
    while let Some(event) = incoming.recv().await {
        match event {
            Incoming::Event(payload, timeout) => {
                let Some(inner) = scripts.upgrade() else {
                    return;
                };
                let saved = Scripts(inner).save_event(&payload, timeout).await;
                let _ = queue.send(Job {
                    payload: *payload,
                    timeout,
                    saved,
                });
            }
            Incoming::Saved(answer) => {
                let _ = answer.send(());
            }
        }
    }
}

/// Takes the events one at a time: the scripts of one event (at most `CONCURRENT` at once) all end
/// before the next event starts. It stops once the `Scripts` are gone.
async fn sequence(scripts: Weak<Inner>, mut jobs: mpsc::UnboundedReceiver<Job>) {
    while let Some(job) = jobs.recv().await {
        let Some(inner) = scripts.upgrade() else {
            return;
        };
        let this = Scripts(inner);
        if this.0.stopping.load(Ordering::SeqCst) {
            // Saved for the next start.
            return;
        }
        if let Some(id) = job.saved {
            this.forget_event(id).await;
        }
        let mut running = JoinSet::new();
        for script in this.listeners(job.payload.event).await {
            running.spawn(this.clone().run(script, job.payload.clone(), job.timeout));
        }
        while running.join_next().await.is_some() {}
    }
}

impl Scripts {
    /// Haul stops: no further event starts its scripts.
    pub fn stop(&self) {
        self.0.stopping.store(true, Ordering::SeqCst);
    }

    /// Waits until all events so far are saved.
    pub async fn saved(&self) {
        let (answer, saved) = oneshot::channel();
        let _ = self.0.queue.send(Incoming::Saved(answer));
        let _ = tokio::time::timeout(SAVE_TIME, saved).await;
    }

    /// Only for an event that a script listens to.
    async fn save_event(&self, payload: &Payload, timeout: Duration) -> Option<i64> {
        let kept = KEPT.iter().any(|e| e.name() == payload.event);
        if !kept || self.listeners(payload.event).await.is_empty() {
            return None;
        }
        let saved =
            sqlx::query("INSERT INTO script_events(payload, cwd, timeout_ms) VALUES (?, ?, ?)")
                .bind(payload.json())
                .bind(payload.cwd.to_string_lossy())
                .bind(timeout.as_millis() as i64)
                .execute(&self.0.db)
                .await;
        match saved {
            Ok(row) => Some(row.last_insert_rowid()),
            Err(e) => {
                tracing::warn!("scripts: saving an event: {e:#}");
                None
            }
        }
    }

    /// Before its scripts start, not after: one that restarts Haul or the machine would run again
    /// after every start.
    async fn forget_event(&self, id: i64) {
        let gone = sqlx::query("DELETE FROM script_events WHERE id = ?")
            .bind(id)
            .execute(&self.0.db)
            .await;
        if let Err(e) = gone {
            tracing::warn!("scripts: {e:#}");
        }
    }

    async fn left_over(&self) -> Vec<Job> {
        let rows: Vec<(i64, String, String, i64)> =
            sqlx::query_as("SELECT id, payload, cwd, timeout_ms FROM script_events ORDER BY id")
                .fetch_all(&self.0.db)
                .await
                .unwrap_or_default();
        let mut jobs = Vec::new();
        for (id, payload, cwd, timeout) in rows {
            match serde_json::from_str::<Payload>(&payload) {
                Ok(payload) => jobs.push(Job {
                    payload: Payload {
                        cwd: cwd.into(),
                        ..payload
                    },
                    timeout: Duration::from_millis(timeout.max(0) as u64),
                    saved: Some(id),
                }),
                Err(e) => {
                    tracing::warn!("scripts: a saved event: {e}");
                    self.forget_event(id).await;
                }
            }
        }
        jobs
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::super::tests::setup;
    use super::*;
    use crate::events::Events;

    /// Haul stops while the scripts of the first event run and others wait: those run after the
    /// start, each once and in order.
    #[tokio::test(flavor = "multi_thread")]
    async fn events_that_wait_survive_a_restart() {
        let _path = crate::engine::extract::PATH_LOCK.lock().await;
        let s = setup().await;
        let (out, folder) = (s.out.display(), s.scripts.dir().join("log.sh"));
        let body = format!(
            "#!/bin/sh\necho \"$HAUL_EVENT $HAUL_PACKAGE_NAME $(pwd)\" >> '{out}/log'\n\
             while [ ! -f '{out}/go' ]; do sleep 0.05; done\n"
        );
        std::fs::write(&folder, body).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        let db = s.scripts.0.db.clone();
        sqlx::query("INSERT INTO scripts(name, enabled, events) VALUES('log.sh', 1, ?)")
            .bind("package.finished,download.failed,queue.finished")
            .execute(&db)
            .await
            .unwrap();
        let log = || std::fs::read_to_string(s.out.join("log")).unwrap_or_default();
        let done = s.out.canonicalize().unwrap();
        let event = |event, name: &str| {
            let mut payload = Payload::sample(event, &done);
            if let Some(package) = &mut payload.package {
                package.name = name.into();
            }
            payload
        };
        let long = Duration::from_secs(60);
        s.scripts.dispatch(event(Event::PackageFinished, "A"), long);
        s.scripts.dispatch(event(Event::DownloadFailed, "B"), long);
        // Nobody listens, or not worth keeping.
        s.scripts
            .dispatch(event(Event::DownloadFinished, "x"), long);
        s.scripts.dispatch(event(Event::QueueFinished, "x"), long);
        s.scripts.dispatch(event(Event::PackageFinished, "C"), long);
        for _ in 0..200 {
            if !log().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        s.scripts.stop();
        s.scripts.saved().await;
        std::fs::write(s.out.join("go"), "").unwrap();

        let again = Scripts::new(db.clone(), Events::new(), s.scripts.dir().to_path_buf());
        for _ in 0..200 {
            if again.runs("log.sh").await.unwrap().len() == 3 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let at = done.display();
        let expected = [
            "package.finished A",
            "download.failed B",
            "package.finished C",
        ];
        let expected: Vec<String> = expected.iter().map(|e| format!("{e} {at}")).collect();
        assert_eq!(log().lines().collect::<Vec<_>>(), expected);
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM script_events")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(left, 0);
    }
}
