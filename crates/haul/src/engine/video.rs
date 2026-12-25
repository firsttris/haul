//! Downloads from video sites through yt-dlp, beside the usual path of `worker.rs`: a link no
//! hoster plugin takes is shown to yt-dlp once; when one of its sites knows the link, yt-dlp
//! downloads it as a child process, and Haul shows its progress and moves the finished file.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

use super::room::DISK_FULL_SECS;
use super::worker::{cancellable, finish_file, Failure};
use super::{Engine, Progress};
use crate::cloudflare::{only_sites, site_of};
use crate::db::{self, Download, KIND_FILE, KIND_VIDEO};
use crate::events::Topic;
use crate::proxy::ProxyProfile;
use crate::util;
use crate::ytdlp::args::{self, Line, Tally};
use crate::ytdlp::{is_offline, Detected};

/// How long yt-dlp gets to stop after SIGTERM before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// Links shown to yt-dlp in one start.
const SORT_AT_ONCE: usize = 100;
/// How long a site that answered "too many requests" is left alone.
const TOO_MANY_WAIT: u64 = 15 * 60;

/// Whether yt-dlp fetches `d`. A link without a hoster plugin is shown to yt-dlp the first time
/// and the answer stored; with yt-dlp missing it stays undecided and goes the usual way.
pub(super) async fn is_video(
    engine: &Engine,
    d: &Download,
    proxy: Option<&ProxyProfile>,
    cancel: &CancellationToken,
) -> Result<bool, Failure> {
    if engine.plugins.find_for(&d.url).is_some() {
        return Ok(false);
    }
    // yt-dlp is a process of its own and does not go through proxy profiles (yet): it must not
    // fetch a link of a package that is meant to leave through a proxy.
    if let Some(proxy) = proxy {
        return match d.kind.as_deref() {
            Some(KIND_VIDEO) => Err(Failure::Fail(crate::msg!(
                "server_proxy_video",
                proxy = proxy.name
            ))),
            _ => Ok(false),
        };
    }
    match d.kind.as_deref() {
        Some(KIND_VIDEO) => return Ok(true),
        Some(_) => return Ok(false),
        None => cancellable(cancel, sort_out(engine, d.package_id)).await??,
    }
    let now = db::get_download(&engine.db, d.id).await?;
    if now.is_some_and(|d| d.kind.as_deref() == Some(KIND_FILE)) {
        return Ok(false);
    }
    let Some(found) = cancellable(cancel, engine.ytdlp.probe(&d.url)).await? else {
        return Ok(false);
    };
    record(engine, d, &found).await?;
    match found {
        Detected::NotVideo => Ok(false),
        Detected::Video { .. } => Ok(true),
        Detected::Playlist => Err(Failure::Fail(crate::msg!("server_video_playlist"))),
        Detected::Failed { message, offline } if offline => Err(Failure::Offline(message)),
        Detected::Failed { message, .. } => Err(Failure::Retry(message)),
    }
}

/// Finds the plain files among a package's undecided links with one start of yt-dlp, which takes
/// over a second each time. What is left, videos most likely, is probed link by link.
pub(super) async fn sort_out(engine: &Engine, package_id: i64) -> anyhow::Result<()> {
    // The package's other downloads wait here for the answer instead of asking themselves.
    let mut sorted = engine.ytdlp.sorted.lock().await;
    let undecided: Vec<Download> = db::package_downloads(&engine.db, package_id)
        .await?
        .into_iter()
        .filter(|d| d.kind.is_none() && d.status != db::status::CRAWLING)
        .filter(|d| !sorted.contains(&d.id) && engine.plugins.find_for(&d.url).is_none())
        .collect();
    if undecided.len() < 2 {
        return Ok(());
    }
    for some in undecided.chunks(SORT_AT_ONCE) {
        let urls: Vec<&str> = some.iter().map(|d| d.url.as_str()).collect();
        let files = engine.ytdlp.no_videos(&urls).await;
        for d in some.iter().filter(|d| files.contains(&d.url)) {
            record(engine, d, &Detected::NotVideo).await?;
        }
        sorted.extend(some.iter().map(|d| d.id));
    }
    Ok(())
}

/// The online check of a link without a hoster plugin: `false` when yt-dlp does not take it
/// (or is missing), so the usual check runs.
pub(super) async fn check(engine: &Engine, d: &Download) -> anyhow::Result<bool> {
    let Some(found) = engine.ytdlp.probe(&d.url).await else {
        return Ok(false);
    };
    record(engine, d, &found).await?;
    let (online, error) = match &found {
        Detected::NotVideo => return Ok(false),
        Detected::Video { .. } => ("online", None),
        Detected::Playlist => ("unknown", Some(crate::msg!("server_video_playlist"))),
        Detected::Failed { message, offline } => (
            if *offline { "offline" } else { "unknown" },
            Some(message.clone()),
        ),
    };
    sqlx::query(
        "UPDATE downloads SET online = ?,
         error = CASE WHEN status IN ('collected','queued') THEN ? ELSE error END WHERE id = ?",
    )
    .bind(online)
    .bind(error)
    .bind(d.id)
    .execute(&engine.db)
    .await?;
    Ok(true)
}

