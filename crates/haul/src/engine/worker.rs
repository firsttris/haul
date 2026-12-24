//! One download from start to finish: resolve via plugin, probe, split into range segments,
//! stream the bytes into `<tmp>/<id>.part`, persist progress and move the file when done.

use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use futures::StreamExt;
use reqwest::header::{
    HeaderMap, HeaderName, HeaderValue, ACCEPT_ENCODING, CONTENT_DISPOSITION, CONTENT_RANGE,
    CONTENT_TYPE, COOKIE, RANGE, USER_AGENT,
};
use reqwest::{Client, RequestBuilder, Response, StatusCode};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::room::DISK_FULL_SECS;
use super::{Engine, Progress, PHASE_DOWNLOAD, PHASE_HASHING, PHASE_HASH_WAIT};
use crate::db::{self, status, Download, Segment};
use crate::events::Topic;
use crate::plugins::{ErrorKind, PluginError};
use crate::scripts::Event;
use crate::util::{self, now_ms};

const MIN_SEGMENT: u64 = 4 * 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const FLUSH_BYTES: u64 = 8 * 1024 * 1024;
const SEGMENT_RETRIES: u32 = 3;
/// How long a download waits for a server that is busy with another one of Haul's.
const SERVER_BUSY_SECS: u64 = 15;

#[derive(Debug)]
pub enum Failure {
    /// Stopped by pause, delete or shutdown. Whoever cancelled owns the status.
    Cancelled,
    /// Transient; the download goes back to the queue with backoff.
    Retry(String),
    /// The server refused the connection (429/503): `Wait` while it serves another download,
    /// else `Retry`.
    Busy(String),
    /// The hoster said when to try again (e.g. a free download limit): queued until then,
    /// without using up an attempt.
    Wait(String, u64),
    /// Like `Wait`, for every download from this hoster (JD: ERROR_IP_BLOCKED).
    HosterWait(String, u64),
    /// Permanent; needs the user.
    Fail(String),
    Offline(String),
}

impl From<std::io::Error> for Failure {
    fn from(e: std::io::Error) -> Self {
        // Although there was room (`Engine::room_for`): wait, that is no failed attempt.
        if e.kind() == std::io::ErrorKind::StorageFull {
            return Failure::Wait(crate::msg!("server_download_diskFull"), DISK_FULL_SECS);
        }
        Failure::Retry(crate::msg!("server_download_fileError", error = e))
    }
}

impl From<anyhow::Error> for Failure {
    fn from(e: anyhow::Error) -> Self {
        Failure::Retry(format!("{e:#}"))
    }
}

impl From<sqlx::Error> for Failure {
    fn from(e: sqlx::Error) -> Self {
        Failure::Retry(crate::msg!("server_download_databaseError", error = e))
    }
}

impl From<PluginError> for Failure {
    fn from(e: PluginError) -> Self {
        match e.kind {
            ErrorKind::Offline => Failure::Offline(e.message),
            ErrorKind::Temporary if e.wait_secs.is_some() && e.hoster_wide => {
                Failure::HosterWait(e.message, e.wait_secs.unwrap_or_default())
            }
            ErrorKind::Temporary if e.wait_secs.is_some() => {
                Failure::Wait(e.message, e.wait_secs.unwrap_or_default())
            }
            ErrorKind::Temporary | ErrorKind::Account => Failure::Retry(e.message),
            ErrorKind::Fatal => Failure::Fail(e.message),
        }
    }
}

fn http_failure(code: StatusCode) -> Failure {
    match code.as_u16() {
        404 | 410 => Failure::Offline(crate::msg!(
            "server_download_offline",
            status = code.as_u16()
        )),
        403 => Failure::Retry(crate::msg!("server_download_forbidden")),
        429 | 503 => Failure::Busy(crate::msg!("server_download_busy", status = code.as_u16())),
        _ => Failure::Retry(format!("HTTP {}", code.as_u16())),
    }
}

/// `proxy`: the name of the profile the request went through. A proxy that cannot be reached
/// is no failure of the download: it waits and tries again, on the same profile.
fn net_failure(e: reqwest::Error, proxy: Option<&str>) -> Failure {
    match proxy {
        Some(proxy) if crate::proxy::is_down(&e) => Failure::Wait(
            crate::msg!("server_proxy_unreachable", proxy = proxy),
            crate::plugins::PROXY_RETRY_SECS,
        ),
        _ => Failure::Retry(crate::msg!("server_download_networkError", error = e)),
    }
}

/// Where the bytes come from, after the plugin resolved the link.
struct Source {
    client: Client,
    /// Name of the proxy profile the client goes through.
    proxy: Option<String>,
    url: String,
    headers: HeaderMap,
    /// The plugin said the server refuses Range requests: none is sent.
    no_ranges: bool,
}

impl Source {
    fn get(&self, from: u64, to_exclusive: Option<u64>) -> RequestBuilder {
        let req = self
            .client
            .get(&self.url)
            .headers(self.headers.clone())
            // Keep bytes as-is: transparent decompression would break ranges and sizes.
            .header(ACCEPT_ENCODING, "identity");
        if self.no_ranges {
            return req;
        }
        let range = match to_exclusive {
            Some(end) => format!("bytes={from}-{}", end - 1),
            None => format!("bytes={from}-"),
        };
        req.header(RANGE, range)
    }
}

