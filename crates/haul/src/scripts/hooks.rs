//! Where the engine tells the scripts what happened. The events come from the places that save
//! the state (`finish_file`, `record_failure`, the extraction), not from `events.rs`: those
//! are for the UI and carry nothing a script needs.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use super::{Event, Payload};
use crate::captcha::Waiting;
use crate::db::{self, status};
use crate::engine::Engine;

/// How long a stop waits for the packages that are being completed.
const COMPLETE_TIME: Duration = Duration::from_secs(10);

/// What the engine remembers to tell the events of a package and of the queue once, in memory:
/// nothing of it is saved, and after a restart a package that goes on starts again.
#[derive(Default)]
pub struct State {
    queue: Mutex<Queue>,
    /// Finished downloads whose package (and its extraction) is still being completed.
    completing: AtomicUsize,
    /// Folder links of started packages that are being read.
    crawling: AtomicUsize,
    /// Packages that told `package.started`, until they are finished.
    started_packages: Mutex<HashSet<i64>>,
    /// How often each package told `package.finished`, for one that is off the list by the time
    /// another end of it is told. Changes only while `telling` is written.
    finishes_told: Mutex<HashMap<i64, u32>>,
    /// Read while a file is saved as finished until `download.finished` is told, written while a
    /// package is looked at: whoever sees all its files finished finds them all told.
    pub(crate) telling: tokio::sync::RwLock<()>,
    /// Tests: how long the next finished file takes from being saved to telling it.
    #[cfg(test)]
    pub(crate) stall: Mutex<Option<std::time::Duration>>,
}

#[derive(Default, Clone, Copy)]
struct Queue {
    /// A download started and the queue has not ended yet.
    busy: bool,
    /// How many downloads started.
    started: u64,
    /// How many downloads, packages, extractions and folder links ended by themselves, so not
    /// because they were paused or deleted.
    ended: u64,
    /// As many of them ended while others were still open: the end of the queue is not theirs.
    settled: u64,
}

impl State {
    /// Something of the queue ended by itself. Before it no longer counts as running, so whoever
    /// finds the queue empty then knows.
    pub fn ended(&self) {
        self.queue.lock().unwrap().ended += 1;
    }

