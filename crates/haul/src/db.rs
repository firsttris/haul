use std::path::Path;
mod mirror;

use std::str::FromStr;

use anyhow::Result;
use serde::Serialize;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{FromRow, SqlitePool};

pub use mirror::Mirror;
mod priority;
pub use priority::{accounts_by_priority, set_account_priority};
mod settings;
pub use settings::{IpCheckFamily, Settings, ARCHIVE_PASSWORDS};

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

/// Active free transfer that a queued download is waiting on.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitingOn {
    pub download_id: i64,
    pub hoster: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<i64>,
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
    /// Given by the user, without the ending (`engine/rename.rs`).
    #[serde(skip)]
    pub custom_name: Option<String>,
    /// The hoster's name of a finished file that the user renamed.
    #[serde(skip)]
    pub original_name: Option<String>,
    /// What the file will be called, if the user renamed it.
    #[sqlx(skip)]
    pub new_name: Option<String>,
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
    /// Active free download of the same hoster that keeps this queued download waiting.
    #[sqlx(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_on: Option<WaitingOn>,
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

#[cfg(test)]
mod tests;
