//! Extractions take turns: one or two at once, never two in one folder, and each can be stopped.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;

use tokio::sync::OwnedMutexGuard;
use tokio_util::sync::CancellationToken;

use super::turns::{Turn, Turns};
use crate::engine::Engine;
use crate::events::{Events, View};

/// How long the extractors get to end when Haul stops.
const STOP_TIME: Duration = Duration::from_secs(10);

pub struct Queue {
    events: Events,
    /// JD extracts one archive at a time. The user can have two, so that a large one does not hold
    /// up everything else (`Settings::extract_at_once`).
    turns: Turns,
    folders: Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<Used>>>>,
    /// Running and waiting ones.
    jobs: Mutex<HashMap<u64, Listed>>,
    last_job: AtomicU64,
    /// Progress per folder (relative to the done folder) and its package.
    pub(in crate::engine) progress: Mutex<HashMap<String, (Option<i64>, u8)>>,
}

struct Listed {
    package: Option<i64>,
    cancel: CancellationToken,
    /// For its turn or its folder; not for a password.
    waits: bool,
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

impl Queue {
    pub(in crate::engine) fn new(events: Events, at_once: u32) -> Self {
        Self {
            events,
            turns: Turns::new(at_once),
            folders: Mutex::default(),
            jobs: Mutex::default(),
            last_job: AtomicU64::default(),
            progress: Mutex::default(),
        }
    }

    pub(in crate::engine) fn set_limit(&self, at_once: u32) {
        self.turns.set_limit(at_once);
    }

    /// Whether all extractions of the package wait for their turn; none if it has no extraction.
    pub(in crate::engine) fn waits(&self, package: i64) -> Option<bool> {
        all_wait(&self.jobs.lock().unwrap(), package)
    }

    fn set_waits(&self, job: u64, waits: bool) {
        self.change(job, |jobs| {
            if let Some(job) = jobs.get_mut(&job) {
                job.waits = waits;
            }
        });
    }

    /// Changes the job, and tells the list if its package waits now, or no longer does.
    fn change(&self, job: u64, change: impl FnOnce(&mut HashMap<u64, Listed>)) {
        let mut jobs = self.jobs.lock().unwrap();
        let package = jobs.get(&job).and_then(|j| j.package);
        let waits = |jobs: &_| package.and_then(|p| all_wait(jobs, p)) == Some(true);
        let before = waits(&jobs);
        change(&mut jobs);
        if before != waits(&jobs) {
            self.events.list_changed(View::Queue);
        }
    }
}

fn all_wait(jobs: &HashMap<u64, Listed>, package: i64) -> Option<bool> {
    let its = jobs.values().filter(|j| j.package == Some(package));
    its.map(|j| j.waits).reduce(|all, waits| all && waits)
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
        let listed = Listed {
            package,
            cancel: cancel.clone(),
            waits: false,
        };
        self.jobs.lock().unwrap().insert(id, listed);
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
        for job in self.jobs.lock().unwrap().values() {
            if job.package.is_some_and(|p| packages.contains(&p)) {
                job.cancel.cancel();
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

    /// Like [`Self::or_cancelled`], for a place that others may have: the package shows that it
    /// waits, unless the place is free.
    async fn in_turn<T>(&self, place: impl Future<Output = T>) -> Result<T, Cancelled> {
        tokio::pin!(place);
        if !self.cancelled() {
            if let Poll::Ready(done) = futures::poll!(&mut place) {
                return Ok(done);
            }
        }
        let _waits = Waits::new(self);
        self.or_cancelled(place).await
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
        self.in_turn(lock.lock_owned()).await
    }

    /// The turn of one archive. Given back between two archives and while a question for a
    /// password waits, so the others go on.
    pub(super) async fn turn(&self) -> Result<Turn<'_>, Cancelled> {
        self.in_turn(self.queue.turns.next()).await
    }
}

/// While a job waits for its turn.
struct Waits<'a>(&'a Job);

impl<'a> Waits<'a> {
    fn new(job: &'a Job) -> Self {
        job.queue.set_waits(job.id, true);
        Self(job)
    }
}

impl Drop for Waits<'_> {
    fn drop(&mut self) {
        self.0.queue.set_waits(self.0.id, false);
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.queue.change(self.id, |jobs| {
            jobs.remove(&self.id);
        });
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
