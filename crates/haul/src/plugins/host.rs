//! Runs plugin code in QuickJS. Every call gets a fresh runtime, so plugins cannot keep
//! state between calls and a misbehaving call cannot poison the next one. State that must
//! survive (logins) lives in the per-account cookie jar on the Rust side.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use reqwest::cookie::CookieStore;
use reqwest::header::HeaderValue;
use reqwest::Client;
use reqwest_cookie_store::CookieStoreMutex;
use rquickjs::prelude::{Async, Func};
use rquickjs::{AsyncContext, AsyncRuntime, CatchResultExt, Context, Function, Promise, Runtime};
use serde::{Deserialize, Serialize};

pub const PRELUDE: &str = include_str!("prelude.js");
const MAX_BODY: usize = 16 * 1024 * 1024;
const CALL_TIMEOUT: Duration = Duration::from_secs(300);
/// How long the waits of a call (`ctx.wait`, a hoster's countdown) are not counted against
/// [`CALL_TIMEOUT`], all together.
const MAX_WAITING: Duration = Duration::from_secs(600);
/// Loading a plugin only defines its functions; anything slower is a broken plugin.
const META_TIMEOUT: Duration = Duration::from_secs(10);

/// HTTP clients handed to one plugin call; both share the same cookie jar.
#[derive(Clone)]
pub struct HttpClients {
    pub follow: Client,
    pub no_follow: Client,
    /// The cookie store both clients use; plugins read and seed it via `ctx.cookies`.
    pub jar: Option<Arc<CookieStoreMutex>>,
    /// The User-Agent a captcha solving service solved with, by site: the session's later
    /// requests there go out with it, as the services ask.
    pub agents: SolverAgents,
    /// The proxy profile the clients go through, if any. Such a session cannot use the
    /// Cloudflare solver, which would fetch the page from Haul's own address.
    pub proxy: Option<ProxyRoute>,
}

/// The proxy profile of a session, as far as the plugin host needs it.
#[derive(Clone)]
pub struct ProxyRoute {
    pub name: Arc<str>,
    /// Set when a request of the current call could not reach the proxy, so the call ends as a
    /// temporary error (whatever the plugin made of the failed request).
    pub down: Arc<std::sync::atomic::AtomicBool>,
}

/// See [`HttpClients::agents`].
#[derive(Clone, Default)]
pub struct SolverAgents(Arc<std::sync::RwLock<HashMap<String, String>>>);

