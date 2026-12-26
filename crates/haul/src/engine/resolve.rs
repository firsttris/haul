//! Step 1 of a download: which plugin, with which account, turns the link into a direct URL.
//!
//! The order follows JD's account handling: the hoster's own premium account first, then the
//! multihoster accounts (debrid services) whose list has the hoster, then the hoster plugin
//! without premium (free, or a free account). A multihoster that fails hands the link on to the
//! next one; a link no plugin knows is downloaded as it is.
//!
//! Mirrors (`engine/mirror.rs`) of the same file are tried too. A link on another hoster can
//! still work when the main link is limited: all links are asked for a premium account or a
//! multihoster first, then for a free download in the order main link, mirrors. The link that
//! resolves becomes the main link, so a later retry starts there.

use std::sync::Arc;

use reqwest::Client;
use tokio_util::sync::CancellationToken;

use super::worker::{cancellable, save_plugin_pages, Failure};
use super::{Engine, Slot};
use crate::captcha::Password;
use crate::db::{Download, Mirror};
use crate::plugins::{AccountCreds, ErrorKind, Job, Plugin, PluginError, Resolved};
use crate::proxy::ProxyProfile;

/// The direct URL, the client that fetches it (with the plugin's cookies) and its connection limit.
pub(super) struct Route {
    pub resolved: Resolved,
    pub client: Client,
    pub max_conns: Option<u32>,
}

/// A link of the download or one of its mirrors.
struct Link {
    url: String,
    mirror: Option<Mirror>,
}

impl Link {
    fn plugin_id(&self, engine: &Engine) -> Option<String> {
        engine.plugins.find_for(&self.url).map(|p| p.id.clone())
    }

    /// The rest of the wait for the link's hoster, if that one is at its limit.
    fn hoster_wait(&self, engine: &Engine) -> Option<Failure> {
        let (until, message) = engine.hoster_wait(&self.plugin_id(engine)?)?;
        Some(wait_for_pause(until, message))
    }

    /// A limit of the hoster holds for this link's hoster, whichever link the download shows.
    fn keep_wait(&self, engine: &Engine, f: Failure) -> Failure {
        let Failure::HosterWait(message, secs) = f else {
            return f;
        };
        if let Some(plugin) = self.plugin_id(engine) {
            let until = crate::util::now_ms() + secs as i64 * 1000;
            engine.set_hoster_wait(&plugin, until, &message);
        }
        Failure::Wait(message, secs)
    }
}

/// What one link can still do after its premium accounts and multihosters were asked.
enum Outcome {
    Route(Box<Route>),
    /// Nothing paid answered: the free download is tried after every link's paid route.
    Free(Ready),
    Failed(Failure),
}

/// A link waiting for the free pass: its hoster plugin and its own account, if any.
struct Ready {
    hoster: Option<Arc<Plugin>>,
    own: Option<AccountCreds>,
}

pub(super) async fn resolve(
    engine: &Arc<Engine>,
    d: &mut Download,
    proxy: Option<&ProxyProfile>,
    slot: &Slot,
    cancel: &CancellationToken,
) -> Result<Route, Failure> {
    let password = Password::new(d.password.clone());
    let job = Job {
        name: Some(&d.name),
        password: &password,
        slot: Some(slot),
    };
    let links = links(engine, d).await?;
    let alone = links.len() == 1;
    let mut failures = Vec::new();
    let mut free = Vec::new();
    for link in links {
        // Its hoster's limit would only be met again; the file is here for the other links.
        if let Some(wait) = link.hoster_wait(engine).filter(|_| !alone) {
            failures.push(wait);
            continue;
        }
        match paid(engine, d, &link, proxy, &job, cancel).await? {
            Outcome::Route(route) => return routed(engine, d, link, *route).await,
            Outcome::Free(ready) => free.push((link, ready)),
            Outcome::Failed(f) => failures.push(link.keep_wait(engine, f)),
        }
    }
    for (link, ready) in free {
        match free_route(engine, d, &link.url, ready, proxy, &job, cancel).await? {
            Ok(route) => return routed(engine, d, link, route).await,
            Err(f) => failures.push(link.keep_wait(engine, f)),
        }
    }
    Err(best_failure(failures))
}

/// The download's own link first, then its mirrors that are not known offline; without those that
/// resolved before but did not load the file.
async fn links(engine: &Engine, d: &Download) -> Result<Vec<Link>, Failure> {
    let own = Link {
        url: d.url.clone(),
        mirror: None,
    };
    let mirrors = super::mirror::of(engine, d.id)
        .await?
        .into_iter()
        .filter(|m| m.online != "offline")
        .map(|m| Link {
            url: m.url.clone(),
            mirror: Some(m),
        });
    let failed = engine.mirror_tries.start(d.id);
    let all = std::iter::once(own).chain(mirrors);
    Ok(all.filter(|l| !failed.contains(&l.url)).collect())
}

