use std::path::Path;
use std::str::FromStr;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{FromRow, SqlitePool};

mod upgrade;

pub type Db = SqlitePool;

pub async fn connect(path: &Path) -> Result<Db> {
    let opts = SqliteConnectOptions::from_str(&format!("sqlite://{}", path.display()))?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        // Not NORMAL: a power cut would take back what was saved since the last checkpoint. A
        // file that is in its folder, or even extracted and deleted, would be loaded again.
        .synchronous(SqliteSynchronous::Full)
        .foreign_keys(true)
        .busy_timeout(std::time::Duration::from_secs(10));
    let pool = SqlitePoolOptions::new()
        .max_connections(8)
        .connect_with(opts)
        .await?;
    upgrade::run(&pool, path).await?;
    Ok(pool)
}

/// Closes the database before Haul ends. SQLite then moves what is still in `haul.db-wal` into
/// `haul.db`: whoever copies only that file gets everything.
pub async fn close(db: &Db) {
    // What still uses a connection must not hold up the end for long
    if tokio::time::timeout(std::time::Duration::from_secs(5), db.close())
        .await
        .is_err()
    {
        tracing::warn!("the database was still in use at the end");
    }
}

pub mod status {
    /// In the Linksammler, never started automatically.
    pub const COLLECTED: &str = "collected";
    /// A folder link waiting to be expanded into its files; the downloader leaves it alone.
    pub const CRAWLING: &str = "crawling";
    pub const QUEUED: &str = "queued";
    pub const RESOLVING: &str = "resolving";
    pub const DOWNLOADING: &str = "downloading";
    pub const PAUSED: &str = "paused";
    pub const FINISHED: &str = "finished";
    pub const FAILED: &str = "failed";
}

#[derive(Debug, Clone, Serialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct Package {
    pub id: i64,
    pub name: String,
    pub target_dir: String,
    pub source: String,
    pub source_page: Option<String>,
    /// Given by the program in `source`: its category (`movies`) and its own id of the package.
    pub category: Option<String>,
    pub external_id: Option<String>,
    #[serde(skip_serializing)]
    pub passwords: Option<String>,
    pub collector: bool,
    pub extract: Option<String>,
    pub extract_error: Option<String>,
    /// Something was extracted already, also if `extract` is `failed`.
    pub extracted: bool,
    /// The proxy profile the downloads go through; none is direct (`proxy.rs`).
    pub proxy_id: Option<i64>,
    /// The extraction settings of `Settings` for this package alone; none follows the setting.
    pub auto_extract: Option<bool>,
    pub delete_archives: Option<bool>,
    pub remove_archive_downloads: Option<bool>,
    pub ask_archive_password: Option<bool>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct Download {
    pub id: i64,
    pub package_id: i64,
    pub url: String,
    pub plugin_id: Option<String>,
    pub status: String,
    pub online: String,
    pub name: String,
    pub size: Option<i64>,
    pub bytes_done: i64,
    pub error: Option<String>,
    pub attempts: i64,
    pub retry_at: Option<i64>,
    pub created_at: i64,
    pub finished_at: Option<i64>,
    /// Download password of a protected file (not sent to the UI).
    #[serde(skip)]
    pub password: Option<String>,
    /// The hoster's checksum, `type:value` (engine/hash.rs); the UI gets only the type.
    #[serde(rename = "hashType", serialize_with = "hash_type")]
    pub hash: Option<String>,
    /// Checked after the download: matched (true) or not (false).
    pub hash_ok: Option<bool>,
    /// Folder inside the package folder (`CD1/Extras`) from the crawled folder, if any.
    pub subdir: Option<String>,
    /// `video` (yt-dlp) or `file`; none until a link without a hoster plugin was looked at.
    pub kind: Option<String>,
    /// Its archive was extracted while the package still loaded (`engine/early.rs`).
    #[serde(skip)]
    pub extracted: bool,
    /// Loaded without premium although a multihoster lists the hoster: what that one said.
    pub free_reason: Option<String>,
    /// Other links of the same file (same name and size in the package), tried when this link is
    /// limited or fails (`engine/mirror.rs`).
    #[sqlx(skip)]
    pub mirrors: Vec<Mirror>,
    /// Waits until the online check that looks for mirrors has run (not for the UI).
    #[serde(skip)]
    pub hold: bool,
}

/// Another link of the same file as a download, on another hoster (`engine/mirror.rs`).
#[derive(Debug, Clone, Serialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct Mirror {
    pub id: i64,
    #[serde(skip)]
    pub download_id: i64,
    pub url: String,
    pub plugin_id: Option<String>,
    pub online: String,
}

