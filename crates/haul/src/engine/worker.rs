//! One download from start to finish: resolve via plugin, probe, split into range segments,
//! stream the bytes into `<tmp>/<id>.part`, persist progress and move the file when done.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use futures::StreamExt;
use reqwest::header::{
    HeaderMap, HeaderName, HeaderValue, ACCEPT_ENCODING, CONTENT_DISPOSITION, CONTENT_RANGE,
    CONTENT_TYPE, COOKIE, RANGE, USER_AGENT,
};
use reqwest::{Client, RequestBuilder, Response, StatusCode};
use tokio_util::sync::CancellationToken;

use super::place::Taken;
use super::room::DISK_FULL_SECS;
use super::segments::{self, Seg};
use super::transfer::{is_range_from, Transfer, GOT_ON};
use super::{Engine, Progress, PHASE_DOWNLOAD, PHASE_HASHING, PHASE_HASH_WAIT};
use crate::db::{self, status, Download, Segment};
use crate::events::Topic;
use crate::plugins::{ErrorKind, PluginError};
use crate::scripts::Event;
use crate::util::{self, now_ms};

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
    /// Another free download is transferring from this hoster on the same IP (`{ parallel: true }`).
    ParallelLimit(String, u64),
    /// Waits cleanly in the queue until the blocking active transfer ends (no `retry_at` / error).
    TransferWait,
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
            ErrorKind::Temporary if e.wait_secs.is_some() && e.parallel_limit => {
                Failure::ParallelLimit(e.message, e.wait_secs.unwrap_or_default())
            }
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