impl SolverAgents {
    /// Remembers `ua` for the site of `page_url` (without `www.`, so its subdomains count).
    pub fn remember(&self, page_url: &str, ua: &str) {
        let Some(host) = url::Url::parse(page_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        else {
            return;
        };
        let site = host.strip_prefix("www.").unwrap_or(&host).to_string();
        self.0.write().unwrap().insert(site, ua.to_string());
    }

    pub fn for_url(&self, url: &str) -> Option<String> {
        let host = url::Url::parse(url).ok()?.host_str()?.to_ascii_lowercase();
        let agents = self.0.read().unwrap();
        // The closest site: `dl.example.com` before `example.com`.
        agents
            .iter()
            .filter(|(site, _)| host == **site || host.ends_with(&format!(".{site}")))
            .max_by_key(|(site, _)| site.len())
            .map(|(_, ua)| ua.clone())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HttpReq {
    method: String,
    url: String,
    #[serde(default)]
    headers: HashMap<String, String>,
    body: Option<String>,
    form: Option<HashMap<String, String>>,
    json: Option<serde_json::Value>,
    #[serde(default = "yes")]
    follow_redirects: bool,
    timeout_ms: Option<u64>,
    /// Read the answer as a page whatever its headers say (JD `getPage`/`postPage` always
    /// load it): Drive's quick link check answers `application/binary` (2026-09-30).
    #[serde(default)]
    page: bool,
}

fn yes() -> bool {
    true
}

/// A page a plugin received from the hoster (only recorded with debug logging on).
#[derive(Debug, Clone)]
pub struct RecordedPage {
    pub method: String,
    pub url: String,
    pub status: u16,
    pub body: String,
}

/// How many pages of a call are kept, and how much of each.
const KEEP_PAGES: usize = 8;
const PAGE_MAX: usize = 1024 * 1024;

type PageLog = std::collections::VecDeque<RecordedPage>;

/// The last pages of the latest call per plugin and link, while debug logging is on: when a
/// download fails inside the plugin (e.g. "direct link not found"), the worker saves them, so
/// one sees what the hoster sent without guessing.
static PAGES: std::sync::LazyLock<std::sync::Mutex<HashMap<String, PageLog>>> =
    std::sync::LazyLock::new(Default::default);

fn page_key(plugin_id: &str, link: &str) -> String {
    format!("{plugin_id} {link}")
}

/// The pages recorded for the latest call of `plugin_id` on `link` (and forgets them).
pub fn take_pages(plugin_id: &str, link: &str) -> Vec<RecordedPage> {
    PAGES
        .lock()
        .unwrap()
        .remove(&page_key(plugin_id, link))
        .map(Vec::from)
        .unwrap_or_default()
}

fn record_page(key: &str, method: &str, resp: &HttpResp) {
    if resp.file || !tracing::enabled!(tracing::Level::DEBUG) {
        return;
    }
    let mut body = resp.body.clone();
    if body.len() > PAGE_MAX {
        body.truncate(body.floor_char_boundary(PAGE_MAX));
    }
    let mut pages = PAGES.lock().unwrap();
    let log = pages.entry(key.to_string()).or_default();
    if log.len() == KEEP_PAGES {
        log.pop_front();
    }
    log.push_back(RecordedPage {
        method: method.to_string(),
        url: resp.url.clone(),
        status: resp.status,
        body,
    });
}

#[derive(Serialize)]
struct HttpResp {
    status: u16,
    url: String,
    headers: HashMap<String, String>,
    body: String,
    /// The response is a file, not a page; its body was not read (like JD's
    /// `looksLikeDownloadableContent`). The core downloads it from `url`.
    file: bool,
}

/// Attachments and binary content types are downloads, not pages to parse.
fn looks_like_file(headers: &reqwest::header::HeaderMap) -> bool {
    let get = |h: reqwest::header::HeaderName| {
        headers
            .get(h)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    if get(reqwest::header::CONTENT_DISPOSITION).contains("attachment") {
        return true;
    }
    let ct = get(reqwest::header::CONTENT_TYPE);
    !ct.is_empty()
        && !ct.starts_with("text/")
        && !["json", "xml", "javascript", "x-www-form-urlencoded"]
            .iter()
            .any(|t| ct.contains(t))
}

/// `ctx.crypto.aesDecrypt`: AES-128 ECB or CBC without padding, hex in and out (mega.nz keys
/// and attributes; QuickJS has no crypto).
fn aes_decrypt(raw: &str) -> Result<String> {
    use aes::cipher::{BlockCipherDecrypt, BlockModeDecrypt, KeyInit, KeyIvInit};
    #[derive(Deserialize)]
    struct Req {
        mode: String,
        key: String,
        #[serde(default)]
        iv: Option<String>,
        data: String,
    }
    let req: Req = serde_json::from_str(raw)?;
    let key: [u8; 16] = hex::decode(&req.key)?
        .try_into()
        .map_err(|_| anyhow!("key must be 16 bytes"))?;
    let mut data = hex::decode(&req.data)?;
    if data.len() % 16 != 0 {
        return Err(anyhow!("data must be a multiple of 16 bytes"));
    }
    match req.mode.as_str() {
        "ecb" => {
            let cipher = aes::Aes128::new(&key.into());
            for block in data.chunks_mut(16) {
                cipher.decrypt_block(<&mut aes::Block>::try_from(block).expect("16-byte block"));
            }
        }
        "cbc" => {
            let iv: [u8; 16] = match &req.iv {
                Some(iv) => hex::decode(iv)?
                    .try_into()
                    .map_err(|_| anyhow!("iv must be 16 bytes"))?,
                None => [0; 16],
            };
            let mut dec = cbc::Decryptor::<aes::Aes128>::new(&key.into(), &iv.into());
            for block in data.chunks_mut(16) {
                dec.decrypt_block(<&mut aes::Block>::try_from(block).expect("16-byte block"));
            }
        }
        other => return Err(anyhow!("unknown mode {other}")),
    }
    Ok(hex::encode(data))
}

/// Largest captcha picture taken; real ones are a few KB.
const MAX_CAPTCHA_IMAGE: usize = 1024 * 1024;

/// The error of a failed request with its host instead of its address: that can hold a password
/// or key, and the text is shown, logged and given to scripts.
pub(crate) fn hide_address(e: reqwest::Error) -> anyhow::Error {
    let host = e.url().and_then(|url| {
        let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
        Some(format!("{}{port}", url.host_str()?))
    });
    let e = anyhow::Error::from(e.without_url());
    match host {
        Some(host) => e.context(host),
        None => e,
    }
}

/// Loads an image captcha through the plugin's client (its cookie jar) as a `data:` URL.
async fn fetch_image(
    clients: &HttpClients,
    req: &crate::captcha::CaptchaRequest,
    url: &str,
) -> Result<String> {
    use base64::Engine;
    let mut rb = clients
        .follow
        .get(url)
        .timeout(Duration::from_secs(30))
        .header(reqwest::header::REFERER, &req.page_url);
    for (k, v) in &req.headers {
        rb = rb.header(k, v);
    }
    let mut resp = rb.send().await.map_err(hide_address)?;
    if !resp.status().is_success() {
        return Err(anyhow!("HTTP {}", resp.status()));
    }
    let declared = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or("").trim().to_lowercase());
    let mut bytes = Vec::new();
    // The error of a piece does not know its address.
    let at = resp.url().clone();
    let broken = |e: reqwest::Error| hide_address(e.with_url(at.clone()));
    while let Some(chunk) = resp.chunk().await.map_err(broken)? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MAX_CAPTCHA_IMAGE {
            return Err(anyhow!("too big (over {MAX_CAPTCHA_IMAGE} bytes)"));
        }
    }
    // By the bytes when the server sends no image type (XFS sends .jpg).
    let sniffed = match bytes.as_slice() {
        [0xFF, 0xD8, ..] => Some("image/jpeg"),
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [b'G', b'I', b'F', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    };
    let mime = match (sniffed, declared.as_deref()) {
        (Some(s), _) => s.to_string(),
        (None, Some(d)) if d.starts_with("image/") && d != "image/svg+xml" => d.to_string(),
        _ => return Err(anyhow!("not an image")),
    };
    Ok(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&bytes)
    ))
}

#[expect(clippy::too_many_lines, reason = "older than the check, to be split")]
async fn do_http(clients: &HttpClients, raw: &str) -> Result<HttpResp> {
    let req: HttpReq = serde_json::from_str(raw)?;
    let client = if req.follow_redirects {
        &clients.follow
    } else {
        &clients.no_follow
    };
    let method = reqwest::Method::from_bytes(req.method.as_bytes())?;
    let mut rb = client
        .request(method.clone(), &req.url)
        .timeout(Duration::from_millis(
            req.timeout_ms.unwrap_or(60_000).min(300_000),
        ));
    // A site the Cloudflare solver cleared accepts its cf_clearance only with the solver's
    // browser identity, whatever User-Agent the plugin sends.
    let cleared_ua =
        crate::cloudflare::user_agent_for(&req.url).or_else(|| clients.agents.for_url(&req.url));
    for (k, v) in &req.headers {
        if cleared_ua.is_some() && k.eq_ignore_ascii_case("user-agent") {
            continue;
        }
        rb = rb.header(k, v);
    }
    if let Some(ua) = &cleared_ua {
        rb = rb.header(reqwest::header::USER_AGENT, ua);
    }
    let empty =
        req.json.is_none() && req.form.is_none() && req.body.as_deref().is_none_or(str::is_empty);
    if let Some(json) = &req.json {
        rb = rb.json(json);
    } else if let Some(form) = &req.form {
        rb = rb.form(form);
    } else if let Some(body) = req.body {
        rb = rb.body(body);
    }
    // A POST without a body still says `Content-Length: 0`, like JD's `postPage(url, "")` (and
    // browsers); reqwest leaves it out, and Google answers 411 "Length Required" (Drive's
    // quick link check, 2026-09-30).
    if empty
        && matches!(
            method,
            reqwest::Method::POST | reqwest::Method::PUT | reqwest::Method::PATCH
        )
        && !req
            .headers
            .keys()
            .any(|k| k.eq_ignore_ascii_case("content-length"))
    {
        rb = rb.header(reqwest::header::CONTENT_LENGTH, "0");
    }
    let mut resp = match rb.send().await {
        Ok(r) => r,
        Err(e) => {
            if let (Some(proxy), true) = (&clients.proxy, crate::proxy::is_down(&e)) {
                proxy.down.store(true, std::sync::atomic::Ordering::Relaxed);
                return Err(anyhow!(crate::msg!(
                    "server_proxy_unreachable",
                    proxy = proxy.name
                )));
            }
            return Err(hide_address(e));
        }
    };
    let status = resp.status().as_u16();
    let url = resp.url().to_string();
    let mut headers: HashMap<String, String> = HashMap::new();
    for (k, v) in resp.headers() {
        let v = String::from_utf8_lossy(v.as_bytes()).to_string();
        headers
            .entry(k.as_str().to_string())
            .and_modify(|e| {
                e.push_str(if k == reqwest::header::SET_COOKIE {
                    "\n"
                } else {
                    ", "
                });
                e.push_str(&v)
            })
            .or_insert(v);
    }
    if !req.page && looks_like_file(resp.headers()) {
        return Ok(HttpResp {
            status,
            url,
            headers,
            body: String::new(),
            file: true,
        });
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(hide_address)? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_BODY {
            return Err(anyhow!("response body larger than {MAX_BODY} bytes"));
        }
    }
    let body = String::from_utf8_lossy(&body).into_owned();
    if method == reqwest::Method::GET && crate::cloudflare::is_challenge(status, &headers, &body) {
        if let Some(solver) = crate::cloudflare::solver() {
            // The solver's cf_clearance is tied to the IP that solved it: through a proxy it
            // would not be valid, and the solver itself does not go through the proxy.
            if let Some(proxy) = &clients.proxy {
                return Err(anyhow!(crate::msg!(
                    "server_proxy_cloudflare",
                    proxy = proxy.name
                )));
            }
            return solve_challenge(clients, &solver, &req.url)
                .await
                .map_err(|e| SolverFailed(format!("{e:#}")).into());
        }
    }
    Ok(HttpResp {
        status,
        url,
        headers,
        body,
        file: false,
    })
}

/// The Cloudflare solver is not reachable or did not pass the check.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct SolverFailed(String);

/// Whether a request that failed may work later: no answer came (no connection, broken off, the
/// solver gave up). Not for a request the plugin built wrong or an answer that is too big.
fn may_work_later(e: &anyhow::Error) -> bool {
    e.chain().any(|cause| {
        cause.is::<SolverFailed>()
            || cause
                .downcast_ref::<reqwest::Error>()
                .is_some_and(|e| !e.is_builder())
    })
}

/// Cloudflare's browser check on a GET: the solver loads the page; its cookies go into the
/// plugin's jar and the page is the answer, as if the check had not been there.
async fn solve_challenge(clients: &HttpClients, solver: &str, url: &str) -> Result<HttpResp> {
    let parsed = url::Url::parse(url)?;
    let sent = clients
        .jar
        .as_ref()
        .and_then(|j| j.cookies(&parsed))
        .and_then(|v| v.to_str().ok().map(str::to_string))
        .unwrap_or_default();
    tracing::info!(url = %parsed.origin().ascii_serialization(), "Cloudflare check, asking the solver");
    let solution = crate::cloudflare::solve(&clients.follow, solver, url, &sent).await?;
    if let Some(jar) = &clients.jar {
        let at = url::Url::parse(&solution.url).unwrap_or(parsed);
        for c in &solution.cookies {
            if let Ok(v) = HeaderValue::from_str(&c.set_cookie()) {
                jar.set_cookies(&mut std::iter::once(&v), &at);
            }
        }
    }
    Ok(HttpResp {
        status: solution.status,
        url: solution.url,
        headers: solution.headers,
        body: solution.response,
        file: false,
    })
}

/// Error categories a plugin can signal by throwing the SDK's error classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ErrorKind {
    /// File is gone; no retry.
    Offline,
    /// Try again later (server busy, limit reached).
    Temporary,
    /// Login failed or account is out of traffic.
    Account,
    Fatal,
}

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct PluginError {
    pub kind: ErrorKind,
    pub message: String,
    /// Seconds until the next try, when the hoster said (`TemporaryError(msg, seconds)`).
    pub wait_secs: Option<u64>,
    /// The wait holds for every download from this hoster (`HosterLimitError`).
    pub hoster_wide: bool,
    /// The limit says another download is already transferring from this IP (`{ parallel: true }`).
    pub parallel_limit: bool,
    /// The call's proxy profile could not be reached: neither the hoster nor the plugin failed.
    pub proxy_down: bool,
}

