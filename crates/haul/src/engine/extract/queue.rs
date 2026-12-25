//! Extractions take turns: a few at once, never two in one folder, and each can be stopped.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{OwnedMutexGuard, Semaphore, SemaphorePermit};
use tokio_util::sync::CancellationToken;

use crate::engine::Engine;

/// JD extracts one archive at a time. Two, so that a large one does not hold up everything else;
/// more only compete for the disk.
const AT_ONCE: usize = 2;
/// How long the extractors get to end when Haul stops.
const STOP_TIME: Duration = Duration::from_secs(10);

pub struct Queue {
    slots: Semaphore,
    folders: Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<Used>>>>,
    /// Running and waiting ones, with their package.
    jobs: Mutex<HashMap<u64, (Option<i64>, CancellationToken)>>,
    last_job: AtomicU64,
    /// Progress per folder (relative to the done folder) and its package.
    pub(in crate::engine) progress: Mutex<HashMap<String, (Option<i64>, u8)>>,
}

/// The archives of an extraction that are not there any more: deleted (`false`), or a file out of
/// them has their name now (`true`).
pub(super) type Gone = HashMap<String, bool>;

/// What is [`Gone`] of a folder, for the extractions that waited for it meanwhile; with the number of
/// the first job that came later and looked at the folder as it is now.
#[derive(Default)]
pub(super) struct Used(HashMap<String, (bool, u64)>);

impl Used {
    pub(super) fn add(&mut self, gone: Gone, job: &Job) {
        let later = job.queue.last_job.load(Ordering::Relaxed);
        let gone = gone.into_iter();
        self.0.extend(gone.map(|(name, by)| (name, (by, later))));
    }

    /// What was gone while `job` waited.
    pub(super) fn meanwhile(&self, job: &Job) -> Gone {
        let used = self.0.iter().filter(|(_, (_, later))| job.id < *later);
        used.map(|(name, (by, _))| (name.clone(), *by)).collect()
    }
}

impl Default for Queue {
    fn default() -> Self {
        Self {
            slots: Semaphore::new(AT_ONCE),
            folders: Mutex::default(),
            jobs: Mutex::default(),
            last_job: AtomicU64::default(),
            progress: Mutex::default(),
        }
    }
}

/// The extraction was stopped: its package was deleted or Haul ends.
#[derive(Debug)]
pub(in crate::engine) struct Cancelled;

impl Queue {
    /// An extraction for `package`; `stop` ends it, as does `cancel`.
    pub(in crate::engine) fn begin(
        self: &Arc<Self>,
        package: Option<i64>,
        stop: &CancellationToken,
    ) -> Job {
        let id = self.last_job.fetch_add(1, Ordering::Relaxed);
        let cancel = stop.child_token();
        self.jobs
            .lock()
            .unwrap()
            .insert(id, (package, cancel.clone()));
        Job {
            queue: self.clone(),
            id,
            cancel,
        }
    }

    pub(in crate::engine) fn is_empty(&self) -> bool {
        self.jobs.lock().unwrap().is_empty()
    }

    /// Stops the extractions of these packages.
    pub(in crate::engine) fn cancel(&self, packages: &[i64]) {
        for (package, cancel) in self.jobs.lock().unwrap().values() {
            if package.is_some_and(|p| packages.contains(&p)) {
                cancel.cancel();
            }
        }
    }

    /// Waits until the extractors ended, after their token was cancelled.
    pub(in crate::engine) async fn ended(&self) {
        let ended = async {
            while !self.is_empty() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        let _ = tokio::time::timeout(STOP_TIME, ended).await;
    }
}

/// One extraction, from its place in the queue to its end.
pub(in crate::engine) struct Job {
    queue: Arc<Queue>,
    id: u64,
    pub(super) cancel: CancellationToken,
}

impl Job {
    pub(in crate::engine) fn cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub(super) async fn or_cancelled<T>(
        &self,
        work: impl Future<Output = T>,
    ) -> Result<T, Cancelled> {
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => Err(Cancelled),
            done = work => Ok(done),
        }
    }

    /// Alone in `dir`: two extractions there would mix up their files.
    pub(super) async fn folder(&self, dir: &Path) -> Result<OwnedMutexGuard<Used>, Cancelled> {
        // The Done view has the real path, a package the one through the done folder's symlink.
        let real = tokio::fs::canonicalize(dir).await;
        let dir = real.unwrap_or_else(|_| dir.to_path_buf());
        let lock = {
            let mut folders = self.queue.folders.lock().unwrap();
            folders.retain(|_, lock| Arc::strong_count(lock) > 1);
            folders.entry(dir).or_default().clone()
        };
        self.or_cancelled(lock.lock_owned()).await
    }

    /// The turn of one archive. Given back between two archives and while a question for a
    /// password waits, so the others go on.
    pub(super) async fn turn(&self) -> Result<SemaphorePermit<'_>, Cancelled> {
        let slot = self.or_cancelled(self.queue.slots.acquire()).await?;
        slot.map_err(|_| Cancelled)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.queue.jobs.lock().unwrap().remove(&self.id);
    }
}

impl Engine {
    /// Those that ran or waited when Haul stopped.
    pub(in crate::engine) async fn resume_pending_extractions(self: Arc<Self>) {
        let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM packages WHERE extract = 'pending'")
            .fetch_all(&self.db)
            .await
            .unwrap_or_default();
        let mut running = tokio::task::JoinSet::new();
        for id in ids {
            // Together: none waits for another's password. Counted first, or the queue looks done.
            self.script_state.begin_completing();
            let this = self.clone();
            running.spawn(async move {
                if this.waits_for_volumes(id).await {
                    this.drop_pending_extraction(id).await;
                } else {
                    this.complete_package(id, true).await;
                }
                this.script_state.end_completing();
                this.check_queue_end().await;
            });
        }
        running.join_all().await;
    }
}