    /// Until it is dropped, the queue is not done.
    pub fn completing(&self) -> impl Drop + '_ {
        struct Completing<'a>(&'a State);
        impl Drop for Completing<'_> {
            fn drop(&mut self) {
                self.0.end_completing();
            }
        }
        self.begin_completing();
        Completing(self)
    }

    /// Like [`Self::completing`], but a stop does not wait for it: it starts over after the restart.
    pub fn crawling(&self) -> impl Drop + '_ {
        struct Crawling<'a>(&'a State);
        impl Drop for Crawling<'_> {
            fn drop(&mut self) {
                self.0.ended();
                self.0.crawling.fetch_sub(1, Ordering::SeqCst);
            }
        }
        self.crawling.fetch_add(1, Ordering::SeqCst);
        Crawling(self)
    }

    #[cfg(test)]
    pub(crate) async fn stall(&self) {
        let time = self.stall.lock().unwrap().take();
        if let Some(time) = time {
            tokio::time::sleep(time).await;
        }
    }

    /// A finished download hands over to `on_download_finished`; the queue is not done before
    /// `end_completing`. Counted before the task starts, or the worker could end first.
    pub fn begin_completing(&self) {
        self.completing.fetch_add(1, Ordering::SeqCst);
    }

    /// Waits, not for ever, until no package is being completed.
    pub async fn completed(&self) {
        let completed = async {
            while self.completing.load(Ordering::SeqCst) > 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let _ = tokio::time::timeout(COMPLETE_TIME, completed).await;
    }

    pub fn end_completing(&self) {
        self.ended();
        self.completing.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Engine {
    /// An event for the scripts and the notifications, both in the background. A script that
    /// fails, or never starts, changes nothing about the download.
    pub(crate) fn script_event(&self, payload: Payload) {
        self.notifier.event(&payload);
        self.scripts
            .dispatch(payload, self.settings().script_timeout());
    }

    /// `download.finished` and `download.failed`: `path` is where the file is, or would be.
    pub(crate) fn download_script_event(
        &self,
        event: Event,
        package: &db::Package,
        download: &db::Download,
        path: &Path,
        error: Option<&str>,
    ) {
        self.script_event(Payload::file(
            event,
            package,
            &self.package_dir(package),
            &self.done_dir(),
            download,
            path,
            error,
        ));
    }

    /// `captcha.waiting`, with the file it is for. The plugin only knows its link, so the same
    /// link in two packages is told apart by which one is being resolved.
    pub(crate) async fn captcha_script_event(&self, waiting: Waiting) {
        let download: Option<db::Download> = sqlx::query_as(
            "SELECT * FROM downloads WHERE url = ? ORDER BY status = ? DESC, id DESC LIMIT 1",
        )
        .bind(&waiting.link)
        .bind(status::RESOLVING)
        .fetch_optional(&self.db)
        .await
        .unwrap_or_default();
        let package = match &download {
            Some(d) => db::get_package(&self.db, d.package_id)
                .await
                .unwrap_or_default(),
            None => None,
        };
        let done = self.done_dir();
        let file = download.zip(package).map(|(d, p)| {
            let path = self.download_dir(&p, &d).join(&d.name);
            let folder = self.package_dir(&p);
            Payload::file(Event::CaptchaWaiting, &p, &folder, &done, &d, &path, None)
        });
        self.script_event(Payload::captcha(file, &waiting, &done));
    }

    /// `extract.failed`.
    pub(crate) fn package_script_event(
        &self,
        event: Event,
        package: &db::Package,
        error: Option<&str>,
    ) {
        self.script_event(Payload::package(
            event,
            package,
            &self.package_dir(package),
            &self.done_dir(),
            error,
        ));
    }

    /// The package as it is before its extraction, for `package_finished_script_event`.
    pub(crate) async fn finished_package(&self, package_id: i64) -> Option<Finished> {
        let _telling = self.script_state.telling.read().await;
        let package = db::get_package(&self.db, package_id).await.ok()??;
        let newest = self.newest_finish(package_id).await;
        let told: Option<i64> =
            sqlx::query_scalar("SELECT finished_notified FROM packages WHERE id = ?")
                .bind(package_id)
                .fetch_optional(&self.db)
                .await
                .ok()??;
        Some(Finished {
            untold: newest.is_some_and(|n| told.is_none_or(|t| t < n)),
            told: self.finishes_told(package_id),
            package,
            newest,
        })
    }

    /// When the newest file of the package finished; none if it has no files or one is missing.
    async fn newest_finish(&self, package_id: i64) -> Option<i64> {
        let downloads = db::package_downloads(&self.db, package_id).await.ok()?;
        let all_done = downloads.iter().all(|d| d.status == status::FINISHED);
        downloads
            .iter()
            .map(|d| d.finished_at.unwrap_or(0))
            .max()
            .filter(|_| all_done)
    }

    /// `package.finished`, once for the files that finished: it is told apart from an earlier
    /// run by the finish time of the package's newest file, so two downloads that end together
    /// do not tell it twice, and a file added and finished later does. The extraction may have
    /// taken files, or with them the whole package, off the list since `before`.
    pub(crate) async fn package_finished_script_event(&self, before: Finished) {
        let _telling = self.script_state.telling.write().await;
        let id = before.package.id;
        let Ok(now) = db::get_package(&self.db, id).await else {
            return;
        };
        let first = match &now {
            Some(_) => match self.newest_finish(id).await {
                Some(newest) => {
                    let newest = before.newest.map_or(newest, |b| b.max(newest));
                    self.claim_finish(id, newest).await
                }
                None => false,
            },
            None => before.untold && before.told == self.finishes_told(id),
        };
        if first {
            let told = &self.script_state.finishes_told;
            *told.lock().unwrap().entry(id).or_default() += 1;
            self.script_state
                .started_packages
                .lock()
                .unwrap()
                .remove(&id);
            let package = now.unwrap_or(before.package);
            self.package_script_event(Event::PackageFinished, &package, None);
        }
    }

    /// Whether the finish at `newest` was not told yet; it counts as told from now on.
    async fn claim_finish(&self, package_id: i64, newest: i64) -> bool {
        sqlx::query(
            "UPDATE packages SET finished_notified = ?2
             WHERE id = ?1 AND (finished_notified IS NULL OR finished_notified < ?2)",
        )
        .bind(package_id)
        .bind(newest)
        .execute(&self.db)
        .await
        .is_ok_and(|r| r.rows_affected() == 1)
    }

    fn finishes_told(&self, package_id: i64) -> u32 {
        let told = self.script_state.finishes_told.lock().unwrap();
        told.get(&package_id).copied().unwrap_or_default()
    }
}

/// A package before its extraction, see `finished_package`.
pub(crate) struct Finished {
    package: db::Package,
    /// When its newest file finished; none while a file is still missing.
    newest: Option<i64>,
    /// `package.finished` did not come for that file yet.
    untold: bool,
    /// How often it came by then (`State::finishes_told`).
    told: u32,
}

impl Engine {
    /// A worker takes a download: `download.started`, and with it `package.started` for the
    /// first of its package and `queue.started` when the queue was idle.
    pub(crate) fn started_script_events(&self, package: &db::Package, download: &db::Download) {
        let state = &self.script_state;
        let idle = {
            let mut queue = state.queue.lock().unwrap();
            queue.started += 1;
            if !queue.busy {
                queue.settled = queue.ended;
            }
            !std::mem::replace(&mut queue.busy, true)
        };
        if idle {
            self.script_event(Payload::queue(Event::QueueStarted, &self.done_dir()));
        }
        if state.started_packages.lock().unwrap().insert(package.id) {
            self.package_script_event(Event::PackageStarted, package, None);
        }
        let path = self.download_dir(package, download).join(&download.name);
        self.download_script_event(Event::DownloadStarted, package, download, &path, None);
    }

    /// `queue.finished` once nothing is loading, waiting for its turn or paused, no folder link
    /// of a started package is being expanded, no package is being completed and no extraction
    /// runs. Called wherever one of those ends. Paused downloads count as waiting: pausing
    /// everything must not look like the end (a script that shuts the machine down would run).
    /// So does a crawling link: its files are about to be queued.
    ///
    /// Whoever finds the queue empty ends it. It is told if something ended by itself since there
    /// was other work; if only the rest was deleted, it is not: a wrong link taken off the list
    /// must not shut the machine down.
    pub(crate) async fn check_queue_end(&self) {
        let state = &self.script_state;
        let before = *state.queue.lock().unwrap();
        if !before.busy {
            return;
        }
        let open: Result<i64, _> = sqlx::query_scalar(
            "SELECT COUNT(*) FROM downloads d WHERE d.status IN (?, ?, ?, ?)
             OR (d.status = ? AND EXISTS
                 (SELECT 1 FROM packages p WHERE p.id = d.package_id AND p.collector = 0))",
        )
        .bind(status::QUEUED)
        .bind(status::RESOLVING)
        .bind(status::DOWNLOADING)
        .bind(status::PAUSED)
        .bind(status::CRAWLING)
        .fetch_one(&self.db)
        .await;
        let Ok(open) = open else { return };
        // Those running without an open row end soon and look again.
        let running = self.active_count() > 0
            || state.completing.load(Ordering::SeqCst) > 0
            || state.crawling.load(Ordering::SeqCst) > 0
            || self.extraction_running();
        let told = {
            let mut queue = state.queue.lock().unwrap();
            if open > 0 {
                queue.settled = queue.settled.max(before.ended);
                return;
            }
            if running || !queue.busy || queue.started != before.started {
                return;
            }
            queue.busy = false;
            queue.ended > queue.settled
        };
        if told {
            self.script_event(Payload::queue(Event::QueueFinished, &self.done_dir()));
        }
    }

    pub(crate) async fn check_hoster_limit(&self) {
        if self.active_count() > 0
            || self.script_state.completing.load(Ordering::SeqCst) > 0
            || self.script_state.crawling.load(Ordering::SeqCst) > 0
        {
            return;
        }
        let limited: Result<i64, _> = sqlx::query_scalar(
            "SELECT COUNT(*) FROM downloads WHERE status = ? AND free_reason IS NOT NULL",
        )
        .bind(status::QUEUED)
        .fetch_one(&self.db)
        .await;

        let total: Result<i64, _> =
            sqlx::query_scalar("SELECT COUNT(*) FROM downloads WHERE status = ?")
                .bind(status::QUEUED)
                .fetch_one(&self.db)
                .await;

        if let (Ok(limited_count), Ok(total_count)) = (limited, total) {
            if limited_count > 0 && limited_count == total_count {
                self.script_event(Payload::queue(Event::HosterLimitReached, &self.done_dir()));
            }
        }
    }
}