/// `Download::kind` of a link that yt-dlp downloads.
pub const KIND_VIDEO: &str = "video";
/// `Download::kind` of a link that is downloaded the usual way.
pub const KIND_FILE: &str = "file";

fn hash_type<S: serde::Serializer>(hash: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
    match hash.as_deref().and_then(|h| h.split_once(':')) {
        Some((kind, _)) => s.serialize_some(kind),
        None => s.serialize_none(),
    }
}

#[derive(Debug, Clone, FromRow)]
pub struct Segment {
    pub idx: i64,
    pub start: i64,
    pub end: Option<i64>,
    pub done: i64,
}

#[derive(Debug, Clone, Serialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: i64,
    pub plugin_id: String,
    pub user: String,
    #[serde(skip_serializing)]
    pub secret: String,
    pub enabled: bool,
    pub status: String,
    pub premium: Option<bool>,
    pub traffic_left: Option<i64>,
    pub valid_until: Option<i64>,
    pub error: Option<String>,
    pub checked_at: Option<i64>,
    pub created_at: i64,
    /// Encrypted cookies of the hoster session.
    #[serde(skip_serializing)]
    pub session: Option<String>,
    /// Multihosters: the domains the account downloads from, a JSON list (`checkAccount`).
    #[serde(skip_serializing)]
    pub hosts: Option<String>,
}

impl Account {
    /// The domains of a multihoster account; empty for other accounts.
    pub fn host_list(&self) -> Vec<String> {
        self.hosts
            .as_deref()
            .and_then(|h| serde_json::from_str(h).ok())
            .unwrap_or_default()
    }
}

