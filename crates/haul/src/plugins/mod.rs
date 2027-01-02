#[cfg(test)]
mod address_tests;
mod crypto;
pub mod host;
#[cfg(test)]
mod network_tests;
#[cfg(test)]
mod time_tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use anyhow::{anyhow, Result};
use regex::Regex;
use reqwest::Client;

use crate::engine::{Holds, Turns};
use crate::proxy::ProxyProfile;
use reqwest_cookie_store::CookieStoreMutex;
use serde::{Deserialize, Serialize};

pub use host::{ErrorKind, HttpClients, PluginError};

use crate::db::Account;

/// The plugins built into the binary (`bun run build:plugins`), for installs without
/// `HAUL_BUILTIN_PLUGINS` (the release binary). Empty when the plugins were not built.
#[derive(rust_embed::RustEmbed)]
#[folder = "../../plugins/dist"]
struct Embedded;

/// How many links one `checkMany` call gets at most.
pub const CHECK_MANY: usize = 100;

/// Sent to hosters: their plugins act like a browser, page by page.
pub const USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36";
/// Sent for links without a plugin. Haul opens those without the page they stand on, which no
/// browser does: hotlink protection refuses a browser there and serves a download program.
const DIRECT_USER_AGENT: &str = concat!("Haul/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Meta {
    id: String,
    name: String,
    version: serde_json::Value,
    matches: Vec<MatchSpec>,
    #[serde(default)]
    domains: Vec<String>,
    account_required: bool,
    #[serde(default)]
    account: Option<AccountForm>,
    has_check: bool,
    #[serde(default)]
    has_check_many: bool,
    has_check_account: bool,
    #[serde(default)]
    has_crawl: bool,
    #[serde(default)]
    folders: Vec<MatchSpec>,
    #[serde(default)]
    serial: bool,
    #[serde(default)]
    max_free_downloads: Option<usize>,
    #[serde(default)]
    free_parallel_after_secs: Option<u64>,
    #[serde(default)]
    crawl_with_account: bool,
    #[serde(default)]
    multihoster: bool,
}

/// Labels and hint for the account form, provided by the plugin.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountForm {
    /// Each a string or `{ "de": …, "en": … }`; the UI picks the language.
    pub user_label: Option<serde_json::Value>,
    pub secret_label: Option<serde_json::Value>,
    pub help: Option<serde_json::Value>,
    /// The secret is several lines (e.g. exported browser cookies): a text area in the UI.
    #[serde(default)]
    pub secret_multiline: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MatchSpec {
    pub source: String,
    pub flags: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plugin {
    pub id: String,
    pub name: String,
    pub version: String,
    pub matches: Vec<MatchSpec>,
    /// The hoster's domains, for the UI.
    pub domains: Vec<String>,
    pub account_required: bool,
    pub account: Option<AccountForm>,
    pub has_check: bool,
    /// `checkMany` answers for up to [`CHECK_MANY`] links in one call.
    pub has_check_many: bool,
    pub has_check_account: bool,
    pub has_crawl: bool,
    /// The links `crawl` expands; empty: it gets every link.
    pub folders: Vec<MatchSpec>,
    /// Calls without an account run one at a time as well.
    pub serial: bool,
    /// Maximum simultaneous free transfers per exit IP / proxy profile; none = unlimited.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_free_downloads: Option<usize>,
    /// Elapsed seconds before one queued free download may probe in parallel while active.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_parallel_after_secs: Option<u64>,
    /// `crawl` gets the account too, e.g. to list private folders (JD's crawlers log in).
    pub crawl_with_account: bool,
    /// A multihoster (debrid service): its accounts download links of other hosters, those in
    /// the `hosts` its `checkAccount` lists.
    pub multihoster: bool,
    pub builtin: bool,
    pub file: PathBuf,
    /// A custom plugin that hides the built-in one with the same id.
    pub replaces: Option<Replaced>,
    #[serde(skip)]
    regexes: Vec<Regex>,
    #[serde(skip)]
    folder_regexes: Vec<Regex>,
    #[serde(skip)]
    code: Arc<String>,
}

/// The built-in plugin a custom one hides; `newer` when the built-in version is higher, i.e.
/// the custom copy is probably outdated.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Replaced {
    pub version: String,
    pub file: PathBuf,
    pub newer: bool,
}

/// `8` > `7`, `1.10` > `1.9`; `None` if either is not a dotted number.
fn version_newer(a: &str, b: &str) -> Option<bool> {
    let parse =
        |v: &str| -> Option<Vec<u64>> { v.trim().split('.').map(|p| p.parse().ok()).collect() };
    Some(parse(a)? > parse(b)?)
}

impl Plugin {
    pub fn code(&self) -> Arc<String> {
        self.code.clone()
    }

    /// Whether `crawl` has to look at the link before it can be checked or loaded.
    pub fn crawls(&self, url: &str) -> bool {
        self.has_crawl
            && (self.folder_regexes.is_empty()
                || self.folder_regexes.iter().any(|r| r.is_match(url)))
    }

