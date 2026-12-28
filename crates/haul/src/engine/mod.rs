//! Queue manager: decides which downloads run, keeps live progress and exposes the
//! operations the API needs (add, pause, resume, delete, online check).

mod accounts;
#[cfg(test)]
mod archive_tests;
mod check;
mod control;
mod crawl;
#[cfg(test)]
mod crawl_tests;
pub mod crypt;
#[cfg(test)]
mod direct_link_tests;
mod early;
#[cfg(test)]
mod early_end_tests;
#[cfg(test)]
mod early_tests;
#[cfg(test)]
pub(crate) mod engine_tests;
pub mod extract;
mod folder;
#[cfg(test)]
mod folder_race_tests;
#[cfg(test)]
mod folder_tests;
pub mod hash;
#[cfg(test)]
mod hoster_tests;
mod keep;
mod limiter;
mod links;
mod live;
mod mirror;
mod multihoster;
#[cfg(test)]
mod multihoster_tests;
mod order;
#[cfg(test)]
mod order_tests;
#[cfg(test)]
mod package_label_tests;
pub mod package_state;
#[cfg(test)]
mod package_state_tests;
#[cfg(test)]
mod password_tests;
mod place;
#[cfg(test)]
mod proxy_tests;
#[cfg(test)]
mod queue_tests;
mod resolve;
mod room;
#[cfg(test)]
mod room_tests;
mod scheduler;
#[cfg(test)]
mod script_captcha_tests;
#[cfg(test)]
mod script_extract_tests;
#[cfg(test)]
mod script_order_tests;
#[cfg(test)]
mod script_queue_tests;
#[cfg(test)]
mod script_removed_tests;
#[cfg(test)]
mod script_tests;
mod segments;
mod slot;
#[cfg(test)]
mod slot_hold_tests;
#[cfg(test)]
mod slot_tests;
mod speed;
#[cfg(test)]
mod speed_tests;
mod stop;
mod take_over;
#[cfg(test)]
mod take_over_tests;
mod transfer;
#[cfg(test)]
mod transfer_tests;
mod video;
#[cfg(test)]
mod video_tests;
mod worker;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use anyhow::Result;
use tokio::sync::{watch, Notify};
use tokio_util::sync::CancellationToken;

use crate::config::Config;
use crate::crypto::SecretBox;
use crate::db::{self, status, Db, Download, Settings};
use crate::events::{Events, Topic};
use crate::plugins::PluginManager;
use crate::util;

pub use limiter::Limiter;
pub use links::{guess_package_name, parse_links, AddLinks};
pub use order::MoveTo;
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
    /// It has other links, maybe on a hoster that is not limited.
    mirrored: bool,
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
    /// Held from reading the settings to saving them changed, so no other change gets lost.
    pub settings_change: tokio::sync::Mutex<()>,
    /// Where finished downloads go: `cfg.done_dir`, unless the desktop's settings moved it.
    done_dir: RwLock<PathBuf>,
    active: Mutex<HashMap<i64, Active>>,
    /// Bytes per second of the running downloads, from the last progress tick.
    speeds: Mutex<HashMap<i64, u64>>,
    /// The external IP address detected last.
    last_known_ip: Mutex<Option<String>>,
    wake: Arc<Notify>,
    limiter: Limiter,
    pub newer: crate::release::Newer,
    /// Whether downloads run slowly now, and why.
    speed: Mutex<speed::Speed>,
    shutdown: CancellationToken,
    folders: folder::Folders,
    extractions: Arc<extract::Queue>,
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
    mirrors: mirror::Mirrors,
    /// Archives extracted while their package still loads.
    early: early::Early,
    /// One checksum check at a time, the others wait (JD GeneralSettings
    /// `getMaxConcurrentHashChecks`, default 1): several at once only compete for the disk.
    pub(crate) hash_checks: tokio::sync::Semaphore,
    /// yt-dlp for video sites: found, installed and updated on start.
    pub ytdlp: Arc<crate::ytdlp::Ytdlp>,
    /// Post-processing scripts started on download and package events.
    pub scripts: crate::scripts::Scripts,
    pub notifier: crate::notify::Notifier,
    /// What the script events remember between calls.
    pub(crate) script_state: crate::scripts::hooks::State,
    /// The disks a test pretends for its folders.
    #[cfg(test)]
    faked_space: Mutex<Vec<(PathBuf, crate::disk::Space)>>,
    /// Whether a test's file system shares the blocks of a copy.
    #[cfg(test)]
    faked_clones: std::sync::atomic::AtomicBool,
}