/// A mirror that resolved becomes the download's link.
async fn routed(
    engine: &Engine,
    d: &mut Download,
    link: Link,
    route: Route,
) -> Result<Route, Failure> {
    if let Some(m) = link.mirror {
        tracing::info!(
            id = d.id,
            hoster = m.plugin_id.as_deref().unwrap_or("direct"),
            "using mirror"
        );
        super::mirror::promote(engine, d, m).await?;
    }
    engine.mirror_tries.resolved(d.id, &d.url);
    Ok(route)
}

/// Own premium account and multihosters of one link, without a free download.
async fn paid(
    engine: &Arc<Engine>,
    d: &Download,
    link: &Link,
    proxy: Option<&ProxyProfile>,
    job: &Job<'_>,
    cancel: &CancellationToken,
) -> Result<Outcome, Failure> {
    let url = link.url.as_str();
    let hoster = engine.plugins.find_for(url);
    let own = match &hoster {
        Some(p) => engine
            .pick_account(&p.id, proxy)
            .await
            .map_err(|e| Failure::Fail(format!("{e:#}")))?,
        None => None,
    };
    // Unknown (never checked, or the plugin cannot tell) counts as premium, as before.
    let own_premium = own.as_ref().filter(|a| a.premium != Some(false));
    let mut own_error = None;
    if let (Some(p), Some(acc)) = (&hoster, own_premium) {
        match call(engine, p, d, url, Some(acc), proxy, job, cancel).await? {
            Ok(r) => {
                return Ok(Outcome::Route(Box::new(route(
                    engine,
                    p,
                    Some(acc),
                    proxy,
                    r,
                ))));
            }
            // The hoster itself says the file is gone: no multihoster will find it.
            Err(e) if e.kind == ErrorKind::Offline => return Ok(Outcome::Failed(e.into())),
            Err(e) => own_error = Some(e),
        }
    }
    let missed =
        match through_multihoster(engine, d, url, hoster.as_deref(), proxy, job, cancel).await? {
            Ok(route) => return Ok(Outcome::Route(Box::new(route))),
            Err(missed) => missed,
        };
    if let Some(e) = own_error {
        return Ok(Outcome::Failed(e.into()));
    }
    Ok(match &hoster {
        Some(p) if p.account_required && own.is_none() => {
            Outcome::Failed(no_account(p, missed.error, missed.paused))
        }
        Some(p) => Outcome::Free(Ready {
            hoster: Some(p.clone()),
            own,
        }),
        None => match (missed.error, missed.paused) {
            (Some(e), _) => Outcome::Failed(multihoster_failure(e)),
            // Only a paused multihoster serves this site (a video site): wait for it rather
            // than download the link as it is.
            (None, Some((until, message))) => Outcome::Failed(wait_for_pause(until, message)),
            (None, None) => Outcome::Free(Ready {
                hoster: None,
                own: None,
            }),
        },
    })
}

/// The free download or the direct URL of a link that has no paid route.
async fn free_route(
    engine: &Arc<Engine>,
    d: &Download,
    url: &str,
    ready: Ready,
    proxy: Option<&ProxyProfile>,
    job: &Job<'_>,
    cancel: &CancellationToken,
) -> Result<Result<Route, Failure>, Failure> {
    match &ready.hoster {
        Some(p) => match call(engine, p, d, url, ready.own.as_ref(), proxy, job, cancel).await? {
            Ok(r) => Ok(Ok(route(engine, p, ready.own.as_ref(), proxy, r))),
            Err(e) => Ok(Err(e.into())),
        },
        None => Ok(Ok(Route {
            resolved: direct(url),
            client: engine.plugins.direct_clients(proxy).follow,
            max_conns: None,
        })),
    }
}

/// Why no multihoster took the link; both empty when none lists its hoster.
#[derive(Default)]
struct Missed {
    /// What the first one said that was asked.
    error: Option<PluginError>,
    /// The earliest end of a pause of those left out, with its message.
    paused: Option<(i64, String)>,
}