pub async fn get_download(db: &Db, id: i64) -> Result<Option<Download>> {
    Ok(sqlx::query_as("SELECT * FROM downloads WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await?)
}

pub async fn get_package(db: &Db, id: i64) -> Result<Option<Package>> {
    Ok(sqlx::query_as("SELECT * FROM packages WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await?)
}

pub async fn package_downloads(db: &Db, package_id: i64) -> Result<Vec<Download>> {
    Ok(
        sqlx::query_as("SELECT * FROM downloads WHERE package_id = ? ORDER BY id")
            .bind(package_id)
            .fetch_all(db)
            .await?,
    )
}

pub async fn get_account(db: &Db, id: i64) -> Result<Option<Account>> {
    Ok(sqlx::query_as("SELECT * FROM accounts WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await?)
}

pub async fn get_setting(db: &Db, key: &str) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
            .bind(key)
            .fetch_optional(db)
            .await?,
    )
}

pub async fn set_setting(db: &Db, key: &str, value: &str) -> Result<()> {
    sqlx::query("INSERT INTO settings(key, value) VALUES(?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
        .bind(key)
        .bind(value)
        .execute(db)
        .await?;
    Ok(())
}

/// User-tunable settings, stored as key-value rows.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub max_parallel: u32,
    pub connections_per_file: u32,
    /// KiB/s over all downloads, 0 = unlimited.
    pub speed_limit_kib: u32,
    /// KiB/s while downloads run slowly (`engine/speed.rs`).
    pub slow_limit_kib: u32,
    /// Slow every day from `slow_from` to `slow_to`: minutes after midnight in `time_zone`.
    pub slow_daily: bool,
    pub slow_from: u16,
    pub slow_to: u16,
    /// The IANA name of the browser's time zone in which the times were set: a container
    /// usually runs in UTC.
    pub time_zone: String,
    pub max_retries: u32,
    /// A link a premium account or multihoster covers waits while that one is at its limit
    /// instead of downloading for free.
    pub disable_free_downloads: bool,
    pub auto_extract: bool,
    /// Extract each archive once its volumes are there instead of all at the end of the
    /// package. Only with `auto_extract`.
    pub extract_early: bool,
    pub delete_archives: bool,
    /// Remove the downloads of the extracted archive volumes from the list after a successful
    /// extraction (JD ExtractionConfig `isDeleteArchiveDownloadlinksAfterExtraction`, default
    /// off), apart from deleting the archives themselves.
    pub remove_archive_downloads: bool,
    /// Take finished packages off the list after so many days (`engine/keep.rs`); 0: never.
    pub remove_finished_days: u32,
    /// Ask for the password when none of the known ones fits (JD ExtractionConfig
    /// `isAskForUnknownPasswordsEnabled`, default on). The known ones are the package's and
    /// the archive password list (`ARCHIVE_PASSWORDS`).
    pub ask_archive_password: bool,
    /// Verify a checksum the hoster published after the download (JD GeneralSettings
    /// `isHashCheckEnabled`, default on).
    pub verify_checksums: bool,
    /// Address of a Cloudflare solver (FlareSolverr or Byparr, e.g. `http://byparr:8191`);
    /// empty: `HAUL_CF_SOLVER`, else none.
    pub cloudflare_solver: String,
    /// Videos (yt-dlp): which quality.
    pub video_quality: crate::ytdlp::args::Quality,
    /// Videos (yt-dlp): SponsorBlock segments marked as chapters or cut out.
    pub video_sponsorblock: crate::ytdlp::args::SponsorBlock,
    /// The proxy profile new packages go through unless the add dialog says otherwise; none is
    /// direct.
    pub default_proxy: Option<i64>,
    /// Seconds a post-processing script may run before it is killed with everything it started.
    pub script_timeout_secs: u32,
    /// Ask GitHub once a day whether there is a newer version of Haul (`release.rs`).
    pub check_version: bool,
}

/// Settings key of the archive password list (JD ExtractionConfig `getPasswordList`): tried on
/// every protected archive, most recently found first. Stored apart from `Settings`, so saving
/// the settings form never overwrites a password that extraction just added.
pub const ARCHIVE_PASSWORDS: &str = "archive_passwords";

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_parallel: 3,
            connections_per_file: 4,
            speed_limit_kib: 0,
            slow_limit_kib: 1024,
            slow_daily: false,
            slow_from: 8 * 60,
            slow_to: 22 * 60,
            time_zone: "UTC".into(),
            max_retries: 5,
            disable_free_downloads: false,
            auto_extract: true,
            extract_early: false,
            delete_archives: false,
            remove_archive_downloads: false,
            remove_finished_days: 0,
            ask_archive_password: true,
            verify_checksums: true,
            cloudflare_solver: String::new(),
            video_quality: crate::ytdlp::args::Quality::default(),
            video_sponsorblock: crate::ytdlp::args::SponsorBlock::default(),
            default_proxy: None,
            script_timeout_secs: 300,
            check_version: true,
        }
    }
}

impl Settings {
    pub async fn load(db: &Db) -> Result<Self> {
        Ok(match get_setting(db, "settings").await? {
            Some(json) => Self::parse(&json),
            None => Self::default(),
        })
    }

    /// The stored settings. A value that does not fit (an older or hand-edited row) falls back
    /// to its default alone instead of taking all the others with it.
    pub fn parse(json: &str) -> Self {
        let err = match serde_json::from_str(json) {
            Ok(s) => return s,
            Err(e) => e,
        };
        tracing::warn!("settings partly unreadable, keeping what fits: {err}");
        let Ok(serde_json::Value::Object(stored)) = serde_json::from_str(json) else {
            return Self::default();
        };
        let mut merged = match serde_json::to_value(Self::default()) {
            Ok(serde_json::Value::Object(m)) => m,
            _ => return Self::default(),
        };
        for (key, value) in stored {
            let mut candidate = merged.clone();
            candidate.insert(key.clone(), value);
            if serde_json::from_value::<Self>(serde_json::Value::Object(candidate.clone())).is_ok()
            {
                merged = candidate;
            } else {
                tracing::warn!(setting = %key, "unreadable setting, using its default");
            }
        }
        serde_json::from_value(serde_json::Value::Object(merged)).unwrap_or_default()
    }

    pub async fn save(&self, db: &Db) -> Result<()> {
        set_setting(db, "settings", &serde_json::to_string(self)?).await
    }

    pub fn clamp(mut self) -> Self {
        self.max_parallel = self.max_parallel.clamp(1, 20);
        self.connections_per_file = self.connections_per_file.clamp(1, 16);
        self.max_retries = self.max_retries.min(50);
        self.remove_finished_days = self.remove_finished_days.min(3650);
        // 0 would be no limit at all.
        self.slow_limit_kib = self.slow_limit_kib.max(1);
        self.slow_from = self.slow_from.min(24 * 60 - 1);
        self.slow_to = self.slow_to.min(24 * 60 - 1);
        if jiff::tz::TimeZone::get(&self.time_zone).is_err() {
            self.time_zone = Self::default().time_zone;
        }
        self.cloudflare_solver = self.cloudflare_solver.trim().to_string();
        self.script_timeout_secs = self.script_timeout_secs.clamp(1, 86_400);
        self
    }

    pub fn script_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.script_timeout_secs.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_bad_setting_keeps_the_others() {
        let s =
            Settings::parse(r#"{"maxParallel": 7, "maxRetries": "many", "autoExtract": false}"#);
        assert_eq!(
            (s.max_parallel, s.max_retries, s.auto_extract),
            (7, Settings::default().max_retries, false)
        );
        assert_eq!(Settings::parse("not json").max_parallel, 3);
    }
}
