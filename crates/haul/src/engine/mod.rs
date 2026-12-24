//! Queue manager: decides which downloads run, keeps live progress and exposes the
//! operations the API needs (add, pause, resume, delete, online check).

pub mod crypt;
#[cfg(test)]
mod direct_link_tests;
pub mod extract;
pub mod hash;
mod limiter;
mod multihoster;
#[cfg(test)]
mod multihoster_tests;
#[cfg(test)]
mod package_extraction_tests;
#[cfg(test)]
mod package_label_tests;
pub mod package_state;
#[cfg(test)]
mod package_state_tests;
#[cfg(test)]
mod proxy_tests;
#[cfg(test)]
mod queue_tests;
mod resolve;
mod room;
#[cfg(test)]
mod room_tests;
#[cfg(test)]
mod script_captcha_tests;
#[cfg(test)]
mod script_extract_tests;
#[cfg(test)]
mod script_order_tests;
#[cfg(test)]
mod script_queue_tests;
#[cfg(test)]
mod script_tests;
mod slot;
#[cfg(test)]
mod slot_hold_tests;
#[cfg(test)]
mod slot_tests;
mod video;
#[cfg(test)]
mod video_tests;
mod worker;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use anyhow::{anyhow, Result};
use futures::StreamExt;
use tokio::sync::{watch, Notify};
use tokio_util::sync::CancellationToken;

use crate::config::Config;
use crate::crypto::SecretBox;
use crate::db::{self, status, Db, Download, Settings};
use crate::events::{Event, Events, ExtractProgress, ProgressItem, Topic};
use crate::plugins::{AccountCreds, ErrorKind, PluginError, PluginManager};
use crate::proxy::ProxyProfile;
use crate::util::{self, now_ms};

pub use limiter::Limiter;
pub use slot::{Holds, Slot, Turns};

/// Live counters of a running download, shared between worker and progress ticker.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    /// -1 while unknown.
    pub size: AtomicI64,
    /// What happens after the last byte: `PHASE_*`.
    pub phase: AtomicU8,
    /// Segments receiving bytes right now.
    pub transferring: AtomicUsize,
    /// What the download blocks for the others.
    pub slot: Slot,
}

impl Progress {
    fn loads(&self) -> bool {
        self.transferring.load(Ordering::SeqCst) > 0
    }
}

/// Downloading (or anything without its own label).
pub const PHASE_DOWNLOAD: u8 = 0;
/// All bytes there, waiting for its turn to verify the checksum (`Engine::hash_checks`).
pub const PHASE_HASH_WAIT: u8 = 1;
/// Verifying the checksum.
pub const PHASE_HASHING: u8 = 2;

/// The phase as the UI gets it; none while downloading.
fn phase_name(phase: u8) -> Option<&'static str> {
    match phase {
        PHASE_HASH_WAIT => Some("hashWait"),
        PHASE_HASHING => Some("hashing"),
        _ => None,
    }
}

/// A download the scheduler may start.
#[derive(Clone, sqlx::FromRow)]
struct Queued {
    id: i64,
    plugin_id: Option<String>,
    /// Hoster and proxy profile: another exit IP is another guest for the hoster.
    #[sqlx(flatten)]
    route: HosterRoute,
}

#[derive(Clone, PartialEq, sqlx::FromRow, serde::Serialize)]
struct HosterRoute {
    /// The plugin's id, or the link's host for one no plugin knows (a multihoster may load it).
    hoster: String,
    proxy_id: Option<i64>,
}

struct Active {
    route: HosterRoute,
    cancel: CancellationToken,
    progress: Arc<Progress>,
    /// Flips to true when the worker task has exited.
    exited: watch::Receiver<bool>,
    /// For a worker that does not stop when cancelled.
    task: tokio::task::AbortHandle,
}

pub struct Engine {
    pub db: Db,
    pub cfg: Config,
    pub plugins: Arc<PluginManager>,
    pub events: Events,
    pub secrets: SecretBox,
    settings: RwLock<Settings>,
    /// Where finished downloads go: `cfg.done_dir`, unless the desktop's settings moved it.
    done_dir: RwLock<PathBuf>,
    active: Mutex<HashMap<i64, Active>>,
    /// Bytes per second of the running downloads, from the last progress tick.
    speeds: Mutex<HashMap<i64, u64>>,
    wake: Arc<Notify>,
    limiter: Limiter,
    shutdown: CancellationToken,
    /// Extraction progress per folder (relative to the done folder) and its package.
    extracting: Mutex<HashMap<String, (Option<i64>, u8)>>,
    /// Last extraction error of folders without a package (Fertig view).
    pub(crate) folder_errors: Mutex<HashMap<String, String>>,
    /// Hosters whose limit holds for all their downloads (`HosterLimitError`, JD:
    /// ERROR_IP_BLOCKED): until when, and the hoster's message.
    hoster_waits: Mutex<HashMap<String, (i64, String)>>,
    /// Multihoster accounts that cannot take a hoster's links for now: (account, domain) →
    /// until, and the service's message.
    multihoster_skips: Mutex<HashMap<(i64, String), (i64, String)>>,
    /// Serializes changes to the archive password list (JD: `PWLOCK`).
    archive_passwords: tokio::sync::Mutex<()>,
    /// One checksum check at a time, the others wait (JD GeneralSettings
    /// `getMaxConcurrentHashChecks`, default 1): several at once only compete for the disk.
    pub(crate) hash_checks: tokio::sync::Semaphore,
    /// yt-dlp for video sites: found, installed and updated on start.
    pub ytdlp: Arc<crate::ytdlp::Ytdlp>,
    /// Post-processing scripts started on download and package events.
    pub scripts: crate::scripts::Scripts,
    /// What the script events remember between calls.
    pub(crate) script_state: crate::scripts::hooks::State,
    /// The disks a test pretends for its folders.
    #[cfg(test)]
    faked_space: Mutex<Vec<(PathBuf, crate::disk::Space)>>,
    /// Whether a test's file system shares the blocks of a copy.
    #[cfg(test)]
    faked_clones: std::sync::atomic::AtomicBool,
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AddLinks {
    pub links: String,
    pub package_name: Option<String>,
    pub target_dir: Option<String>,
    /// Queue immediately instead of keeping the links in the Linksammler.
    pub start: bool,
    /// Who adds the links: the name of a program (`quasarr`), or one of Haul's own (`manual`,
    /// `cnl`, `extension`, `clipboard`); none is `manual`.
    pub source: Option<String>,
    pub source_page: Option<String>,
    /// The program's category for the package, to tell its packages apart by.
    pub category: Option<String>,
    /// The program's own id for the package. Haul returns it and does not check for duplicates.
    pub external_id: Option<String>,
    /// Archive passwords, one per line.
    pub passwords: Option<String>,
    /// Password of protected files or folders (JD's Linkgrabber "Download password"); plugins
    /// get it through `ctx.password`.
    pub download_password: Option<String>,
    /// The Linksammler's one password field: usually one password covers the protected
    /// download and the archive, so it serves as both (download password and the first archive
    /// password) wherever those are not given on their own.
    pub password: Option<String>,
    /// The proxy profile the package's downloads go through: `0` is direct, none takes the
    /// default profile of the settings.
    pub proxy: Option<i64>,
    /// The extraction settings for this package alone, so a program can choose them without
    /// changing the user's; none follows the setting of the same name.
    pub auto_extract: Option<bool>,
    pub delete_archives: Option<bool>,
    pub remove_archive_downloads: Option<bool>,
    pub ask_archive_password: Option<bool>,
}

impl Engine {
    pub async fn new(
        db: Db,
        cfg: Config,
        plugins: Arc<PluginManager>,
        events: Events,
    ) -> Result<Arc<Self>> {
        let settings = Settings::load(&db).await?;
        crate::cloudflare::configure(&settings.cloudflare_solver, cfg.cf_solver.as_deref());
        if let Some(c) = plugins.captchas() {
            let secrets = SecretBox::new(&cfg.app_secret);
            crate::solver::settings::apply(&c.solver, &db, &secrets, &cfg.captcha_solver).await;
        }
        let limiter = Limiter::new(settings.speed_limit_kib);
        // Anything that was running when the process stopped goes back to the queue;
        // segment progress in the database makes it resume where it left off.
        sqlx::query("UPDATE downloads SET status = ? WHERE status IN (?, ?)")
            .bind(status::QUEUED)
            .bind(status::RESOLVING)
            .bind(status::DOWNLOADING)
            .execute(&db)
            .await?;
        sqlx::query("UPDATE packages SET extract = 'pending' WHERE extract = 'running'")
            .execute(&db)
            .await?;
        let ytdlp = Arc::new(crate::ytdlp::Ytdlp::new(
            &cfg,
            plugins.direct_clients(None).follow,
        ));
        let scripts = crate::scripts::Scripts::new(db.clone(), events.clone(), cfg.scripts_dir());
        let engine = Arc::new(Self {
            ytdlp,
            scripts,
            script_state: Default::default(),
            #[cfg(test)]
            faked_space: Mutex::default(),
            #[cfg(test)]
            faked_clones: Default::default(),
            secrets: SecretBox::new(&cfg.app_secret),
            db,
            done_dir: RwLock::new(cfg.done_dir.clone()),
            cfg,
            plugins,
            events,
            settings: RwLock::new(settings),
            active: Mutex::new(HashMap::new()),
            speeds: Mutex::new(HashMap::new()),
            wake: Arc::default(),
            limiter,
            shutdown: CancellationToken::new(),
            extracting: Mutex::new(HashMap::new()),
            folder_errors: Mutex::new(HashMap::new()),
            hoster_waits: Mutex::new(HashMap::new()),
            multihoster_skips: Mutex::new(HashMap::new()),
            archive_passwords: tokio::sync::Mutex::new(()),
            hash_checks: tokio::sync::Semaphore::new(1),
        });
        if let Some(c) = engine.plugins.captchas() {
            // Weak: the engine owns the plugins, and they the captchas.
            let weak = Arc::downgrade(&engine);
            c.on_waiting(move |waiting| {
                if let Some(e) = weak.upgrade() {
                    tokio::spawn(async move { e.captcha_script_event(waiting).await });
                }
            });
        }
        Ok(engine)
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    pub async fn update_settings(&self, s: Settings) -> Result<Settings> {
        let s = s.clamp();
        s.save(&self.db).await?;
        self.limiter.set_limit(s.speed_limit_kib);
        crate::cloudflare::configure(&s.cloudflare_solver, self.cfg.cf_solver.as_deref());
        *self.settings.write().unwrap() = s.clone();
        self.events.changed(Topic::Settings);
        self.wake.notify_one();
        Ok(s)
    }

    pub fn wake(&self) {
        self.wake.notify_one();
    }

    pub(crate) fn set_extract_progress(
        &self,
        rel: &str,
        package_id: Option<i64>,
        percent: Option<u8>,
    ) {
        let mut map = self.extracting.lock().unwrap();
        match percent {
            Some(p) => {
                map.insert(rel.to_string(), (package_id, p));
            }
            None => {
                map.remove(rel);
            }
        }
    }

    pub fn extract_progress_of(&self, rel: &str) -> Option<u8> {
        self.extracting.lock().unwrap().get(rel).map(|(_, p)| *p)
    }

    /// Whether an extraction runs in `rel` (relative to the done folder, as
    /// `files::relative` writes it), in a folder inside it, or in a folder it is inside.
    pub fn extracting_near(&self, rel: &str) -> bool {
        let within = |inner: &str, outer: &str| {
            outer.is_empty() || inner == outer || inner.starts_with(&format!("{outer}/"))
        };
        self.extracting
            .lock()
            .unwrap()
            .keys()
            .any(|k| within(k, rel) || within(rel, k))
    }

    /// Whether any extraction runs.
    pub(crate) fn extraction_running(&self) -> bool {
        !self.extracting.lock().unwrap().is_empty()
    }

    pub fn active_count(&self) -> usize {
        self.active.lock().unwrap().len()
    }

    /// The parallel slots in use: a download waiting for a person's answer takes none.
    pub fn busy_slots(&self) -> usize {
        let active = self.active.lock().unwrap();
        active.values().filter(|a| a.progress.slot.taken()).count()
    }

    /// Gives free slots back to started downloads that wait for one (they come before the queue);
    /// returns how many are left.
    fn free_after_grants(&self) -> usize {
        let max = self.settings().max_parallel as usize;
        let active = self.active.lock().unwrap();
        let busy = |a: &&Active| a.progress.slot.taken();
        let mut free = max.saturating_sub(active.values().filter(busy).count());
        let mut ids: Vec<_> = active.keys().collect();
        ids.sort();
        for id in ids {
            if free > 0 && active[id].progress.slot.grant() {
                free -= 1;
            }
        }
        free
    }

    /// The hosters whose next downloads wait for one that is running (`Slot::holds_hoster`).
    fn held_hosters(&self) -> Vec<HosterRoute> {
        let active = self.active.lock().unwrap();
        active
            .values()
            .filter(|a| a.progress.slot.holds_hoster())
            .map(|a| a.route.clone())
            .collect()
    }

    pub fn tmp_path(&self, id: i64) -> PathBuf {
        self.cfg.tmp_dir.join(format!("{id}.part"))
    }

    /// The done folder: where finished downloads go and what the Done view shows.
    pub fn done_dir(&self) -> PathBuf {
        self.done_dir.read().unwrap().clone()
    }

    /// Moves the done folder for what finishes from now on (desktop settings); the files
    /// already there stay where they are.
    pub fn set_done_dir(&self, dir: PathBuf) {
        *self.done_dir.write().unwrap() = dir;
        self.events.changed(Topic::Settings);
    }

    pub fn package_dir(&self, pkg: &db::Package) -> PathBuf {
        let rel = util::sanitize_rel_dir(&pkg.target_dir);
        if rel.is_empty() {
            self.done_dir()
        } else {
            self.done_dir().join(rel)
        }
    }

    /// Where a finished download goes: the package folder, or its subfolder from the crawl.
    pub fn download_dir(&self, pkg: &db::Package, d: &Download) -> PathBuf {
        let dir = self.package_dir(pkg);
        match d.subdir.as_deref().map(util::sanitize_rel_dir) {
            Some(sub) if !sub.is_empty() => dir.join(sub),
            _ => dir,
        }
    }

    /// Scheduler loop plus the progress ticker. Runs until shutdown.
    pub async fn run(self: Arc<Self>) {
        let ticker = tokio::spawn(self.clone().progress_loop());
        let this = self.clone();
        tokio::spawn(async move { this.resume_pending_extractions().await });
        tokio::spawn(self.clone().resume_crawls());
        let ytdlp = self.ytdlp.clone();
        tokio::spawn(async move { ytdlp.refresh().await });
        loop {
            if let Err(e) = self.fill_slots().await {
                tracing::error!("scheduler: {e:#}");
            }
            tokio::select! {
                _ = self.shutdown.cancelled() => break,
                _ = self.wake.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            }
        }
        ticker.abort();
    }

    /// Stops all workers and waits until they have written their progress.
    pub async fn shutdown(&self) {
        self.shutdown.cancel();
        let waits: Vec<_> = {
            let active = self.active.lock().unwrap();
            active
                .values()
                .map(|a| {
                    a.cancel.cancel();
                    a.exited.clone()
                })
                .collect()
        };
        for mut w in waits {
            let _ = tokio::time::timeout(Duration::from_secs(10), w.wait_for(|x| *x)).await;
        }
    }

    /// Every download from `plugin` waits until `until` (ms), with the hoster's message.
    pub(crate) fn set_hoster_wait(&self, plugin: &str, until: i64, message: &str) {
        tracing::info!(
            plugin,
            wait_s = (until - now_ms()) / 1000,
            "hoster limit: all its downloads wait"
        );
        self.hoster_waits
            .lock()
            .unwrap()
            .insert(plugin.to_string(), (until, message.to_string()));
    }

    /// Puts queued downloads of limited hosters on hold (retry_at and the message), so the
    /// scheduler skips them and the UI shows why; also those queued after the limit came.
    async fn apply_hoster_waits(&self) -> Result<()> {
        let now = now_ms();
        let waits: Vec<(String, i64, String)> = {
            let mut map = self.hoster_waits.lock().unwrap();
            map.retain(|_, (until, _)| *until > now);
            map.iter()
                .map(|(p, (u, m))| (p.clone(), *u, m.clone()))
                .collect()
        };
        for (plugin, until, message) in waits {
            let changed = sqlx::query(
                "UPDATE downloads SET retry_at = ?, error = ?
                 WHERE plugin_id = ? AND status = ? AND (retry_at IS NULL OR retry_at < ?)",
            )
            .bind(until)
            .bind(&message)
            .bind(&plugin)
            .bind(status::QUEUED)
            .bind(until)
            .execute(&self.db)
            .await?
            .rows_affected();
            if changed > 0 {
                self.events.changed(Topic::Downloads);
            }
        }
        Ok(())
    }

    async fn fill_slots(self: &Arc<Self>) -> Result<()> {
        if self.shutdown.is_cancelled() {
            return Ok(());
        }
        self.apply_hoster_waits().await?;
        // Again as long as something starts: the first links may be all of one hoster that serves
        // one at a time, and leave slots to those behind them.
        loop {
            let free = self.free_after_grants();
            if free == 0
                || self.shutdown.is_cancelled()
                || !self.start_queued(&self.next_queued(free + 8).await?)
            {
                return Ok(());
            }
        }
    }

    /// The next downloads in the queue's order, without those of the hosters that have to wait.
    async fn next_queued(&self, limit: usize) -> Result<Vec<Queued>> {
        let queued = sqlx::query_as(
            "WITH queue AS (
                 SELECT d.*, p.proxy_id, COALESCE(d.plugin_id, SUBSTR(after, 1, INSTR(after, '/') - 1)) AS hoster
                 FROM (SELECT *, SUBSTR(url, INSTR(url, '://') + 3) || '/' AS after FROM downloads) d
                 JOIN packages p ON p.id = d.package_id
             )
             SELECT d.id, d.plugin_id, d.hoster, d.proxy_id FROM queue d
             WHERE d.status = ? AND (d.retry_at IS NULL OR d.retry_at <= ?)
               AND NOT EXISTS (SELECT 1 FROM json_each(?) held
                               WHERE held.value ->> 'hoster' = d.hoster
                                 AND held.value ->> 'proxy_id' IS d.proxy_id)
             ORDER BY d.package_id, d.id LIMIT ?",
        )
        .bind(status::QUEUED)
        .bind(now_ms())
        .bind(serde_json::to_string(&self.held_hosters())?)
        .bind(limit as i64)
        .fetch_all(&self.db)
        .await?;
        Ok(queued)
    }