pub(super) fn http_failure(code: StatusCode) -> Failure {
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
pub(super) fn net_failure(e: reqwest::Error, proxy: Option<&str>) -> Failure {
    match proxy {
        Some(proxy) if crate::proxy::is_down(&e) => Failure::Wait(
            crate::msg!("server_proxy_unreachable", proxy = proxy),
            crate::plugins::PROXY_RETRY_SECS,
        ),
        // Without the address: a direct link can hold a token, and the text is shown and sent on.
        _ => Failure::Retry(crate::msg!(
            "server_download_networkError",
            error = e.without_url()
        )),
    }
}

/// Where the bytes come from, after the plugin resolved the link.
pub(super) struct Source {
    pub(super) client: Client,
    /// Name of the proxy profile the client goes through.
    pub(super) proxy: Option<String>,
    pub(super) url: String,
    pub(super) headers: HeaderMap,
    /// The plugin said the server refuses Range requests: none is sent.
    pub(super) no_ranges: bool,
}

impl Source {
    pub(super) fn get(&self, from: u64, to_exclusive: Option<u64>) -> RequestBuilder {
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
        .await
        .map_err(reqwest::Error::without_url)?;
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

/// Returns whether it ended by itself: not paused, deleted or stopped with the server.
pub async fn run(
    engine: &Arc<Engine>,
    id: i64,
    cancel: &CancellationToken,
    progress: &Arc<Progress>,
) -> bool {
    let failure = match execute(engine, id, cancel, progress).await {
        Ok(()) => {
            engine.mirrors.tries.forget(id);
            return true;
        }
        Err(Failure::Cancelled) => return false,
        Err(f) => f,
    };
    if let Err(e) = end_attempt(engine, id, failure).await {
        tracing::error!(id, "failed to record download state: {e:#}");
    }
    !cancel.is_cancelled()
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

/// Goes on with another link of the file if this one has failed for good, else records the failure.
async fn end_attempt(engine: &Engine, id: i64, f: Failure) -> Result<()> {
    let Some(d) = db::get_download(&engine.db, id).await? else {
        return Ok(());
    };
    let f = settle_busy(engine, &d, f).await;
    let max = engine.settings().max_retries as i64;
    let ends = match &f {
        Failure::Retry(_) => d.attempts + 1 > max,
        Failure::Offline(_) | Failure::Fail(_) => true,
        _ => false,
    };
    if ends && super::mirror::hand_over(engine, &d, &f).await? {
        return Ok(());
    }
    record_failure(engine, &d, f, max).await
}

async fn requeue_for_transfer(engine: &Engine, id: i64, running: [&str; 2]) -> Result<()> {
    sqlx::query(
        "UPDATE downloads SET status = ?, retry_at = NULL, error = NULL
         WHERE id = ? AND status IN (?, ?)",
    )
    .bind(status::QUEUED)
    .bind(id)
    .bind(running[0])
    .bind(running[1])
    .execute(&engine.db)
    .await?;
    engine.events.changed(Topic::Downloads);
    Ok(())
}

async fn settle_parallel_limit(engine: &Engine, d: &Download, f: Failure) -> Result<Failure> {
    let Failure::ParallelLimit(m, secs) = f else {
        return Ok(f);
    };
    let proxy_id = db::get_package(&engine.db, d.package_id)
        .await?
        .and_then(|p| p.proxy_id);
    let fallback = d.plugin_id.as_deref().and_then(|plugin| {
        let route = super::HosterRoute {
            hoster: plugin.to_string(),
            proxy_id,
        };
        engine
            .transfer_holds
            .on_parallel_limit(&route, d.id, secs, now_ms())
    });
    Ok(match fallback {
        Some(wait_secs) => Failure::HosterWait(m, wait_secs),
        None => Failure::TransferWait,
    })
}

async fn record_failure(engine: &Engine, d: &Download, f: Failure, max: i64) -> Result<()> {
    let id = d.id;
    let running = [status::RESOLVING, status::DOWNLOADING];
    let f = settle_parallel_limit(engine, d, f).await?;
    let (new_status, online, retry_at, attempts, msg) = match f {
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
        Failure::TransferWait | Failure::ParallelLimit(..) => {
            return requeue_for_transfer(engine, id, running).await;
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
            let path = engine.download_dir(&pkg, d).join(d.target_name());
            engine.download_script_event(Event::DownloadFailed, &pkg, d, &path, Some(&msg));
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
        let text = format!(
            "<!-- {} {} {} -->\n{}",
            p.method,
            p.status,
            util::page_of(&p.url),
            p.body
        );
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
    let mut d = db::get_download(&engine.db, id)
        .await?
        .ok_or(Failure::Cancelled)?;
    let pkg = db::get_package(&engine.db, d.package_id)
        .await?
        .ok_or(Failure::Cancelled)?;
    if cancellable(cancel, engine.still_no_room(&d, progress)).await?? {
        return Err(Failure::Cancelled);
    }
    let marked =
        sqlx::query("UPDATE downloads SET status = ?, error = NULL, free_reason = NULL WHERE id = ? AND status = ?")
            .bind(status::RESOLVING)
            .bind(id)
            .bind(status::QUEUED)
            .execute(&engine.db)
            .await?;
    if marked.rows_affected() == 0 {
        return Err(Failure::Cancelled);
    }
    engine.started_script_events(&pkg, &d);
    engine.download_changed(id).await;

    // With a wrong checksum it is asked: file or checksum may be corrected by now.
    let loaded = loaded_before(engine, id).await?;
    if let Some(size) = loaded.filter(|_| d.hash_ok != Some(false)) {
        engine.transfer_holds.clear_probe(id);
        progress.slot.set_turn(false);
        cancellable(cancel, engine.room_for(id, progress, size)).await??;
        progress.done.store(size, Ordering::Relaxed);
        start_loading(engine, &d, &d.name, Some(size), size).await?;
        return complete(engine, &d, pkg, d.name.clone(), size, cancel, progress).await;
    }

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
        free,
        plugin_id,
    } = super::resolve::resolve(engine, &mut d, proxy, &progress.slot, cancel).await?;
    // Hand off atomically from the resolve `serial` lock to the active free-transfer hold before
    // releasing the turn, so no second free download can slip in between.
    if let Some(plugin_id) = plugin_id.filter(|_| free) {
        let parallel_after = engine
            .plugins
            .get(&plugin_id)
            .and_then(|p| p.free_parallel_after_secs);
        let route = super::HosterRoute {
            hoster: plugin_id,
            proxy_id: pkg.proxy_id,
        };
        engine
            .transfer_holds
            .register_free_transfer(route, id, parallel_after, now_ms());
    } else {
        engine.transfer_holds.clear_probe(id);
    }
    progress.slot.set_turn(false);
    engine.events.changed(Topic::Downloads);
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

    // 2. Probe: size, range support, file name. The answer is the first connection too, so a
    //    download that goes on asks from where that one is needed.
    let path = engine.tmp_path(id);
    let existing: Vec<Segment> = sqlx::query_as(
        "SELECT idx, start, \"end\", done FROM segments WHERE download_id = ? ORDER BY idx",
    )
    .bind(id)
    .fetch_all(&engine.db)
    .await?;
    let file_len = tokio::fs::metadata(&path).await.map(|m| m.len()).ok();
    let known = d.size.map(|s| s as u64);
    let from = if known.is_some() && known == file_len {
        let missing = existing.iter().map(Seg::stored).find(|s| !s.is_done());
        missing.map_or(0, |s| s.pos())
    } else {
        0
    };
    let (resp, from) = first_answer(&source, from, known, cancel).await?;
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
        // Without the path: a direct link can hold its token there.
        let site = crate::cloudflare::site_of(resp.url().as_str());
        // Only the start: the "page" may be the whole file with a wrong type.
        let body = cancellable(cancel, page_start(resp)).await?;
        let text: String = body
            .split('<')
            .filter_map(|t| t.split_once('>').map(|(_, rest)| rest.trim()))
            .filter(|t| !t.is_empty())
            .take(6)
            .collect::<Vec<_>>()
            .join(" ");
        tracing::debug!(id, url = %site, "direct link returned HTML: {body:.2000}");
        // With debug logging the whole page goes to a file, to see what the hoster wants.
        if tracing::enabled!(tracing::Level::DEBUG) {
            let file = engine.cfg.tmp_dir.join(format!("{id}.page.html"));
            if tokio::fs::write(&file, format!("<!-- {site} -->\n{body}"))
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
    tokio::fs::create_dir_all(&engine.cfg.tmp_dir).await?;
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
    let conns = engine
        .settings()
        .connections_per_file
        .min(max_conns.unwrap_or(u32::MAX))
        .max(1);
    if !reuse {
        // Before the file: stopped in between, the new empty one would count as what was loaded.
        segments::forget(&engine.db, id).await?;
    }
    let file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(!reuse)
        .open(&path)
        .await?;
    let segs: Vec<Arc<Seg>> = if reuse {
        existing.iter().map(|s| Arc::new(Seg::stored(s))).collect()
    } else {
        if let Some(t) = total {
            file.set_len(t).await?;
        }
        segments::plan(engine, id, total, ranges, conns.into()).await?
    };

    let already: u64 = segs.iter().map(|s| s.done.load(Ordering::Relaxed)).sum();
    progress.done.store(already, Ordering::Relaxed);
    progress
        .size
        .store(total.map(|t| t as i64).unwrap_or(-1), Ordering::Relaxed);
    // Saved now: once all bytes are there, the hoster is not asked again.
    if let Some(hash) = resolved.hash.as_ref().filter(|h| h.usable()) {
        d.hash = Some(hash.to_db());
        sqlx::query("UPDATE downloads SET hash = ? WHERE id = ?")
            .bind(&d.hash)
            .bind(id)
            .execute(&engine.db)
            .await?;
    }
    start_loading(engine, &d, &name, total, already).await?;

    // 4. Transfer. The probe asked for all from `from` on: it is the answer for the first segment
    // that is not done, which stops at its own end. Some hosters (ddownload) allow only one
    // connection per file, or count the requests of a link.
    let next = segs.iter().find(|s| !s.is_done()).map(|s| s.pos());
    let fits = resp.status() != StatusCode::PARTIAL_CONTENT || is_range_from(&resp, from);
    // Bytes of another place are dropped before the segments connect: kept open, that would be
    // one connection more than the hoster allows (free servers often allow one).
    let first = (!ranges || (fits && next == Some(from))).then_some(resp);
    let transfer = Arc::new(Transfer {
        id,
        engine: engine.clone(),
        source: source.clone(),
        path: path.clone(),
        segs: Mutex::new(segs),
        conns: conns as usize,
        taken_over: Default::default(),
        queue: Default::default(),
        taking: Default::default(),
        fixed: AtomicBool::new(!ranges),
        progress: progress.clone(),
        cancel: cancel.child_token(),
        ranges,
        file: Arc::new(file.into_std().await),
        sync_failed: AtomicBool::new(false),
        #[cfg(test)]
        faked_sync_error: None,
        decrypt: decrypt.clone(),
    });
    let failure = transfer.run(first).await?;
    if engine.transfer_holds.release_transfer(id) {
        engine.events.changed(Topic::Downloads);
        engine.wake();
    }
    if cancel.is_cancelled() {
        return Err(Failure::Cancelled);
    }
    let written = transfer.written();
    if let Some(f) = failure {
        if ranges && written.saturating_sub(already) >= GOT_ON {
            // Only further than before: what one attempt loads and the next throws away could go
            // on for ever.
            sqlx::query("UPDATE downloads SET attempts = 0, furthest = ? WHERE id = ? AND ? - furthest >= ?")
                .bind(written as i64)
                .bind(id)
                .bind(written as i64)
                .bind(GOT_ON as i64)
                .execute(&engine.db)
                .await?;
        }
        return Err(f);
    }
    if let Some(t) = total {
        if written != t {
            return Err(Failure::Retry(crate::msg!(
                "server_download_incomplete",
                written = written,
                total = t
            )));
        }
    }

    complete(engine, &d, pkg, name, written, cancel, progress).await
}

/// The server's answer from `from` on, or from the start if that one is of no use for a file of
/// `size` bytes, and where it starts.
async fn first_answer(
    source: &Source,
    from: u64,
    size: Option<u64>,
    cancel: &CancellationToken,
) -> Result<(Response, u64), Failure> {
    let ask = async |from| {
        cancellable(cancel, source.get(from, None).send())
            .await?
            .map_err(|e| net_failure(e, source.proxy.as_deref()))
    };
    let resp = ask(from).await?;
    let same_file = || {
        let total = probe_from(&resp).size.map(|s| s as u64);
        is_range_from(&resp, from) && total == size
    };
    match resp.status() {
        // The file has changed, or the server counts in its own way.
        StatusCode::RANGE_NOT_SATISFIABLE if from > 0 => {}
        StatusCode::PARTIAL_CONTENT if from > 0 && !same_file() => {}
        StatusCode::PARTIAL_CONTENT => return Ok((resp, from)),
        // Without ranges it is the whole file.
        _ => return Ok((resp, 0)),
    }
    drop(resp);
    Ok((ask(0).await?, 0))
}

/// The size of the file, if all of it was loaded by an attempt before this one.
async fn loaded_before(engine: &Engine, id: i64) -> Result<Option<u64>, Failure> {
    // A segment without an end is one of a file whose size nobody knows.
    let done: Option<i64> = sqlx::query_scalar(
        "SELECT SUM(done) FROM segments WHERE download_id = ? HAVING COUNT(*) = COUNT(\"end\")",
    )
    .bind(id)
    .fetch_optional(&engine.db)
    .await?
    .flatten();
    let part = tokio::fs::metadata(engine.tmp_path(id)).await;
    let size = part.map_or(0, |part| part.len());
    Ok((size > 0 && done == Some(size as i64)).then_some(size))
}

/// Shows the download as loading, unless it was stopped meanwhile.
async fn start_loading(
    engine: &Engine,
    d: &Download,
    name: &str,
    size: Option<u64>,
    done: u64,
) -> Result<(), Failure> {
    let marked = sqlx::query("UPDATE downloads SET status = ?, name = ?, size = ?, bytes_done = ? WHERE id = ? AND status = ?")
        .bind(status::DOWNLOADING)
        .bind(name)
        .bind(size.map(|s| s as i64))
        .bind(done as i64)
        .bind(d.id)
        .bind(status::RESOLVING)
        .execute(&engine.db)
        .await?;
    if marked.rows_affected() == 0 {
        return Err(Failure::Cancelled);
    }
    engine.download_changed(d.id).await;
    Ok(())
}

/// What is left once all bytes are there: the checksum and the way into the package folder.
async fn complete(
    engine: &Arc<Engine>,
    d: &Download,
    pkg: db::Package,
    name: String,
    written: u64,
    cancel: &CancellationToken,
    progress: &Progress,
) -> Result<(), Failure> {
    let (id, path) = (d.id, engine.tmp_path(d.id));
    // 5. Checksum, if the hoster published one and checking is on (JD HashInfo, "CRC OK"). A
    //    mismatch loads the file once more from scratch; a second one fails.
    let spec = d.hash.as_deref().and_then(super::hash::HashSpec::from_db);
    let spec = spec.filter(|h| h.usable());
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
            sqlx::query("UPDATE downloads SET bytes_done = 0, furthest = 0 WHERE id = ?")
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
    finish_file(engine, d, pkg, &path, name, written, cancel).await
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
    cancel: &CancellationToken,
) -> Result<(), Failure> {
    let id = d.id;
    // Read again: name and folder may have changed since the download started.
    let folder = engine.folder_lock(pkg.id);
    let folder = folder.read().await;
    // Until it is marked as finished: from here on it cannot be renamed.
    let Some((now, _finishing)) = engine.begin_finishing(id).await? else {
        return Err(Failure::Cancelled);
    };
    let hosters = name;
    let name = super::rename::named(now.custom_name.as_deref(), &hosters);
    let pkg = db::get_package(&engine.db, pkg.id).await?.unwrap_or(pkg);
    let dest = engine.download_dir(&pkg, d).join(&name);
    let placing = &engine.folders.placing;
    let placed = placing.place_unless(cancel, id, path, &dest, Taken::Rename);
    let dest = placed.await.map_err(|e| match e.kind() {
        std::io::ErrorKind::Interrupted if cancel.is_cancelled() => Failure::Cancelled,
        _ => e.into(),
    })?;
    // Before it counts as finished: nothing comes back for the leftovers of a finished video.
    super::video::remove_work(engine, id).await;
    // Held until the event is out; taken before the transaction, which the holder of the other
    // side may need to wait for.
    let telling = engine.script_state.telling.read().await;
    let mut tx = engine.db.begin().await?;
    let finished = sqlx::query(
        "UPDATE downloads SET status = ?, size = ?, bytes_done = ?, finished_at = ?, error = NULL, name = ?,
         original_name = ?, custom_name = NULL, extracted = 0
         WHERE id = ?",
    )
    .bind(status::FINISHED)
    .bind(written as i64)
    .bind(written as i64)
    .bind(now_ms())
    .bind(dest.file_name().map_or_else(|| name.clone(), |n| n.to_string_lossy().to_string()))
    .bind((name != hosters).then_some(hosters))
    .bind(id)
    .execute(&mut *tx)
    .await?;
    if finished.rows_affected() == 0 {
        // Deleted while the file moved.
        tokio::fs::remove_file(&dest).await?;
        return Err(Failure::Cancelled);
    }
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
        e.check_queue_end().await;
    });
    Ok(())
}

/// `movie.part1.rar` yes, `ry772kx58yfh` (a hoster's file id) no.
pub(super) fn has_extension(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty()
            && (1..=5).contains(&ext.len())
            && ext.chars().all(|c| c.is_ascii_alphanumeric())
    })
}

#[cfg(test)]
#[path = "first_answer_tests.rs"]
mod first_answer_tests;

#[cfg(test)]
#[path = "complete_tests.rs"]
mod complete_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions() {
        assert!(has_extension("Movie.2026.part1.rar"));
        assert!(has_extension("a.7z"));
        assert!(!has_extension("ry772kx58yfh"));
        assert!(!has_extension(".hidden"));
        assert!(!has_extension("name.with space"));
    }
}