struct Seg {
    idx: i64,
    start: u64,
    /// Exclusive; `None` when the size is unknown.
    end: Option<u64>,
    /// Bytes written (live, for the UI).
    done: AtomicU64,
    /// Bytes flushed to the OS; this is what gets persisted for resume.
    safe: AtomicU64,
}

pub struct Probe {
    pub name: Option<String>,
    pub size: Option<i64>,
    pub ranges: bool,
}

fn probe_from(resp: &Response) -> Probe {
    let ranges = resp.status() == StatusCode::PARTIAL_CONTENT;
    let size = if ranges {
        resp.headers()
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit('/').next())
            .and_then(|v| v.trim().parse::<i64>().ok())
    } else {
        resp.content_length().map(|l| l as i64)
    };
    let name = resp
        .headers()
        .get(CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(util::filename_from_disposition);
    Probe { name, size, ranges }
}

/// Cheap HEAD-like probe for the online check: asks for one byte.
pub async fn probe_direct(client: &Client, url: &str) -> Result<Probe> {
    let resp = client
        .get(url)
        .header(ACCEPT_ENCODING, "identity")
        .header(RANGE, "bytes=0-0")
        .timeout(Duration::from_secs(30))
        .send()
        .await?;
    if !resp.status().is_success() {
        anyhow::bail!("HTTP {}", resp.status().as_u16());
    }
    let mut p = probe_from(&resp);
    if p.name.is_none() {
        p.name = util::filename_from_url(resp.url().as_str());
    }
    Ok(p)
}

/// What is read of a web page in place of a file: enough for its text and the debug log.
const PAGE_LIMIT: usize = 64 << 10;

