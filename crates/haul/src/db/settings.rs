use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::{get_setting, set_setting, Db};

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
    /// Archives extracted at a time over all packages, 1 or 2: more only compete for the disk.
    pub extract_at_once: u32,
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
    /// Restart hoster-limited direct downloads when the external IP address changes
    /// (`engine/ip_watch.rs`).
    pub restart_on_ip_change: bool,
    /// Which IP address family to probe for external IP changes: ipv4, ipv6, or both.
    pub ip_change_family: IpCheckFamily,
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

/// Which IP address family `engine/ip_watch.rs` probes for external IP changes.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum IpCheckFamily {
    #[default]
    Ipv4,
    Ipv6,
    Both,
}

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
            extract_at_once: 1,
            delete_archives: false,
            remove_archive_downloads: false,
            remove_finished_days: 0,
            ask_archive_password: true,
            restart_on_ip_change: false,
            ip_change_family: IpCheckFamily::default(),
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
            Some(json) => Self::parse(&json).clamp(),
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
        self.extract_at_once = self.extract_at_once.clamp(1, 2);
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
