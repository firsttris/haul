//! The event a script gets: JSON on stdin and the same as `HAUL_*` variables.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize};

use super::{Event, PAYLOAD_VERSION};
use crate::captcha::Waiting;
use crate::db;
use crate::util::now_ms;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageInfo {
    pub id: i64,
    pub name: String,
    /// The package's folder, absolute.
    pub folder: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileInfo {
    pub id: i64,
    pub name: String,
    /// Where the file is (or would have been), absolute.
    pub path: String,
    pub size: Option<i64>,
    /// The id of the hoster plugin, none for a plain link.
    pub hoster: Option<String>,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptchaInfo {
    /// `recaptcha`, `hcaptcha`, `turnstile`, `image` or `grid`.
    pub kind: String,
    /// The site that asks.
    pub host: String,
    /// The id of the hoster plugin.
    pub hoster: String,
    /// Until when Haul waits for the answer: UTC, ISO 8601.
    pub expires: String,
}

/// Not spelled out in `Payload`: serde would want to borrow it from the JSON.
type EventName = &'static str;

/// An event as a script gets it. Neither passwords nor account data are part of it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Payload {
    pub version: u32,
    #[serde(deserialize_with = "known_event")]
    pub event: EventName,
    /// UTC, ISO 8601.
    pub time: String,
    /// Not for `queue.*`, which belong to no package, nor for a captcha of a login.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<PackageInfo>,
    /// The file of a `download.*` event, and of a captcha while its link is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<FileInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub captcha: Option<CaptchaInfo>,
    /// The id of the hoster plugin, for `hoster.limit`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hoster: Option<String>,
    /// Why it failed, for the failure events and `hoster.limit`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The same as a message, which can be shown in a language (`notify`).
    #[serde(skip)]
    pub message: Option<String>,
    /// Set for a run started with the Test button.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub test: bool,
    /// Where the script runs: the done folder.
    #[serde(skip)]
    pub cwd: PathBuf,
}

fn known_event<'de, D: Deserializer<'de>>(d: D) -> Result<&'static str, D::Error> {
    let name = String::deserialize(d)?;
    let event = Event::parse(&name).map(Event::name);
    event.ok_or_else(|| serde::de::Error::custom(name))
}

impl Payload {
    fn new(event: Event, package: Option<PackageInfo>, cwd: PathBuf) -> Self {
        Self {
            version: PAYLOAD_VERSION,
            event: event.name(),
            time: iso_time(now_ms()),
            package,
            file: None,
            captcha: None,
            hoster: None,
            error: None,
            message: None,
            test: false,
            cwd,
        }
    }

    /// An event of a package, in its `folder`; the script runs in the `done` folder.
    pub fn package(
        event: Event,
        package: &db::Package,
        folder: &Path,
        done: &Path,
        error: Option<&str>,
    ) -> Self {
        let info = PackageInfo {
            id: package.id,
            name: package.name.clone(),
            folder: folder.display().to_string(),
        };
        let mut p = Self::new(event, Some(info), done.to_path_buf());
        p.error = error.map(crate::i18n::plain);
        p.message = error.map(str::to_string);
        p
    }

    pub fn hoster_limit(
        package: &db::Package,
        folder: &Path,
        done: &Path,
        hoster: &str,
        error: &str,
    ) -> Self {
        let info = PackageInfo {
            id: package.id,
            name: package.name.clone(),
            folder: folder.display().to_string(),
        };
        let mut p = Self::new(Event::HosterLimit, Some(info), done.to_path_buf());
        p.hoster = Some(hoster.to_string());
        p.error = Some(crate::i18n::plain(error));
        p
    }

    /// `queue.started` and `queue.finished`: no package, no file.
    pub fn queue(event: Event, done: &Path) -> Self {
        Self::new(event, None, done.to_path_buf())
    }

    /// An event of one file; `path` is where it is or would have gone.
    pub fn file(
        event: Event,
        package: &db::Package,
        folder: &Path,
        done: &Path,
        download: &db::Download,
        path: &Path,
        error: Option<&str>,
    ) -> Self {
        let mut p = Self::package(event, package, folder, done, error);
        p.file = Some(FileInfo {
            id: download.id,
            name: path.file_name().map_or_else(
                || download.name.clone(),
                |n| n.to_string_lossy().to_string(),
            ),
            path: path.display().to_string(),
            size: download.size,
            hoster: download.plugin_id.clone(),
            url: download.url.clone(),
        });
        p
    }