impl Engine {
    pub async fn new(
        db: Db,
        cfg: Config,
        plugins: Arc<PluginManager>,
        events: Events,
    ) -> Result<Arc<Self>> {
        crate::proxy::move_logins(&db, &SecretBox::new(&cfg.app_secret)).await?;
        let settings = Settings::load(&db).await?;
        crate::cloudflare::configure(&settings.cloudflare_solver, cfg.cf_solver.as_deref());
        if let Some(c) = plugins.captchas() {
            let secrets = SecretBox::new(&cfg.app_secret);
            crate::solver::settings::apply(&c.solver, &db, &secrets, &cfg.captcha_solver).await;
        }
        let speed = speed::Speed::load(&db, &settings).await?;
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
        mirror::release_holds_after_stop(&db).await?;
        let ytdlp = Arc::new(crate::ytdlp::Ytdlp::new(
            &cfg,
            plugins.direct_clients(None).follow,
        ));
        let notifier = crate::notify::Notifier::new(db.clone(), SecretBox::new(&cfg.app_secret));
        let scripts = crate::scripts::Scripts::new(db.clone(), events.clone(), cfg.scripts_dir());
        let engine = Arc::new(Self {
            ytdlp,
            scripts,
            notifier,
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
            settings_change: Default::default(),
            active: Mutex::new(HashMap::new()),
            speeds: Mutex::new(HashMap::new()),
            wake: Arc::default(),
            limiter: Limiter::new(0),
            newer: Default::default(),
            speed: Mutex::new(speed),
            shutdown: CancellationToken::new(),
            folders: folder::Folders::default(),
            extractions: Default::default(),
            folder_errors: Mutex::new(HashMap::new()),
            hoster_waits: Mutex::new(HashMap::new()),
            multihoster_skips: Mutex::new(HashMap::new()),
            archive_passwords: tokio::sync::Mutex::new(()),
            mirrors: Default::default(),
            early: Default::default(),
            hash_checks: tokio::sync::Semaphore::new(1),
        });
        engine.apply_speed(jiff::Timestamp::now());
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
        crate::cloudflare::configure(&s.cloudflare_solver, self.cfg.cf_solver.as_deref());
        *self.settings.write().unwrap() = s.clone();
        self.apply_speed(jiff::Timestamp::now());
        self.events.changed(Topic::Settings);
        self.wake.notify_one();
        Ok(s)
    }

    pub(crate) async fn flush_retry_state(&self) -> Result<()> {
        tracing::info!("IP changed, flushing retry_at and hoster_waits");
        self.hoster_waits.lock().unwrap().clear();
        sqlx::query("UPDATE downloads SET retry_at = NULL WHERE retry_at IS NOT NULL")
            .execute(&self.db)
            .await?;
        self.events.changed(Topic::Downloads);
        self.wake.notify_one();
        Ok(())
    }

    async fn check_ip_loop(self: Arc<Self>) {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(5 * 60));
        let client = reqwest::Client::new();
        loop {
            interval.tick().await;
            if let Ok(resp) = client.get("https://api.ipify.org").send().await {
                if let Ok(ip) = resp.text().await {
                    let mut last_ip = self.last_known_ip.lock().unwrap();
                    if last_ip.is_some() && last_ip.as_ref().unwrap() != &ip {
                        if let Err(e) = self.flush_retry_state().await {
                            tracing::error!("failed to flush retry state: {e:#}");
                        }
                    }
                    *last_ip = Some(ip);
                }
            }
        }
    }

    /// After its profile is deleted: new packages go out directly.
    pub async fn forget_default_proxy(&self, id: i64) -> Result<()> {
        let _change = self.settings_change.lock().await;
        let mut settings = self.settings();
        if settings.default_proxy == Some(id) {
            settings.default_proxy = None;
            self.update_settings(settings).await?;
        }
        Ok(())
    }

    pub fn wake(&self) {
        self.wake.notify_one();
    }

    pub fn active_count(&self) -> usize {
        self.active.lock().unwrap().len()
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
        tokio::spawn(self.clone().check_ip_loop());
        let ytdlp = self.ytdlp.clone();
        tokio::spawn(async move { ytdlp.keep_current().await });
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
}