impl PluginError {
    pub fn fatal(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Fatal,
            message: message.into(),
            wait_secs: None,
            hoster_wide: false,
            parallel_limit: false,
            proxy_down: false,
        }
    }
}

#[derive(Deserialize)]
struct InvokeResult {
    ok: bool,
    value: Option<serde_json::Value>,
    kind: Option<ErrorKind>,
    message: Option<String>,
    wait: Option<f64>,
    scope: Option<String>,
    parallel: Option<bool>,
}

async fn new_context() -> Result<(AsyncRuntime, AsyncContext)> {
    let rt = AsyncRuntime::new()?;
    rt.set_memory_limit(64 << 20).await;
    rt.set_max_stack_size(1 << 20).await;
    let ctx = AsyncContext::full(&rt).await?;
    Ok((rt, ctx))
}

/// Evaluates the plugin once and returns its metadata as JSON.
pub async fn read_meta(code: &str) -> Result<String> {
    let (rt, ctx) = new_context().await?;
    let deadline = Instant::now() + META_TIMEOUT;
    rt.set_interrupt_handler(Some(Box::new(move || Instant::now() > deadline)))
        .await;
    let code = code.to_string();
    ctx.async_with(async |ctx| {
        let run = || -> rquickjs::Result<String> {
            ctx.globals().set("__host_http", Func::from(|| ()))?;
            ctx.globals().set("__host_sleep", Func::from(|| ()))?;
            ctx.globals().set("__host_log", Func::from(|| ()))?;
            ctx.globals().set("__host_cookies", Func::from(|| ()))?;
            ctx.globals().set("__host_set_cookie", Func::from(|| ()))?;
            ctx.globals().set("__host_sha256", Func::from(|| ()))?;
            ctx.globals().set("__host_aes", Func::from(|| ()))?;
            ctx.globals().set("__host_crypto", Func::from(|| ()))?;
            ctx.globals().set("__host_captcha", Func::from(|| ()))?;
            ctx.globals().set("__host_password", Func::from(|| ()))?;
            ctx.eval::<(), _>(PRELUDE)?;
            ctx.eval::<(), _>(code.as_str())?;
            let meta: Function = ctx.globals().get("__haul_meta")?;
            meta.call(())
        };
        run().catch(&ctx).map_err(|e| anyhow!("{e}"))
    })
    // rquickjs 0.15: a queued job that throws cancels the closure (JobError)
    .await?
}

/// Calls `method(...args, ctx)` on the plugin and returns its JSON result.
#[cfg(test)]
pub async fn invoke(
    plugin_id: &str,
    code: &str,
    method: &str,
    args: serde_json::Value,
    env: serde_json::Value,
    clients: HttpClients,
) -> std::result::Result<serde_json::Value, PluginError> {
    invoke_with(plugin_id, code, method, args, env, clients, None).await
}

/// Like [`invoke`], with `ctx.captcha` answered by the user through `asker`.
pub async fn invoke_with(
    plugin_id: &str,
    code: &str,
    method: &str,
    args: serde_json::Value,
    env: serde_json::Value,
    clients: HttpClients,
    asker: Option<crate::captcha::Asker>,
) -> std::result::Result<serde_json::Value, PluginError> {
    invoke_timed(
        plugin_id,
        code,
        method,
        args,
        env,
        clients,
        asker,
        CALL_TIMEOUT,
    )
    .await
}

/// When a call has to be done; moves on while a person or a countdown is waited for.
type Deadline = Arc<std::sync::Mutex<tokio::time::Instant>>;

/// Waits for `what`, up to `extra` of it not counted against the call's time.
async fn uncounted<T>(deadline: &Deadline, extra: Duration, what: impl Future<Output = T>) -> T {
    *deadline.lock().unwrap() += extra;
    let started = tokio::time::Instant::now();
    let out = what.await;
    *deadline.lock().unwrap() -= extra.saturating_sub(started.elapsed());
    out
}