/// Step 2: the multihosters that list the hoster, one after the other.
async fn through_multihoster(
    engine: &Arc<Engine>,
    d: &Download,
    url: &str,
    hoster: Option<&Plugin>,
    proxy: Option<&ProxyProfile>,
    job: &Job<'_>,
    cancel: &CancellationToken,
) -> Result<Result<Route, Missed>, Failure> {
    let candidates = engine.multihoster_accounts(url, hoster, proxy).await?;
    let mut missed = Missed {
        paused: candidates.paused,
        ..Default::default()
    };
    for c in candidates.usable {
        match call(
            engine,
            &c.plugin,
            d,
            url,
            Some(&c.account),
            proxy,
            job,
            cancel,
        )
        .await?
        {
            Ok(r) => {
                tracing::info!(id = d.id, via = %c.plugin.id, "multihoster resolved the link");
                return Ok(Ok(route(engine, &c.plugin, Some(&c.account), proxy, r)));
            }
            // The proxy is down, not the multihoster: no pause for it (that would hold every
            // route), and the next candidate goes through the same dead proxy.
            Err(e) if e.proxy_down => {
                return Err(e.into());
            }
            Err(e) => {
                tracing::info!(
                    id = d.id,
                    via = %c.plugin.id,
                    "multihoster failed: {}",
                    crate::i18n::plain(&e.message)
                );
                if let Some(secs) = e.wait_secs {
                    engine.skip_multihoster(c.account.id, &c.domain, secs, &e.message);
                }
                missed.error.get_or_insert(e);
            }
        }
    }
    Ok(Err(missed))
}

/// The failure to keep when every link failed: the soonest wait, then a retry, a refusal, offline.
fn best_failure(failures: Vec<Failure>) -> Failure {
    fn rank(f: &Failure) -> (u8, i64) {
        match f {
            Failure::Wait(_, secs) | Failure::HosterWait(_, secs) => {
                (0, crate::util::now_ms().saturating_add(*secs as i64 * 1000))
            }
            Failure::Retry(_) | Failure::Busy(_) => (1, 0),
            Failure::Fail(_) => (2, 0),
            Failure::Offline(_) => (3, 0),
            Failure::Cancelled => (4, 0),
        }
    }
    failures
        .into_iter()
        .min_by_key(rank)
        .unwrap_or_else(|| Failure::Retry("no link resolved".to_string()))
}

/// One `resolve` call of a plugin, with what goes with it: the session and the password are
/// saved, a rejected account is checked again, the pages of a failed call are kept for debugging.
#[expect(
    clippy::too_many_arguments,
    reason = "the link, its account and the try"
)]
async fn call(
    engine: &Arc<Engine>,
    plugin: &Plugin,
    d: &Download,
    url: &str,
    acc: Option<&AccountCreds>,
    proxy: Option<&ProxyProfile>,
    job: &Job<'_>,
    cancel: &CancellationToken,
) -> Result<Result<Resolved, PluginError>, Failure> {
    let r = cancellable(cancel, engine.plugins.resolve(plugin, url, acc, proxy, job)).await?;
    if let Some(a) = acc {
        engine.save_session(&plugin.id, a.id, proxy).await;
        if let Err(e) = &r {
            engine.recheck_rejected_account(a.id, e).await;
        }
    }
    // Debug logging: the pages the plugin got from the hoster, saved when it failed.
    let pages = crate::plugins::host::take_pages(&plugin.id, url);
    if let Err(e) = &r {
        save_plugin_pages(engine, d.id, &pages, e).await;
    }
    // Entered or rejected, whatever the call's outcome (JD: setDownloadPassword).
    if let Some(p) = job.password.changed() {
        engine.save_password(d.id, p.as_deref()).await?;
    }
    Ok(r)
}

fn route(
    engine: &Engine,
    plugin: &Plugin,
    acc: Option<&AccountCreds>,
    proxy: Option<&ProxyProfile>,
    r: Resolved,
) -> Route {
    let clients = engine
        .plugins
        .clients_for(&plugin.id, acc.map(|a| a.id), proxy);
    Route {
        max_conns: r.max_connections,
        resolved: r,
        client: clients.follow,
    }
}

/// A hoster that needs an account, without one of its own: the multihosters' error, the wait
/// for a multihoster that pauses for this hoster, or "no account".
fn no_account(
    p: &Plugin,
    multi_error: Option<PluginError>,
    paused: Option<(i64, String)>,
) -> Failure {
    match (multi_error, paused) {
        (Some(e), _) => multihoster_failure(e),
        (None, Some((until, message))) => wait_for_pause(until, message),
        (None, None) => Failure::Fail(crate::msg!("server_download_noAccount", plugin = p.name)),
    }
}

/// The link waits until the multihoster's pause for its hoster ends.
fn wait_for_pause(until: i64, message: String) -> Failure {
    let secs = (until - crate::util::now_ms()).max(1000) / 1000;
    Failure::Wait(message, secs as u64)
}

/// A multihoster's limit holds for the multihoster, not for every download of the hoster.
fn multihoster_failure(mut e: PluginError) -> Failure {
    e.hoster_wide = false;
    e.into()
}

fn direct(url: &str) -> Resolved {
    Resolved {
        url: url.to_string(),
        headers: Default::default(),
        cookies: None,
        name: None,
        size: None,
        max_connections: None,
        ranges: None,
        decrypt: None,
        hash: None,
    }
}