/// Stores what yt-dlp found: the kind, and a video's title and size. A package that holds only
/// this link and still has the name taken from its address is named after the video.
async fn record(engine: &Engine, d: &Download, found: &Detected) -> anyhow::Result<()> {
    let kind = if *found == Detected::NotVideo {
        KIND_FILE
    } else {
        KIND_VIDEO
    };
    let (title, size) = match found {
        Detected::Video { title, size } => (title.as_deref().map(util::sanitize_filename), *size),
        _ => (None, None),
    };
    sqlx::query(
        "UPDATE downloads SET kind = ?, name = COALESCE(?, name), size = COALESCE(?, size) WHERE id = ?",
    )
    .bind(kind)
    .bind(&title)
    .bind(size)
    .bind(d.id)
    .execute(&engine.db)
    .await?;
    if let Some(title) = title.filter(|t| !t.is_empty()) {
        let guessed = super::guess_package_name(std::slice::from_ref(&d.name));
        sqlx::query(
            "UPDATE packages SET name = ?, target_dir = CASE WHEN target_dir = ? THEN ? ELSE target_dir END
             WHERE id = ? AND name = ?
             AND (SELECT COUNT(*) FROM downloads WHERE package_id = packages.id) = 1",
        )
        .bind(&title)
        .bind(util::sanitize_filename(&guessed))
        .bind(&title)
        .bind(d.package_id)
        .bind(&guessed)
        .execute(&engine.db)
        .await?;
    }
    engine.events.changed(Topic::Downloads);
    Ok(())
}

/// Where yt-dlp writes a download, its pieces included, until it is finished.
pub(super) fn work_dir(engine: &Engine, id: i64) -> PathBuf {
    engine.cfg.tmp_dir.join(format!("{id}.video"))
}

/// Downloads a video with yt-dlp and moves it into the package folder.
pub(super) async fn run(
    engine: &Arc<Engine>,
    d: &Download,
    cancel: &CancellationToken,
    progress: &Arc<Progress>,
) -> Result<(), Failure> {
    // Read again: `is_video` may just have named the package (and its folder) after the video.
    let pkg = db::get_package(&engine.db, d.package_id)
        .await?
        .ok_or(Failure::Cancelled)?;
    let program = engine
        .ytdlp
        .program()
        .await
        .ok_or_else(|| Failure::Fail(crate::msg!("server_ytdlp_missing")))?;
    let dir = work_dir(engine, d.id);
    tokio::fs::create_dir_all(&dir).await?;
    let marked = sqlx::query("UPDATE downloads SET status = ? WHERE id = ? AND status = ?")
        .bind(db::status::DOWNLOADING)
        .bind(d.id)
        .bind(db::status::RESOLVING)
        .execute(&engine.db)
        .await?;
    if marked.rows_affected() == 0 {
        return Err(Failure::Cancelled);
    }
    progress
        .done
        .store(d.bytes_done.max(0) as u64, Ordering::Relaxed);
    engine.events.changed(Topic::Downloads);
    let s = engine.settings();
    let options = args::Options {
        quality: s.video_quality,
        sponsorblock: s.video_sponsorblock,
        ffmpeg: crate::ytdlp::ffmpeg(),
        limit_kib: engine.speed_now().1,
    };
    let mut cmd = Command::new(&program.path);
    cmd.args(args::download_args(&options, &dir, &d.url))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // A group of its own, so stopping it reaches ffmpeg and yt-dlp's own child processes.
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd
        .spawn()
        .map_err(|e| Failure::Fail(crate::msg!("server_ytdlp_startFailed", detail = e)))?;
    tracing::info!(id = d.id, url = %site_of(&d.url), "yt-dlp started");
    let errors = tokio::spawn(last_lines(child.stderr.take().expect("piped")));
    let stdout = child.stdout.take().expect("piped");
    let file = tokio::select! {
        file = follow(stdout, progress) => file,
        _ = cancel.cancelled() => {
            stop(&mut child).await;
            save_progress(engine, d.id, progress).await;
            return Err(Failure::Cancelled);
        }
    };
    let exit = child.wait().await?;
    let errors = errors.await.unwrap_or_default();
    save_progress(engine, d.id, progress).await;
    match file {
        Some(file) if exit.success() => {
            let name = file
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| d.name.clone());
            // On the disk before the download counts as finished, as far as the file system can.
            let written = tokio::fs::File::open(&file).await?;
            let _ = written.sync_all().await;
            let size = written.metadata().await?.len();
            finish_file(engine, d, pkg, &file, name, size, cancel).await
        }
        _ => Err(failure(&errors)),
    }
}