/// The first [`PAGE_LIMIT`] bytes of a response, as text.
async fn page_start(resp: Response) -> String {
    let mut stream = resp.bytes_stream();
    let mut buf = Vec::new();
    while let Some(Ok(chunk)) = stream.next().await {
        buf.extend_from_slice(&chunk);
        if buf.len() >= PAGE_LIMIT {
            buf.truncate(PAGE_LIMIT);
            break;
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

pub async fn run(
    engine: &Arc<Engine>,
    id: i64,
    cancel: &CancellationToken,
    progress: &Arc<Progress>,
) {
    let outcome = execute(engine, id, cancel, progress).await;
    let result = match outcome {
        Ok(()) | Err(Failure::Cancelled) => Ok(()),
        Err(f) => record_failure(engine, id, f).await,
    };
    if let Err(e) = result {
        tracing::error!(id, "failed to record download state: {e:#}");
    }
}

/// Turns `Busy` into what it means for `d`: its turn comes once the server is done with another
/// download of Haul's, however long that takes. With none loading there, the attempts count.
async fn settle_busy(engine: &Engine, d: &Download, f: Failure) -> Failure {
    match f {
        Failure::Busy(m) if engine.server_serves_another(d).await.unwrap_or(false) => {
            Failure::Wait(m, SERVER_BUSY_SECS)
        }
        Failure::Busy(m) => Failure::Retry(m),
        f => f,
    }
}

async fn record_failure(engine: &Engine, id: i64, f: Failure) -> Result<()> {
    let Some(d) = db::get_download(&engine.db, id).await? else {
        return Ok(());
    };
    let max = engine.settings().max_retries as i64;
    let running = [status::RESOLVING, status::DOWNLOADING];
    let (new_status, online, retry_at, attempts, msg) = match settle_busy(engine, &d, f).await {
        Failure::Offline(m) => (status::FAILED, "offline", None, d.attempts, m),
        Failure::Fail(m) => (status::FAILED, d.online.as_str(), None, d.attempts, m),
        Failure::Retry(m) if d.attempts + 1 > max => (
            status::FAILED,
            d.online.as_str(),
            None,
            d.attempts + 1,
            format!(
                "{m} {}",
                crate::msg!("server_download_afterAttempts", attempts = d.attempts + 1)
            ),
        ),
        Failure::Retry(m) => {
            let backoff = (10_000i64 << d.attempts.min(6)).min(600_000);
            (
                status::QUEUED,
                d.online.as_str(),
                Some(now_ms() + backoff),
                d.attempts + 1,
                m,
            )
        }
        Failure::Wait(m, secs) => (
            status::QUEUED,
            d.online.as_str(),
            Some(now_ms() + secs as i64 * 1000),
            d.attempts,
            m,
        ),
        Failure::HosterWait(m, secs) => {
            let until = now_ms() + secs as i64 * 1000;
            if let Some(plugin) = &d.plugin_id {
                engine.set_hoster_wait(plugin, until, &m);
            }
            (
                status::QUEUED,
                d.online.as_str(),
                Some(until),
                d.attempts,
                m,
            )
        }
        Failure::Busy(_) | Failure::Cancelled => return Ok(()),
    };
    tracing::warn!(
        id,
        status = new_status,
        "download: {}",
        crate::i18n::plain(&msg)
    );
    let changed = sqlx::query(
        "UPDATE downloads SET status = ?, online = ?, retry_at = ?, attempts = ?, error = ?
         WHERE id = ? AND status IN (?, ?)",
    )
    .bind(new_status)
    .bind(online)
    .bind(retry_at)
    .bind(attempts)
    .bind(&msg)
    .bind(id)
    .bind(running[0])
    .bind(running[1])
    .execute(&engine.db)
    .await?;
    // A retry or a wait is no event; the end of the attempts is.
    if new_status == status::FAILED && changed.rows_affected() > 0 {
        if let Some(pkg) = db::get_package(&engine.db, d.package_id).await? {
            let path = engine.download_dir(&pkg, &d).join(&d.name);
            engine.download_script_event(Event::DownloadFailed, &pkg, &d, &path, Some(&msg));
        }
    }
    Ok(())
}

/// Writes the pages a failed plugin call received to `<tmp>/<id>.plugin-<n>.html`, each with
/// method, status and URL in a comment on top, like the page a direct link gave instead of the
/// file.
pub(super) async fn save_plugin_pages(
    engine: &Engine,
    id: i64,
    pages: &[crate::plugins::host::RecordedPage],
    error: &crate::plugins::PluginError,
) {
    if pages.is_empty() {
        return;
    }
    let _ = tokio::fs::create_dir_all(&engine.cfg.tmp_dir).await;
    let mut files = Vec::new();
    for (n, p) in pages.iter().enumerate() {
        let file = engine
            .cfg
            .tmp_dir
            .join(format!("{id}.plugin-{}.html", n + 1));
        let text = format!("<!-- {} {} {} -->\n{}", p.method, p.status, p.url, p.body);
        if tokio::fs::write(&file, text).await.is_ok() {
            files.push(file.display().to_string());
        }
    }
    tracing::debug!(
        id,
        error = %crate::i18n::plain(&error.message),
        "plugin failed; the hoster's pages it got: {}",
        files.join(", ")
    );
}

pub(super) async fn cancellable<T>(
    cancel: &CancellationToken,
    fut: impl std::future::Future<Output = T>,
) -> Result<T, Failure> {
    tokio::select! {
        _ = cancel.cancelled() => Err(Failure::Cancelled),
        v = fut => Ok(v),
    }
}

#[expect(clippy::too_many_lines, reason = "older than the check, to be split")]
async fn execute(
    engine: &Arc<Engine>,
    id: i64,
    cancel: &CancellationToken,
    progress: &Arc<Progress>,
) -> Result<(), Failure> {
    let d = db::get_download(&engine.db, id)
        .await?
        .ok_or(Failure::Cancelled)?;
    let pkg = db::get_package(&engine.db, d.package_id)
        .await?
        .ok_or(Failure::Cancelled)?;
    if cancellable(cancel, engine.still_no_room(&d, progress)).await?? {
        return Err(Failure::Cancelled);
    }
    let marked =
        sqlx::query("UPDATE downloads SET status = ?, error = NULL WHERE id = ? AND status = ?")
            .bind(status::RESOLVING)
            .bind(id)
            .bind(status::QUEUED)
            .execute(&engine.db)
            .await?;
    if marked.rows_affected() == 0 {
        return Err(Failure::Cancelled);
    }
    engine.started_script_events(&pkg, &d);
    engine.events.changed(Topic::Downloads);

    // The package's route: every request of this download goes through it.
    let proxy = engine
        .package_proxy(d.package_id)
        .await
        .map_err(|e| Failure::Fail(format!("{e:#}")))?;
    let proxy = proxy.as_ref();

    // 0. A video site's link goes to yt-dlp instead.
    if super::video::is_video(engine, &d, proxy, cancel).await? {
        return super::video::run(engine, &d, cancel, progress).await;
    }

    // 1. Resolve the link to a direct URL: through the hoster's plugin or a multihoster.
    let super::resolve::Route {
        resolved,
        client,
        max_conns,
    } = super::resolve::resolve(engine, &d, proxy, &progress.slot, cancel).await?;
    progress.slot.set_turn(false);
    let mut headers = HeaderMap::new();
    for (k, v) in &resolved.headers {
        if let (Ok(k), Ok(v)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            headers.insert(k, v);
        }
    }
    if let Some(c) = resolved
        .cookie_header()
        .and_then(|c| HeaderValue::from_str(&c).ok())
    {
        headers.insert(COOKIE, c);
    }
    // A file server behind the Cloudflare check the solver passed wants its browser identity.
    if let Some(ua) = crate::cloudflare::user_agent_for(&resolved.url)
        .and_then(|ua| HeaderValue::from_str(&ua).ok())
    {
        headers.insert(USER_AGENT, ua);
    }
    let source = Arc::new(Source {
        client,
        proxy: proxy.map(|p| p.name.clone()),
        url: resolved.url.clone(),
        headers,
        no_ranges: resolved.ranges == Some(false),
    });
    let decrypt = match &resolved.decrypt {
        Some(spec) => Some(Arc::new(
            super::crypt::Decrypt::from_spec(spec).map_err(Failure::Fail)?,
        )),
        None => None,
    };

    // 2. Probe: size, range support, file name.
    let resp = cancellable(cancel, source.get(0, None).send())
        .await?
        .map_err(|e| net_failure(e, source.proxy.as_deref()))?;
    if !resp.status().is_success() {
        return Err(http_failure(resp.status()));
    }
    // A hoster that answers the direct link with a web page (error, captcha, login) must not
    // end up as the downloaded file.
    let html = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/html"));
    if html && resp.headers().get(CONTENT_DISPOSITION).is_none() {
        let resp_url = resp.url().to_string();
        // Only the start: the "page" may be the whole file with a wrong type.
        let body = cancellable(cancel, page_start(resp)).await?;
        let text: String = body
            .split('<')
            .filter_map(|t| t.split_once('>').map(|(_, rest)| rest.trim()))
            .filter(|t| !t.is_empty())
            .take(6)
            .collect::<Vec<_>>()
            .join(" ");
        tracing::debug!(id, url = %resp_url, "direct link returned HTML: {body:.2000}");
        // With debug logging the whole page goes to a file, to see what the hoster wants.
        if tracing::enabled!(tracing::Level::DEBUG) {
            let file = engine.cfg.tmp_dir.join(format!("{id}.page.html"));
            if tokio::fs::write(&file, format!("<!-- {resp_url} -->\n{body}"))
                .await
                .is_ok()
            {
                tracing::debug!(id, file = %file.display(), "page saved");
            }
        }
        let text = text.chars().take(160).collect::<String>();
        return Err(Failure::Retry(crate::msg!(
            "server_download_webPage",
            text = text
        )));
    }
    let probe = probe_from(&resp);
    // The name the link was added with is only a placeholder when it is just the last path
    // segment of the link (e.g. the file id of `https://ddownload.com/ry772kx58yfh`).
    let placeholder = util::filename_from_url(&d.url);
    let known_name = (placeholder.as_deref() != Some(d.name.as_str()) || has_extension(&d.name))
        .then(|| d.name.clone());
    let url_name = util::filename_from_url(resp.url().as_str()).filter(|n| has_extension(n));
    let plugin_name = resolved.name.as_deref().map(util::sanitize_filename);
    // An encrypted file's real name is known to the plugin only (mega.nz: in the attributes).
    let server_name = probe.name.clone().filter(|_| decrypt.is_none());
    let name = server_name
        .or(plugin_name)
        .or(url_name)
        .or(known_name)
        .or_else(|| util::filename_from_url(resp.url().as_str()))
        .unwrap_or_else(|| d.name.clone());
    tracing::info!(id, %name, "file name");
    let total = probe
        .size
        .or(resolved.size)
        .filter(|s| *s >= 0)
        .map(|s| s as u64);
    let ranges = probe.ranges && total.is_some();

    // 3. Segments: reuse persisted ones to resume, otherwise plan fresh.
    let path = engine.tmp_path(id);
    tokio::fs::create_dir_all(&engine.cfg.tmp_dir).await?;
    let existing: Vec<Segment> = sqlx::query_as(
        "SELECT idx, start, \"end\", done FROM segments WHERE download_id = ? ORDER BY idx",
    )
    .bind(id)
    .fetch_all(&engine.db)
    .await?;
    let file_len = tokio::fs::metadata(&path).await.map(|m| m.len()).ok();
    let reuse =
        ranges && !existing.is_empty() && d.size.map(|s| s as u64) == total && file_len == total;
    if let Some(size) = total {
        // Known from now on, so the next look for room needs no link.
        sqlx::query("UPDATE downloads SET size = ? WHERE id = ?")
            .bind(size as i64)
            .bind(id)
            .execute(&engine.db)
            .await?;
        cancellable(cancel, engine.room_for(id, progress, size)).await??;
    }
    let segs: Vec<Arc<Seg>> = if reuse {
        existing
            .into_iter()
            .map(|s| {
                Arc::new(Seg {
                    idx: s.idx,
                    start: s.start as u64,
                    end: s.end.map(|e| e as u64),
                    done: AtomicU64::new(s.done as u64),
                    safe: AtomicU64::new(s.done as u64),
                })
            })
            .collect()
    } else {
        let conns = engine
            .settings()
            .connections_per_file
            .min(max_conns.unwrap_or(u32::MAX))
            .max(1) as u64;
        let plan = plan_segments(total, ranges, conns);
        let file = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)
            .await?;
        if let Some(t) = total {
            file.set_len(t).await?;
        }
        let mut tx = engine.db.begin().await?;
        sqlx::query("DELETE FROM segments WHERE download_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        for (i, (start, end)) in plan.iter().enumerate() {
            sqlx::query("INSERT INTO segments(download_id, idx, start, \"end\", done) VALUES(?, ?, ?, ?, 0)")
                .bind(id)
                .bind(i as i64)
                .bind(*start as i64)
                .bind(end.map(|e| e as i64))
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        plan.into_iter()
            .enumerate()
            .map(|(i, (start, end))| {
                Arc::new(Seg {
                    idx: i as i64,
                    start,
                    end,
                    done: AtomicU64::new(0),
                    safe: AtomicU64::new(0),
                })
            })
            .collect()
    };

    let already: u64 = segs.iter().map(|s| s.done.load(Ordering::Relaxed)).sum();
    progress.done.store(already, Ordering::Relaxed);
    progress
        .size
        .store(total.map(|t| t as i64).unwrap_or(-1), Ordering::Relaxed);
    let res = sqlx::query("UPDATE downloads SET status = ?, name = ?, size = ?, bytes_done = ? WHERE id = ? AND status = ?")
        .bind(status::DOWNLOADING)
        .bind(&name)
        .bind(total.map(|t| t as i64))
        .bind(already as i64)
        .bind(id)
        .bind(status::RESOLVING)
        .execute(&engine.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(Failure::Cancelled);
    }
    engine.events.changed(Topic::Downloads);

    // 4. Transfer. Without range support the probe response is the download itself.
    // The probe asked for `bytes=0-`: without range support, or when a fresh download uses a
    // single connection, it already is the whole transfer. Some hosters (ddownload) allow only
    // one connection per file, so a second request would be refused.
    let fresh_single =
        segs.len() == 1 && segs[0].start == 0 && segs[0].done.load(Ordering::Relaxed) == 0;
    let mut first = if !ranges || fresh_single {
        Some(resp)
    } else {
        // Closed before the segments connect: kept open, it would be one connection more than
        // the hoster allows (free servers often allow one).
        drop(resp);
        None
    };
    let seg_cancel = cancel.child_token();
    let mut set = JoinSet::new();
    for seg in &segs {
        if seg
            .end
            .is_some_and(|e| seg.start + seg.done.load(Ordering::Relaxed) >= e)
        {
            continue;
        }
        let ctx = SegCtx {
            engine: engine.clone(),
            source: source.clone(),
            path: path.clone(),
            seg: seg.clone(),
            progress: progress.clone(),
            cancel: seg_cancel.clone(),
            ranges,
            decrypt: decrypt.clone(),
        };
        let first = first.take();
        set.spawn(async move { run_segment(ctx, first).await });
    }

    let mut failure: Option<Failure> = None;
    let mut persist = tokio::time::interval(Duration::from_secs(3));
    loop {
        tokio::select! {
            joined = set.join_next() => match joined {
                None => break,
                Some(Ok(Ok(()))) => {}
                Some(Ok(Err(f))) => {
                    seg_cancel.cancel();
                    if failure.is_none() || matches!(failure, Some(Failure::Cancelled)) {
                        failure = Some(f);
                    }
                }
                Some(Err(e)) => {
                    seg_cancel.cancel();
                    failure.get_or_insert(Failure::Retry(crate::msg!("server_download_internalError", error = e)));
                }
            },
            _ = persist.tick() => {
                let _ = persist_segments(engine, id, &segs).await;
            }
        }
    }
    persist_segments(engine, id, &segs).await?;
    if cancel.is_cancelled() {
        return Err(Failure::Cancelled);
    }
    if let Some(f) = failure {
        return Err(f);
    }
    let written: u64 = segs.iter().map(|s| s.done.load(Ordering::Relaxed)).sum();
    if let Some(t) = total {
        if written != t {
            return Err(Failure::Retry(crate::msg!(
                "server_download_incomplete",
                written = written,
                total = t
            )));
        }
    }

    // 5. Checksum, if the hoster published one and checking is on (JD HashInfo, "CRC OK"). A
    //    mismatch loads the file once more from scratch; a second one fails.
    let spec = resolved
        .hash
        .clone()
        .filter(|h| h.usable())
        .or_else(|| d.hash.as_deref().and_then(super::hash::HashSpec::from_db))
        .filter(|h| h.usable());
    if let Some(spec) = spec.filter(|_| engine.settings().verify_checksums) {
        progress.phase.store(PHASE_HASH_WAIT, Ordering::Relaxed);
        let _turn = cancellable(cancel, engine.hash_checks.acquire())
            .await?
            .map_err(|e| Failure::Retry(format!("{e}")))?;
        progress.phase.store(PHASE_HASHING, Ordering::Relaxed);
        let (p, h) = (path.clone(), spec.clone());
        let ok = cancellable(
            cancel,
            tokio::task::spawn_blocking(move || super::hash::verify(&p, &h)),
        )
        .await?
        .map_err(|e| Failure::Retry(format!("{e}")))??;
        tracing::info!(id, kind = %spec.kind, ok, "checksum");
        sqlx::query("UPDATE downloads SET hash = ?, hash_ok = ? WHERE id = ?")
            .bind(spec.to_db())
            .bind(ok)
            .bind(id)
            .execute(&engine.db)
            .await?;
        if !ok {
            if d.hash_ok == Some(false) {
                return Err(Failure::Fail(crate::msg!(
                    "server_download_checksumWrongAgain",
                    kind = spec.kind.to_uppercase()
                )));
            }
            // Start over: the next attempt plans fresh segments into a new file.
            let _ = tokio::fs::remove_file(&path).await;
            sqlx::query("DELETE FROM segments WHERE download_id = ?")
                .bind(id)
                .execute(&engine.db)
                .await?;
            sqlx::query("UPDATE downloads SET bytes_done = 0 WHERE id = ?")
                .bind(id)
                .execute(&engine.db)
                .await?;
            return Err(Failure::Retry(crate::msg!(
                "server_download_checksumWrong",
                kind = spec.kind.to_uppercase()
            )));
        }
        progress.phase.store(PHASE_DOWNLOAD, Ordering::Relaxed);
    }

    // 6. Move into the package folder.
    finish_file(engine, &d, pkg, &path, name, written).await
}

/// Moves a finished download into its package folder (under a free name) and marks it
/// finished; the package's extraction follows.
pub(super) async fn finish_file(
    engine: &Arc<Engine>,
    d: &db::Download,
    pkg: db::Package,
    path: &Path,
    name: String,
    written: u64,
) -> Result<(), Failure> {
    let id = d.id;
    // Read again: name and folder may have changed since the download started.
    let folder = engine.folder_lock(pkg.id);
    let folder = folder.read().await;
    let pkg = db::get_package(&engine.db, pkg.id).await?.unwrap_or(pkg);
    let dir = engine.download_dir(&pkg, d);
    tokio::fs::create_dir_all(&dir).await?;
    let dest = unique_path(&dir, &name).await;
    move_file(path, &dest).await?;
    // Before it counts as finished: nothing comes back for the leftovers of a finished video.
    super::video::remove_work(engine, id).await;
    // Held until the event is out; taken before the transaction, which the holder of the other
    // side may need to wait for.
    let telling = engine.script_state.telling.read().await;
    let mut tx = engine.db.begin().await?;
    sqlx::query(
        "UPDATE downloads SET status = ?, size = ?, bytes_done = ?, finished_at = ?, error = NULL, name = ?
         WHERE id = ?",
    )
    .bind(status::FINISHED)
    .bind(written as i64)
    .bind(written as i64)
    .bind(now_ms())
    .bind(dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(name))
    .bind(id)
    .execute(&mut *tx)
    .await?;
    // With the last file, in one step: a stop right here must not lose the extraction, and
    // nobody may see a finished package that is about to be extracted.
    let auto_extract = engine.settings().auto_extract;
    super::extract::expect_extraction(&mut tx, pkg.id, auto_extract).await?;
    tx.commit().await?;
    drop(folder);
    #[cfg(test)]
    engine.script_state.stall().await;
    crate::stats::count_finished(&engine.db, now_ms(), written as i64).await?;
    sqlx::query("DELETE FROM segments WHERE download_id = ?")
        .bind(id)
        .execute(&engine.db)
        .await?;
    tracing::info!(id, file = %dest.display(), "download finished");
    let finished = Download {
        size: Some(written as i64),
        ..d.clone()
    };
    engine.download_script_event(Event::DownloadFinished, &pkg, &finished, &dest, None);
    drop(telling);
    // Counted from here, so the queue does not look done before the package's extraction runs.
    engine.script_state.begin_completing();
    let e = engine.clone();
    tokio::spawn(async move {
        e.clone().on_download_finished(pkg.id).await;
        e.script_state.end_completing();
        e.queue_finished_script_event().await;
    });
    Ok(())
}

/// `movie.part1.rar` yes, `ry772kx58yfh` (a hoster's file id) no.
fn has_extension(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty()
            && (1..=5).contains(&ext.len())
            && ext.chars().all(|c| c.is_ascii_alphanumeric())
    })
}

/// Splits `total` bytes into up to `conns` ranges of at least `MIN_SEGMENT`.
fn plan_segments(total: Option<u64>, ranges: bool, conns: u64) -> Vec<(u64, Option<u64>)> {
    match total {
        Some(t) if ranges && t > 0 => {
            let n = conns.min(t / MIN_SEGMENT).max(1);
            let size = t / n;
            (0..n)
                .map(|i| {
                    let start = i * size;
                    let end = if i == n - 1 { t } else { start + size };
                    (start, Some(end))
                })
                .collect()
        }
        _ => vec![(0, total)],
    }
}

async fn persist_segments(engine: &Engine, id: i64, segs: &[Arc<Seg>]) -> Result<(), Failure> {
    let mut tx = engine.db.begin().await?;
    let mut sum = 0u64;
    for s in segs {
        let safe = s.safe.load(Ordering::Relaxed);
        sum += safe;
        sqlx::query("UPDATE segments SET done = ? WHERE download_id = ? AND idx = ?")
            .bind(safe as i64)
            .bind(id)
            .bind(s.idx)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("UPDATE downloads SET bytes_done = ? WHERE id = ?")
        .bind(sum as i64)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

struct SegCtx {
    engine: Arc<Engine>,
    source: Arc<Source>,
    path: PathBuf,
    seg: Arc<Seg>,
    progress: Arc<Progress>,
    cancel: CancellationToken,
    ranges: bool,
    /// Encrypted by the hoster (mega.nz): decrypted at each byte's position in the file.
    decrypt: Option<Arc<super::crypt::Decrypt>>,
}

impl SegCtx {
    /// A write failed. It may be an earlier one, whose bytes are counted already: only those up
    /// to the last flush are in the file, and the segment goes on from there.
    fn lost(&self, e: std::io::Error) -> Failure {
        let safe = self.seg.safe.load(Ordering::Relaxed);
        let done = self.seg.done.swap(safe, Ordering::Relaxed);
        self.progress.done.fetch_sub(done - safe, Ordering::Relaxed);
        e.into()
    }
}

/// Counts a segment as transferring while it lives.
struct Transferring(Arc<Progress>);

impl Transferring {
    fn new(progress: &Arc<Progress>) -> Self {
        progress.transferring.fetch_add(1, Ordering::SeqCst);
        Self(progress.clone())
    }
}

impl Drop for Transferring {
    fn drop(&mut self) {
        self.0.transferring.fetch_sub(1, Ordering::SeqCst);
    }
}

/// How long a segment the server refused waits before asking again, while another one loads.
const BUSY_WAIT: Duration = Duration::from_secs(3);
/// How long a refused segment waits for the answer of the connection the server serves: the
/// refusal often arrives first, and that segment only counts as loading once its answer is there.
const BUSY_GRACE: Duration = Duration::from_millis(500);

/// Whether another segment of this download loads, asked after the server refused one (429/503).
async fn other_segment_loads(ctx: &SegCtx) -> Result<bool, Failure> {
    if ctx.progress.loads() {
        return Ok(true);
    }
    cancellable(&ctx.cancel, tokio::time::sleep(BUSY_GRACE)).await?;
    Ok(ctx.progress.loads())
}

async fn run_segment(ctx: SegCtx, mut first: Option<Response>) -> Result<(), Failure> {
    let seg = &ctx.seg;
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .open(&ctx.path)
        .await?;
    let mut attempt = 0;
    loop {
        let pos = seg.start + seg.done.load(Ordering::Relaxed);
        if seg.end.is_some_and(|e| pos >= e) {
            return Ok(());
        }
        let resp = match first.take() {
            Some(r) => Ok(r),
            None => {
                let r = cancellable(&ctx.cancel, ctx.source.get(pos, seg.end).send())
                    .await?
                    .map_err(|e| net_failure(e, ctx.source.proxy.as_deref()));
                match r {
                    Ok(r) if r.status() == StatusCode::PARTIAL_CONTENT => Ok(r),
                    // Too many connections (429/503) while another segment loads: the server
                    // allows fewer than planned (free downloads often one). Wait for a free
                    // slot instead of failing the download, whose direct link may have cost a
                    // captcha; the segments then load one after the other. Refused while none
                    // loads: the segment retry below.
                    Ok(r) if matches!(r.status().as_u16(), 429 | 503) => {
                        let status = r.status();
                        drop(r);
                        if other_segment_loads(&ctx).await? {
                            tracing::debug!(
                                seg = seg.idx,
                                "server refused another connection, waiting for a free one"
                            );
                            cancellable(&ctx.cancel, tokio::time::sleep(BUSY_WAIT)).await?;
                            continue;
                        }
                        Err(http_failure(status))
                    }
                    Ok(r) if r.status().is_success() => {
                        Err(Failure::Retry(crate::msg!("server_download_rangeIgnored")))
                    }
                    // A network error: the segment retry below. Anything else (403: link
                    // expired, 404) ends the download now.
                    Ok(r) => return Err(http_failure(r.status())),
                    Err(e) => Err(e),
                }
            }
        };
        let err = match resp {
            Err(e) => e,
            Ok(resp) => {
                file.seek(SeekFrom::Start(pos)).await?;
                let busy = Transferring::new(&ctx.progress);
                let result = pump(&ctx, resp, &mut file).await;
                drop(busy);
                file.flush().await.map_err(|e| ctx.lost(e))?;
                seg.safe
                    .store(seg.done.load(Ordering::Relaxed), Ordering::Relaxed);
                match result {
                    Ok(()) => match seg.end {
                        None => return Ok(()),
                        Some(e) if seg.start + seg.done.load(Ordering::Relaxed) >= e => {
                            return Ok(())
                        }
                        Some(_) => Failure::Retry(crate::msg!("server_download_closedEarly")),
                    },
                    Err(e) => e,
                }
            }
        };
        match err {
            Failure::Retry(msg) | Failure::Busy(msg) if ctx.ranges && attempt < SEGMENT_RETRIES => {
                attempt += 1;
                tracing::debug!(seg = seg.idx, attempt, "segment retry: {msg}");
                // Staggered by segment, so refused segments do not ask again all at once
                let stagger = Duration::from_millis(250 * seg.idx.unsigned_abs());
                cancellable(
                    &ctx.cancel,
                    tokio::time::sleep(Duration::from_secs(2 * attempt as u64) + stagger),
                )
                .await?;
            }
            other => return Err(other),
        }
    }
}

async fn pump(ctx: &SegCtx, resp: Response, file: &mut tokio::fs::File) -> Result<(), Failure> {
    let seg = &ctx.seg;
    let mut stream = resp.bytes_stream();
    let mut unflushed = 0u64;
    let mut last_flush = Instant::now();
    loop {
        let next = cancellable(
            &ctx.cancel,
            tokio::time::timeout(READ_TIMEOUT, stream.next()),
        )
        .await?;
        let chunk = match next {
            Err(_) => return Err(Failure::Retry(crate::msg!("server_download_readTimeout"))),
            Ok(None) => return Ok(()),
            Ok(Some(Err(e))) => return Err(net_failure(e, ctx.source.proxy.as_deref())),
            Ok(Some(Ok(c))) => c,
        };
        let mut data = &chunk[..];
        if let Some(end) = seg.end {
            let remaining = end.saturating_sub(seg.start + seg.done.load(Ordering::Relaxed));
            if remaining == 0 {
                return Ok(());
            }
            data = &data[..data.len().min(remaining as usize)];
        }
        cancellable(&ctx.cancel, ctx.engine.limiter.consume(data.len())).await?;
        if let Some(d) = &ctx.decrypt {
            let mut plain = data.to_vec();
            d.apply(seg.start + seg.done.load(Ordering::Relaxed), &mut plain);
            file.write_all(&plain).await.map_err(|e| ctx.lost(e))?;
        } else {
            file.write_all(data).await.map_err(|e| ctx.lost(e))?;
        }
        let n = data.len() as u64;
        seg.done.fetch_add(n, Ordering::Relaxed);
        ctx.progress.done.fetch_add(n, Ordering::Relaxed);
        unflushed += n;
        if unflushed >= FLUSH_BYTES || last_flush.elapsed() > Duration::from_secs(2) {
            file.flush().await.map_err(|e| ctx.lost(e))?;
            seg.safe
                .store(seg.done.load(Ordering::Relaxed), Ordering::Relaxed);
            unflushed = 0;
            last_flush = Instant::now();
        }
        if seg
            .end
            .is_some_and(|e| seg.start + seg.done.load(Ordering::Relaxed) >= e)
        {
            return Ok(());
        }
    }
}

/// `dir/name`, or `dir/name (1).ext` etc. if taken.
async fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if tokio::fs::metadata(&first).await.is_err() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    for i in 1.. {
        let p = dir.join(format!("{stem} ({i}){ext}"));
        if tokio::fs::metadata(&p).await.is_err() {
            return p;
        }
    }
    unreachable!()
}

/// Rename, or copy + delete when tmp and target are on different file systems.
pub(super) async fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if tokio::fs::rename(from, to).await.is_ok() {
        return Ok(());
    }
    // Another file system (tmp and done on two volumes): copy next to the target under a
    // hidden name and rename it into place, so an interrupted copy never shows up as a cut-off
    // file under the real name (which the retry would then avoid with `name (1).ext`).
    let partial = partial_path(to);
    if let Err(e) = copy_contents(from, &partial).await {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(e);
    }
    if let Err(e) = tokio::fs::rename(&partial, to).await {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(e);
    }
    match tokio::fs::remove_file(from).await {
        // It stays where it was, so the copy must not: the next try would find the name taken.
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            let _ = tokio::fs::remove_file(to).await;
            Err(e)
        }
        _ => Ok(()),
    }
}