/// Tells the work on another thread that nobody waits for it any more.
#[derive(Default)]
struct StopOnDrop(Arc<std::sync::atomic::AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn invoke_timed(
    plugin_id: &str,
    code: &str,
    method: &str,
    args: serde_json::Value,
    env: serde_json::Value,
    clients: HttpClients,
    asker: Option<crate::captcha::Asker>,
    timeout: Duration,
) -> std::result::Result<serde_json::Value, PluginError> {
    // The time limit does not count time spent waiting for the user or a countdown.
    let deadline = Arc::new(std::sync::Mutex::new(tokio::time::Instant::now() + timeout));
    let fut = invoke_inner(
        plugin_id,
        code,
        method,
        args,
        env,
        clients,
        asker,
        deadline.clone(),
    );
    tokio::pin!(fut);
    let raw = loop {
        let until = *deadline.lock().unwrap();
        tokio::select! {
            r = &mut fut => break r,
            _ = tokio::time::sleep_until(until) => {
                if *deadline.lock().unwrap() <= tokio::time::Instant::now() {
                    return Err(PluginError {
                        kind: ErrorKind::Temporary,
                        message: crate::msg!("server_plugin_timeout"),
                        wait_secs: None,
                        hoster_wide: false,
                        parallel_limit: false,
                        proxy_down: false,
                    });
                }
            }
        }
    };
    let raw = match raw {
        Ok(raw) => raw,
        // Stopped by the interrupt handler: the same as running out of time at an `await`.
        Err(_) if *deadline.lock().unwrap() <= tokio::time::Instant::now() => {
            return Err(PluginError {
                kind: ErrorKind::Temporary,
                message: crate::msg!("server_plugin_timeout"),
                wait_secs: None,
                hoster_wide: false,
                parallel_limit: false,
                proxy_down: false,
            });
        }
        Err(e) => return Err(PluginError::fatal(format!("plugin error: {e}"))),
    };
    let res: InvokeResult = serde_json::from_str(&raw)
        .map_err(|e| PluginError::fatal(format!("bad plugin result: {e}")))?;
    if res.ok {
        Ok(res.value.unwrap_or(serde_json::Value::Null))
    } else {
        Err(PluginError {
            kind: res.kind.unwrap_or(ErrorKind::Fatal),
            message: res.message.unwrap_or_else(|| "unknown plugin error".into()),
            // At most a day: a hoster's number is not trusted blindly.
            wait_secs: res
                .wait
                .filter(|w| *w > 0.0)
                .map(|w| (w.ceil() as u64).min(86_400)),
            hoster_wide: res.scope.as_deref() == Some("hoster"),
            parallel_limit: res.parallel.unwrap_or(false),
            proxy_down: false,
        })
    }
}

#[expect(clippy::too_many_lines, reason = "older than the check, to be split")]
#[allow(clippy::too_many_arguments)]
async fn invoke_inner(
    plugin_id: &str,
    code: &str,
    method: &str,
    args: serde_json::Value,
    env: serde_json::Value,
    clients: HttpClients,
    asker: Option<crate::captcha::Asker>,
    deadline: Deadline,
) -> Result<String> {
    let (rt, ctx) = new_context().await?;
    // The timeout in `invoke_with` only fires when the script yields at an `await`;
    // the interrupt handler also stops a script stuck in synchronous code (a regex
    // backtracking on an unexpected page), which would otherwise hold a runtime thread.
    let d = deadline.clone();
    rt.set_interrupt_handler(Some(Box::new(move || {
        tokio::time::Instant::now() > *d.lock().unwrap()
    })))
    .await;
    let code = code.to_string();
    let method = method.to_string();
    let plugin_id = plugin_id.to_string();
    // Pages are kept per plugin and link (the call's first argument), for the latest call.
    // Only for `resolve`: the worker takes them after each one. Nobody takes those of other
    // calls, so they would pile up, and `checkAccount` pages carry the account's session.
    let page_key = (method == "resolve").then(|| {
        page_key(
            &plugin_id,
            args.get(0).and_then(|a| a.as_str()).unwrap_or(""),
        )
    });
    if let Some(key) = &page_key {
        PAGES.lock().unwrap().remove(key);
    }
    let args = args.to_string();
    let env = env.to_string();
    let clients = Arc::new(clients);
    let out = ctx.async_with(async |ctx| {
        let setup = || -> rquickjs::Result<Promise> {
            let g = ctx.globals();
            let (c, key) = (clients.clone(), page_key.clone());
            g.set(
                "__host_http",
                Func::from(Async(move |req: String| {
                    let (c, key) = (c.clone(), key.clone());
                    async move {
                        match do_http(&c, &req).await {
                            Ok(r) => {
                                let method = serde_json::from_str::<HttpReq>(&req).map(|q| q.method).unwrap_or_default();
                                if let Some(key) = &key {
                                    record_page(key, &method, &r);
                                }
                                serde_json::to_string(&r).unwrap_or_default()
                            }
                            Err(e) => serde_json::json!({ "error": format!("{e:#}"), "temporary": may_work_later(&e) }).to_string(),
                        }
                    }
                })),
            )?;
            let (a, d, c) = (asker.clone(), deadline.clone(), clients.clone());
            g.set(
                "__host_captcha",
                Func::from(Async(move |req: String| {
                    let asker = a.clone();
                    let deadline = d.clone();
                    let clients = c.clone();
                    async move {
                        let Some(asker) = asker else {
                            return serde_json::json!({ "error": "captchas are not available here" }).to_string();
                        };
                        let mut req: crate::captcha::CaptchaRequest = match serde_json::from_str(&req) {
                            Ok(r) => r,
                            Err(e) => return serde_json::json!({ "error": format!("bad captcha request: {e}") }).to_string(),
                        };
                        let grid = req.kind.eq_ignore_ascii_case("grid");
                        if grid || req.kind.eq_ignore_ascii_case("image") {
                            // The pictures belong to the plugin's session: load them with its cookies.
                            let loaded = async {
                                let url = req.image_url.as_deref().ok_or_else(|| anyhow!("no imageUrl"))?;
                                req.image = Some(fetch_image(&clients, &req, url).await?);
                                if grid {
                                    if req.image_urls.len() > crate::captcha::MAX_GRID_IMAGES {
                                        return Err(anyhow!("too many pictures ({})", req.image_urls.len()));
                                    }
                                    let pictures = req.image_urls.iter().map(|u| fetch_image(&clients, &req, u));
                                    req.images = futures::future::try_join_all(pictures).await?;
                                }
                                Ok::<(), anyhow::Error>(())
                            }
                            .await;
                            if let Err(e) = loaded {
                                return serde_json::json!({ "error": format!("captcha image: {e:#}") }).to_string();
                            }
                        }
                        // The person's time, and before that the solving service's.
                        let extra = crate::captcha::TIMEOUT + crate::solver::LIMIT;
                        let page = req.page_url.clone();
                        let answer = asker.captchas.request_answer(&asker, req);
                        match uncounted(&deadline, extra, answer).await {
                            Ok(answer) => {
                                if let Some(ua) = &answer.user_agent {
                                    clients.agents.remember(&page, ua);
                                }
                                serde_json::json!({ "token": answer.token }).to_string()
                            }
                            Err(e) => serde_json::json!({ "error": e }).to_string(),
                        }
                    }
                })),
            )?;
            let (a, d) = (asker.clone(), deadline.clone());
            g.set(
                "__host_password",
                // mode: `get` (saved or ask), `wrong` (forget, ask again), `forget`, `saved`.
                Func::from(Async(move |mode: String| {
                    let asker = a.clone();
                    let deadline = d.clone();
                    async move {
                        let Some((asker, password)) = asker.and_then(|a| a.password.clone().map(|p| (a, p))) else {
                            return if mode == "saved" {
                                "{}".to_string()
                            } else {
                                serde_json::json!({ "error": "unavailable" }).to_string()
                            };
                        };
                        if mode == "saved" {
                            return serde_json::json!({ "password": password.get() }).to_string();
                        }
                        let wrong = mode != "get";
                        if wrong {
                            password.set(None);
                        } else if let Some(saved) = password.get() {
                            return serde_json::json!({ "password": saved }).to_string();
                        }
                        if mode == "forget" {
                            return "{}".to_string();
                        }
                        let answer = asker.captchas.ask_password(&asker, wrong);
                        match uncounted(&deadline, crate::captcha::TIMEOUT, answer).await {
                            Ok(p) => {
                                password.set(Some(p.clone()));
                                serde_json::json!({ "password": p }).to_string()
                            }
                            Err(e) => serde_json::json!({ "error": e }).to_string(),
                        }
                    }
                })),
            )?;
            let d = deadline.clone();
            let waiting = Arc::new(std::sync::Mutex::new(MAX_WAITING));
            g.set(
                "__host_sleep",
                Func::from(Async(move |ms: f64| {
                    let (deadline, waiting) = (d.clone(), waiting.clone());
                    async move {
                        let wait = Duration::from_millis(ms.clamp(0.0, 600_000.0) as u64);
                        let extra = {
                            let mut left = waiting.lock().unwrap();
                            let extra = wait.min(*left);
                            *left -= extra;
                            extra
                        };
                        uncounted(&deadline, extra, tokio::time::sleep(wait)).await;
                    }
                })),
            )?;
            let id = plugin_id.clone();
            g.set(
                "__host_log",
                Func::from(move |level: String, msg: String| match level.as_str() {
                    "error" => tracing::error!(plugin = %id, "{msg}"),
                    "warn" => tracing::warn!(plugin = %id, "{msg}"),
                    "debug" => tracing::debug!(plugin = %id, "{msg}"),
                    _ => tracing::info!(plugin = %id, "{msg}"),
                }),
            )?;
            g.set(
                "__host_sha256",
                Func::from(|text: String| -> String {
                    use sha2::Digest;
                    hex::encode(sha2::Sha256::digest(text.as_bytes()))
                }),
            )?;
            g.set(
                "__host_aes",
                Func::from(|req: String| -> String {
                    match aes_decrypt(&req) {
                        Ok(out) => serde_json::json!({ "data": out }).to_string(),
                        Err(e) => serde_json::json!({ "error": format!("{e:#}") }).to_string(),
                    }
                }),
            )?;
            g.set(
                "__host_crypto",
                // Off the async runtime: PBKDF2 and the hashcash take a while.
                Func::from(Async(|op: String, args: String| async move {
                    let call = StopOnDrop::default();
                    let stop = call.0.clone();
                    let result = tokio::task::spawn_blocking(move || {
                        let args: serde_json::Value = serde_json::from_str(&args)?;
                        super::crypto::run(&op, &args, &stop)
                    })
                    .await;
                    match result {
                        Ok(Ok(out)) => serde_json::json!({ "data": out }).to_string(),
                        Ok(Err(e)) => serde_json::json!({ "error": format!("{e:#}") }).to_string(),
                        Err(e) => serde_json::json!({ "error": e.to_string() }).to_string(),
                    }
                })),
            )?;
            let jar = clients.jar.clone();
            g.set(
                "__host_cookies",
                Func::from(move |url: String| -> String {
                    let (Some(jar), Ok(url)) = (&jar, url::Url::parse(&url)) else {
                        return String::new();
                    };
                    jar.cookies(&url)
                        .and_then(|v| v.to_str().ok().map(str::to_string))
                        .unwrap_or_default()
                }),
            )?;
            let jar = clients.jar.clone();
            g.set(
                "__host_set_cookie",
                Func::from(move |url: String, cookie: String| {
                    if let (Some(jar), Ok(url), Ok(value)) =
                        (&jar, url::Url::parse(&url), HeaderValue::from_str(&cookie))
                    {
                        jar.set_cookies(&mut std::iter::once(&value), &url);
                    }
                }),
            )?;
            ctx.eval::<(), _>(PRELUDE)?;
            ctx.eval::<(), _>(code.as_str())?;
            let invoke: Function = g.get("__haul_invoke")?;
            invoke.call((method.as_str(), args.as_str(), env.as_str()))
        };
        let promise = setup().catch(&ctx).map_err(|e| anyhow!("{e}"))?;
        promise.into_future::<String>().await.catch(&ctx).map_err(|e| anyhow!("{e}"))
    })
    .await;
    drop(ctx);
    // Only clean-up: the result is in. idle() stops at a failed job; go on until the queue is empty.
    while rt.idle().await.is_err() {}
    // rquickjs 0.15: a queued job that throws cancels the closure (JobError)
    out?
}

/// Runs an untrusted snippet in an isolated QuickJS instance without any host functions,
/// with tight memory and time limits, and returns the string result of `expr`.
/// Used for the `jk` field of Click'n'Load 2.
pub fn eval_isolated(script: &str, expr: &str) -> Result<String> {
    let rt = Runtime::new()?;
    rt.set_memory_limit(16 << 20);
    rt.set_max_stack_size(256 << 10);
    let deadline = Instant::now() + Duration::from_secs(2);
    rt.set_interrupt_handler(Some(Box::new(move || Instant::now() > deadline)));
    let ctx = Context::full(&rt)?;
    ctx.with(|ctx| {
        let run = || -> rquickjs::Result<String> {
            ctx.eval::<(), _>(script)?;
            ctx.eval::<String, _>(expr)
        };
        run().catch(&ctx).map_err(|e| anyhow!("{e}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated_eval() {
        let s = eval_isolated("function f(){ return '31323334'; }", "f()").unwrap();
        assert_eq!(s, "31323334");
        assert!(eval_isolated("while(true){}", "1").is_err());
        assert!(
            eval_isolated("function f(){ return typeof __host_http; }", "f()").unwrap()
                == "undefined"
        );
    }

    /// The User-Agent solved for a subdomain is the one used there, whatever the order of the
    /// map; the parent site keeps its own.
    #[test]
    fn solver_agent_of_the_closest_site() {
        for _ in 0..64 {
            let agents = SolverAgents::default();
            agents.remember("https://example.com/a", "PARENT");
            agents.remember("https://dl.example.com/b", "SUB");
            assert_eq!(
                agents.for_url("https://dl.example.com/file").as_deref(),
                Some("SUB")
            );
            assert_eq!(
                agents.for_url("https://www.example.com/").as_deref(),
                Some("PARENT")
            );
        }
    }

    fn clients() -> HttpClients {
        HttpClients {
            follow: Client::new(),
            no_follow: Client::new(),
            jar: Some(Arc::default()),
            agents: Default::default(),
            proxy: None,
        }
    }

    const PLUGIN: &str = r#"
        var __plugin = { default: {
            id: "t", version: 2, matches: [/https?:\/\/t\.example\/(\w+)/i],
            async resolve(link, ctx) {
                await ctx.wait(0.01);
                ctx.log("resolving", link);
                const acc = ctx.account.get();
                return { url: link + "?u=" + (acc ? acc.user : "-") };
            },
            async check(link) { const e = new Error("gone"); e.haulKind = "offline"; throw e; },
        }};
    "#;

    #[tokio::test]
    async fn meta_and_invoke() {
        let meta: serde_json::Value =
            serde_json::from_str(&read_meta(PLUGIN).await.unwrap()).unwrap();
        assert_eq!(meta["id"], "t");
        assert_eq!(meta["matches"][0]["flags"], "i");
        let v = invoke(
            "t",
            PLUGIN,
            "resolve",
            serde_json::json!(["http://t.example/x"]),
            serde_json::json!({"pluginId": "t", "account": {"user": "bob"}}),
            clients(),
        )
        .await
        .unwrap();
        assert_eq!(v["url"], "http://t.example/x?u=bob");
        let e = invoke(
            "t",
            PLUGIN,
            "check",
            serde_json::json!(["x"]),
            serde_json::json!({}),
            clients(),
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Offline);
    }

    #[tokio::test]
    async fn synchronous_loop_hits_the_time_limit() {
        const BUSY: &str = r#"
            var __plugin = { default: {
                id: "busy", version: 1, matches: [/busy/],
                async resolve(link) { while (true) {} },
            }};
        "#;
        let started = std::time::Instant::now();
        let e = invoke_timed(
            "busy",
            BUSY,
            "resolve",
            serde_json::json!(["busy"]),
            serde_json::json!({}),
            clients(),
            None,
            Duration::from_millis(300),
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Temporary);
        assert!(started.elapsed() < Duration::from_secs(5));
        // A plugin that never finishes loading is stopped, too.
        assert!(read_meta("while (true) {}").await.is_err());
    }
}

#[cfg(test)]
mod bundled {
    use super::*;

    /// Runs the esbuild bundle of the ddownload plugin in QuickJS (skipped if not built).
    #[tokio::test]
    async fn ddownload_bundle_runs_in_quickjs() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/dist/ddownload.js"
        );
        let Ok(code) = std::fs::read_to_string(path) else {
            eprintln!("plugins/dist/ddownload.js not built, skipping");
            return;
        };
        let meta: serde_json::Value =
            serde_json::from_str(&read_meta(&code).await.unwrap()).unwrap();
        assert_eq!(meta["id"], "ddownload");
        // Free downloads without an account since plugin version 16: resolving without an account
        // goes to the hoster, which the plugin's own tests cover against recorded pages
        assert_eq!(meta["accountRequired"], false);
        assert_eq!(meta["hasCheckAccount"], true);
        assert!(meta["account"]["help"]["de"]
            .as_str()
            .unwrap()
            .contains("xfss"));
        assert!(meta["account"]["help"]["en"]
            .as_str()
            .unwrap()
            .contains("xfss"));
    }

    /// The 1fichier bundle's error handling in QuickJS: waits with their seconds, the link.
    #[tokio::test]
    async fn onefichier_bundle_in_quickjs() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/dist/1fichier.js"
        );
        let Ok(code) = std::fs::read_to_string(path) else {
            eprintln!("plugins/dist/1fichier.js not built, skipping");
            return;
        };
        let code = format!(
            r#"{code}
            __plugin.default.resolve = async (html) => {{
                if (html.startsWith("rows:")) return {{ url: JSON.stringify(__plugin.folderRows(html.slice(5))) }};
                const res = {{ status: 200, url: "https://1fichier.com/?x", body: html, file: false, headers: {{}} }};
                try {{ __plugin.checkErrors(res); }} catch (e) {{ return {{ url: e.haulKind + ":" + (e.haulWait || 0) }}; }}
                return {{ url: "link:" + __plugin.downloadLink(html) }};
            }};"#
        );
        let run = |html: &str| {
            let clients = HttpClients {
                follow: Client::new(),
                no_follow: Client::new(),
                jar: None,
                agents: Default::default(),
                proxy: None,
            };
            invoke(
                "1fichier",
                &code,
                "resolve",
                serde_json::json!([html]),
                serde_json::json!({}),
                clients,
            )
        };
        let url = |v: serde_json::Value| v["url"].as_str().unwrap().to_string();
        assert_eq!(
            url(run("<p> You must wait 7 minutes</p>").await.unwrap()),
            "temporary:420"
        );
        assert_eq!(
            url(run("<b> IP Locked</b>").await.unwrap()),
            "temporary:3600"
        );
        assert_eq!(
            url(run("<p> File not found !</p>").await.unwrap()),
            "offline:0"
        );
        assert_eq!(
            url(
                run(r#"<a href="https://a-1.1fichier.com/c1">Click here to download</a>"#)
                    .await
                    .unwrap()
            ),
            "link:https://a-1.1fichier.com/c1"
        );
        // Files of a password-protected folder, read from its HTML (JD's regex).
        let rows = url(
            run(r#"rows:<a href="https://1fichier.com/?abcde12345">a &amp; b.rar</a></td> <td>1.5 GB</td>"#)
                .await
                .unwrap(),
        );
        assert_eq!(
            rows,
            r#"[{"url":"https://1fichier.com/?abcde12345","name":"a & b.rar","size":1610612736}]"#
        );
    }

    /// mega.nz in QuickJS: base64url, AES-CBC through the host, UTF-8 names.
    #[tokio::test]
    async fn mega_bundle_in_quickjs() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins/dist/mega.js");
        let Ok(code) = std::fs::read_to_string(path) else {
            eprintln!("plugins/dist/mega.js not built, skipping");
            return;
        };
        let code = format!(
            r#"{code}
            __plugin.default.resolve = async (at, ctx) => ({{ url: __plugin.decryptAttr(ctx, at, [0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15]).n }});"#
        );
        let clients = HttpClients {
            follow: Client::new(),
            no_follow: Client::new(),
            jar: None,
            agents: Default::default(),
            proxy: None,
        };
        let v = invoke(
            "mega",
            &code,
            "resolve",
            serde_json::json!(["89W6_aLFeM6oXJnwA_xV97Rn5EDQ_Q2J-C0AFelRAPQ"]),
            serde_json::json!({}),
            clients,
        )
        .await
        .unwrap();
        assert_eq!(v["url"], "Film ä.rar");
    }

    /// `ctx.crypto.run` in QuickJS: async, off the runtime, errors as exceptions.
    #[tokio::test]
    async fn crypto_run_in_quickjs() {
        let code = r#"var __plugin = { default: { id: "c", version: 1, matches: [],
            async resolve(_, ctx) {
                const k = await ctx.crypto.run("pbkdf2Sha512", { password: "password", salt: "73616c74", iterations: 1, length: 8 });
                const m = await ctx.crypto.run("modPow", { base: "4", exp: "d", mod: ["7", "47"] });
                let err = "";
                try { await ctx.crypto.run("nope", {}); } catch (e) { err = String(e.message); }
                return { url: [k, m, err].join("|") };
            } } };"#;
        let clients = HttpClients {
            follow: Client::new(),
            no_follow: Client::new(),
            jar: None,
            agents: Default::default(),
            proxy: None,
        };
        let v = invoke(
            "c",
            code,
            "resolve",
            serde_json::json!(["x"]),
            serde_json::json!({}),
            clients,
        )
        .await
        .unwrap();
        assert_eq!(
            v["url"],
            "867f70cf1ade02cf|1bd|crypto nope: unknown crypto operation nope"
        );
    }

    /// Google Drive's confirm-link parsing in QuickJS (no URL class there).
    #[tokio::test]
    async fn gdrive_bundle_in_quickjs() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins/dist/gdrive.js");
        let Ok(code) = std::fs::read_to_string(path) else {
            eprintln!("plugins/dist/gdrive.js not built, skipping");
            return;
        };
        let code = format!(
            r#"{code}
            __plugin.default.resolve = async (html) => ({{ url: String(__plugin.confirmUrl(html, "https://drive.usercontent.google.com/download?id=x")) }});"#
        );
        let clients = HttpClients {
            follow: Client::new(),
            no_follow: Client::new(),
            jar: None,
            agents: Default::default(),
            proxy: None,
        };
        let html = r#"<form id="download-form" action="https://drive.usercontent.google.com/download" method="get"><input type="hidden" name="id" value="abc"><input type="hidden" name="confirm" value="t"></form>"#;
        let v = invoke(
            "gdrive",
            &code,
            "resolve",
            serde_json::json!([html]),
            serde_json::json!({}),
            clients,
        )
        .await
        .unwrap();
        assert_eq!(
            v["url"],
            "https://drive.usercontent.google.com/download?id=abc&confirm=t"
        );
        // Folder page: key pair (back reference), hex-escaped _DRIVE_ivd and the title.
        let code = format!(
            r#"{code}
            __plugin.default.resolve = async (html) => ({{ url: JSON.stringify([__plugin.webApiInfo(html), __plugin.folderTitle(html)]) }});"#
        );
        let page = r#"<title>Fotos \u00e4 &amp; mehr – Google Drive</title><script>x = ["AIzaSyKEY123rest","AIzaSyOTHER",null];
            window['_DRIVE_ivd'] = '\x5bnull,null,1234567890123,5,\x220ATeam12345\x22,null,null\x5d';</script>"#;
        let clients = HttpClients {
            follow: Client::new(),
            no_follow: Client::new(),
            jar: None,
            agents: Default::default(),
            proxy: None,
        };
        let v = invoke(
            "gdrive",
            &code,
            "resolve",
            serde_json::json!([page]),
            serde_json::json!({}),
            clients,
        )
        .await
        .unwrap();
        assert_eq!(
            v["url"],
            r#"[{"key":"AIzaSyKEY123rest","teamDriveId":"0ATeam12345"},"Fotos ä & mehr"]"#
        );
    }

    /// The gofile bundle declares `crawl`; `ctx.hash.sha256` works in QuickJS.
    #[tokio::test]
    async fn gofile_bundle_crawls_and_hashes() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins/dist/gofile.js");
        if let Ok(code) = std::fs::read_to_string(path) {
            let meta: serde_json::Value =
                serde_json::from_str(&read_meta(&code).await.unwrap()).unwrap();
            assert_eq!(meta["id"], "gofile");
            assert_eq!(meta["hasCrawl"], true);
            assert_eq!(meta["serial"], true);
            assert_eq!(meta["accountRequired"], false);
        }
        let code = r#"
            var __plugin = { default: { id: "h", version: 1, matches: [],
                async resolve(text, ctx) { return { url: ctx.hash.sha256(text) }; },
            }};
        "#;
        let clients = HttpClients {
            follow: Client::new(),
            no_follow: Client::new(),
            jar: None,
            agents: Default::default(),
            proxy: None,
        };
        let v = invoke(
            "h",
            code,
            "resolve",
            serde_json::json!(["abc"]),
            serde_json::json!({}),
            clients,
        )
        .await
        .unwrap();
        assert_eq!(
            v["url"],
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}