    pub fn matches(&self, url: &str) -> bool {
        self.regexes.iter().any(|r| r.is_match(url))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LoadError {
    pub file: PathBuf,
    pub error: String,
}

/// What `check` returns: online state and, if known, name and size.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct CheckResult {
    pub online: Option<bool>,
    pub name: Option<String>,
    pub size: Option<i64>,
    #[serde(default)]
    pub hash: Option<crate::engine::hash::HashSpec>,
}

/// What `resolve` returns: a direct URL the core can download.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resolved {
    pub url: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub cookies: Option<serde_json::Value>,
    pub name: Option<String>,
    pub size: Option<i64>,
    pub max_connections: Option<u32>,
    /// `false`: the server refuses Range requests (RapidGator's free links answer them with
    /// HTTP 400). The core asks for the whole file, with one connection, and starts over
    /// instead of resuming.
    #[serde(default)]
    pub ranges: Option<bool>,
    /// Explicitly marks whether this direct URL is a free transfer (`true`) or not (`false`).
    #[serde(default)]
    pub free: Option<bool>,
    /// The hoster sends the file encrypted (mega.nz): decrypted while writing.
    #[serde(default)]
    pub decrypt: Option<crate::engine::crypt::DecryptSpec>,
    /// The hoster's checksum of the (decrypted) file, verified after the download.
    #[serde(default)]
    pub hash: Option<crate::engine::hash::HashSpec>,
}