/// Copies the bytes only. `fs::copy` also sets the source's mode on the copy, and a ZFS dataset
/// with NFSv4 ACLs (TrueNAS, `aclmode=restricted`) refuses every chmod with EPERM, even to root.
/// The copy gets the mode of any new file in its folder instead.
async fn copy_contents(from: &Path, to: &Path) -> std::io::Result<()> {
    let (from, to) = (from.to_path_buf(), to.to_path_buf());
    tokio::task::spawn_blocking(move || {
        let mut source = std::fs::File::open(from)?;
        let mut target = std::fs::File::create(to)?;
        std::io::copy(&mut source, &mut target).map(|_| ())
    })
    .await
    .map_err(std::io::Error::other)?
}

/// Where [`move_file`] copies to first: `.haul-move-<name>` in the target's folder.
pub(super) fn partial_path(to: &Path) -> PathBuf {
    let name = to
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    to.with_file_name(format!(".haul-move-{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_file_that_cannot_leave_its_folder_leaves_no_copy() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("status");
        // Readable, but not even root can remove it.
        move_file(Path::new("/proc/self/status"), &to)
            .await
            .unwrap_err();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn move_leaves_no_file_under_the_target_name_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("done/file.bin");
        // The source does not exist: rename and copy fail.
        assert!(move_file(&dir.path().join("missing"), &to).await.is_err());
        assert!(!to.exists());
        assert!(!partial_path(&to).exists());
        assert_eq!(
            partial_path(&to).file_name().unwrap(),
            ".haul-move-file.bin"
        );
    }

    #[tokio::test]
    async fn copy_leaves_the_mode_to_the_target_folder() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode();
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("a.part"), dir.path().join("a.bin"));
        let fresh = dir.path().join("fresh");
        std::fs::write(&fresh, "").unwrap();
        std::fs::write(&from, "content").unwrap();
        std::fs::set_permissions(&from, std::fs::Permissions::from_mode(0o700)).unwrap();

        copy_contents(&from, &to).await.unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"content");
        assert_eq!(mode(&to), mode(&fresh));
    }

    /// The write that fails is told by the next one or by the flush: its bytes are not there.
    #[tokio::test]
    async fn bytes_a_full_disk_refused_are_not_counted() {
        use axum::routing::get;
        let dir = tempfile::tempdir().unwrap();
        let plugins = crate::plugins::PluginManager::new(vec![], None);
        let engine = super::super::engine_tests::engine_with(dir.path(), plugins).await;
        let app = axum::Router::new().route("/f", get(|| async { vec![7u8; 1_000_000] }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/f", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let progress = Arc::new(Progress::default());
        let seg = Arc::new(Seg {
            idx: 0,
            start: 0,
            end: Some(1_000_000),
            done: AtomicU64::new(0),
            safe: AtomicU64::new(0),
        });
        let first = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(&url)
            .send()
            .await
            .unwrap();
        let ctx = SegCtx {
            engine,
            source: Arc::new(Source {
                client: Client::new(),
                proxy: None,
                url,
                headers: HeaderMap::new(),
                no_ranges: false,
            }),
            path: "/dev/full".into(),
            seg: seg.clone(),
            progress: progress.clone(),
            cancel: CancellationToken::new(),
            ranges: true,
            decrypt: None,
        };
        let failure = run_segment(ctx, Some(first)).await.unwrap_err();
        assert!(matches!(failure, Failure::Wait(..)), "{failure:?}");
        assert_eq!(seg.safe.load(Ordering::Relaxed), 0);
        assert_eq!(seg.done.load(Ordering::Relaxed), 0);
        assert_eq!(progress.done.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn extensions() {
        assert!(has_extension("Movie.2026.part1.rar"));
        assert!(has_extension("a.7z"));
        assert!(!has_extension("ry772kx58yfh"));
        assert!(!has_extension(".hidden"));
        assert!(!has_extension("name.with space"));
    }

    #[test]
    fn plans() {
        assert_eq!(plan_segments(None, false, 4), vec![(0, None)]);
        assert_eq!(plan_segments(Some(1000), true, 4), vec![(0, Some(1000))]);
        let p = plan_segments(Some(40 * 1024 * 1024 + 3), true, 4);
        assert_eq!(p.len(), 4);
        assert_eq!(p[0].0, 0);
        assert_eq!(p[3].1, Some(40 * 1024 * 1024 + 3));
        for w in p.windows(2) {
            assert_eq!(w[0].1, Some(w[1].0));
        }
    }
}