#[cfg(test)]
mod cookie_and_file_tests {
    use super::*;
    use axum::http::{header, HeaderMap};
    use axum::routing::get;

    #[tokio::test]
    async fn cookies_and_file_responses() {
        let app = axum::Router::new()
            .route(
                "/page",
                get(|h: HeaderMap| async move {
                    let sent = h
                        .get(header::COOKIE)
                        .map(|v| v.to_str().unwrap().to_string())
                        .unwrap_or_default();
                    ([(header::SET_COOKIE, "xfss=RENEWED; Path=/")], sent)
                }),
            )
            .route(
                "/file.bin",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "application/octet-stream")],
                        vec![0u8; 20 * 1024 * 1024],
                    )
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let jar: Arc<CookieStoreMutex> = Arc::default();
        let build = || {
            Client::builder()
                .cookie_provider(jar.clone())
                .build()
                .unwrap()
        };
        let clients = HttpClients {
            follow: build(),
            no_follow: build(),
            jar: Some(jar.clone()),
            agents: Default::default(),
            proxy: None,
        };
        let code = r#"
            var __plugin = { default: { id: "c", version: 1, matches: [],
                async resolve(base, ctx) {
                    ctx.cookies.set(base, "xfss=PASTED; Path=/");
                    const first = (await ctx.http.get(base + "/page")).body;
                    const second = (await ctx.http.get(base + "/page")).body;
                    const file = await ctx.http.get(base + "/file.bin");
                    return { url: [first, second, ctx.cookies.get(base), String(file.file), String(file.body.length)].join("|") };
                },
            }};
        "#;
        let v = invoke(
            "c",
            code,
            "resolve",
            serde_json::json!([base]),
            serde_json::json!({}),
            clients,
        )
        .await
        .unwrap();
        // 20 MB would exceed the page limit: the file is recognised without reading it.
        assert_eq!(v["url"], "xfss=PASTED|xfss=RENEWED|xfss=RENEWED|true|0");
    }

    /// Cloudflare's browser check on a GET goes to the solver: the plugin gets the solved page,
    /// the cookies land in its jar, and later requests to that site carry the solver's
    /// User-Agent instead of the plugin's.
    #[tokio::test]
    async fn cloudflare_check_goes_through_the_solver() {
        let app = axum::Router::new()
            .route(
                "/page",
                get(|h: HeaderMap| async move {
                    let cookie = h.get(header::COOKIE).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
                    let ua = h.get(header::USER_AGENT).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
                    if cookie.contains("cf_clearance=OK") && ua == "Mozilla/5.0 SolverBrowser" {
                        (axum::http::StatusCode::OK, [("cf-mitigated", "")], "the page".to_string())
                    } else {
                        (axum::http::StatusCode::FORBIDDEN, [("cf-mitigated", "challenge")], "<title>Just a moment...</title>".to_string())
                    }
                }),
            )
            .route(
                "/v1",
                axum::routing::post(|axum::Json(req): axum::Json<serde_json::Value>| async move {
                    let url = req["url"].as_str().unwrap().to_string();
                    axum::Json(serde_json::json!({
                        "status": "ok",
                        "message": "Challenge solved!",
                        "solution": {
                            "url": url, "status": 200, "response": "solved page",
                            "userAgent": "Mozilla/5.0 SolverBrowser",
                            "cookies": [{ "name": "cf_clearance", "value": "OK", "domain": "localhost", "path": "/", "httpOnly": true, "secure": false }]
                        }
                    }))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        // `localhost`: other tests talk to 127.0.0.1, which must keep their own User-Agent.
        let base = format!("http://localhost:{port}");
        // On this thread only: the engines of tests running alongside reset the shared solver.
        crate::cloudflare::set_test_solver(Some(&format!("127.0.0.1:{port}")));

        let jar: Arc<CookieStoreMutex> = Arc::default();
        let build = || {
            Client::builder()
                .cookie_provider(jar.clone())
                .build()
                .unwrap()
        };
        let clients = HttpClients {
            follow: build(),
            no_follow: build(),
            jar: Some(jar.clone()),
            agents: Default::default(),
            proxy: None,
        };
        let code = r#"
            var __plugin = { default: { id: "c", version: 1, matches: [],
                async resolve(base, ctx) {
                    const first = await ctx.http.get(base + "/page", { headers: { "User-Agent": "PluginUA" } });
                    const second = await ctx.http.get(base + "/page", { headers: { "User-Agent": "PluginUA" } });
                    return { url: [first.status, first.body, second.status, second.body, ctx.cookies.get(base)].join("|") };
                },
            }};
        "#;
        let v = invoke(
            "c",
            code,
            "resolve",
            serde_json::json!([base]),
            serde_json::json!({}),
            clients,
        )
        .await
        .unwrap();
        crate::cloudflare::set_test_solver(None);
        assert_eq!(v["url"], "200|solved page|200|the page|cf_clearance=OK");
        assert_eq!(
            crate::cloudflare::user_agent_for(&format!("{base}/file.bin")).as_deref(),
            Some("Mozilla/5.0 SolverBrowser")
        );
    }

    /// An image captcha is loaded with the plugin's cookies and shown as a data: URL; the typed
    /// text is the answer.
    #[tokio::test]
    async fn image_captcha_uses_the_session() {
        // The picture only for the session that loaded the page (like XFS).
        let app = axum::Router::new()
            .route(
                "/page",
                get(|| async { ([(header::SET_COOKIE, "sess=S1; Path=/")], "page") }),
            )
            .route(
                "/captchas/abc.jpg",
                get(|h: HeaderMap| async move {
                    let ok = h
                        .get(header::COOKIE)
                        .is_some_and(|v| v.to_str().unwrap().contains("sess=S1"))
                        && h.get(header::REFERER).is_some()
                        && h.get(header::USER_AGENT).is_some_and(|v| v == "PluginUA");
                    let jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];
                    if ok {
                        (axum::http::StatusCode::OK, jpeg)
                    } else {
                        (axum::http::StatusCode::FORBIDDEN, Vec::new())
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let jar: Arc<CookieStoreMutex> = Arc::default();
        let build = || {
            Client::builder()
                .cookie_provider(jar.clone())
                .build()
                .unwrap()
        };
        let clients = HttpClients {
            follow: build(),
            no_follow: build(),
            jar: Some(jar.clone()),
            agents: Default::default(),
            proxy: None,
        };
        let captchas = Arc::new(crate::captcha::Captchas::new(crate::events::Events::new()));
        let asker = crate::captcha::Asker {
            captchas: captchas.clone(),
            plugin_id: "c".into(),
            plugin_name: "C".into(),
            link: Some(format!("{base}/file")),
            name: None,
            password: None,
            holds: Default::default(),
        };
        let code = r#"
            var __plugin = { default: { id: "c", version: 1, matches: [],
                async resolve(base, ctx) {
                    await ctx.http.get(base + "/page");
                    const code = await ctx.captcha.solve({ kind: "image", imageUrl: base + "/captchas/abc.jpg",
                        pageUrl: base + "/page", headers: { "User-Agent": "PluginUA" } });
                    return { url: code };
                },
            }};
        "#;
        let solver = tokio::spawn({
            let captchas = captchas.clone();
            async move {
                loop {
                    if let Some(v) = captchas.list().pop() {
                        assert_eq!(v.kind, "image");
                        assert_eq!(
                            v.image.as_deref(),
                            Some("data:image/jpeg;base64,/9j/4AECAw==")
                        );
                        assert!(captchas.solve(&v.id, &v.secret, " x7k2 "));
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
        });
        let v = invoke_with(
            "c",
            code,
            "resolve",
            serde_json::json!([base]),
            serde_json::json!({}),
            clients,
            Some(asker),
        )
        .await
        .unwrap();
        solver.await.unwrap();
        assert_eq!(v["url"], "x7k2");
    }

    /// A grid captcha loads the example and every picture with the plugin's cookies; the
    /// answer is the chosen positions, and one outside the grid is refused.
    #[tokio::test]
    async fn grid_captcha_loads_every_picture() {
        let png = vec![0x89, b'P', b'N', b'G', 1, 2, 3];
        let picture = |name: &'static str| {
            let png = png.clone();
            get(move |h: HeaderMap| async move {
                let ok = h
                    .get(header::COOKIE)
                    .is_some_and(|v| v.to_str().unwrap().contains("sess=S1"));
                let _ = name;
                if ok {
                    (axum::http::StatusCode::OK, png)
                } else {
                    (axum::http::StatusCode::FORBIDDEN, Vec::new())
                }
            })
        };
        let app = axum::Router::new()
            .route(
                "/page",
                get(|| async { ([(header::SET_COOKIE, "sess=S1; Path=/")], "page") }),
            )
            .route("/x/example.png", picture("example"))
            .route("/x/a.png", picture("a"))
            .route("/x/b.png", picture("b"))
            .route("/x/c.png", picture("c"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let jar: Arc<CookieStoreMutex> = Arc::default();
        let build = || {
            Client::builder()
                .cookie_provider(jar.clone())
                .build()
                .unwrap()
        };
        let clients = HttpClients {
            follow: build(),
            no_follow: build(),
            jar: Some(jar.clone()),
            agents: Default::default(),
            proxy: None,
        };
        let captchas = Arc::new(crate::captcha::Captchas::new(crate::events::Events::new()));
        let asker = crate::captcha::Asker {
            captchas: captchas.clone(),
            plugin_id: "g".into(),
            plugin_name: "G".into(),
            link: Some(format!("{base}/file")),
            name: None,
            password: None,
            holds: Default::default(),
        };
        let code = r#"
            var __plugin = { default: { id: "g", version: 1, matches: [],
                async resolve(base, ctx) {
                    await ctx.http.get(base + "/page");
                    const code = await ctx.captcha.solve({ kind: "grid", imageUrl: base + "/x/example.png",
                        imageUrls: [base + "/x/a.png", base + "/x/b.png", base + "/x/c.png"],
                        columns: 2, pageUrl: base + "/page" });
                    return { url: code };
                },
            }};
        "#;
        let solver = tokio::spawn({
            let captchas = captchas.clone();
            async move {
                loop {
                    if let Some(v) = captchas.list().pop() {
                        assert_eq!(v.kind, "grid");
                        assert_eq!(v.images.len(), 3);
                        assert_eq!(v.columns, Some(2));
                        assert_eq!(
                            v.image.as_deref(),
                            Some("data:image/png;base64,iVBORwECAw==")
                        );
                        // Outside the grid, twice, not a number: refused, the question stays.
                        for bad in ["4", "0", "1,1", "a", "1,,2"] {
                            assert!(!captchas.solve(&v.id, &v.secret, bad), "{bad}");
                        }
                        assert!(captchas.solve(&v.id, &v.secret, " 1,3 "));
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
        });
        let v = invoke_with(
            "g",
            code,
            "resolve",
            serde_json::json!([base]),
            serde_json::json!({}),
            clients,
            Some(asker),
        )
        .await
        .unwrap();
        solver.await.unwrap();
        assert_eq!(v["url"], "1,3");
    }
}

#[cfg(test)]
mod empty_post_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A POST with an empty body says `Content-Length: 0`, like JD's `postPage(url, "")`:
    /// Google answers a POST without it with 411 "Length Required" (Drive's quick link check,
    /// 2026-09-30).
    #[tokio::test]
    async fn empty_post_sends_content_length_zero() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut heads = Vec::new();
            for _ in 0..2 {
                let (mut s, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let mut got = Vec::new();
                while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = s.read(&mut buf).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    got.extend_from_slice(&buf[..n]);
                }
                heads.push(String::from_utf8_lossy(&got).to_lowercase());
                s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok")
                    .await
                    .unwrap();
            }
            heads
        });
        let clients = HttpClients {
            follow: Client::new(),
            no_follow: Client::new(),
            jar: None,
            agents: Default::default(),
            proxy: None,
        };
        for body in [r#""body":"","#, ""] {
            let raw = format!(
                r#"{{"method":"POST","url":"http://{addr}/uc?id=x",{body}"headers":{{}}}}"#
            );
            let res = do_http(&clients, &raw).await.unwrap();
            assert_eq!(res.status, 200);
        }
        for head in server.await.unwrap() {
            assert!(head.starts_with("post /uc?id=x"), "{head}");
            assert!(head.contains("\r\ncontent-length: 0\r\n"), "{head}");
        }
    }
    /// A binary answer is a file unless the plugin wants the page (Drive's quick link check
    /// comes as `application/binary` after a 307, 2026-09-30).
    #[tokio::test]
    async fn page_option_reads_a_binary_answer() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let _ = s.read(&mut buf).await.unwrap();
                let body = ")]}'\n{\"fileName\":\"a.bin\"}";
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/binary\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                s.write_all(head.as_bytes()).await.unwrap();
                s.write_all(body.as_bytes()).await.unwrap();
            }
        });
        let clients = HttpClients {
            follow: Client::new(),
            no_follow: Client::new(),
            jar: None,
            agents: Default::default(),
            proxy: None,
        };
        let url = format!("http://{addr}/uc");
        let file = do_http(
            &clients,
            &format!(r#"{{"method":"POST","url":"{url}","body":""}}"#),
        )
        .await
        .unwrap();
        assert!(file.file && file.body.is_empty());
        let page = do_http(
            &clients,
            &format!(r#"{{"method":"POST","url":"{url}","body":"","page":true}}"#),
        )
        .await
        .unwrap();
        assert!(!page.file);
        assert!(
            page.body.ends_with(r#"{"fileName":"a.bin"}"#),
            "{}",
            page.body
        );
    }
}