/// Reads yt-dlp's output until it ends: progress into `progress`; returns the finished file.
async fn follow(out: impl AsyncRead + Unpin, progress: &Progress) -> Option<PathBuf> {
    let mut lines = BufReader::new(out).lines();
    let mut tally = Tally::default();
    let mut file = None;
    while let Ok(Some(line)) = lines.next_line().await {
        match args::parse_line(&line) {
            Line::Progress(done, total) => {
                let (done, total) = tally.add(done, total);
                progress.done.store(done, Ordering::Relaxed);
                progress
                    .size
                    .store(total.map_or(-1, |t| t as i64), Ordering::Relaxed);
            }
            Line::File(path) => file = Some(path),
            Line::Other => {}
        }
    }
    file
}

/// The last lines yt-dlp wrote to stderr, for the error message.
async fn last_lines(err: impl AsyncRead + Unpin) -> Vec<String> {
    let mut lines = BufReader::new(err).lines();
    let mut last = std::collections::VecDeque::new();
    while let Ok(Some(line)) = lines.next_line().await {
        if last.len() == 20 {
            last.pop_front();
        }
        last.push_back(line);
    }
    last.into()
}

/// What a failed yt-dlp run means for the download.
pub(super) fn failure(stderr: &[String]) -> Failure {
    let line = stderr
        .iter()
        .rev()
        .find(|l| l.starts_with("ERROR:"))
        .or_else(|| stderr.iter().rev().find(|l| !l.trim().is_empty()))
        .map(|l| l.trim_start_matches("ERROR:").trim().to_string());
    let Some(line) = line else {
        return Failure::Retry(crate::msg!("server_video_noFile"));
    };
    if line.contains("No space left on device") {
        return Failure::Wait(crate::msg!("server_download_diskFull"), DISK_FULL_SECS);
    }
    let message = crate::msg!("server_video_failed", detail = only_sites(&line, ""));
    if is_offline(&line) {
        Failure::Offline(message)
    } else if line.contains("HTTP Error 429") || line.contains("Too Many Requests") {
        Failure::Wait(message, TOO_MANY_WAIT)
    } else {
        Failure::Retry(message)
    }
}

/// Stops yt-dlp and everything it started: SIGTERM to its group, SIGKILL after a grace period.
/// Its pieces stay, so the next start continues where it stopped.
async fn stop(child: &mut Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        let group = -(pid as i32);
        // SAFETY: signals a process group this function's caller started; no memory involved.
        unsafe { libc::kill(group, libc::SIGTERM) };
        let _ = tokio::time::timeout(STOP_GRACE, child.wait()).await;
        // Whatever of the group is still there, ffmpeg included.
        // SAFETY: as above.
        unsafe { libc::kill(group, libc::SIGKILL) };
    }
    let _ = child.kill().await;
}

async fn save_progress(engine: &Engine, id: i64, progress: &Progress) {
    let done = progress.done.load(Ordering::Relaxed) as i64;
    let _ = sqlx::query("UPDATE downloads SET bytes_done = ? WHERE id = ?")
        .bind(done)
        .bind(id)
        .execute(&engine.db)
        .await;
}

/// Removes what yt-dlp left of a deleted download.
pub(super) async fn remove_work(engine: &Engine, id: i64) {
    let _ = tokio::fs::remove_dir_all(work_dir(engine, id)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn errors_map_to_failures() {
        let f = failure(&lines(&[
            "[youtube] x: Downloading",
            "ERROR: [youtube] x: Video unavailable",
        ]));
        assert!(matches!(f, Failure::Offline(m) if m.contains("Video unavailable")));
        let f = failure(&lines(&[
            "ERROR: Unable to download https://v.test/x?token=S3cret: HTTP Error 403",
        ]));
        assert!(
            matches!(&f, Failure::Retry(m) if m.contains("https://v.test HTTP Error 403") && !m.contains("S3cret")),
            "{f:?}"
        );
        let f = failure(&lines(&[
            "ERROR: unable to download video data: HTTP Error 429: Too Many Requests",
        ]));
        assert!(matches!(f, Failure::Wait(_, TOO_MANY_WAIT)));
        let f = failure(&lines(&[
            "ERROR: Sign in to confirm you're not a bot",
            "WARNING: later",
        ]));
        assert!(matches!(f, Failure::Retry(m) if m.contains("Sign in")));
        let f = failure(&lines(&[
            "ERROR: unable to write data: [Errno 28] No space left on device",
        ]));
        assert!(matches!(f, Failure::Wait(m, _) if m.contains("server_download_diskFull")));
        assert!(matches!(failure(&[]), Failure::Retry(m) if m.contains("server_video_noFile")));
    }
}