impl Resolved {
    /// Cookies as a single `Cookie` header value.
    pub fn cookie_header(&self) -> Option<String> {
        match self.cookies.as_ref()? {
            serde_json::Value::String(s) if !s.is_empty() => Some(s.clone()),
            serde_json::Value::Object(map) if !map.is_empty() => Some(
                map.iter()
                    .map(|(k, v)| {
                        format!(
                            "{k}={}",
                            v.as_str()
                                .map(str::to_string)
                                .unwrap_or_else(|| v.to_string())
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("; "),
            ),
            _ => None,
        }
    }
}

/// What `crawl` returns: the files behind a folder link.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CrawlResult {
    pub package_name: Option<String>,
    pub files: Vec<CrawledFile>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CrawledFile {
    pub url: String,
    pub name: Option<String>,
    pub size: Option<i64>,
    #[serde(default)]
    pub hash: Option<crate::engine::hash::HashSpec>,
    /// Folder of the file below the crawled folder (`CD1/Extras`), kept in the package folder.
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AccountInfo {
    pub valid: bool,
    pub premium: Option<bool>,
    pub traffic_left: Option<i64>,
    pub valid_until: Option<i64>,
    pub message: Option<String>,
    /// Multihosters: the domains the account downloads from.
    pub hosts: Option<Vec<String>>,
}

/// Decrypted account handed to plugins.
#[derive(Debug, Clone, Serialize)]
pub struct AccountCreds {
    pub id: i64,
    pub user: String,
    pub secret: String,
    /// What the last check said; not for the plugin.
    #[serde(skip)]
    pub premium: Option<bool>,
    /// Remaining traffic in bytes from the last check, if known.
    #[serde(skip)]
    pub traffic_left: Option<i64>,
    /// Timestamp (ms) of the last check.
    #[serde(skip)]
    pub checked_at: Option<i64>,
}

impl AccountCreds {
    pub fn from_account(a: &Account, secret: String) -> Self {
        Self {
            id: a.id,
            user: a.user.clone(),
            secret,
            premium: a.premium,
            traffic_left: a.traffic_left,
            checked_at: a.checked_at,
        }
    }
}

pub struct PluginManager {
    dirs: Vec<(PathBuf, bool)>,
    /// Load the plugins built into the binary first, as built-in ones.
    embedded: bool,
    plugins: RwLock<Vec<Arc<Plugin>>>,
    errors: RwLock<Vec<LoadError>>,
    /// Cookie jars per plugin and account, so logins survive between calls.
    clients: Mutex<HashMap<String, Session>>,
    direct: HttpClients,
    /// Clients for links without a plugin, per proxy profile (id → fingerprint, clients).
    direct_proxied: Mutex<HashMap<i64, (String, HttpClients)>>,
    user_agent: String,
    /// For links without a plugin.
    direct_user_agent: String,
    /// Captchas for the user to solve; unset in tests that do not need them.
    captchas: std::sync::OnceLock<Arc<crate::captcha::Captchas>>,
}

/// HTTP clients of one plugin + account and the cookie store they share.
struct Session {
    clients: HttpClients,
    /// [`ProxyProfile::fingerprint`] the clients were built for.
    proxy_fp: String,
    cookies: Arc<CookieStoreMutex>,
    /// Plugin calls of one account run one after another, like JD's `synchronized (account)`:
    /// parallel logins or page loads of the same session confuse some hosters.
    turns: Arc<Turns>,
}

/// One session per plugin, account and proxy profile: cookies of a login are often tied to the
/// IP, so the same account through two proxies must not share them.
/// How long a download waits before it tries a proxy that could not be reached again.
pub const PROXY_RETRY_SECS: u64 = 30;

fn session_key(plugin: &str, account: Option<i64>, proxy: Option<&ProxyProfile>) -> String {
    format!(
        "{plugin}:{}:{}",
        account.map(|a| a.to_string()).unwrap_or_default(),
        proxy.map(|p| p.id.to_string()).unwrap_or_default()
    )
}

/// `proxy`: every request goes through it and never around it, so a dead proxy is an error.
fn build_clients(
    user_agent: &str,
    jar: Option<Arc<CookieStoreMutex>>,
    proxy: Option<&ProxyProfile>,
) -> HttpClients {
    let build = |follow: bool| {
        let mut b = Client::builder()
            .user_agent(user_agent)
            .connect_timeout(Duration::from_secs(20))
            .redirect(if follow {
                reqwest::redirect::Policy::limited(10)
            } else {
                reqwest::redirect::Policy::none()
            });
        if let Some(proxy) = proxy {
            b = b.proxy(proxy.to_reqwest());
        }
        if let Some(jar) = &jar {
            b = b.cookie_provider(jar.clone());
        }
        b.build().expect("http client")
    };
    HttpClients {
        follow: build(true),
        no_follow: build(false),
        jar,
        agents: Default::default(),
        proxy: proxy.map(|p| host::ProxyRoute {
            name: Arc::from(p.name.as_str()),
            down: Default::default(),
        }),
    }
}

fn to_regex(m: &MatchSpec) -> Result<Regex> {
    let mut prefix = String::new();
    for f in m.flags.chars() {
        match f {
            'i' => prefix.push_str("(?i)"),
            's' => prefix.push_str("(?s)"),
            'm' => prefix.push_str("(?m)"),
            _ => {}
        }
    }
    // JS escapes `/` inside regex literals; Rust's regex does not need it.
    let source = m.source.replace("\\/", "/");
    Ok(Regex::new(&format!("{prefix}{source}"))?)
}

impl PluginManager {
    /// `dirs` in load order; later directories override plugins with the same id.
    /// `user_agent` overrides both defaults: the browser's for hosters and Haul's own for links
    /// without a plugin.
    pub fn new(dirs: Vec<(PathBuf, bool)>, user_agent: Option<String>) -> Self {
        let direct_user_agent = user_agent
            .clone()
            .unwrap_or_else(|| DIRECT_USER_AGENT.to_string());
        let user_agent = user_agent.unwrap_or_else(|| USER_AGENT.to_string());
        Self {
            dirs,
            embedded: false,
            plugins: RwLock::new(Vec::new()),
            errors: RwLock::new(Vec::new()),
            clients: Mutex::new(HashMap::new()),
            direct: build_clients(&direct_user_agent, Some(Arc::default()), None),
            direct_proxied: Mutex::new(HashMap::new()),
            user_agent,
            direct_user_agent,
            captchas: std::sync::OnceLock::new(),
        }
    }

    /// Also loads the plugins built into the binary, before `dirs`.
    pub fn with_embedded(mut self) -> Self {
        self.embedded = true;
        self
    }

    /// Lets plugins ask the user for captchas (`ctx.captcha.solve`).
    pub fn set_captchas(&self, captchas: Arc<crate::captcha::Captchas>) {
        let _ = self.captchas.set(captchas);
    }

    /// The user's questions, for the engine's own (archive passwords); `None` in tests.
    pub fn captchas(&self) -> Option<Arc<crate::captcha::Captchas>> {
        self.captchas.get().cloned()
    }

    pub async fn reload(&self) {
        let mut by_id: HashMap<String, Arc<Plugin>> = HashMap::new();
        let mut errors = Vec::new();
        // (file, built-in, code), in load order.
        let mut sources: Vec<(PathBuf, bool, std::io::Result<String>)> = Vec::new();
        if self.embedded {
            let mut names: Vec<_> = Embedded::iter().filter(|n| n.ends_with(".js")).collect();
            names.sort();
            for name in names {
                let code = Embedded::get(&name)
                    .map(|f| String::from_utf8_lossy(&f.data).into_owned())
                    .ok_or_else(|| std::io::ErrorKind::NotFound.into());
                sources.push((PathBuf::from(format!("built-in/{name}")), true, code));
            }
        }
        for (dir, builtin) in &self.dirs {
            let mut files: Vec<PathBuf> = match std::fs::read_dir(dir) {
                Ok(rd) => rd
                    .filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.extension().is_some_and(|e| e == "js"))
                    .collect(),
                Err(_) => continue,
            };
            files.sort();
            for file in files {
                let code = tokio::fs::read_to_string(&file).await;
                sources.push((file, *builtin, code));
            }
        }
        for (file, builtin, code) in sources {
            let loaded = match code {
                Ok(code) => load_plugin(code, &file, builtin).await,
                Err(e) => Err(e.into()),
            };
            match loaded {
                Ok(mut p) => {
                    tracing::info!(id = %p.id, version = %p.version, file = %file.display(), "plugin loaded");
                    if let Some(old) = by_id.get(&p.id).filter(|old| old.builtin && !p.builtin) {
                        let newer = version_newer(&old.version, &p.version).unwrap_or(false);
                        if newer {
                            tracing::warn!(
                                id = %p.id,
                                custom = %p.version,
                                builtin = %old.version,
                                "custom plugin hides a newer built-in one"
                            );
                        }
                        p.replaces = Some(Replaced {
                            version: old.version.clone(),
                            file: old.file.clone(),
                            newer,
                        });
                    }
                    by_id.insert(p.id.clone(), Arc::new(p));
                }
                Err(e) => {
                    tracing::warn!(file = %file.display(), "plugin failed to load: {e:#}");
                    errors.push(LoadError {
                        file,
                        error: format!("{e:#}"),
                    });
                }
            }
        }
        let mut list: Vec<_> = by_id.into_values().collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        *self.plugins.write().unwrap() = list;
        *self.errors.write().unwrap() = errors;
    }

    pub fn user_agent(&self) -> &str {
        &self.user_agent
    }

    pub fn list(&self) -> Vec<Arc<Plugin>> {
        self.plugins.read().unwrap().clone()
    }

    pub fn errors(&self) -> Vec<LoadError> {
        self.errors.read().unwrap().clone()
    }

    pub fn get(&self, id: &str) -> Option<Arc<Plugin>> {
        self.plugins
            .read()
            .unwrap()
            .iter()
            .find(|p| p.id == id)
            .cloned()
    }

    pub fn find_for(&self, url: &str) -> Option<Arc<Plugin>> {
        self.plugins
            .read()
            .unwrap()
            .iter()
            .find(|p| p.matches(url))
            .cloned()
    }

    /// Clients for plain HTTP downloads without a plugin, through `proxy` if given.
    pub fn direct_clients(&self, proxy: Option<&ProxyProfile>) -> HttpClients {
        let Some(proxy) = proxy else {
            return self.direct.clone();
        };
        let mut cache = self.direct_proxied.lock().unwrap();
        let fp = proxy.fingerprint();
        match cache.get(&proxy.id) {
            Some((cached, clients)) if *cached == fp => clients.clone(),
            _ => {
                let clients =
                    build_clients(&self.direct_user_agent, Some(Arc::default()), Some(proxy));
                cache.insert(proxy.id, (fp, clients.clone()));
                clients
            }
        }
    }

    /// Clients with the cookie jar of `plugin` + `account` (+ `proxy`).
    pub fn clients_for(
        &self,
        plugin: &str,
        account: Option<i64>,
        proxy: Option<&ProxyProfile>,
    ) -> HttpClients {
        self.session_parts(plugin, account, proxy).0
    }

    fn session_parts(
        &self,
        plugin: &str,
        account: Option<i64>,
        proxy: Option<&ProxyProfile>,
    ) -> (HttpClients, Arc<Turns>) {
        let mut sessions = self.clients.lock().unwrap();
        let s = sessions
            .entry(session_key(plugin, account, proxy))
            .or_insert_with(|| self.new_session(cookie_store::CookieStore::default(), proxy));
        // A profile whose address or login changed: new clients, same cookies.
        let fp = proxy.map(ProxyProfile::fingerprint).unwrap_or_default();
        if s.proxy_fp != fp {
            s.clients = build_clients(&self.user_agent, Some(s.cookies.clone()), proxy);
            s.proxy_fp = fp;
        }
        // A renamed profile keeps its clients; its errors name it as it is called now.
        if let (Some(p), Some(route)) = (proxy, s.clients.proxy.as_mut()) {
            if *route.name != *p.name {
                route.name = Arc::from(p.name.as_str());
            }
        }
        (s.clients.clone(), s.turns.clone())
    }

    fn new_session(
        &self,
        store: cookie_store::CookieStore,
        proxy: Option<&ProxyProfile>,
    ) -> Session {
        let cookies = Arc::new(CookieStoreMutex::new(store));
        Session {
            clients: build_clients(&self.user_agent, Some(cookies.clone()), proxy),
            proxy_fp: proxy.map(ProxyProfile::fingerprint).unwrap_or_default(),
            cookies,
            turns: Arc::default(),
        }
    }

    /// Whether this account's session (through `proxy`) is already in memory.
    pub fn has_session(&self, plugin: &str, account: i64, proxy: Option<&ProxyProfile>) -> bool {
        self.clients
            .lock()
            .unwrap()
            .contains_key(&session_key(plugin, Some(account), proxy))
    }

    /// Restores an account's cookies saved by [`Self::session_json`], e.g. after a restart. A
    /// session that is there by now stays: another call has restored it and may have logged in.
    pub fn restore_session(
        &self,
        plugin: &str,
        account: i64,
        proxy: Option<&ProxyProfile>,
        json: &str,
    ) -> Result<()> {
        let store =
            cookie_store::serde::json::load_all(json.as_bytes()).map_err(|e| anyhow!("{e}"))?;
        let session = self.new_session(store, proxy);
        self.clients
            .lock()
            .unwrap()
            .entry(session_key(plugin, Some(account), proxy))
            .or_insert(session);
        Ok(())
    }

    /// All cookies of an account's session (including session cookies), to persist them.
    pub fn session_json(
        &self,
        plugin: &str,
        account: i64,
        proxy: Option<&ProxyProfile>,
    ) -> Option<String> {
        let cookies = self
            .clients
            .lock()
            .unwrap()
            .get(&session_key(plugin, Some(account), proxy))?
            .cookies
            .clone();
        let store = cookies.lock().ok()?;
        let mut out = Vec::new();
        cookie_store::serde::json::save_incl_expired_and_nonpersistent(&store, &mut out).ok()?;
        String::from_utf8(out).ok()
    }

    /// Drops the cookie jars of an account (through every proxy), e.g. after its credentials
    /// changed.
    pub fn forget_account(&self, plugin: &str, account: i64) {
        let prefix = format!("{plugin}:{account}:");
        self.clients
            .lock()
            .unwrap()
            .retain(|key, _| !key.starts_with(&prefix));
    }

    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        plugin: &Plugin,
        method: &str,
        args: serde_json::Value,
        account: Option<&AccountCreds>,
        proxy: Option<&ProxyProfile>,
        job: Option<&Job<'_>>,
    ) -> std::result::Result<T, PluginError> {
        self.call_with(plugin, method, args, account, proxy, job, true)
            .await
    }

    /// `ask`: whether the call may ask a person or the solving service for a captcha.
    #[expect(clippy::too_many_arguments, reason = "the call and what it runs with")]
    async fn call_with<T: serde::de::DeserializeOwned>(
        &self,
        plugin: &Plugin,
        method: &str,
        args: serde_json::Value,
        account: Option<&AccountCreds>,
        proxy: Option<&ProxyProfile>,
        job: Option<&Job<'_>>,
        ask: bool,
    ) -> std::result::Result<T, PluginError> {
        let env = serde_json::json!({
            "pluginId": plugin.id,
            "account": account,
            // With free downloads switched off an account that cannot download for premium
            // right now must not fall back to a guest download.
            "freeFallback": job.is_none_or(|j| j.free_fallback),
        });
        let (mut clients, turns) = self.session_parts(&plugin.id, account.map(|a| a.id), proxy);
        // Own flag per call: parallel calls of one session do not blame each other.
        let proxy_down = clients.proxy.as_mut().map(|p| {
            p.down = Default::default();
            (p.name.clone(), p.down.clone())
        });
        let slot = job.and_then(|j| j.slot);
        let turns = (account.is_some() || plugin.serial).then_some(turns);
        let _turn = match &turns {
            Some(turns) => Some(turns.take(slot).await),
            None => None,
        };
        let captchas = self.captchas.get().filter(|_| ask);
        let asker = captchas.map(|c| crate::captcha::Asker {
            captchas: c.clone(),
            plugin_id: plugin.id.clone(),
            plugin_name: plugin.name.clone(),
            link: args.get(0).and_then(|v| v.as_str()).map(str::to_string),
            name: job.and_then(|j| j.name.map(str::to_string)),
            password: job.map(|j| j.password.clone()),
            holds: Holds {
                slot: slot.cloned(),
                turns: turns.clone(),
            },
        });
        let solved = asker.as_ref().map(|a| {
            (
                a.captchas.solver.clone(),
                crate::solver::tries_key(&a.plugin_id, a.link.as_deref()),
            )
        });
        let value = host::invoke_with(&plugin.id, &plugin.code, method, args, env, clients, asker)
            .await
            .map_err(|e| match &proxy_down {
                // The proxy is down, not the hoster: wait and try again, no failure.
                Some((name, down)) if down.load(std::sync::atomic::Ordering::Relaxed) => {
                    PluginError {
                        kind: ErrorKind::Temporary,
                        message: crate::msg!("server_proxy_unreachable", proxy = name),
                        wait_secs: Some(PROXY_RETRY_SECS),
                        hoster_wide: false,
                        parallel_limit: false,
                        proxy_down: true,
                    }
                }
                _ => e,
            })?;
        // The call went through: whatever the solving service answered in it was right.
        if let Some((solver, tries)) = solved {
            solver.succeeded(&tries);
        }
        serde_json::from_value(value).map_err(|e| {
            PluginError::fatal(format!(
                "{} returned an unexpected value from {method}: {e}",
                plugin.id
            ))
        })
    }

    pub async fn check(
        &self,
        plugin: &Plugin,
        link: &str,
        account: Option<&AccountCreds>,
        proxy: Option<&ProxyProfile>,
    ) -> std::result::Result<CheckResult, PluginError> {
        self.call(
            plugin,
            "check",
            serde_json::json!([link]),
            account,
            proxy,
            None,
        )
        .await
    }

    /// Asks about up to [`CHECK_MANY`] links at once. One answer per link, in their order; `None`
    /// where the hoster said nothing.
    pub async fn check_many(
        &self,
        plugin: &Plugin,
        links: &[&str],
        proxy: Option<&ProxyProfile>,
    ) -> std::result::Result<Vec<Option<CheckResult>>, PluginError> {
        let args = serde_json::json!([links]);
        self.call(plugin, "checkMany", args, None, proxy, None)
            .await
    }

    /// Expands a folder link into its files; runs without an account.
    /// `account`: only for plugins with `crawl_with_account`.
    pub async fn crawl(
        &self,
        plugin: &Plugin,
        link: &str,
        account: Option<&AccountCreds>,
        proxy: Option<&ProxyProfile>,
        job: &Job<'_>,
    ) -> std::result::Result<CrawlResult, PluginError> {
        let account = account.filter(|_| plugin.crawl_with_account);
        self.call(
            plugin,
            "crawl",
            serde_json::json!([link]),
            account,
            proxy,
            Some(job),
        )
        .await
    }

    pub async fn resolve(
        &self,
        plugin: &Plugin,
        link: &str,
        account: Option<&AccountCreds>,
        proxy: Option<&ProxyProfile>,
        job: &Job<'_>,
    ) -> std::result::Result<Resolved, PluginError> {
        self.call(
            plugin,
            "resolve",
            serde_json::json!([link]),
            account,
            proxy,
            Some(job),
        )
        .await
    }

    pub async fn check_account(
        &self,
        plugin: &Plugin,
        account: &AccountCreds,
        ask: bool,
    ) -> std::result::Result<AccountInfo, PluginError> {
        self.call_with(
            plugin,
            "checkAccount",
            serde_json::json!([]),
            Some(account),
            None,
            None,
            ask,
        )
        .await
    }
}

/// The download a `resolve` or `crawl` call works for: its name (shown when asking for a
/// password) and its password (`ctx.password`), which the caller saves if the call changed it.
pub struct Job<'a> {
    pub name: Option<&'a str>,
    pub password: &'a crate::captcha::Password,
    /// The slot a running download gives away while a person is asked.
    pub slot: Option<&'a crate::engine::Slot>,
    /// Whether an account that cannot download right now may fall back to a guest download
    /// (`Settings::disable_free_downloads`). `ctx.freeFallback` in the plugin.
    pub free_fallback: bool,
}

async fn load_plugin(code: String, file: &Path, builtin: bool) -> Result<Plugin> {
    let meta: Meta = serde_json::from_str(&host::read_meta(&code).await?)?;
    if meta.id.is_empty()
        || !meta
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        return Err(anyhow!("invalid plugin id {:?}", meta.id));
    }
    let compile = |specs: &[MatchSpec]| specs.iter().map(to_regex).collect::<Result<Vec<_>>>();
    let (regexes, folder_regexes) = (compile(&meta.matches)?, compile(&meta.folders)?);
    Ok(Plugin {
        id: meta.id,
        name: meta.name,
        version: match meta.version {
            serde_json::Value::String(s) => s,
            v => v.to_string(),
        },
        matches: meta.matches,
        domains: meta.domains,
        account_required: meta.account_required,
        account: meta.account,
        has_check: meta.has_check,
        has_check_many: meta.has_check_many,
        has_check_account: meta.has_check_account,
        has_crawl: meta.has_crawl,
        folders: meta.folders,
        serial: meta.serial,
        max_free_downloads: meta.max_free_downloads,
        free_parallel_after_secs: meta.free_parallel_after_secs,
        crawl_with_account: meta.crawl_with_account,
        multihoster: meta.multihoster,
        builtin,
        file: file.to_path_buf(),
        replaces: None,
        regexes,
        folder_regexes,
        code: Arc::new(code),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_regex_to_rust() {
        let r = to_regex(&MatchSpec {
            source: r"https?:\/\/(?:www\.)?ddownload\.com\/([a-z0-9]{12})".into(),
            flags: "i".into(),
        })
        .unwrap();
        assert!(r.is_match("https://DDownload.com/abcdefghijkl"));
        assert!(!r.is_match("https://example.com/abcdefghijkl"));
    }
}

#[cfg(test)]
mod session_tests {
    use super::*;
    use axum::http::{header, HeaderMap};
    use axum::routing::get;

    /// Two downloads of an account start together after a restart, and both saw no session. The
    /// second one must not throw away what the first has done with its session by then.
    #[test]
    fn a_session_is_restored_once() {
        let (site, login) = ("https://h.test/".parse().unwrap(), "xfss=OLD; path=/");
        let before = PluginManager::new(vec![], None);
        let store = before.clients_for("ddownload", Some(7), None).jar.unwrap();
        store.lock().unwrap().parse(login, &site).unwrap();
        let saved = before.session_json("ddownload", 7, None).unwrap();

        let restarted = PluginManager::new(vec![], None);
        let restore = || restarted.restore_session("ddownload", 7, None, &saved);
        restore().unwrap();
        let (first, turns) = restarted.session_parts("ddownload", Some(7), None);
        let store = first.jar.unwrap();
        store
            .lock()
            .unwrap()
            .parse("xfss=NEW; path=/", &site)
            .unwrap();
        restore().unwrap();

        let (_, turns_after) = restarted.session_parts("ddownload", Some(7), None);
        assert!(
            Arc::ptr_eq(&turns, &turns_after),
            "calls no longer take turns"
        );
        let kept = restarted.session_json("ddownload", 7, None).unwrap();
        assert!(kept.contains("NEW") && !kept.contains("OLD"), "{kept}");
    }

    /// A login sets a session cookie; after saving and restoring (= server restart) the new
    /// client must still send it.
    #[tokio::test]
    async fn session_survives_restart() {
        let app = axum::Router::new()
            .route(
                "/login",
                get(|| async {
                    (
                        [(header::SET_COOKIE, "xfss=SESSION123; path=/; HttpOnly")],
                        "ok",
                    )
                }),
            )
            .route(
                "/whoami",
                get(|h: HeaderMap| async move {
                    h.get(header::COOKIE)
                        .map(|v| v.to_str().unwrap().to_string())
                        .unwrap_or_default()
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let first = PluginManager::new(vec![], None);
        let c = first.clients_for("ddownload", Some(7), None);
        c.follow.get(format!("{base}/login")).send().await.unwrap();
        let saved = first.session_json("ddownload", 7, None).unwrap();
        assert!(saved.contains("SESSION123"));

        let restarted = PluginManager::new(vec![], Some("Test/1".into()));
        assert!(!restarted.has_session("ddownload", 7, None));
        restarted
            .restore_session("ddownload", 7, None, &saved)
            .unwrap();
        let c = restarted.clients_for("ddownload", Some(7), None);
        let cookie = c
            .follow
            .get(format!("{base}/whoami"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(cookie, "xfss=SESSION123");
        // Other accounts do not see it.
        let other = restarted.clients_for("ddownload", Some(8), None);
        let cookie = other
            .follow
            .get(format!("{base}/whoami"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(cookie, "");
    }
}

#[cfg(test)]
mod replace_tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(version_newer("8", "7"), Some(true));
        assert_eq!(version_newer("1.10", "1.9"), Some(true));
        assert_eq!(version_newer("2", "2"), Some(false));
        assert_eq!(version_newer("2", "beta"), None);
    }

    /// A custom plugin with the id of a built-in one wins, and says which one it hides.
    #[tokio::test]
    async fn custom_plugin_hides_builtin() {
        let tmp = tempfile::tempdir().unwrap();
        let (builtin, custom) = (tmp.path().join("builtin"), tmp.path().join("custom"));
        std::fs::create_dir_all(&builtin).unwrap();
        std::fs::create_dir_all(&custom).unwrap();
        let code = |v: u32| {
            format!(
                r#"var __plugin = {{ default: {{ id: "x", version: {v}, matches: [/x\.test/], async resolve() {{ return {{ url: "" }}; }} }} }};"#
            )
        };
        std::fs::write(builtin.join("x.js"), code(8)).unwrap();
        std::fs::write(custom.join("x.js"), code(5)).unwrap();
        let pm = PluginManager::new(vec![(builtin.clone(), true), (custom, false)], None);
        pm.reload().await;
        let p = pm.get("x").unwrap();
        assert!(!p.builtin);
        let r = p.replaces.as_ref().unwrap();
        assert_eq!((r.version.as_str(), r.newer), ("8", true));
        assert_eq!(r.file, builtin.join("x.js"));
    }

    /// The binary's own plugins load as built-in ones, the same as from the folder, and a
    /// custom plugin still overrides them. Skipped if the plugins are not built.
    #[tokio::test]
    async fn embedded_plugins_load() {
        if Embedded::get("mega.js").is_none() {
            eprintln!("plugins/dist not built, skipping");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("mega.js"),
            r#"var __plugin = { default: { id: "mega", version: 1, matches: [/x\.test/], async resolve() { return { url: "" }; } } };"#,
        )
        .unwrap();
        let pm = PluginManager::new(vec![(tmp.path().to_path_buf(), false)], None).with_embedded();
        pm.reload().await;
        assert!(pm.errors().is_empty(), "{:?}", pm.errors());
        let one = pm.get("1fichier").unwrap();
        assert!(one.builtin);
        assert_eq!(one.file, PathBuf::from("built-in/1fichier.js"));
        let mega = pm.get("mega").unwrap();
        assert!(!mega.builtin);
        assert_eq!(
            mega.replaces.as_ref().unwrap().file,
            PathBuf::from("built-in/mega.js")
        );
    }

    /// Every built plugin loads in the real host: valid meta, and link patterns the Rust regex
    /// engine accepts (no lookarounds or back references). Skipped if the plugins are not built.
    #[tokio::test]
    async fn all_built_plugins_load() {
        let dist = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins/dist"));
        if !dist.exists() {
            eprintln!("plugins/dist not built, skipping");
            return;
        }
        let pm = PluginManager::new(vec![(dist, true)], None);
        pm.reload().await;
        assert!(pm.errors().is_empty(), "{:?}", pm.errors());
        let ids: Vec<String> = pm.list().iter().map(|p| p.id.clone()).collect();
        for id in [
            "1fichier",
            "ddownload",
            "filekeeper",
            "fileq",
            "gdrive",
            "gofile",
            "mediafire",
            "mega",
            "send",
        ] {
            assert!(ids.iter().any(|i| i == id), "{id} missing in {ids:?}");
        }
        let one = pm.find_for("https://1fichier.com/?abc123def456").unwrap();
        assert!(one.serial && one.has_crawl && !one.account_required);
        // The multihoster has no links of its own; its accounts serve other hosters.
        for id in ["debrid-link", "real-debrid", "alldebrid"] {
            let debrid = pm.get(id).unwrap();
            assert!(debrid.multihoster && debrid.account_required && debrid.matches.is_empty());
        }
        assert!(!one.multihoster);
        // Domains for the plugin list, also through the XFS base.
        assert!(one.domains.iter().any(|d| d == "alterupload.com"));
        let send = pm.find_for("https://send.now/abcdefghijkl").unwrap();
        assert_eq!(send.domains.first().map(String::as_str), Some("send.now"));
        for p in pm.list() {
            assert!(!p.domains.is_empty(), "{} names no domains", p.id);
        }
        assert_eq!(
            pm.find_for("https://send.cm/d/abcdefghijkl").unwrap().id,
            "send"
        );
        // Links in the forms the plugins know reach them (Rust regex, not JS).
        for link in [
            "https://mega.nz/folder/F0lder12#a2V5a2V5a2V5a2V5a2V5aw",
            "https://mega.nz/file/AbCdEfGh#key",
            "https://mega.co.nz/#!AbCdEfGh!key",
            "https://drive.google.com/drive/folders/1xyz",
            "https://docs.google.com/document/d/1AbCdEf/edit",
            "https://send.now/s/bob",
            "https://send.now/d/1pLfI",
        ] {
            assert!(pm.find_for(link).is_some(), "{link}");
        }
        // Send's short link goes to Send, not to the plain HTTP download.
        assert_eq!(pm.find_for("https://send.now/d/1pLfI").unwrap().id, "send");
        for (link, id) in [
            ("https://fileq.net/abcdefghijkl/Film.rar.html", "fileq"),
            ("https://filekeeper.net/abcdefghijkl", "filekeeper"),
            ("https://hitfile.net/aBc12De", "hitfile"),
            (
                "https://nitroflare.com/view/ABC123DEF456/a.rar",
                "nitroflare",
            ),
            (
                "https://nitroflare.com/folder/12/L2ZvbGRlcg==",
                "nitroflare",
            ),
            ("https://katfile.com/abcdefghijkl/a.rar.html", "katfile"),
            ("https://alfafile.net/file/AbC1", "alfafile"),
            ("https://ironfiles.net/file/download/id/123", "ironfiles"),
            ("https://akirabox.to/AbCdEf123456/folder", "akirabox"),
            ("https://buzzheavier.com/abcdefghijkl", "buzzheavier"),
            ("https://clickndownload.org/abcdefghijkl", "clicknupload"),
            (
                "https://krakenfiles.com/view/AbCdE12345/file.html",
                "krakenfiles",
            ),
            ("https://down.mdiaload.com/abcdefghijkl", "mdiaload"),
            (
                "https://multiup.io/en/mirror/0123456789abcdef0123456789abcdef",
                "multiup",
            ),
            ("https://rapidrar.com/abcdefghijkl", "rapidrar"),
            ("https://frdl.my/abcdefghijkl", "frdl"),
            ("https://tezfiles.com/file/abc123", "k2s"),
            ("https://turbobit.net/abc123.html", "turbobit"),
        ] {
            assert_eq!(
                pm.find_for(link).map(|p| p.id.clone()).as_deref(),
                Some(id),
                "{link}"
            );
        }
    }
}

#[cfg(test)]
mod cookie_login_tests {
    use super::*;

    /// Exported browser cookies go into the account's jar through `ctx.cookies.set` (the SDK's
    /// importCookies), as Set-Cookie lines with Domain, Path, Secure and the `__Host-` rules; the
    /// real jar must then send them where a browser would. `crawlWithAccount` hands the account
    /// to `crawl`.
    #[tokio::test]
    async fn imported_cookies_reach_the_right_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let code = r#"var __plugin = { default: { id: "ck", version: 1, matches: [/https?:\/\/ck\.test\//],
            crawlWithAccount: true,
            async crawl(link, ctx) {
                const acc = ctx.account.get();
                return { files: [{ url: link, name: acc ? acc.secret : "none" }] };
            },
            async resolve(link, ctx) {
                ctx.cookies.set("https://google.com/", "SAPISID=sap/1; Domain=.google.com; Path=/; Secure");
                ctx.cookies.set("https://drive.google.com/", "OSID=o1; Path=/; Secure");
                ctx.cookies.set("https://accounts.google.com/", "__Host-GAPS=g1; Path=/; Secure");
                ctx.cookies.set("https://google.com/", "NID=n1; Domain=.google.com; Path=/");
                const at = (u) => ctx.cookies.get(u);
                return { url: "https://x.test/f", name: JSON.stringify({
                    drive: at("https://drive.google.com/uc"),
                    clients6: at("https://clients6.google.com/drive/v2beta/files"),
                    accounts: at("https://accounts.google.com/"),
                    plain: at("http://drive.google.com/"),
                }) };
            },
        }};"#;
        std::fs::write(dir.path().join("ck.js"), code).unwrap();
        let pm = PluginManager::new(vec![(dir.path().to_path_buf(), true)], None);
        pm.reload().await;
        let plugin = pm.find_for("https://ck.test/a").unwrap();
        assert!(plugin.crawl_with_account);
        let acc = AccountCreds {
            id: 3,
            user: String::new(),
            secret: "COOKIES".into(),
            premium: None,
            traffic_left: None,
            checked_at: None,
        };
        let password = crate::captcha::Password::new(None);
        let job = Job {
            name: None,
            password: &password,
            slot: None,
            free_fallback: true,
        };
        let crawled = pm
            .crawl(&plugin, "https://ck.test/a", Some(&acc), None, &job)
            .await
            .unwrap();
        assert_eq!(crawled.files[0].name.as_deref(), Some("COOKIES"));

        let r = pm
            .resolve(&plugin, "https://ck.test/a", Some(&acc), None, &job)
            .await
            .unwrap();
        let seen: serde_json::Value = serde_json::from_str(r.name.as_deref().unwrap()).unwrap();
        let has = |host: &str, cookie: &str| seen[host].as_str().unwrap().contains(cookie);
        // Domain=.google.com: every Google host; host-only: only its host; Secure: https only.
        assert!(has("drive", "SAPISID=sap/1") && has("drive", "OSID=o1") && has("drive", "NID=n1"));
        assert!(has("clients6", "SAPISID=sap/1") && !has("clients6", "OSID"));
        assert!(has("accounts", "__Host-GAPS=g1") && !has("drive", "__Host-GAPS"));
        assert!(has("plain", "NID=n1") && !has("plain", "SAPISID"));
    }
}
