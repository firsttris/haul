//! Whether yt-dlp takes a link, and what it finds there.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;

use super::{failure, run, NO_GENERIC};

/// How long looking at a link may take: YouTube solves a JavaScript challenge first.
const PROBE_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq)]
pub enum Detected {
    /// None of yt-dlp's sites takes the link: a file, or a page for a hoster.
    NotVideo,
    Video {
        title: Option<String>,
        /// Exact or estimated size of the chosen formats.
        size: Option<i64>,
    },
    /// A playlist or channel; not supported yet.
    Playlist,
    /// A video site's link that yt-dlp could not open.
    Failed { message: String, offline: bool },
}

#[derive(Deserialize)]
struct Info {
    #[serde(rename = "_type")]
    kind: Option<String>,
    title: Option<String>,
    filesize: Option<f64>,
    filesize_approx: Option<f64>,
}

/// `yt-dlp -J` without its catch-all extractor: a link no site extractor knows fails at once,
/// without a request. `None`: yt-dlp did not run (it could not start, or failed without one of
/// its `ERROR:` lines), which says nothing about the link.
pub(super) async fn probe(program: &Path, url: &str) -> Option<Detected> {
    let args = [
        "--no-config",
        "-J",
        "--flat-playlist",
        "--no-playlist",
        "--no-warnings",
        "--ies",
        NO_GENERIC,
        "--",
        url,
    ];
    let out = match run(program, &args, PROBE_TIMEOUT).await {
        Ok(out) => out,
        Err(message) if message.contains("server_ytdlp_startFailed") => {
            tracing::warn!("yt-dlp did not start: {}", crate::i18n::plain(&message));
            return None;
        }
        // A timeout: only a site extractor takes that long.
        Err(message) => {
            return Some(Detected::Failed {
                message,
                offline: false,
            })
        }
    };
    if !out.status.success() {
        let message = failure(&out);
        if !String::from_utf8_lossy(&out.stderr)
            .lines()
            .any(|l| l.starts_with("ERROR:"))
        {
            tracing::warn!("yt-dlp did not run: {message}");
            return None;
        }
        if message.starts_with("No suitable extractor") || message.starts_with("Unsupported URL") {
            return Some(Detected::NotVideo);
        }
        return Some(Detected::Failed {
            offline: is_offline(&message),
            message: crate::msg!("server_video_failed", detail = message),
        });
    }
    Some(match serde_json::from_slice::<Info>(&out.stdout) {
        Ok(info) if matches!(info.kind.as_deref(), Some("playlist" | "multi_video")) => {
            Detected::Playlist
        }
        Ok(info) => Detected::Video {
            title: info.title,
            size: info.filesize.or(info.filesize_approx).map(|s| s as i64),
        },
        Err(e) => Detected::Failed {
            message: crate::msg!("server_video_failed", detail = e),
            offline: false,
        },
    })
}

/// Asks for many links at once which ones no site takes. A site's own links would be opened one
/// after the other, so yt-dlp gets a proxy that does not exist: they fail at once and without a
/// request, and only the answer that needs none counts.
pub(super) async fn no_videos(program: &Path, urls: &[&str]) -> HashSet<String> {
    let mut args = vec![
        "--no-config",
        "-J",
        "-i",
        "--flat-playlist",
        "--no-playlist",
        "--no-warnings",
        "--proxy",
        "http://127.0.0.1:9",
        "--retries",
        "0",
        "--extractor-retries",
        "0",
        "--ies",
        NO_GENERIC,
        "--",
    ];
    args.extend(urls);
    let Ok(out) = run(program, &args, PROBE_TIMEOUT).await else {
        return HashSet::new();
    };
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .filter_map(|l| l.strip_prefix("ERROR: No suitable extractor found for URL "))
        .map(str::to_string)
        .collect()
}

/// yt-dlp's errors for a video that is gone or not open to Haul, as opposed to one that may
/// work on the next try.
pub fn is_offline(message: &str) -> bool {
    const GONE: [&str; 8] = [
        "Video unavailable",
        "Private video",
        "This video is private",
        "has been removed",
        "This video does not exist",
        "HTTP Error 404",
        "HTTP Error 410",
        "account associated with this video has been terminated",
    ];
    GONE.iter().any(|g| message.contains(g))
}