    /// Starts the downloads while there are free slots. Slots and hoster limits count as they are
    /// now: both can change while the queue is read, by the settings or by a download that just
    /// ran into its hoster's limit. Returns whether any started.
    fn start_queued(self: &Arc<Self>, queued: &[Queued]) -> bool {
        let mut started = false;
        for next in queued {
            // In this order: a worker reports its hoster's limit before it gives up its slot.
            if self.busy_slots() >= self.settings().max_parallel as usize {
                break;
            }
            let plugin = next.plugin_id.as_deref();
            if plugin.is_some_and(|p| self.hoster_waits_for(p))
                || self.held_hosters().contains(&next.route)
            {
                continue;
            }
            started |= self.start_worker(next);
        }
        started
    }

    /// Whether the hoster's limit still holds (`set_hoster_wait`).
    fn hoster_waits_for(&self, plugin: &str) -> bool {
        self.hoster_waits
            .lock()
            .unwrap()
            .get(plugin)
            .is_some_and(|(until, _)| *until > now_ms())
    }

    /// Whether another download without a plugin loads from the server of `d` (its link's host).
    async fn server_serves_another(&self, d: &Download) -> Result<bool> {
        let host = |url: &str| Some(url::Url::parse(url).ok()?.host_str()?.to_string());
        if self.plugins.find_for(&d.url).is_some() {
            return Ok(false);
        }
        let loading: Vec<i64> = {
            let active = self.active.lock().unwrap();
            let others = active.iter().filter(|(id, _)| **id != d.id);
            others
                .filter(|(_, a)| a.progress.loads())
                .map(|(id, _)| *id)
                .collect()
        };
        for id in loading {
            let other = db::get_download(&self.db, id).await?;
            if other.is_some_and(|o| host(&o.url) == host(&d.url)) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn start_worker(self: &Arc<Self>, next: &Queued) -> bool {
        let id = next.id;
        let route = next.route.clone();
        let serial = next
            .plugin_id
            .as_deref()
            .and_then(|p| self.plugins.get(p))
            .is_some_and(|p| p.serial);
        let mut active = self.active.lock().unwrap();
        if active.contains_key(&id) {
            return false;
        }
        let cancel = self.shutdown.child_token();
        let progress = Arc::new(Progress {
            done: AtomicU64::new(0),
            size: AtomicI64::new(-1),
            phase: AtomicU8::new(PHASE_DOWNLOAD),
            transferring: AtomicUsize::new(0),
            slot: Slot::new(self.wake.clone(), serial),
        });
        let (tx, rx) = watch::channel(false);
        let this = self.clone();
        let (c, p) = (cancel.clone(), progress.clone());
        // Started while `active` is locked: the task's own removal waits for the entry.
        let task = tokio::spawn(async move {
            worker::run(&this, id, &c, &p).await;
            this.forget_worker(id, &p);
            let _ = tx.send(true);
            this.events.changed(Topic::Downloads);
            this.wake.notify_one();
            this.queue_finished_script_event().await;
        });
        active.insert(
            id,
            Active {
                route,
                cancel,
                progress,
                exited: rx,
                task: task.abort_handle(),
            },
        );
        true
    }

    /// Removes the worker of `id` from the active ones, if it is still the run with `progress`
    /// (a stuck run given up by `stop_worker` must not remove the next one).
    fn forget_worker(&self, id: i64, progress: &Arc<Progress>) {
        let mut active = self.active.lock().unwrap();
        if active
            .get(&id)
            .is_some_and(|a| Arc::ptr_eq(&a.progress, progress))
        {
            active.remove(&id);
        }
    }

    /// Cancels a running worker and waits until it has persisted its state.
    async fn stop_worker(&self, id: i64) {
        let exited = {
            let active = self.active.lock().unwrap();
            active.get(&id).map(|a| {
                a.cancel.cancel();
                a.exited.clone()
            })
        };
        let Some(mut rx) = exited else { return };
        if tokio::time::timeout(Duration::from_secs(15), rx.wait_for(|x| *x))
            .await
            .is_err()
        {
            // Stuck past its cancellation: stop it where it waits and give up its slot, or the
            // slot stays taken until the server restarts.
            tracing::warn!(id, "worker did not stop within 15 s, aborting it");
            let gone = self.active.lock().unwrap().remove(&id);
            if let Some(a) = gone {
                a.task.abort();
            }
            self.events.changed(Topic::Downloads);
            self.wake.notify_one();
        }
    }

    async fn progress_loop(self: Arc<Self>) {
        let mut last: HashMap<i64, (u64, f64)> = HashMap::new();
        let mut extracted_before = false;
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            interval.tick().await;
            let snapshot: Vec<(i64, u64, i64, u8)> = {
                let active = self.active.lock().unwrap();
                active
                    .iter()
                    .map(|(id, a)| {
                        (
                            *id,
                            a.progress.done.load(Ordering::Relaxed),
                            a.progress.size.load(Ordering::Relaxed),
                            a.progress.phase.load(Ordering::Relaxed),
                        )
                    })
                    .collect()
            };
            let mut items = Vec::with_capacity(snapshot.len());
            let mut next = HashMap::new();
            let mut total = 0u64;
            for (id, done, size, phase) in snapshot {
                let (prev_done, prev_speed) = last.get(&id).copied().unwrap_or((done, 0.0));
                let delta = done.saturating_sub(prev_done) as f64;
                // Exponential moving average keeps the number readable.
                let speed = if prev_speed == 0.0 {
                    delta
                } else {
                    prev_speed * 0.6 + delta * 0.4
                };
                next.insert(id, (done, speed));
                total += speed as u64;
                items.push(ProgressItem {
                    id,
                    bytes_done: done,
                    size: (size >= 0).then_some(size as u64),
                    speed: speed as u64,
                    phase: phase_name(phase),
                });
            }
            *self.speeds.lock().unwrap() = items.iter().map(|i| (i.id, i.speed)).collect();
            last = next;
            let extract: Vec<ExtractProgress> = self
                .extracting
                .lock()
                .unwrap()
                .iter()
                .map(|(path, &(package_id, percent))| ExtractProgress {
                    path: path.clone(),
                    package_id,
                    percent,
                })
                .collect();
            if !items.is_empty() || !last.is_empty() || !extract.is_empty() || extracted_before {
                self.events.send(Event::Progress {
                    items,
                    total_speed: total,
                    extract: extract.clone(),
                });
            }
            extracted_before = !extract.is_empty();
        }
    }

    /// Current total speed in bytes/s (sum of the last progress tick's per-download speed
    /// is kept in the UI; this is a cheap fallback for `/api/stats`).
    pub fn live_bytes(&self) -> HashMap<i64, u64> {
        let active = self.active.lock().unwrap();
        active
            .iter()
            .map(|(id, a)| (*id, a.progress.done.load(Ordering::Relaxed)))
            .collect()
    }

    pub async fn pick_account(
        &self,
        plugin_id: &str,
        proxy: Option<&ProxyProfile>,
    ) -> Result<Option<AccountCreds>> {
        let acc: Option<db::Account> = sqlx::query_as(
            "SELECT * FROM accounts WHERE plugin_id = ? AND enabled = 1 AND status != 'invalid'
             ORDER BY traffic_left IS NULL, traffic_left DESC, id LIMIT 1",
        )
        .bind(plugin_id)
        .fetch_optional(&self.db)
        .await?;
        match acc {
            Some(a) => Ok(Some(self.account_creds(&a, proxy).await?)),
            None => Ok(None),
        }
    }

    /// Decrypts an account for a plugin call and brings back its saved session, so a login
    /// survives restarts (like JD's saved account cookies).
    /// The session is the one of `proxy`: logins through another exit IP are kept apart.
    pub async fn account_creds(
        &self,
        a: &db::Account,
        proxy: Option<&ProxyProfile>,
    ) -> Result<AccountCreds> {
        if !self.plugins.has_session(&a.plugin_id, a.id, proxy) {
            let stored = match proxy {
                None => a.session.clone(),
                Some(p) => crate::proxy::stored_session(&self.db, a.id, p.id).await?,
            };
            if let Some(stored) = &stored {
                let restored = self.secrets.decrypt(stored).and_then(|json| {
                    self.plugins
                        .restore_session(&a.plugin_id, a.id, proxy, &json)
                });
                if let Err(e) = restored {
                    tracing::warn!(account = a.id, "saved session not usable: {e:#}");
                }
            }
        }
        let secret = self.secrets.decrypt(&a.secret)?;
        Ok(AccountCreds::from_account(a, secret))
    }

    /// Persists an account's cookies after a plugin call.
    /// Keeps the download password a plugin call got from the user, or forgets a wrong one.
    pub async fn save_password(&self, id: i64, password: Option<&str>) -> Result<()> {
        sqlx::query("UPDATE downloads SET password = ? WHERE id = ?")
            .bind(password)
            .bind(id)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    pub async fn save_session(&self, plugin_id: &str, account: i64, proxy: Option<&ProxyProfile>) {
        let Some(json) = self.plugins.session_json(plugin_id, account, proxy) else {
            return;
        };
        let saved = match self.secrets.encrypt(&json) {
            Ok(enc) => match proxy {
                None => sqlx::query("UPDATE accounts SET session = ? WHERE id = ?")
                    .bind(enc)
                    .bind(account)
                    .execute(&self.db)
                    .await
                    .map(|_| ()),
                Some(p) => crate::proxy::store_session(&self.db, account, p.id, &enc).await,
            },
            Err(e) => {
                tracing::warn!(account, "cannot encrypt session: {e:#}");
                return;
            }
        };
        if let Err(e) = saved {
            tracing::warn!(account, "cannot save session: {e:#}");
        }
    }

    /// An account the hoster rejected during a download or crawl is checked again: the check
    /// marks it invalid if the login really fails, and `pick_account` skips it from then on.
    /// Plugins also use `AccountError` for passing limits, which the check leaves valid.
    pub async fn recheck_rejected_account(&self, account: i64, error: &PluginError) {
        if error.kind != ErrorKind::Account {
            return;
        }
        if let Err(e) = self.check_account(account).await {
            tracing::warn!(account, "account check: {e:#}");
        }
    }

    /// Logs in with an account through its plugin and stores what the hoster says about it.
    pub async fn check_account(&self, id: i64) -> Result<()> {
        let db = &self.db;
        let Some(acc) = db::get_account(db, id).await? else {
            return Ok(());
        };
        let Some(plugin) = self.plugins.get(&acc.plugin_id) else {
            anyhow::bail!(crate::msg!(
                "server_api_pluginNotLoaded",
                plugin = acc.plugin_id
            ));
        };
        if !plugin.has_check_account {
            return Ok(());
        }
        sqlx::query("UPDATE accounts SET status = 'checking' WHERE id = ?")
            .bind(id)
            .execute(db)
            .await?;
        self.events.changed(Topic::Accounts);
        let creds = self.account_creds(&acc, None).await?;
        let result = self.plugins.check_account(&plugin, &creds).await;
        self.save_session(&plugin.id, acc.id, None).await;
        // A multihoster's list of hosters, kept as it was when the check says nothing about it.
        let hosts = match &result {
            Ok(i) if i.valid && plugin.multihoster => i
                .hosts
                .as_deref()
                .map(|h| serde_json::to_string(&multihoster::normalize_hosts(h)))
                .transpose()?,
            _ => None,
        };
        let (status, premium, traffic, until, error) = match result {
            Ok(i) if i.valid => ("valid", i.premium, i.traffic_left, i.valid_until, i.message),
            Ok(i) => (
                "invalid",
                i.premium,
                None,
                None,
                Some(
                    i.message
                        .unwrap_or_else(|| crate::msg!("server_api_loginFailed")),
                ),
            ),
            Err(e) if e.kind == ErrorKind::Account => {
                ("invalid", None, None, None, Some(e.message))
            }
            Err(e) => ("error", None, None, None, Some(e.message)),
        };
        sqlx::query(
            "UPDATE accounts SET status = ?, premium = ?, traffic_left = ?, valid_until = ?, error = ?, checked_at = ?,
             hosts = COALESCE(?, hosts) WHERE id = ?",
        )
        .bind(status)
        .bind(premium)
        .bind(traffic)
        .bind(until)
        .bind(error)
        .bind(now_ms())
        .bind(hosts)
        .bind(id)
        .execute(db)
        .await?;
        self.events.changed(Topic::Accounts);
        Ok(())
    }

    // ---- operations used by the API ------------------------------------------------

    /// Stores the links right away and returns. Folder links (plugins with `crawl`) are
    /// expanded afterwards in the background, so a slow crawl never holds up the request:
    /// Click'n'Load forwarders give up after a while, and a dropped request would lose the links.
    #[expect(clippy::too_many_lines, reason = "older than the check, to be split")]
    pub async fn add_links(self: &Arc<Self>, mut req: AddLinks) -> Result<i64> {
        if let Some(pw) = req.password.take().filter(|p| !p.trim().is_empty()) {
            let pw = pw.trim().to_string();
            if req
                .download_password
                .as_deref()
                .is_none_or(|p| p.is_empty())
            {
                req.download_password = Some(pw.clone());
            }
            req.passwords = Some(
                match req.passwords.take().filter(|p| !p.trim().is_empty()) {
                    Some(list) if list.lines().any(|l| l.trim() == pw) => list,
                    Some(list) => format!("{pw}\n{list}"),
                    None => pw,
                },
            );
        }
        let links = parse_links(&req.links);
        if links.is_empty() {
            return Err(anyhow!(crate::msg!("server_links_noneValid")));
        }
        let names: Vec<String> = links
            .iter()
            .map(|l| util::filename_from_url(l).unwrap_or_else(|| "download".into()))
            .collect();
        let category = label(req.category, MAX_CATEGORY)?;
        let external_id = label(req.external_id, MAX_EXTERNAL_ID)?;
        let given_name = req.package_name.filter(|n| !n.trim().is_empty());
        let named_by_user = given_name.is_some();
        let name = given_name.unwrap_or_else(|| guess_package_name(&names));
        let given_dir = req.target_dir.filter(|d| !d.trim().is_empty());
        let dir_by_user = given_dir.is_some();
        let target_dir = given_dir
            .map(|d| util::sanitize_rel_dir(&d))
            .unwrap_or_else(|| util::sanitize_filename(&name));
        // Click'n'Load is open to every web page the user visits: its links reach the server
        // without the user's doing. A direct link is probed with a request from the server's
        // network (to anything, `http://192.168.1.1/…` included), so those wait until the user
        // checks or starts the package; hoster links only go to their plugin's hoster.
        let probe_direct = req.source.as_deref() != Some("cnl");
        let proxy_id = self.choose_proxy(req.proxy).await?;
        let now = now_ms();
        let mut tx = self.db.begin().await?;
        let pkg_id: i64 = sqlx::query_scalar(
            "INSERT INTO packages(name, target_dir, source, source_page, passwords, collector, proxy_id,
             auto_extract, delete_archives, remove_archive_downloads, ask_archive_password,
             category, external_id, created_at)
             VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(&name)
        .bind(&target_dir)
        .bind(req.source.as_deref().unwrap_or("manual"))
        .bind(&req.source_page)
        .bind(req.passwords.as_deref().filter(|p| !p.trim().is_empty()))
        .bind(!req.start)
        .bind(proxy_id)
        .bind(req.auto_extract)
        .bind(req.delete_archives)
        .bind(req.remove_archive_downloads)
        .bind(req.ask_archive_password)
        .bind(category)
        .bind(external_id)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;
        let mut crawls = false;
        let password = req.download_password.as_deref().filter(|p| !p.is_empty());
        for (link, fname) in links.iter().zip(names) {
            let plugin = self.plugins.find_for(link);
            let crawl = plugin.as_ref().is_some_and(|p| p.has_crawl);
            crawls |= crawl;
            let status = if crawl {
                status::CRAWLING
            } else if req.start {
                status::QUEUED
            } else {
                status::COLLECTED
            };
            sqlx::query(
                "INSERT INTO downloads(package_id, url, plugin_id, status, name, password, created_at)
                 VALUES(?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(pkg_id)
            .bind(link)
            .bind(plugin.map(|p| p.id.clone()))
            .bind(status)
            .bind(fname)
            .bind(password)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        self.events.changed(Topic::Downloads);
        if req.start {
            self.wake();
        }
        let this = self.clone();
        // A task of its own: it must not end with the request that added the links.
        tokio::spawn(async move {
            if crawls {
                let rename = Rename {
                    name: (!named_by_user).then(|| name.clone()),
                    dir: (!dir_by_user).then(|| target_dir.clone()),
                };
                if let Err(e) = this.crawl_package(pkg_id, rename).await {
                    tracing::warn!(pkg_id, "crawl: {e:#}");
                }
                // A crawl that queued nothing may be the last thing the queue waited for.
                this.queue_finished_script_event().await;
            }
            if !req.start {
                // Files from a folder crawl are known already; checking each one again would
                // only cost the hoster's rate limit.
                if let Err(e) = this.check_downloads(pkg_id, true, probe_direct).await {
                    tracing::warn!("online check: {e:#}");
                }
            }
        });
        Ok(pkg_id)
    }

    /// Expands the folder links of a package (status `crawling`) through their plugin's
    /// `crawl`, like JD's link crawler: each link is replaced by the files behind it. A failing
    /// crawl keeps the link, with the error, so it stays visible. Links deleted meanwhile are
    /// skipped.
    #[expect(clippy::too_many_lines, reason = "older than the check, to be split")]
    async fn crawl_package(self: &Arc<Self>, pkg_id: i64, rename: Rename) -> Result<()> {
        let links: Vec<Download> = db::package_downloads(&self.db, pkg_id)
            .await?
            .into_iter()
            .filter(|d| d.status == status::CRAWLING)
            .collect();
        let mut folder_name = None;
        let proxy = self.package_proxy(pkg_id).await;
        for d in links {
            let password = crate::captcha::Password::new(d.password.clone());
            let job = crate::plugins::Job {
                name: None,
                password: &password,
                slot: None,
            };
            let result = match self.plugins.find_for(&d.url).filter(|p| p.has_crawl) {
                // The profile of the package is gone: no request goes out without it.
                Some(_) if proxy.is_err() => Err(PluginError::fatal(
                    proxy
                        .as_ref()
                        .err()
                        .map(|e| format!("{e:#}"))
                        .unwrap_or_default(),
                )),
                Some(plugin) => {
                    let proxy = proxy.as_ref().ok().and_then(Option::as_ref);
                    let acc = if plugin.crawl_with_account {
                        self.pick_account(&plugin.id, proxy).await.ok().flatten()
                    } else {
                        None
                    };
                    let r = self
                        .plugins
                        .crawl(&plugin, &d.url, acc.as_ref(), proxy, &job)
                        .await;
                    if let Some(a) = &acc {
                        self.save_session(&plugin.id, a.id, proxy).await;
                        if let Err(e) = &r {
                            self.recheck_rejected_account(a.id, e).await;
                        }
                    }
                    r
                }
                // The plugin is gone (reloaded without it): keep the link as it is.
                None => Ok(crate::plugins::CrawlResult {
                    package_name: None,
                    files: vec![crate::plugins::CrawledFile {
                        url: d.url.clone(),
                        name: None,
                        size: None,
                        hash: None,
                        path: None,
                    }],
                }),
            };
            let Some(pkg) = db::get_package(&self.db, pkg_id).await? else {
                return Ok(());
            };
            // The package may have been started from the Linksammler meanwhile.
            let target = if pkg.collector {
                status::COLLECTED
            } else {
                status::QUEUED
            };
            let links = match result {
                Ok(r) if !r.files.is_empty() => {
                    folder_name = folder_name.or(r.package_name.filter(|n| !n.trim().is_empty()));
                    r.files
                        .into_iter()
                        .map(|f| NewLink {
                            online: if f.name.is_some() {
                                "online"
                            } else {
                                "unknown"
                            },
                            name: f
                                .name
                                .as_deref()
                                .map(util::sanitize_filename)
                                .or_else(|| util::filename_from_url(&f.url))
                                .unwrap_or_else(|| "download".into()),
                            url: f.url,
                            size: f.size,
                            error: None,
                            // JD: the crawler gives its files the folder's password.
                            password: password.get(),
                            hash: f.hash.filter(|h| h.usable()).map(|h| h.to_db()),
                            subdir: f
                                .path
                                .as_deref()
                                .map(util::sanitize_rel_dir)
                                .filter(|p| !p.is_empty()),
                        })
                        .collect()
                }
                Ok(_) => vec![NewLink {
                    error: Some(crate::msg!("server_links_folderEmpty")),
                    password: password.get(),
                    ..NewLink::keep(&d)
                }],
                Err(e) => {
                    tracing::warn!(url = %d.url, "crawl: {}", crate::i18n::plain(&e.message));
                    vec![NewLink {
                        online: if e.kind == ErrorKind::Offline {
                            "offline"
                        } else {
                            "unknown"
                        },
                        error: Some(e.message),
                        password: password.get(),
                        ..NewLink::keep(&d)
                    }]
                }
            };
            self.replace_link(&d, &links, target).await?;
            if target == status::QUEUED {
                self.wake();
            }
        }
        if let Some(folder) = folder_name {
            self.rename_after_crawl(pkg_id, &rename, &folder).await?;
        }
        Ok(())
    }

    /// Swaps a crawled link for its files, in one transaction; nothing if it was deleted.
    async fn replace_link(&self, d: &Download, links: &[NewLink], status: &str) -> Result<()> {
        let mut tx = self.db.begin().await?;
        let gone = sqlx::query("DELETE FROM downloads WHERE id = ? AND status = ?")
            .bind(d.id)
            .bind(status::CRAWLING)
            .execute(&mut *tx)
            .await?
            .rows_affected()
            == 0;
        if gone {
            return Ok(());
        }
        let now = now_ms();
        for l in links {
            sqlx::query(
                "INSERT INTO downloads(package_id, url, plugin_id, status, name, size, online, error, password, hash, subdir, created_at)
                 VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(d.package_id)
            .bind(&l.url)
            .bind(self.plugins.find_for(&l.url).map(|p| p.id.clone()))
            .bind(status)
            .bind(&l.name)
            .bind(l.size)
            .bind(l.online)
            .bind(&l.error)
            .bind(&l.password)
            .bind(&l.hash)
            .bind(&l.subdir)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        self.events.changed(Topic::Downloads);
        Ok(())
    }

    /// Names the package after the crawled folder, unless the user named it (then or since).
    async fn rename_after_crawl(&self, pkg_id: i64, rename: &Rename, folder: &str) -> Result<()> {
        if let Some(old) = &rename.name {
            sqlx::query("UPDATE packages SET name = ? WHERE id = ? AND name = ?")
                .bind(folder)
                .bind(pkg_id)
                .bind(old)
                .execute(&self.db)
                .await?;
        }
        if let Some(old) = &rename.dir {
            sqlx::query("UPDATE packages SET target_dir = ? WHERE id = ? AND target_dir = ?")
                .bind(util::sanitize_filename(folder))
                .bind(pkg_id)
                .bind(old)
                .execute(&self.db)
                .await?;
        }
        self.events.changed(Topic::Downloads);
        Ok(())
    }

    /// Crawls cut short by a restart start over.
    async fn resume_crawls(self: Arc<Self>) {
        let pkgs: Vec<i64> =
            match sqlx::query_scalar("SELECT DISTINCT package_id FROM downloads WHERE status = ?")
                .bind(status::CRAWLING)
                .fetch_all(&self.db)
                .await
            {
                Ok(p) => p,
                Err(e) => {
                    tracing::warn!("resume crawls: {e:#}");
                    return;
                }
            };
        for pkg in pkgs {
            // The name given before the restart is unknown now: keep it.
            let rename = Rename {
                name: None,
                dir: None,
            };
            if let Err(e) = self.crawl_package(pkg, rename).await {
                tracing::warn!(pkg, "crawl: {e:#}");
            }
        }
        self.queue_finished_script_event().await;
    }

    /// Online check for all downloads of a package: plugin `check` or an HTTP probe.
    pub async fn check_package(self: &Arc<Self>, package_id: i64) -> Result<()> {
        self.check_downloads(package_id, false, true).await
    }

    /// `probe_direct`: also check links no plugin handles, with an HTTP request.
    async fn check_downloads(
        self: &Arc<Self>,
        package_id: i64,
        only_unknown: bool,
        probe_direct: bool,
    ) -> Result<()> {
        let proxy = self.package_proxy(package_id).await?;
        let downloads = db::package_downloads(&self.db, package_id)
            .await?
            .into_iter()
            .filter(|d| d.status != status::CRAWLING)
            .filter(|d| probe_direct || self.plugins.find_for(&d.url).is_some())
            .filter(|d| !only_unknown || (d.online == "unknown" && d.error.is_none()));
        futures::stream::iter(downloads)
            .for_each_concurrent(4, |d| {
                let this = self.clone();
                let proxy = proxy.clone();
                async move {
                    if let Err(e) = this.check_download(&d, proxy.as_ref()).await {
                        tracing::debug!(id = d.id, "check failed: {e:#}");
                    }
                }
            })
            .await;
        self.events.changed(Topic::Downloads);
        Ok(())
    }

    async fn check_download(&self, d: &Download, proxy: Option<&ProxyProfile>) -> Result<()> {
        let plugin = self.plugins.find_for(&d.url);
        // yt-dlp does not go through proxy profiles (yet): a link is not shown to it then.
        if plugin.is_none()
            && proxy.is_none()
            && d.kind.as_deref() != Some(db::KIND_FILE)
            && video::check(self, d).await?
        {
            return Ok(());
        }
        let mut hash = None;
        let (online, name, size, err) = match &plugin {
            Some(p) if p.has_check => {
                // Like JD's and pyLoad's link check: anonymous, without the premium session.
                // Logged in, hosters like ddownload redirect the file page straight to the file
                // ("direct downloads"), so name and size never show up.
                match self.plugins.check(p, &d.url, None, proxy).await {
                    Ok(r) => {
                        hash = r.hash.filter(|h| h.usable()).map(|h| h.to_db());
                        (
                            if r.online.unwrap_or(true) {
                                "online"
                            } else {
                                "offline"
                            },
                            r.name.map(|n| util::sanitize_filename(&n)),
                            r.size,
                            None,
                        )
                    }
                    Err(e) if e.kind == ErrorKind::Offline => {
                        ("offline", None, None, Some(e.message))
                    }
                    Err(e) => ("unknown", None, None, Some(e.message)),
                }
            }
            Some(_) => ("unknown", None, None, None),
            None => match worker::probe_direct(&self.plugins.direct_clients(proxy).follow, &d.url)
                .await
            {
                Ok(p) => ("online", p.name, p.size, None),
                Err(e) => {
                    let offline = e.to_string().contains("404") || e.to_string().contains("410");
                    (
                        if offline { "offline" } else { "unknown" },
                        None,
                        None,
                        Some(format!("{e:#}")),
                    )
                }
            },
        };
        sqlx::query(
            "UPDATE downloads SET online = ?, name = COALESCE(?, name), size = COALESCE(?, size),
             hash = COALESCE(?, hash), plugin_id = ?,
             error = CASE WHEN status IN ('collected','queued') THEN ? ELSE error END WHERE id = ?",
        )
        .bind(online)
        .bind(name)
        .bind(size)
        .bind(hash)
        .bind(plugin.map(|p| p.id.clone()))
        .bind(err)
        .bind(d.id)
        .execute(&self.db)
        .await?;
        Ok(())
    }

    /// Moves a package from the Linksammler into the queue.
    pub async fn start_package(&self, id: i64) -> Result<()> {
        sqlx::query("UPDATE packages SET collector = 0 WHERE id = ?")
            .bind(id)
            .execute(&self.db)
            .await?;
        sqlx::query("UPDATE downloads SET status = ? WHERE package_id = ? AND status = ? AND online != 'offline'")
            .bind(status::QUEUED)
            .bind(id)
            .bind(status::COLLECTED)
            .execute(&self.db)
            .await?;
        self.events.changed(Topic::Downloads);
        self.wake();
        Ok(())
    }

    /// Starts only the checked downloads of a Linksammler package. They move into a new package
    /// with the same name, folder, archive passwords and proxy; the unchecked ones stay behind in
    /// the Linksammler. All of them checked (or a package already started): the whole package.
    /// Returns the package that was started.
    pub async fn start_selected(&self, id: i64, only: &[i64]) -> Result<i64> {
        let pkg = db::get_package(&self.db, id)
            .await?
            .ok_or_else(|| anyhow::anyhow!(crate::msg!("server_package_notFound")))?;
        let all = self.package_ids(id).await?;
        let chosen: Vec<i64> = all.iter().copied().filter(|d| only.contains(d)).collect();
        if chosen.is_empty() {
            anyhow::bail!(crate::msg!("server_package_noFileSelected"));
        }
        if chosen.len() == all.len() || !pkg.collector {
            self.start_package(id).await?;
            return Ok(id);
        }
        let mut tx = self.db.begin().await?;
        let new_id = sqlx::query(
            "INSERT INTO packages(name, target_dir, source, source_page, passwords, collector, proxy_id,
             auto_extract, delete_archives, remove_archive_downloads, ask_archive_password,
             category, external_id, created_at)
             SELECT name, target_dir, source, source_page, passwords, 0, proxy_id,
             auto_extract, delete_archives, remove_archive_downloads, ask_archive_password,
             category, external_id, ?
             FROM packages WHERE id = ?",
        )
        .bind(now_ms())
        .bind(id)
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
        for d in &chosen {
            sqlx::query("UPDATE downloads SET package_id = ? WHERE id = ? AND package_id = ?")
                .bind(new_id)
                .bind(d)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("UPDATE downloads SET status = ? WHERE package_id = ? AND status = ? AND online != 'offline'")
            .bind(status::QUEUED)
            .bind(new_id)
            .bind(status::COLLECTED)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        self.events.changed(Topic::Downloads);
        self.wake();
        Ok(new_id)
    }

    pub async fn pause(&self, ids: &[i64]) -> Result<()> {
        for &id in ids {
            let res =
                sqlx::query("UPDATE downloads SET status = ? WHERE id = ? AND status IN (?, ?, ?)")
                    .bind(status::PAUSED)
                    .bind(id)
                    .bind(status::QUEUED)
                    .bind(status::RESOLVING)
                    .bind(status::DOWNLOADING)
                    .execute(&self.db)
                    .await?;
            if res.rows_affected() > 0 {
                self.stop_worker(id).await;
            }
        }
        self.events.changed(Topic::Downloads);
        Ok(())
    }

    pub async fn resume(&self, ids: &[i64]) -> Result<()> {
        for &id in ids {
            sqlx::query(
                "UPDATE downloads SET status = ?, attempts = 0, retry_at = NULL, error = NULL
                 WHERE id = ? AND status IN (?, ?)",
            )
            .bind(status::QUEUED)
            .bind(id)
            .bind(status::PAUSED)
            .bind(status::FAILED)
            .execute(&self.db)
            .await?;
        }
        self.events.changed(Topic::Downloads);
        self.wake();
        Ok(())
    }

    pub async fn ids_with_status(&self, statuses: &[&str]) -> Result<Vec<i64>> {
        let placeholders = vec!["?"; statuses.len()].join(",");
        let sql = format!("SELECT id FROM downloads WHERE status IN ({placeholders})");
        // Only "?" placeholders are put into the SQL.
        let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql));
        for s in statuses {
            q = q.bind(*s);
        }
        Ok(q.fetch_all(&self.db).await?)
    }

    pub async fn package_ids(&self, package_id: i64) -> Result<Vec<i64>> {
        Ok(
            sqlx::query_scalar("SELECT id FROM downloads WHERE package_id = ?")
                .bind(package_id)
                .fetch_all(&self.db)
                .await?,
        )
    }

    /// Removes downloads and their partial files. Finished files stay on disk.
    pub async fn delete(&self, ids: &[i64]) -> Result<()> {
        for &id in ids {
            sqlx::query("UPDATE downloads SET status = ? WHERE id = ?")
                .bind(status::PAUSED)
                .bind(id)
                .execute(&self.db)
                .await?;
            self.stop_worker(id).await;
            let _ = tokio::fs::remove_file(self.tmp_path(id)).await;
            video::remove_work(self, id).await;
            sqlx::query("DELETE FROM downloads WHERE id = ?")
                .bind(id)
                .execute(&self.db)
                .await?;
        }
        sqlx::query("DELETE FROM packages WHERE NOT EXISTS (SELECT 1 FROM downloads d WHERE d.package_id = packages.id)")
            .execute(&self.db)
            .await?;
        self.events.changed(Topic::Downloads);
        Ok(())
    }

    pub async fn clear_finished(&self) -> Result<()> {
        let ids = self.ids_with_status(&[status::FINISHED]).await?;
        self.delete(&ids).await
    }
}

/// What replaces a crawled link: its files, or the link itself with an error.
struct NewLink {
    url: String,
    name: String,
    size: Option<i64>,
    /// `online` when name and size came from the hoster: the link counts as checked.
    online: &'static str,
    error: Option<String>,
    password: Option<String>,
    hash: Option<String>,
    subdir: Option<String>,
}

impl NewLink {
    fn keep(d: &Download) -> Self {
        Self {
            url: d.url.clone(),
            name: d.name.clone(),
            size: d.size,
            online: "unknown",
            error: None,
            password: d.password.clone(),
            hash: d.hash.clone(),
            subdir: d.subdir.clone(),
        }
    }
}

const MAX_CATEGORY: usize = 64;
const MAX_EXTERNAL_ID: usize = 200;

/// A label a program gives its package, trimmed; an empty one is none.
fn label(value: Option<String>, max: usize) -> Result<Option<String>> {
    let Some(value) = value else { return Ok(None) };
    let value = value.trim();
    if value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(anyhow!(crate::msg!("server_links_labelInvalid", max = max)));
    }
    Ok(Some(value.to_string()).filter(|v| !v.is_empty()))
}

/// Which package names `crawl_package` may replace with the folder name: the ones it set itself.
struct Rename {
    name: Option<String>,
    dir: Option<String>,
}

/// Extracts http(s) links from free text, one per whitespace-separated token, deduplicated.
pub fn parse_links(text: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    // Control characters separate too: decrypted Click'n'Load payloads end in padding bytes.
    text.split(|c: char| {
        c.is_whitespace() || c.is_control() || c == '"' || c == '\'' || c == '<' || c == '>'
    })
    .map(|t| t.trim_matches(|c: char| c == ',' || c == ';'))
    .filter(|t| t.starts_with("http://") || t.starts_with("https://"))
    .filter(|t| url::Url::parse(t).is_ok())
    .filter(|t| seen.insert(t.to_string()))
    .map(str::to_string)
    .collect()
}

/// `Foo.part1.rar`, `Foo.part2.rar` → `Foo`; mixed files → `first (+n)`.
pub fn guess_package_name(names: &[String]) -> String {
    static TYPE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)(\.part\d+)?\.(rar|zip|7z|r\d\d|\d{3}|iso|mkv|mp4|avi|bin|tar|gz)$")
            .unwrap()
    });
    let stems: Vec<String> = names
        .iter()
        .map(|n| TYPE.replace(n, "").to_string())
        .collect();
    if let Some(first) = stems.first() {
        if !first.is_empty() && stems.iter().all(|s| s == first) {
            return first.clone();
        }
    }
    match stems.first() {
        Some(first) if !first.is_empty() => format!("{first} (+{})", stems.len() - 1),
        _ => "Neues Paket".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_and_names() {
        let l = parse_links(
            "foo https://a.com/x.rar\nhttps://a.com/x.rar, http://b.org/y ftp://c <https://d.io/z>",
        );
        assert_eq!(
            l,
            vec!["https://a.com/x.rar", "http://b.org/y", "https://d.io/z"]
        );
        assert_eq!(
            guess_package_name(&["Foto.part1.rar".into(), "Foto.part2.rar".into()]),
            "Foto"
        );
        assert_eq!(
            guess_package_name(&["a.iso".into(), "b.iso".into()]),
            "a (+1)"
        );
    }
}

#[cfg(test)]
mod engine_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{header, HeaderMap, StatusCode};
    use axum::response::Response;
    use axum::routing::get;

    /// Serves `data` at `/file.bin` with Range support, slowly enough to pause mid-way.
    /// `requests` counts the requests to `/file.bin`.
    pub(super) async fn range_server(data: Arc<Vec<u8>>, requests: Arc<AtomicU64>) -> String {
        let app = axum::Router::new()
            .route(
                "/file.bin",
                get(move |headers: HeaderMap| {
                    let data = data.clone();
                    requests.fetch_add(1, Ordering::SeqCst);
                    async move {
                        let len = data.len();
                        let (start, end) = headers
                            .get(header::RANGE)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| v.strip_prefix("bytes="))
                            .and_then(|v| v.split_once('-'))
                            .map(|(a, b)| (a.parse().unwrap_or(0), b.parse().unwrap_or(len - 1)))
                            .unwrap_or((0, len - 1));
                        let slice = data[start..=end].to_vec();
                        let stream = futures::stream::iter(
                            slice
                                .chunks(64 * 1024)
                                .map(|c| c.to_vec())
                                .collect::<Vec<_>>(),
                        )
                        .then(|c| async move {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                            Ok::<_, std::io::Error>(c)
                        });
                        Response::builder()
                            .status(StatusCode::PARTIAL_CONTENT)
                            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"))
                            .header(header::CONTENT_LENGTH, end - start + 1)
                            .header(
                                header::CONTENT_DISPOSITION,
                                "attachment; filename=\"file.bin\"",
                            )
                            .body(Body::from_stream(stream))
                            .unwrap()
                    }
                }),
            )
            .route("/missing.bin", get(|| async { StatusCode::NOT_FOUND }))
            // Like a hoster link from a crypter: only the file id, redirecting to a CDN URL
            // that carries the name but no Content-Disposition.
            .route(
                "/ry772kx58yfh",
                get(|| async { axum::response::Redirect::to("/d/HASH/Movie.2026.part1.rar") }),
            )
            .route(
                "/d/HASH/Movie.2026.part1.rar",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "application/octet-stream")],
                        "Rar!\u{1a}\u{7}\u{1}\u{0}",
                    )
                }),
            )
            // A web page that never ends: only its start may be read.
            .route(
                "/endless.html",
                get(|| async {
                    let chunk = axum::body::Bytes::from_static(b"<p>Link expired</p>\n");
                    let stream = futures::stream::repeat(chunk).map(Ok::<_, std::io::Error>);
                    (
                        [(header::CONTENT_TYPE, "text/html")],
                        Body::from_stream(stream),
                    )
                }),
            )
            .route(
                "/page.bin",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                        "<html><body><h1>Oops!</h1><p>Link expired</p></body></html>",
                    )
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    async fn engine(dir: &std::path::Path) -> Arc<Engine> {
        engine_with(dir, PluginManager::new(vec![], None)).await
    }

    pub(super) async fn engine_with(dir: &std::path::Path, plugins: PluginManager) -> Arc<Engine> {
        let cfg = Config {
            cookie_secure: false,
            forward_auth: None,
            listen: "127.0.0.1:0".parse().unwrap(),
            cnl_listen: None,
            config_dir: dir.join("config"),
            tmp_dir: dir.join("tmp"),
            done_dir: dir.join("done"),
            builtin_plugins: None,
            app_secret: "test".into(),
            initial_user: None,
            user_agent: None,
            cf_solver: None,
            captcha_solver: Default::default(),
            ytdlp: None,
            ytdlp_bundled: None,
            ytdlp_release: None,
            desktop_token: None,
        };
        std::fs::create_dir_all(&cfg.config_dir).unwrap();
        let db = db::connect(&cfg.db_path()).await.unwrap();
        let plugins = Arc::new(plugins);
        let e = Engine::new(db, cfg, plugins, Events::new()).await.unwrap();
        tokio::spawn(e.clone().run());
        e
    }

    #[tokio::test]
    async fn extraction_guard_covers_parents_and_children() {
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path()).await;
        e.extracting
            .lock()
            .unwrap()
            .insert("Pkg/Sub".into(), (None, 10));
        for busy in ["Pkg/Sub", "Pkg", "Pkg/Sub/file.rar", ""] {
            assert!(e.extracting_near(busy), "{busy}");
        }
        for free in ["Other", "Pkg/Subway", "Pk"] {
            assert!(!e.extracting_near(free), "{free}");
        }
        e.shutdown().await;
    }

    pub(super) async fn wait_for(e: &Engine, id: i64, want: &str) -> Download {
        for _ in 0..600 {
            let d = db::get_download(&e.db, id).await.unwrap().unwrap();
            if d.status == want {
                return d;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("download {id} never reached {want}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn segmented_download_with_pause_and_resume() {
        let data: Arc<Vec<u8>> = Arc::new(
            (0..24 * 1024 * 1024u32)
                .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
                .collect(),
        );
        let base = range_server(data.clone(), Arc::default()).await;
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path()).await;

        let pkg = e
            .add_links(AddLinks {
                links: format!("{base}/file.bin\n{base}/missing.bin"),
                package_name: Some("Pkg".into()),
                start: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let ids = e.package_ids(pkg).await.unwrap();
        let (file, missing) = (ids[0], ids[1]);

        wait_for(&e, file, status::DOWNLOADING).await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        e.pause(&[file]).await.unwrap();
        let paused = db::get_download(&e.db, file).await.unwrap().unwrap();
        assert_eq!(paused.status, status::PAUSED);
        let segments: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM segments WHERE download_id = ?")
                .bind(file)
                .fetch_one(&e.db)
                .await
                .unwrap();
        assert_eq!(segments, 4, "24 MiB with 4 connections → 4 segments");
        assert!(
            paused.bytes_done > 0 && paused.bytes_done < data.len() as i64,
            "{}",
            paused.bytes_done
        );

        e.resume(&[file]).await.unwrap();
        let done = wait_for(&e, file, status::FINISHED).await;
        assert_eq!(done.size, Some(data.len() as i64));
        let written = std::fs::read(dir.path().join("done/Pkg/file.bin")).unwrap();
        assert!(written == *data, "file content differs");
        assert!(!e.tmp_path(file).exists());

        let m = wait_for(&e, missing, status::FAILED).await;
        assert_eq!(m.online, "offline");
        e.shutdown().await;
    }

    /// A free download server that allows one connection at a time and answers every other one
    /// with 503 (fileq.net, 2026-09): the download plans 4 segments, but the refused ones wait
    /// for a free slot instead of failing the download (whose link may have cost a captcha).
    /// With debug logging, a plugin that fails ("direct link not found") leaves the hoster's pages
    /// it got in the tmp folder, so one can see what the hoster sent.
    #[tokio::test(flavor = "multi_thread")]
    async fn failed_plugin_leaves_its_pages_with_debug_logging() {
        // Global, so the plugin runtime's threads see it too (other tests only log more).
        let _ = tracing::subscriber::set_global_default(
            tracing_subscriber::fmt()
                .with_env_filter("haul=debug")
                .with_test_writer()
                .finish(),
        );
        let app = axum::Router::new()
            .route(
                "/f/abc",
                get(|| async { "<html><form id=\"downloadForm\">step one</form></html>" }),
            )
            .route(
                "/f/abc/next",
                axum::routing::post(|| async { "<html>step two, no link</html>" }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hoster = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("plugins");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let code = format!(
            r#"var __plugin = {{ default: {{ id: "pg", version: 1, matches: [/https?:\/\/pg\.test\//],
                async resolve(link, ctx) {{
                    await ctx.http.get("{hoster}/f/abc");
                    await ctx.http.post("{hoster}/f/abc/next", "op=download1");
                    throw new Error("direct link not found");
                }},
            }}}};"#
        );
        std::fs::write(plugin_dir.join("pg.js"), code).unwrap();
        let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
        plugins.reload().await;
        let e = engine_with(dir.path(), plugins).await;
        let pkg = e
            .add_links(AddLinks {
                links: "https://pg.test/f/abc".into(),
                start: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let id = e.package_ids(pkg).await.unwrap()[0];
        let (one, two) = (
            dir.path().join(format!("tmp/{id}.plugin-1.html")),
            dir.path().join(format!("tmp/{id}.plugin-2.html")),
        );
        for _ in 0..200 {
            if two.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let first = std::fs::read_to_string(&one).unwrap();
        assert!(
            first.starts_with(&format!("<!-- GET 200 {hoster}/f/abc -->")),
            "{first}"
        );
        assert!(first.contains("step one"));
        let second = std::fs::read_to_string(&two).unwrap();
        assert!(
            second.starts_with("<!-- POST 200 ") && second.contains("step two"),
            "{second}"
        );
        e.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn refused_connections_wait_for_a_free_one() {
        struct Slot(Arc<std::sync::atomic::AtomicUsize>);
        impl Drop for Slot {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let data: Arc<Vec<u8>> =
            Arc::new((0..21 * 1024 * 1024u32).map(|i| (i % 253) as u8).collect());
        let active = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let refused = Arc::new(AtomicU64::new(0));
        let app = axum::Router::new().route(
            "/file.bin",
            get({
                let (data, active, refused) = (data.clone(), active.clone(), refused.clone());
                move |headers: HeaderMap| {
                    let (data, active, refused) = (data.clone(), active.clone(), refused.clone());
                    async move {
                        if active.fetch_add(1, Ordering::SeqCst) > 0 {
                            active.fetch_sub(1, Ordering::SeqCst);
                            refused.fetch_add(1, Ordering::SeqCst);
                            return Response::builder().status(503).body(Body::empty()).unwrap();
                        }
                        let slot = Slot(active.clone());
                        // The served connection's answer comes later than the refusals, as from
                        // a busy hoster: the refused segments must still wait for it.
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        let len = data.len();
                        let (start, end) = headers
                            .get(header::RANGE)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| v.strip_prefix("bytes="))
                            .and_then(|v| v.split_once('-'))
                            .map(|(a, b)| (a.parse().unwrap_or(0), b.parse().unwrap_or(len - 1)))
                            .unwrap_or((0, len - 1));
                        let chunks: Vec<Vec<u8>> = data[start..=end]
                            .chunks(64 * 1024)
                            .map(|c| c.to_vec())
                            .collect();
                        // The slot is free again when the body ends or the client goes away.
                        let stream = futures::stream::iter(chunks).then(move |c| {
                            let _hold = &slot;
                            async move {
                                tokio::time::sleep(Duration::from_millis(5)).await;
                                Ok::<_, std::io::Error>(c)
                            }
                        });
                        Response::builder()
                            .status(StatusCode::PARTIAL_CONTENT)
                            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"))
                            .header(header::CONTENT_LENGTH, end - start + 1)
                            .header(
                                header::CONTENT_DISPOSITION,
                                "attachment; filename=\"file.bin\"",
                            )
                            .body(Body::from_stream(stream))
                            .unwrap()
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path()).await;
        // One segment more than the retries a segment has: each refusal counted as one failed the
        // download, as on a slow CI runner with 4.
        let mut s = e.settings();
        s.connections_per_file = 5;
        e.update_settings(s).await.unwrap();
        let pkg = e
            .add_links(AddLinks {
                links: format!("{base}/file.bin"),
                package_name: Some("Busy".into()),
                start: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let id = e.package_ids(pkg).await.unwrap()[0];
        let d = wait_for(&e, id, status::FINISHED).await;
        assert_eq!(
            d.attempts, 0,
            "the download itself was retried: {:?}",
            d.error
        );
        assert!(
            refused.load(Ordering::SeqCst) > 0,
            "the server never refused a connection"
        );
        assert!(std::fs::read(dir.path().join("done/Busy/file.bin")).unwrap() == *data);
        e.shutdown().await;
    }

    /// Hosters like ddownload allow one connection per file: then the probe request itself
    /// must carry the whole download, without a second request.
    #[tokio::test(flavor = "multi_thread")]
    async fn single_connection_uses_one_request() {
        let data: Arc<Vec<u8>> = Arc::new((0..6 * 1024 * 1024u32).map(|i| i as u8).collect());
        let requests = Arc::new(AtomicU64::new(0));
        let base = range_server(data.clone(), requests.clone()).await;
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path()).await;
        let mut s = e.settings();
        s.connections_per_file = 1;
        e.update_settings(s).await.unwrap();

        let pkg = e
            .add_links(AddLinks {
                links: format!("{base}/file.bin\n{base}/page.bin\n{base}/endless.html"),
                package_name: Some("One".into()),
                start: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let ids = e.package_ids(pkg).await.unwrap();
        wait_for(&e, ids[0], status::FINISHED).await;
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        assert!(std::fs::read(dir.path().join("done/One/file.bin")).unwrap() == *data);

        // A web page instead of the file is an error, not a finished download.
        let mut reported = 0;
        for _ in 0..100 {
            reported = 0;
            for &id in &ids[1..] {
                let d = db::get_download(&e.db, id).await.unwrap().unwrap();
                if let Some(err) = d.error {
                    let err = crate::i18n::german(&err);
                    assert!(err.contains("Webseite statt der Datei"), "{err}");
                    assert!(err.contains("Link expired"), "{err}");
                    assert_ne!(d.status, status::FINISHED);
                    reported += 1;
                }
            }
            if reported == 2 {
                e.shutdown().await;
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("HTML responses were not reported ({reported} of 2)");
    }

    /// RapidGator's free links refuse any Range request (HTTP 400, `X-Error: Unexpected range
    /// request`, JD's RapidGatorNet): with `ranges: false` from the plugin the download goes
    /// without one.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_link_without_ranges_is_loaded_without_a_range_header() {
        let ranged = Arc::new(AtomicU64::new(0));
        let app = axum::Router::new().route(
            "/free.bin",
            get({
                let ranged = ranged.clone();
                move |headers: HeaderMap| {
                    let ranged = ranged.clone();
                    async move {
                        if headers.contains_key(header::RANGE) {
                            ranged.fetch_add(1, Ordering::SeqCst);
                            return Response::builder()
                                .status(StatusCode::BAD_REQUEST)
                                .header("X-Error", "Unexpected range request")
                                .body(Body::empty())
                                .unwrap();
                        }
                        Response::builder()
                            .header(header::CONTENT_LENGTH, 4)
                            .header(
                                header::CONTENT_DISPOSITION,
                                "attachment; filename=\"free.bin\"",
                            )
                            .body(Body::from("DATA"))
                            .unwrap()
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hoster = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("plugins");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let code = format!(
            r#"var __plugin = {{ default: {{ id: "nr", version: 1, matches: [/https?:\/\/nr\.test\//],
                async resolve() {{ return {{ url: "{hoster}/free.bin", maxConnections: 1, ranges: false }}; }},
            }}}};"#
        );
        std::fs::write(plugin_dir.join("nr.js"), code).unwrap();
        let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
        plugins.reload().await;
        let e = engine_with(dir.path(), plugins).await;
        let pkg = e
            .add_links(AddLinks {
                links: "https://nr.test/f/1".into(),
                package_name: Some("Free".into()),
                start: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let id = e.package_ids(pkg).await.unwrap()[0];
        let d = wait_for(&e, id, status::FINISHED).await;
        assert_eq!(d.attempts, 0, "{:?}", d.error);
        assert_eq!(ranged.load(Ordering::SeqCst), 0);
        assert_eq!(
            std::fs::read(dir.path().join("done/Free/free.bin")).unwrap(),
            b"DATA"
        );
        e.shutdown().await;
    }

    /// Click'n'Load links come from any web page: direct links are not probed from the server
    /// until the user checks the package.
    #[tokio::test(flavor = "multi_thread")]
    async fn click_n_load_links_are_not_probed_on_their_own() {
        let requests = Arc::new(AtomicU64::new(0));
        let base = range_server(Arc::new(vec![0u8; 16]), requests.clone()).await;
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path()).await;
        let pkg = e
            .add_links(AddLinks {
                links: format!("{base}/file.bin"),
                source: Some("cnl".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        let id = e.package_ids(pkg).await.unwrap()[0];
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(requests.load(Ordering::SeqCst), 0);
        e.check_package(pkg).await.unwrap();
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        let d = db::get_download(&e.db, id).await.unwrap().unwrap();
        assert_eq!(d.online, "online");
        e.shutdown().await;
    }

    /// The file id from a crypter link is only a placeholder: even when the online check
    /// marked the link online, the real name from the download wins (here: the CDN URL).
    #[tokio::test(flavor = "multi_thread")]
    async fn placeholder_name_is_replaced() {
        let base = range_server(Arc::new(vec![0u8; 16]), Arc::default()).await;
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path()).await;
        let pkg = e
            .add_links(AddLinks {
                links: format!("{base}/ry772kx58yfh"),
                package_name: Some("Crypt".into()),
                start: false,
                ..Default::default()
            })
            .await
            .unwrap();
        let id = e.package_ids(pkg).await.unwrap()[0];
        // Let the automatic online check finish, then put the download into the state from the
        // log: online, but named after the file id.
        for _ in 0..100 {
            if db::get_download(&e.db, id).await.unwrap().unwrap().online != "unknown" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        sqlx::query("UPDATE downloads SET online = 'online', name = 'ry772kx58yfh' WHERE id = ?")
            .bind(id)
            .execute(&e.db)
            .await
            .unwrap();
        e.start_package(pkg).await.unwrap();
        let d = wait_for(&e, id, status::FINISHED).await;
        assert_eq!(d.name, "Movie.2026.part1.rar");
        assert!(dir.path().join("done/Crypt/Movie.2026.part1.rar").exists());
        e.shutdown().await;
    }

    /// Only the checked files of a Linksammler package start: they move into a new package
    /// with the same name, folder and archive passwords; the others stay in the Linksammler.
    /// The Linksammler's one password field is the download password and the first archive
    /// password; given lists and download passwords stay as they are.
    #[tokio::test]
    async fn one_password_serves_download_and_archive() {
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path()).await;
        let add = |password: Option<&str>, passwords: Option<&str>, download: Option<&str>| {
            let e = e.clone();
            let (password, passwords, download) = (
                password.map(str::to_string),
                passwords.map(str::to_string),
                download.map(str::to_string),
            );
            async move {
                let pkg = e
                    .add_links(AddLinks {
                        links: "http://127.0.0.1:9/a.rar".into(),
                        password,
                        passwords,
                        download_password: download,
                        ..Default::default()
                    })
                    .await
                    .unwrap();
                let p = db::get_package(&e.db, pkg).await.unwrap().unwrap();
                let id = e.package_ids(pkg).await.unwrap()[0];
                let d = db::get_download(&e.db, id).await.unwrap().unwrap();
                (p.passwords, d.password)
            }
        };
        assert_eq!(
            add(Some(" geheim "), None, None).await,
            (Some("geheim".into()), Some("geheim".into()))
        );
        assert_eq!(
            add(Some("geheim"), Some("alt\ngeheim"), Some("dl")).await,
            (Some("alt\ngeheim".into()), Some("dl".into()))
        );
        assert_eq!(
            add(Some("neu"), Some("alt"), None).await,
            (Some("neu\nalt".into()), Some("neu".into()))
        );
        assert_eq!(add(Some("  "), None, None).await, (None, None));
        e.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn checked_files_start_the_rest_stays_collected() {
        let base = range_server(Arc::new(b"DATA".to_vec()), Arc::default()).await;
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path()).await;
        let pkg = e
            .add_links(AddLinks {
                links: format!("{base}/file.bin?a {base}/file.bin?b {base}/file.bin?c"),
                package_name: Some("CNL".into()),
                passwords: Some("pw".into()),
                start: false,
                ..Default::default()
            })
            .await
            .unwrap();
        let ids = e.package_ids(pkg).await.unwrap();
        assert!(e.start_selected(pkg, &[]).await.is_err());
        let started = e.start_selected(pkg, &[ids[1], 999_999]).await.unwrap();
        assert_ne!(started, pkg);
        wait_for(&e, ids[1], status::FINISHED).await;
        let new = db::get_package(&e.db, started).await.unwrap().unwrap();
        let old = db::get_package(&e.db, pkg).await.unwrap().unwrap();
        assert_eq!(
            (
                new.name.as_str(),
                new.target_dir.as_str(),
                new.passwords.as_deref(),
                new.collector
            ),
            ("CNL", old.target_dir.as_str(), Some("pw"), false)
        );
        assert!(old.collector);
        assert_eq!(e.package_ids(pkg).await.unwrap(), [ids[0], ids[2]]);
        for id in [ids[0], ids[2]] {
            let d = db::get_download(&e.db, id).await.unwrap().unwrap();
            assert_eq!(d.status, status::COLLECTED);
        }
        // All checked: the package itself starts.
        assert_eq!(e.start_selected(pkg, &[ids[0], ids[2]]).await.unwrap(), pkg);
        assert!(
            !db::get_package(&e.db, pkg)
                .await
                .unwrap()
                .unwrap()
                .collector
        );
        e.shutdown().await;
    }

    /// Folder links go through the plugin's `crawl` when added: one download per file, with
    /// name and size from the hoster and the folder name as package name.
    #[tokio::test(flavor = "multi_thread")]
    async fn folder_links_are_crawled() {
        let dir = tempfile::tempdir().unwrap();
        let e = engine_with(dir.path(), folder_plugin(dir.path()).await).await;

        let started = std::time::Instant::now();
        let pkg = e
            .add_links(AddLinks {
                links: "https://folder.test/d/x https://folder.test/gone".into(),
                start: false,
                ..Default::default()
            })
            .await
            .unwrap();
        // The request returns before the (slow) crawl; the links are stored already.
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "{:?}",
            started.elapsed()
        );
        let d = db::package_downloads(&e.db, pkg).await.unwrap();
        assert!(d.iter().all(|d| d.status == status::CRAWLING), "{d:?}");

        wait_crawled(&e, pkg).await;
        // The folder is renamed last, after the links: on a busy machine a while later.
        for _ in 0..100 {
            let p = db::get_package(&e.db, pkg).await.unwrap().unwrap();
            if p.target_dir == "My Folder" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let p = db::get_package(&e.db, pkg).await.unwrap().unwrap();
        assert_eq!(
            (p.name.as_str(), p.target_dir.as_str()),
            ("My Folder", "My Folder")
        );
        let d = db::package_downloads(&e.db, pkg).await.unwrap();
        let got: Vec<_> = d
            .iter()
            .map(|d| {
                (
                    d.url.as_str(),
                    d.name.as_str(),
                    d.size,
                    d.online.as_str(),
                    d.status.as_str(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                (
                    "https://folder.test/f#file=1",
                    "a.part1.rar",
                    Some(100),
                    "online",
                    "collected"
                ),
                (
                    "https://folder.test/f#file=2",
                    "a.part2.rar",
                    Some(50),
                    "online",
                    "collected"
                ),
                (
                    "https://folder.test/gone",
                    "gone",
                    None,
                    "offline",
                    "collected"
                ),
            ]
        );
        assert_eq!(d[2].error.as_deref(), Some("Ordner gelöscht"));
        e.shutdown().await;
    }

    /// A name typed by the user stays; a link deleted during the crawl stays deleted; a package
    /// started from the Linksammler meanwhile gets its files queued.
    #[tokio::test(flavor = "multi_thread")]
    async fn crawl_respects_changes_made_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let e = engine_with(dir.path(), folder_plugin(dir.path()).await).await;

        let named = e
            .add_links(AddLinks {
                links: "https://folder.test/d/x".into(),
                package_name: Some("Mein Name".into()),
                start: false,
                ..Default::default()
            })
            .await
            .unwrap();
        let deleted = e
            .add_links(AddLinks {
                links: "https://folder.test/d/y".into(),
                start: false,
                ..Default::default()
            })
            .await
            .unwrap();
        let id = e.package_ids(deleted).await.unwrap()[0];
        e.delete(&[id]).await.unwrap();
        e.start_package(named).await.unwrap();

        wait_crawled(&e, named).await;
        wait_crawled(&e, deleted).await;
        let p = db::get_package(&e.db, named).await.unwrap().unwrap();
        assert_eq!(p.name, "Mein Name");
        let d = db::package_downloads(&e.db, named).await.unwrap();
        assert_eq!(d.len(), 2);
        assert!(
            d.iter()
                .all(|d| d.status != status::CRAWLING && d.status != status::COLLECTED),
            "{d:?}"
        );
        assert!(db::package_downloads(&e.db, deleted)
            .await
            .unwrap()
            .is_empty());
        e.shutdown().await;
    }

    /// A plugin whose `crawl` takes a second, like a slow hoster.
    async fn folder_plugin(dir: &std::path::Path) -> PluginManager {
        let plugin_dir = dir.join("plugins");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("folder.js"),
            r#"var __plugin = { default: { id: "folder", version: 1, matches: [/https?:\/\/folder\.test\//],
                async crawl(link, ctx) {
                    await ctx.wait(1);
                    if (link.endsWith("/gone")) { const e = new Error("Ordner gelöscht"); e.haulKind = "offline"; throw e; }
                    return { packageName: "My Folder", files: [
                        { url: "https://folder.test/f#file=1", name: "a.part1.rar", size: 100 },
                        { url: "https://folder.test/f#file=2", name: "a.part2.rar", size: 50 },
                    ] };
                },
                async resolve() { throw new Error("not in this test"); },
            }};"#,
        )
        .unwrap();
        let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
        plugins.reload().await;
        plugins
    }

    /// The files of a crawled folder keep their subfolders (Google Drive): each lands in its
    /// folder inside the package folder, so equal names in different folders do not collide,
    /// and a path cannot leave the package folder.
    #[tokio::test(flavor = "multi_thread")]
    async fn crawled_subfolders_are_kept() {
        let data: Arc<Vec<u8>> = Arc::new((0..4096u32).map(|i| i as u8).collect());
        let base = range_server(data.clone(), Arc::new(AtomicU64::new(0))).await;
        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("plugins");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("tree.js"),
            r#"var __plugin = { default: { id: "tree", version: 1, matches: [/https?:\/\/tree\.test\//],
                async crawl() {
                    const u = "BASE/file.bin?";
                    return { packageName: "Tree", files: [
                        { url: u + 1, name: "top.nfo", size: 4096 },
                        { url: u + 2, name: "x.nfo", size: 4096, path: "Extras" },
                        { url: u + 3, name: "x.nfo", size: 4096, path: "Extras/CD 1" },
                        { url: u + 4, name: "y.nfo", size: 4096, path: "../../escape" },
                    ] };
                },
            }};"#
                .replace("BASE", &base),
        )
        .unwrap();
        let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
        plugins.reload().await;
        let e = engine_with(dir.path(), plugins).await;
        let pkg = e
            .add_links(AddLinks {
                links: "https://tree.test/folder".into(),
                start: false,
                ..Default::default()
            })
            .await
            .unwrap();
        wait_crawled(&e, pkg).await;
        let downloads = db::package_downloads(&e.db, pkg).await.unwrap();
        let subdirs: Vec<Option<&str>> = downloads.iter().map(|d| d.subdir.as_deref()).collect();
        assert_eq!(
            subdirs,
            [None, Some("Extras"), Some("Extras/CD 1"), Some("escape")]
        );
        e.start_package(pkg).await.unwrap();
        for d in &downloads {
            wait_for(&e, d.id, status::FINISHED).await;
        }
        let folder = e.cfg.done_dir.join("Tree");
        // The server names every file `file.bin`: one per folder, none renamed to `file (1).bin`.
        for sub in ["", "Extras", "Extras/CD 1", "escape"] {
            let file = folder.join(sub).join("file.bin");
            assert_eq!(std::fs::read(&file).unwrap(), *data, "{}", file.display());
        }
        assert!(!folder.join("file (1).bin").exists());
        e.shutdown().await;
    }

    /// Archives of a crawled folder are extracted in their own subfolder; equal archive names
    /// in two subfolders are two archives, not one set.
    #[tokio::test(flavor = "multi_thread")]
    async fn archives_are_extracted_in_their_subfolder() {
        let _path = extract::PATH_LOCK.lock().await;
        let Some(seven) = extract::available_tools()
            .into_iter()
            .map(|t| t.describe())
            .find(|p| p.ends_with("7z") || p.ends_with("7zz") || p.ends_with("7za"))
        else {
            eprintln!("skipped: 7-Zip is not installed");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path()).await;
        let pkg = sqlx::query(
            "INSERT INTO packages(name, target_dir, collector, created_at) VALUES ('P', 'P', 0, 0)",
        )
        .execute(&e.db)
        .await
        .unwrap()
        .last_insert_rowid();
        // Another package's archive in the main folder stays packed.
        let folder = e.cfg.done_dir.join("P");
        std::fs::create_dir_all(&folder).unwrap();
        let other = dir.path().join("src/other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("other.txt"), "other").unwrap();
        assert!(std::process::Command::new(&seven)
            .current_dir(&other)
            .args(["a", folder.join("other.7z").to_str().unwrap(), "other.txt"])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap()
            .success());
        for sub in ["CD1", "CD2"] {
            let src = dir.path().join("src").join(sub);
            std::fs::create_dir_all(&src).unwrap();
            std::fs::write(src.join("film.txt"), sub).unwrap();
            let folder = e.cfg.done_dir.join("P").join(sub);
            std::fs::create_dir_all(&folder).unwrap();
            let ok = std::process::Command::new(&seven)
                .current_dir(&src)
                .arg("a")
                .arg(folder.join("film.7z"))
                .arg("film.txt")
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap()
                .success();
            assert!(ok);
            sqlx::query(
                "INSERT INTO downloads(package_id, url, status, name, subdir, created_at) VALUES (?, ?, ?, 'film.7z', ?, 0)",
            )
            .bind(pkg)
            .bind(format!("https://x.test/{sub}"))
            .bind(status::FINISHED)
            .bind(sub)
            .execute(&e.db)
            .await
            .unwrap();
        }
        e.extract_package(pkg).await.unwrap();
        for sub in ["CD1", "CD2"] {
            let text = std::fs::read_to_string(e.cfg.done_dir.join("P").join(sub).join("film.txt"));
            assert_eq!(text.unwrap(), sub);
        }
        assert!(!e.cfg.done_dir.join("P/film.txt").exists());
        assert!(!e.cfg.done_dir.join("P/other.txt").exists());
        let p = db::get_package(&e.db, pkg).await.unwrap().unwrap();
        assert_eq!(p.extract.as_deref(), Some("done"), "{:?}", p.extract_error);
        e.shutdown().await;
    }

    async fn wait_crawled(e: &Engine, pkg: i64) {
        for _ in 0..200 {
            let d = db::package_downloads(&e.db, pkg).await.unwrap();
            if d.iter().all(|d| d.status != status::CRAWLING) {
                // Let the rename after the last link land too.
                tokio::time::sleep(Duration::from_millis(100)).await;
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("crawl of package {pkg} did not finish");
    }

    /// The built Mediafire plugin (skipped if not built) against a local copy of the site:
    /// API name check when the link is added, file page with the checkbox captcha, the link
    /// base64-encoded on the button, then the real download through the engine.
    #[tokio::test(flavor = "multi_thread")]
    async fn mediafire_plugin_end_to_end() {
        use base64::Engine as _;
        let bundle = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/dist/mediafire.js"
        );
        let Ok(code) = std::fs::read_to_string(bundle) else {
            eprintln!("plugins/dist/mediafire.js not built, skipping");
            return;
        };
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");
        let scrambled =
            base64::engine::general_purpose::STANDARD.encode(format!("{base}/dl/Film.part1.rar"));
        let size = data.len();
        let body = data.clone();
        let app = axum::Router::new()
            .route(
                "/api/1.5/file/get_info.php",
                get(move |q: axum::extract::Query<HashMap<String, String>>| async move {
                    assert_eq!(q.0["quick_key"], "q1w2e3r4t5y6u7i");
                    assert_eq!(q.0["response_format"], "json");
                    axum::Json(serde_json::json!({"response": {"action": "file/get_info", "result": "Success",
                        "file_info": {"quickkey": "q1w2e3r4t5y6u7i", "filename": "Film.part1.rar",
                            "size": size.to_string(), "privacy": "public", "password_protected": "no"}}}))
                }),
            )
            .route(
                "/file/q1w2e3r4t5y6u7i",
                get(|| async {
                    axum::response::Html(
                        r#"<form name="form_captcha" method="post" action="/file/q1w2e3r4t5y6u7i">
                        <input type="hidden" name="security" value="s1"><input type="checkbox" id="customCaptchaCheckbox">
                        <label for="customCaptchaCheckbox">I'm not a robot</label></form>"#,
                    )
                })
                .post(move |form: axum::Form<HashMap<String, String>>| async move {
                    assert_eq!(form.0["mf_captcha_response"], "1");
                    assert_eq!(form.0["security"], "s1");
                    axum::response::Html(format!(
                        r#"<a class="input popsok" aria-label="Download file" href="javascript:void(0)" id="downloadButton" data-scrambled-url="{scrambled}">Download</a>"#
                    ))
                }),
            )
            .route(
                "/dl/Film.part1.rar",
                get(move |h: HeaderMap| {
                    let body = body.clone();
                    async move {
                        assert!(h[header::USER_AGENT].to_str().unwrap().starts_with("Mozilla/5.0"));
                        Response::builder()
                            .header(header::CONTENT_TYPE, "application/x-rar-compressed")
                            .header(header::CONTENT_DISPOSITION, "attachment; filename=\"Film.part1.rar\"")
                            .body(Body::from(body))
                            .unwrap()
                    }
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("plugins");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let code = code
            .replace("https://www.mediafire.com", &base)
            .replace(r"mediafire\\.com|", &format!(r"127\\.0\\.0\\.1:{port}|"));
        std::fs::write(plugin_dir.join("mediafire.js"), code).unwrap();
        let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
        plugins.reload().await;
        assert!(plugins.errors().is_empty(), "{:?}", plugins.errors());
        let e = engine_with(dir.path(), plugins).await;

        let link = format!("{base}/file/q1w2e3r4t5y6u7i/Film.part1.rar/file");
        let pkg = e
            .add_links(AddLinks {
                links: link.clone(),
                start: false,
                ..Default::default()
            })
            .await
            .unwrap();
        wait_crawled(&e, pkg).await;
        let d = &db::package_downloads(&e.db, pkg).await.unwrap()[0];
        assert_eq!(
            (d.url.as_str(), d.name.as_str(), d.size, d.online.as_str()),
            (link.as_str(), "Film.part1.rar", Some(size as i64), "online"),
            "{:?}",
            d.error
        );
        e.start_package(pkg).await.unwrap();
        let done = wait_for(&e, d.id, status::FINISHED).await;
        let pkg_dir = db::get_package(&e.db, pkg)
            .await
            .unwrap()
            .unwrap()
            .target_dir;
        let written =
            std::fs::read(dir.path().join("done").join(pkg_dir).join(&done.name)).unwrap();
        assert!(written == data, "file content differs");
        e.shutdown().await;
    }

    /// A wait the hoster demands (free download limit) schedules the next try exactly then and
    /// does not use up an attempt, like JD's ERROR_IP_BLOCKED.
    #[tokio::test(flavor = "multi_thread")]
    async fn hoster_wait_schedules_the_retry() {
        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("plugins");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("limit.js"),
            r#"var __plugin = { default: { id: "limit", version: 1, matches: [/https?:\/\/limit\.test\//],
                async resolve() { const e = new Error("wait please"); e.haulKind = "temporary"; e.haulWait = 900; throw e; },
            }};"#,
        )
        .unwrap();
        let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
        plugins.reload().await;
        let e = engine_with(dir.path(), plugins).await;
        let pkg = e
            .add_links(AddLinks {
                links: "https://limit.test/f/1".into(),
                start: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let id = e.package_ids(pkg).await.unwrap()[0];
        for _ in 0..100 {
            let d = db::get_download(&e.db, id).await.unwrap().unwrap();
            if let Some(retry_at) = d.retry_at {
                let left = retry_at - now_ms();
                assert!((890_000..=900_000).contains(&left), "{left}");
                assert_eq!((d.status.as_str(), d.attempts), (status::QUEUED, 0));
                assert_eq!(d.error.as_deref(), Some("wait please"));
                e.shutdown().await;
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the wait was not recorded");
    }

    /// An account the hoster rejects during a download is checked again: a bad login is marked
    /// invalid and the next try takes another account, a passing limit leaves it in use.
    #[tokio::test(flavor = "multi_thread")]
    async fn rejected_account_is_checked_and_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("plugins");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("acc.js"),
            r#"var __plugin = { default: { id: "acc", version: 1, accountRequired: true,
                matches: [/https?:\/\/acc\.test\//],
                async resolve(url, ctx) {
                    const e = new Error("rejected " + ctx.account.get().user); e.haulKind = "account"; throw e;
                },
                async checkAccount(ctx) { return { valid: ctx.account.get().user === "limited" }; },
            }};"#,
        )
        .unwrap();
        let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
        plugins.reload().await;
        let e = engine_with(dir.path(), plugins).await;
        for (user, traffic) in [("bad", 2), ("limited", 1)] {
            sqlx::query(
                "INSERT INTO accounts(plugin_id, user, secret, traffic_left, created_at) VALUES('acc', ?, ?, ?, 0)",
            )
            .bind(user)
            .bind(e.secrets.encrypt("pw").unwrap())
            .bind(traffic)
            .execute(&e.db)
            .await
            .unwrap();
        }
        let status_of = |user: &'static str| {
            let e = e.clone();
            async move {
                sqlx::query_scalar::<_, String>("SELECT status FROM accounts WHERE user = ?")
                    .bind(user)
                    .fetch_one(&e.db)
                    .await
                    .unwrap()
            }
        };
        let pkg = e
            .add_links(AddLinks {
                links: "https://acc.test/f/1".into(),
                start: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let id = e.package_ids(pkg).await.unwrap()[0];
        for _ in 0..100 {
            let d = db::get_download(&e.db, id).await.unwrap().unwrap();
            if d.retry_at.is_some() && status_of("bad").await == "invalid" {
                assert_eq!(d.error.as_deref(), Some("rejected bad"));
                assert_eq!(status_of("limited").await, "unchecked");
                let next = e.pick_account("acc", None).await.unwrap().unwrap();
                assert_eq!(next.user, "limited");
                // The other account's rejection is only a limit: the check keeps it.
                e.recheck_rejected_account(
                    next.id,
                    &PluginError {
                        kind: ErrorKind::Account,
                        message: "limit".into(),
                        wait_secs: None,
                        hoster_wide: false,
                        proxy_down: false,
                    },
                )
                .await;
                assert_eq!(status_of("limited").await, "valid");
                e.shutdown().await;
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the rejected account was not marked invalid");
    }

    /// A hoster-wide limit (HosterLimitError) holds every queued download of that hoster
    /// without trying each one, like JD's ERROR_IP_BLOCKED; other hosters go on.
    #[tokio::test(flavor = "multi_thread")]
    async fn hoster_limit_holds_all_its_downloads() {
        // Counts how often the "hoster" is asked.
        let hits = Arc::new(AtomicU64::new(0));
        let counter = hits.clone();
        let app = axum::Router::new().route(
            "/page",
            get(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                async { "limited" }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hoster = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("plugins");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let code = format!(
            r#"var __plugin = {{ default: {{ id: "limit", version: 1, matches: [/https?:\/\/limit\.test\//],
                async resolve(link, ctx) {{
                    await ctx.http.get("{hoster}/page");
                    const e = new Error("one download at a time"); e.haulKind = "temporary"; e.haulWait = 600; e.haulScope = "hoster";
                    throw e;
                }},
            }}}};"#
        );
        std::fs::write(plugin_dir.join("limit.js"), code).unwrap();
        let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
        plugins.reload().await;
        assert!(plugins.errors().is_empty(), "{:?}", plugins.errors());
        let e = engine_with(dir.path(), plugins).await;
        let mut s = e.settings();
        s.max_parallel = 1;
        e.update_settings(s).await.unwrap();
        let pkg = e
            .add_links(AddLinks {
                links: "https://limit.test/f/1 https://limit.test/f/2 https://limit.test/f/3"
                    .into(),
                start: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let ids = e.package_ids(pkg).await.unwrap();
        for _ in 0..100 {
            let all = db::package_downloads(&e.db, pkg).await.unwrap();
            if all.iter().all(|d| d.retry_at.is_some()) {
                for d in &all {
                    let left = d.retry_at.unwrap() - now_ms();
                    assert!((500_000..=600_000).contains(&left), "{left}");
                    assert_eq!((d.status.as_str(), d.attempts), (status::QUEUED, 0));
                    assert_eq!(d.error.as_deref(), Some("one download at a time"));
                }
                // Only one download asked the hoster; the others were held back.
                assert_eq!(hits.load(Ordering::SeqCst), 1);
                assert_eq!(all.len(), ids.len());
                e.shutdown().await;
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!(
            "not all downloads of the hoster wait: {:?}",
            db::package_downloads(&e.db, pkg).await.unwrap()
        );
    }

    #[tokio::test]
    async fn download_password_asked_once_and_kept() {
        // The "hoster" accepts the password "secret" only.
        let app = axum::Router::new()
            .route(
                "/check",
                get(
                    |q: axum::extract::Query<HashMap<String, String>>| async move {
                        if q.get("pw").map(String::as_str) == Some("secret") {
                            "ok"
                        } else {
                            "wrong"
                        }
                    },
                ),
            )
            .route("/file.bin", get(|| async { "DATA" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hoster = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("plugins");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let code = format!(
            r#"var __plugin = {{ default: {{ id: "pw", version: 1, matches: [/https?:\/\/pw\.test\//],
                async resolve(link, ctx) {{
                    let pw = await ctx.password.get();
                    for (let i = 0; i < 3; i++) {{
                        const r = await ctx.http.get("{hoster}/check?pw=" + encodeURIComponent(pw));
                        if (r.body === "ok") return {{ url: "{hoster}/file.bin" }};
                        pw = await ctx.password.get({{ wrong: true }});
                    }}
                    throw new Error("wrong password");
                }},
            }}}};"#
        );
        std::fs::write(plugin_dir.join("pw.js"), code).unwrap();
        let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
        plugins.reload().await;
        let captchas = Arc::new(crate::captcha::Captchas::new(Events::new()));
        plugins.set_captchas(captchas.clone());
        let e = engine_with(dir.path(), plugins).await;
        // Added with a wrong password: the plugin tries it, then the user is asked.
        let pkg = e
            .add_links(AddLinks {
                links: "https://pw.test/f/1".into(),
                start: true,
                download_password: Some("guess".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        let id = e.package_ids(pkg).await.unwrap()[0];
        let ask = loop {
            if let Some(a) = captchas.list().pop() {
                break a;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert_eq!((ask.kind.as_str(), ask.wrong), ("password", true));
        assert_eq!(ask.link.as_deref(), Some("https://pw.test/f/1"));
        assert!(captchas.solve(&ask.id, &ask.secret, "secret"));
        let d = wait_for(&e, id, status::FINISHED).await;
        assert_eq!(d.password.as_deref(), Some("secret"));

        // Downloading it again uses the saved password without asking.
        sqlx::query("UPDATE downloads SET status = ?, bytes_done = 0 WHERE id = ?")
            .bind(status::QUEUED)
            .bind(id)
            .execute(&e.db)
            .await
            .unwrap();
        e.wake();
        wait_for(&e, id, status::FINISHED).await;
        assert!(captchas.list().is_empty());
        e.shutdown().await;
    }

    /// Two packages in one folder (the Linksammler's "3 of 5" start): each extracts only the
    /// archives it downloaded, so a half-downloaded one of the other package neither fails it
    /// nor does the other package extract its archives a second time.
    #[tokio::test(flavor = "multi_thread")]
    async fn package_extracts_only_its_own_archives() {
        let _path = extract::PATH_LOCK.lock().await;
        let Some(seven) = extract::available_tools()
            .into_iter()
            .map(|t| t.describe())
            .find(|p| p.ends_with("7z") || p.ends_with("7zz") || p.ends_with("7za"))
        else {
            eprintln!("skipped: 7-Zip is not installed");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path()).await;
        let folder = e.cfg.done_dir.join("Film");
        let src = dir.path().join("src");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&src).unwrap();
        let seven_a = |args: &[&str]| {
            let ok = std::process::Command::new(&seven)
                .current_dir(&src)
                .arg("a")
                .args(args)
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap()
                .success();
            assert!(ok);
        };
        std::fs::write(src.join("film.txt"), "film").unwrap();
        seven_a(&[folder.join("Film.7z").to_str().unwrap(), "film.txt"]);
        // Bonus in two volumes (random data does not compress).
        let noise: Vec<u8> = (0..300_000u32)
            .map(|i| (i.wrapping_mul(2654435761) >> 7) as u8)
            .collect();
        std::fs::write(src.join("bonus.bin"), noise).unwrap();
        seven_a(&[
            "-v150k",
            "-mx0",
            src.join("Bonus.7z").to_str().unwrap(),
            "bonus.bin",
        ]);
        // Two packages with one folder, like the Linksammler's "3 of 5" start.
        let package = |name: &'static str, files: &'static [(&'static str, &'static str)]| {
            let e = e.clone();
            async move {
                let id = sqlx::query(
                    "INSERT INTO packages(name, target_dir, collector, created_at) VALUES (?, 'Film', 0, 0)",
                )
                .bind(name)
                .execute(&e.db)
                .await
                .unwrap()
                .last_insert_rowid();
                for (file, st) in files {
                    sqlx::query(
                        "INSERT INTO downloads(package_id, url, status, name, created_at) VALUES (?, ?, ?, ?, 0)",
                    )
                    .bind(id)
                    .bind(format!("https://x.test/{file}"))
                    .bind(st)
                    .bind(file)
                    .execute(&e.db)
                    .await
                    .unwrap();
                }
                id
            }
        };
        let film = package("Film", &[("Film.7z", status::FINISHED)]).await;
        let bonus = package(
            "Film",
            &[
                ("Bonus.7z.001", status::FINISHED),
                ("Bonus.7z.002", status::DOWNLOADING),
            ],
        )
        .await;
        // Only the first bonus volume is done yet.
        std::fs::rename(src.join("Bonus.7z.001"), folder.join("Bonus.7z.001")).unwrap();

        // The film package extracts the film; the half bonus archive is not its business.
        e.extract_package(film).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(folder.join("film.txt")).unwrap(),
            "film"
        );
        assert!(!folder.join("bonus.bin").exists());
        let pkg = db::get_package(&e.db, film).await.unwrap().unwrap();
        assert_eq!(
            (pkg.extract.as_deref(), pkg.extract_error),
            (Some("done"), None)
        );

        // The bonus package, once complete, extracts the bonus and leaves the film alone.
        std::fs::rename(src.join("Bonus.7z.002"), folder.join("Bonus.7z.002")).unwrap();
        sqlx::query("UPDATE downloads SET status = ? WHERE package_id = ?")
            .bind(status::FINISHED)
            .bind(bonus)
            .execute(&e.db)
            .await
            .unwrap();
        std::fs::remove_file(folder.join("film.txt")).unwrap();
        e.extract_package(bonus).await.unwrap();
        assert_eq!(
            std::fs::metadata(folder.join("bonus.bin")).unwrap().len(),
            300_000
        );
        assert!(
            !folder.join("film.txt").exists(),
            "the film was extracted again"
        );

        // Files renamed in Fertig: none of the package's names is there, so the whole folder.
        sqlx::query("UPDATE downloads SET name = 'gone.7z' WHERE package_id = ?")
            .bind(film)
            .execute(&e.db)
            .await
            .unwrap();
        e.extract_package(film).await.unwrap();
        assert!(folder.join("film.txt").exists());
        e.shutdown().await;
    }

    /// After a successful extraction the archive volumes' downloads leave the list when asked
    /// (JD ExtractionConfig `isDeleteArchiveDownloadlinksAfterExtraction`, default off); the
    /// package's other files stay, an emptied package goes; the files on disk stay.
    #[tokio::test(flavor = "multi_thread")]
    async fn extracted_archive_downloads_leave_the_list_when_asked() {
        let _path = extract::PATH_LOCK.lock().await;
        let Some(seven) = extract::available_tools()
            .into_iter()
            .map(|t| t.describe())
            .find(|p| p.ends_with("7z") || p.ends_with("7zz") || p.ends_with("7za"))
        else {
            eprintln!("skipped: 7-Zip is not installed");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path()).await;
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("film.txt"), "film").unwrap();
        let package = |name: &'static str, files: &'static [&'static str]| {
            let e = e.clone();
            let seven = seven.clone();
            let src = src.clone();
            async move {
                let folder = e.cfg.done_dir.join(name);
                std::fs::create_dir_all(&folder).unwrap();
                let ok = std::process::Command::new(&seven)
                    .current_dir(&src)
                    .arg("a")
                    .arg(folder.join(format!("{name}.7z")))
                    .arg("film.txt")
                    .stdout(std::process::Stdio::null())
                    .status()
                    .unwrap()
                    .success();
                assert!(ok);
                let id = sqlx::query(
                    "INSERT INTO packages(name, target_dir, collector, created_at) VALUES (?, ?, 0, 0)",
                )
                .bind(name)
                .bind(name)
                .execute(&e.db)
                .await
                .unwrap()
                .last_insert_rowid();
                for file in files {
                    if !file.ends_with(".7z") {
                        std::fs::write(folder.join(file), "info").unwrap();
                    }
                    sqlx::query(
                        "INSERT INTO downloads(package_id, url, status, name, created_at) VALUES (?, ?, ?, ?, 0)",
                    )
                    .bind(id)
                    .bind(format!("https://x.test/{name}/{file}"))
                    .bind(status::FINISHED)
                    .bind(file)
                    .execute(&e.db)
                    .await
                    .unwrap();
                }
                id
            }
        };
        let names = |id: i64| {
            let e = e.clone();
            async move {
                db::package_downloads(&e.db, id)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|d| d.name)
                    .collect::<Vec<_>>()
            }
        };

        // Off (the default): everything stays.
        let a = package("A", &["A.7z"]).await;
        e.extract_package(a).await.unwrap();
        assert_eq!(names(a).await, ["A.7z"]);

        e.update_settings(Settings {
            remove_archive_downloads: true,
            ..e.settings()
        })
        .await
        .unwrap();
        // On: the archive's entry goes, the .nfo stays, the files on disk too.
        let b = package("B", &["B.7z", "B.nfo"]).await;
        e.extract_package(b).await.unwrap();
        assert_eq!(names(b).await, ["B.nfo"]);
        assert!(e.cfg.done_dir.join("B/film.txt").is_file());
        assert!(e.cfg.done_dir.join("B/B.7z").is_file());
        // Only archives: the package goes with them.
        let c = package("C", &["C.7z"]).await;
        e.extract_package(c).await.unwrap();
        assert!(db::get_package(&e.db, c).await.unwrap().is_none());
        assert!(e.cfg.done_dir.join("C/film.txt").is_file());
        e.shutdown().await;
    }

    /// An incomplete archive is not extracted (JD ExtractionExtension: "Incomplete Archive"):
    /// a part still loading in another package of the folder makes the automatic start wait;
    /// a lone first RAR part whose end block says another follows fails with the missing name,
    /// without trying passwords or asking for one (2026-09-30: part01 of a larger set).
    #[tokio::test(flavor = "multi_thread")]
    async fn incomplete_archive_waits_or_names_the_missing_part() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = PluginManager::new(vec![], None);
        let captchas = Arc::new(crate::captcha::Captchas::new(Events::new()));
        plugins.set_captchas(captchas.clone());
        let e = engine_with(dir.path(), plugins).await;
        let folder = e.cfg.done_dir.join("Game");
        std::fs::create_dir_all(&folder).unwrap();
        // RAR5 volume with the end of archive flag "not last volume" (rarlab technote).
        let mut part1 = b"Rar!\x1a\x07\x01\x00".to_vec();
        part1.extend([0u8; 40]);
        let body = [0x03, 0x05, 0x00, 0x01];
        part1.extend(crc32fast::hash(&body).to_le_bytes());
        part1.extend(body);
        std::fs::write(folder.join("Game.part01.rar"), &part1).unwrap();
        let package = |files: &'static [(&'static str, &'static str)]| {
            let e = e.clone();
            async move {
                let id = sqlx::query(
                    "INSERT INTO packages(name, target_dir, collector, created_at) VALUES ('Game', 'Game', 0, 0)",
                )
                .execute(&e.db)
                .await
                .unwrap()
                .last_insert_rowid();
                for (file, st) in files {
                    sqlx::query(
                        "INSERT INTO downloads(package_id, url, status, name, created_at) VALUES (?, ?, ?, ?, 0)",
                    )
                    .bind(id)
                    .bind(format!("https://x.test/{file}"))
                    .bind(st)
                    .bind(file)
                    .execute(&e.db)
                    .await
                    .unwrap();
                }
                id
            }
        };
        let first = package(&[("Game.part01.rar", status::FINISHED)]).await;
        let rest = package(&[("Game.part02.rar", status::DOWNLOADING)]).await;

        // Part 2 is still loading in the other package: the automatic start waits.
        e.clone().on_download_finished(first).await;
        let pkg = db::get_package(&e.db, first).await.unwrap().unwrap();
        assert_eq!(pkg.extract, None);
        // Started by hand it says so.
        let err = e.extract_package(first).await.unwrap_err().to_string();
        assert!(
            crate::i18n::german(&err).contains("noch nicht heruntergeladen: Game.part02.rar"),
            "{err}"
        );

        // Part 2 gone from the list: the end block of part 1 names it, no password is tried.
        sqlx::query("DELETE FROM downloads WHERE package_id = ?")
            .bind(rest)
            .execute(&e.db)
            .await
            .unwrap();
        e.clone().on_download_finished(first).await;
        let pkg = db::get_package(&e.db, first).await.unwrap().unwrap();
        assert_eq!(pkg.extract.as_deref(), Some("failed"));
        let msg = crate::i18n::german(pkg.extract_error.as_deref().unwrap());
        assert!(
            msg.contains("Archiv unvollständig, es fehlt: Game.part02.rar"),
            "{msg}"
        );
        assert!(captchas.list().is_empty());
        assert!(folder.join("Game.part01.rar").exists());
        e.shutdown().await;
    }

    /// A protected archive, JD's way: the package's passwords and the list are tried, then the
    /// user is asked (again after a wrong answer); the password that opened it goes first in
    /// the list and opens the next archive without asking. With asking off it just fails.
    #[tokio::test(flavor = "multi_thread")]
    async fn archive_password_asked_then_remembered() {
        let _path = extract::PATH_LOCK.lock().await;
        let Some(seven) = extract::available_tools()
            .into_iter()
            .map(|t| t.describe())
            .find(|p| p.ends_with("7z") || p.ends_with("7zz") || p.ends_with("7za"))
        else {
            eprintln!("skipped: 7-Zip is not installed");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let plugins = PluginManager::new(vec![], None);
        let captchas = Arc::new(crate::captcha::Captchas::new(Events::new()));
        plugins.set_captchas(captchas.clone());
        let e = engine_with(dir.path(), plugins).await;
        let package = |name: &'static str, passwords: Option<&'static str>| {
            let e = e.clone();
            let seven = seven.clone();
            async move {
                let folder = e.cfg.done_dir.join(name);
                std::fs::create_dir_all(&folder).unwrap();
                let src = dir_of(&folder).join(format!("{name}.txt"));
                std::fs::write(&src, name).unwrap();
                let ok = std::process::Command::new(&seven)
                    .arg("a")
                    .arg("-psecret")
                    .arg(folder.join(format!("{name}.7z")))
                    .arg(&src)
                    .stdout(std::process::Stdio::null())
                    .status()
                    .unwrap()
                    .success();
                assert!(ok);
                std::fs::remove_file(&src).unwrap();
                sqlx::query(
                    "INSERT INTO packages(name, target_dir, passwords, collector, created_at)
                     VALUES (?, ?, ?, 0, 0)",
                )
                .bind(name.to_uppercase())
                .bind(name)
                .bind(passwords)
                .execute(&e.db)
                .await
                .unwrap()
                .last_insert_rowid()
            }
        };
        fn dir_of(p: &std::path::Path) -> std::path::PathBuf {
            p.parent().unwrap().to_path_buf()
        }
        async fn next_question(c: &crate::captcha::Captchas) -> crate::captcha::CaptchaView {
            for _ in 0..1500 {
                if let Some(q) = c.list().pop() {
                    return q;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("no question");
        }
        assert_eq!(
            e.set_archive_passwords(vec!["other".into(), "".into(), "other".into()])
                .await
                .unwrap(),
            ["other"]
        );

        let a = package("a", Some("nope")).await;
        let job = tokio::spawn({
            let e = e.clone();
            async move { e.extract_package(a).await }
        });
        let q = next_question(&captchas).await;
        assert_eq!(q.kind, crate::captcha::ARCHIVE_PASSWORD);
        assert_eq!(
            (q.name.as_deref(), q.plugin_name.as_str(), q.wrong),
            (Some("a.7z"), "A", false)
        );
        assert!(captchas.solve(&q.id, &q.secret, "bad"));
        let q2 = loop {
            let q2 = next_question(&captchas).await;
            if q2.id != q.id {
                break q2;
            }
        };
        assert!(q2.wrong);
        assert!(captchas.solve(&q2.id, &q2.secret, "secret"));
        job.await.unwrap().unwrap();
        assert_eq!(
            std::fs::read_to_string(e.cfg.done_dir.join("a/a.txt")).unwrap(),
            "a"
        );
        assert_eq!(e.archive_passwords().await, ["secret", "other"]);

        // The next archive with that password opens without a question.
        let b = package("b", None).await;
        e.extract_package(b).await.unwrap();
        assert!(e.cfg.done_dir.join("b/b.txt").is_file());
        assert!(captchas.list().is_empty());

        // Asking off, no known password fits: the error points to the list.
        e.set_archive_passwords(vec![]).await.unwrap();
        e.update_settings(Settings {
            ask_archive_password: false,
            ..e.settings()
        })
        .await
        .unwrap();
        let c = package("c", None).await;
        let err = e.extract_package(c).await.unwrap_err().to_string();
        assert!(
            crate::i18n::german(&err).contains("Archiv-Passwörter"),
            "{err}"
        );
        assert!(captchas.list().is_empty());
        let pkg = db::get_package(&e.db, c).await.unwrap().unwrap();
        assert_eq!(pkg.extract.as_deref(), Some("failed"));
        e.shutdown().await;
    }

    /// An encrypted file (mega.nz): 4 segments, paused and resumed, decrypted on disk.
    #[tokio::test(flavor = "multi_thread")]
    async fn encrypted_download_is_decrypted_per_segment() {
        let plain: Vec<u8> = (0..24 * 1024 * 1024u32 + 5)
            .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
            .collect();
        let spec = crypt::DecryptSpec {
            cipher: "aes-128-ctr".into(),
            key: "000102030405060708090a0b0c0d0e0f".into(),
            iv: "a0a1a2a3a4a5a6a70000000000000000".into(),
        };
        let mut encrypted = plain.clone();
        crypt::Decrypt::from_spec(&spec)
            .unwrap()
            .apply(0, &mut encrypted);
        let base = range_server(Arc::new(encrypted), Arc::default()).await;

        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("plugins");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let code = format!(
            r#"var __plugin = {{ default: {{ id: "enc", version: 1, matches: [/https?:\/\/enc\.test\//],
                async resolve(link, ctx) {{
                    return {{ url: "{base}/file.bin", name: "plain.bin", size: {len},
                        decrypt: {{ cipher: "aes-128-ctr", key: "{key}", iv: "{iv}" }} }};
                }},
            }}}};"#,
            len = plain.len(),
            key = spec.key,
            iv = spec.iv
        );
        std::fs::write(plugin_dir.join("enc.js"), code).unwrap();
        let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
        plugins.reload().await;
        let e = engine_with(dir.path(), plugins).await;
        let pkg = e
            .add_links(AddLinks {
                links: "https://enc.test/f/1".into(),
                package_name: Some("Enc".into()),
                start: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let id = e.package_ids(pkg).await.unwrap()[0];
        wait_for(&e, id, status::DOWNLOADING).await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        e.pause(&[id]).await.unwrap();
        let paused = db::get_download(&e.db, id).await.unwrap().unwrap();
        assert!(paused.bytes_done > 0 && paused.bytes_done < plain.len() as i64);
        e.resume(&[id]).await.unwrap();
        let done = wait_for(&e, id, status::FINISHED).await;
        let listing: Vec<_> = walk(&dir.path().join("done"));
        assert_eq!(
            done.name, "plain.bin",
            "the plugin's name, not the server's"
        );
        let written = std::fs::read(dir.path().join("done/Enc").join(&done.name))
            .unwrap_or_else(|e| panic!("{e}: {} in {listing:?}", done.name));
        assert!(written == plain, "decrypted content differs");
        e.shutdown().await;
    }

    /// The hoster's checksum is verified after the download; a wrong one loads the file once
    /// more, then fails.
    #[tokio::test(flavor = "multi_thread")]
    async fn checksum_verified_after_download() {
        use sha2::Digest;
        let data: Arc<Vec<u8>> =
            Arc::new((0..3 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect());
        let right = hex::encode(sha2::Sha256::digest(data.as_slice()));
        let requests: Arc<AtomicU64> = Arc::default();
        let base = range_server(data.clone(), requests.clone()).await;
        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("plugins");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let code = format!(
            r#"var __plugin = {{ default: {{ id: "sum", version: 1, matches: [/https?:\/\/sum\.test\//],
                async resolve(link) {{
                    const value = link.endsWith("/good") ? "{right}" : "{wrong}";
                    return {{ url: "{base}/file.bin", name: link.split("/").pop() + ".bin", hash: {{ type: "sha256", value }} }};
                }},
            }}}};"#,
            wrong = "0".repeat(64)
        );
        std::fs::write(plugin_dir.join("sum.js"), code).unwrap();
        let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
        plugins.reload().await;
        let e = engine_with(dir.path(), plugins).await;
        let pkg = e
            .add_links(AddLinks {
                links: "https://sum.test/f/good https://sum.test/f/bad".into(),
                package_name: Some("Sum".into()),
                start: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let ids = e.package_ids(pkg).await.unwrap();
        let good = wait_for(&e, ids[0], status::FINISHED).await;
        assert_eq!(good.hash_ok, Some(true));
        assert_eq!(
            good.hash.as_deref(),
            Some(format!("sha256:{right}").as_str())
        );
        let json = serde_json::to_value(&good).unwrap();
        assert_eq!(json["hashType"], "sha256");
        assert_eq!(json["hashOk"], true);

        // Wrong: back to the queue with the file deleted, then (without the 10 s backoff)
        // a second complete download, which fails for good.
        let bad = ids[1];
        for _ in 0..200 {
            let d = db::get_download(&e.db, bad).await.unwrap().unwrap();
            if d.status == status::QUEUED && d.hash_ok == Some(false) {
                assert!(
                    d.error.as_deref().unwrap_or("").contains("SHA256"),
                    "{:?}",
                    d.error
                );
                assert!(!e.tmp_path(bad).exists());
                sqlx::query("UPDATE downloads SET retry_at = NULL WHERE id = ?")
                    .bind(bad)
                    .execute(&e.db)
                    .await
                    .unwrap();
                e.wake();
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let failed = wait_for(&e, bad, status::FAILED).await;
        assert!(
            failed.error.as_deref().unwrap_or("").contains("SHA256"),
            "{:?}",
            failed.error
        );
        assert!(!dir.path().join("done/Sum/bad.bin").exists());

        // Checking off (JD HashCheckEnabled): the same wrong checksum is not verified.
        e.update_settings(Settings {
            verify_checksums: false,
            ..e.settings()
        })
        .await
        .unwrap();
        let pkg = e
            .add_links(AddLinks {
                links: "https://sum.test/f/unchecked".into(),
                package_name: Some("Off".into()),
                start: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let id = e.package_ids(pkg).await.unwrap()[0];
        let d = wait_for(&e, id, status::FINISHED).await;
        assert_eq!(d.hash_ok, None);
        assert!(dir.path().join("done/Off/file.bin").is_file());

        // Another check holds the one slot: the finished download waits ("hashWait"), then
        // verifies once the slot is free.
        e.update_settings(Settings {
            verify_checksums: true,
            ..e.settings()
        })
        .await
        .unwrap();
        let slot = e.hash_checks.acquire().await.unwrap();
        let pkg = e
            .add_links(AddLinks {
                links: "https://sum.test/f/good".into(),
                package_name: Some("Turn".into()),
                start: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let id = e.package_ids(pkg).await.unwrap()[0];
        let phase = || {
            e.active
                .lock()
                .unwrap()
                .get(&id)
                .map(|a| a.progress.phase.load(Ordering::Relaxed))
        };
        let mut waited = false;
        for _ in 0..400 {
            if phase() == Some(PHASE_HASH_WAIT) {
                waited = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(waited, "never waited for the check slot");
        assert_eq!(phase_name(PHASE_HASH_WAIT), Some("hashWait"));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(phase(), Some(PHASE_HASH_WAIT));
        drop(slot);
        let d = wait_for(&e, id, status::FINISHED).await;
        assert_eq!(d.hash_ok, Some(true));
        e.shutdown().await;
    }

    fn walk(p: &std::path::Path) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(p)
            .map(|r| {
                r.flatten()
                    .flat_map(|e| {
                        let path = e.path();
                        if path.is_dir() {
                            walk(&path)
                        } else {
                            vec![path]
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}