    /// `captcha.waiting`: `base` is the event of the file it is for, if one is known.
    pub fn captcha(base: Option<Self>, waiting: &Waiting, done: &Path) -> Self {
        let mut p =
            base.unwrap_or_else(|| Self::new(Event::CaptchaWaiting, None, done.to_path_buf()));
        p.captcha = Some(CaptchaInfo {
            kind: waiting.kind.clone(),
            host: waiting.host.clone(),
            hoster: waiting.plugin_id.clone(),
            expires: iso_time(waiting.expires_at),
        });
        p
    }

    /// What the Test button sends: made up, flagged as a test, run in the done folder.
    pub fn sample(event: Event, done: &Path) -> Self {
        if matches!(event, Event::QueueStarted | Event::QueueFinished) {
            let mut p = Self::queue(event, done);
            p.test = true;
            return p;
        }
        let folder = done.join("Sample package");
        let info = PackageInfo {
            id: 0,
            name: "Sample package".into(),
            folder: folder.display().to_string(),
        };
        let mut p = Self::new(event, Some(info), done.to_path_buf());
        p.test = true;
        if matches!(
            event,
            Event::DownloadStarted
                | Event::DownloadFinished
                | Event::DownloadFailed
                | Event::CaptchaWaiting
        ) {
            p.file = Some(FileInfo {
                id: 0,
                name: "sample.bin".into(),
                path: folder.join("sample.bin").display().to_string(),
                size: Some(1_048_576),
                hoster: Some("example".into()),
                url: "https://example.com/sample.bin".into(),
            });
        }
        if event == Event::CaptchaWaiting {
            p.captcha = Some(CaptchaInfo {
                kind: "turnstile".into(),
                host: "example.com".into(),
                hoster: "example".into(),
                expires: iso_time(now_ms() + crate::captcha::TIMEOUT.as_millis() as i64),
            });
        }
        if matches!(event, Event::DownloadFailed | Event::ExtractFailed) {
            p.error = Some("Sample error".into());
        }
        if event == Event::HosterLimit {
            p.hoster = Some("example".into());
            p.error = Some("Sample hoster limit error".into());
        }
        p
    }

    pub fn json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// The same for scripts that do not want to parse JSON.
    pub(super) fn env(&self) -> Vec<(&'static str, String)> {
        let mut env = vec![
            ("HAUL_VERSION", self.version.to_string()),
            ("HAUL_EVENT", self.event.to_string()),
            ("HAUL_TIME", self.time.clone()),
        ];
        if let Some(p) = &self.package {
            env.push(("HAUL_PACKAGE_ID", p.id.to_string()));
            env.push(("HAUL_PACKAGE_NAME", p.name.clone()));
            env.push(("HAUL_PACKAGE_FOLDER", p.folder.clone()));
            // The file for a file event, else the package's folder.
            env.push(("HAUL_PATH", p.folder.clone()));
        }
        if let Some(f) = &self.file {
            env.push(("HAUL_PATH", f.path.clone()));
            env.push(("HAUL_FILE_ID", f.id.to_string()));
            env.push(("HAUL_FILE_NAME", f.name.clone()));
            env.push((
                "HAUL_FILE_SIZE",
                f.size.map(|s| s.to_string()).unwrap_or_default(),
            ));
            env.push(("HAUL_HOSTER", f.hoster.clone().unwrap_or_default()));
            env.push(("HAUL_URL", f.url.clone()));
        }
        if let Some(c) = &self.captcha {
            env.push(("HAUL_HOSTER", c.hoster.clone()));
            env.push(("HAUL_CAPTCHA_KIND", c.kind.clone()));
            env.push(("HAUL_CAPTCHA_HOST", c.host.clone()));
            env.push(("HAUL_CAPTCHA_EXPIRES", c.expires.clone()));
        }
        if let Some(h) = &self.hoster {
            env.push(("HAUL_HOSTER", h.clone()));
        }
        if let Some(e) = &self.error {
            env.push(("HAUL_ERROR", e.clone()));
        }
        env
    }
}

pub(super) fn iso_time(ms: i64) -> String {
    let t = time::OffsetDateTime::from_unix_timestamp(ms / 1000)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}
