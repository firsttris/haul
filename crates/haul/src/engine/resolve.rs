//! Step 1 of a download: which plugin, with which account, turns the link into a direct URL.
//!
//! The order follows JD's account handling: the hoster's own premium account first, then the
//! multihoster accounts (debrid services) whose list has the hoster, then the hoster plugin
//! without premium (free, or a free account). With `disable_free_downloads` a file a premium
//! account or multihoster covers does not go free: it waits for the limit that one names or fails
//! with its refusal. A multihoster that fails hands the link on to the next one; a link no plugin
//! knows is downloaded as it is.
//!
//! Mirrors (`engine/mirror.rs`) of the same file are tried too. A link on another hoster can
//! still work when the main link is limited: all links are asked for a premium account or a
//! multihoster first, then for a free download in the order main link, mirrors. The link that
//! resolves becomes the main link, so a later retry starts there.

mod link;
mod multihosters;
#[cfg(test)]
mod out_of_traffic_tests;

use std::collections::HashSet;
use std::sync::Arc;

use reqwest::Client;
use tokio_util::sync::CancellationToken;

use self::link::{links, routed, Link};
use self::multihosters::{through_multihoster, Missed};
use super::worker::{cancellable, save_plugin_pages, Failure};
use super::{Engine, Slot};
use crate::captcha::Password;
use crate::db::Download;
use crate::events::Topic;
use crate::plugins::{AccountCreds, ErrorKind, Job, Plugin, PluginError, Resolved};
use crate::proxy::ProxyProfile;

/// The direct URL, the client that fetches it (with the plugin's cookies) and its connection limit.
pub(super) struct Route {
    pub resolved: Resolved,
    pub client: Client,
    pub max_conns: Option<u32>,
}

/// What one link can still do after its premium accounts and multihosters were asked.
enum Outcome {
    Route(Box<Route>),
    /// Nothing paid answered: the free download is tried after every link's paid route.
    Free(Ready),
    /// A premium account or a multihoster covers the link, but does not load it now.
    Refused(Failure),
    Failed(Failure),
}

/// A link waiting for the free pass: its hoster plugin and its own account, if any.
struct Ready {
    hoster: Option<Arc<Plugin>>,
    own: Option<AccountCreds>,
    missed: Missed,
}

pub(super) async fn resolve(
    engine: &Arc<Engine>,
    d: &mut Download,
    proxy: Option<&ProxyProfile>,
    slot: &Slot,
    cancel: &CancellationToken,
) -> Result<Route, Failure> {
    let disable_free = engine.settings().disable_free_downloads;
    let password = Password::new(d.password.clone());
    let job = Job {
        name: Some(&d.name),
        password: &password,
        slot: Some(slot),
        free_fallback: !disable_free,
    };
    let mut failures = Vec::new();
    let mut covered = false;
    if let Some(m) = engine
        .mirrors
        .tries
        .paid_failed(d.id)
        .filter(|_| disable_free)
    {
        covered = true;
        failures.push(Failure::Fail(m));
    }
    // Again for mirrors that came while the others were asked.
    let mut asked: HashSet<String> = HashSet::new();
    loop {
        let mut links = links(engine, d).await?;
        let alone = links.len() == 1;
        links.retain(|l| !asked.contains(&l.url));
        if links.is_empty() {
            return Err(best_failure(failures));
        }
        let mut free = Vec::new();
        for link in links {
            asked.insert(link.url.clone());
            // Its hoster's limit would only be met again. Without free downloads the link is asked
            // all the same: whether an account covers it decides about the others.
            if let Some(wait) = link.hoster_wait(engine).filter(|_| !alone && !disable_free) {
                failures.push(wait);
                continue;
            }
            match paid(engine, d, &link, proxy, &job, cancel).await? {
                Outcome::Route(route) => return routed(engine, d, link, *route, true).await,
                Outcome::Free(ready) if disable_free && ready.missed.any() => {
                    covered = true;
                    failures.push(ready.missed.failure());
                }
                Outcome::Free(ready) => free.push((link, ready)),
                Outcome::Refused(f) => {
                    covered = true;
                    failures.push(link.keep_wait(engine, f));
                }
                Outcome::Failed(f) => failures.push(link.keep_wait(engine, f)),
            }
        }
        if covered && disable_free {
            continue;
        }
        // The engine decided this file may load free: the plugin's own fallback is allowed.
        let job = Job {
            free_fallback: true,
            ..job
        };
        for (link, ready) in free {
            if let Some(wait) = link.hoster_wait(engine).filter(|_| !alone) {
                failures.push(wait);
                continue;
            }
            match free_route(engine, d, &link.url, ready, proxy, &job, cancel).await? {
                Ok(route) => return routed(engine, d, link, route, false).await,
                Err(f) => failures.push(link.keep_wait(engine, f)),
            }
        }
    }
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
    let premium = hoster
        .as_ref()
        .zip(own.as_ref().filter(|a| a.premium != Some(false)));
    let out_of_traffic = premium.and_then(|(_, acc)| no_traffic_until(acc));
    let mut refused = None;
    if let Some((p, acc)) = premium {
        if let Some(until) = out_of_traffic {
            tracing::info!(id = d.id, hoster = %p.id, "skipping account with no traffic left");
            let message = crate::msg!("server_download_noTraffic", plugin = p.name);
            refused = Some(wait_for_pause(until, message));
        } else {
            match own_account(engine, p, d, url, acc, proxy, job, cancel).await? {
                Ok(outcome) => return Ok(outcome),
                Err(f) => refused = Some(f),
            }
        }
    }
    let missed =
        match through_multihoster(engine, d, url, hoster.as_deref(), proxy, job, cancel).await? {
            Ok(route) => return Ok(Outcome::Route(Box::new(route))),
            Err(missed) => missed,
        };
    // The plugin may load as a guest instead (RapidGator): only it knows.
    if let Some((p, acc)) = premium.filter(|_| out_of_traffic.is_some() && job.free_fallback) {
        match own_account(engine, p, d, url, acc, proxy, job, cancel).await? {
            Ok(outcome) => return Ok(outcome),
            // Its own wait counts; any other failure leaves the wait for the traffic.
            Err(f @ (Failure::Wait(..) | Failure::HosterWait(..))) => refused = Some(f),
            Err(_) => {}
        }
    }
    if let Some(f) = refused {
        return Ok(Outcome::Refused(f));
    }
    Ok(match &hoster {
        Some(p) if p.account_required && own.is_none() => match missed.any() {
            true if !job.free_fallback => Outcome::Refused(missed.failure()),
            true => Outcome::Refused(missed.asked_first()),
            false => Outcome::Failed(Failure::Fail(crate::msg!(
                "server_download_noAccount",
                plugin = p.name
            ))),
        },
        // Only a multihoster serves this site (a video site): wait for it rather than download
        // the link as it is.
        None if missed.any() && !job.free_fallback => Outcome::Refused(missed.failure()),
        None if missed.any() => Outcome::Refused(missed.asked_first()),
        hoster => Outcome::Free(Ready {
            hoster: hoster.clone(),
            own,
            missed,
        }),
    })
}

/// When an account without traffic left is worth a try again; `None`: now.
/// A free account has no traffic to wait for.
fn no_traffic_until(acc: &AccountCreds) -> Option<i64> {
    acc.traffic_left
        .filter(|&t| t <= 0 && acc.premium != Some(false))
        .and(acc.checked_at)
        .map(|t| t + super::accounts::TRAFFIC_REFRESH_MS)
        .filter(|&u| u > crate::util::now_ms())
}

/// Tries the hoster's own premium account; `Err`: why it does not take the link now.
#[expect(
    clippy::too_many_arguments,
    reason = "the link, its hoster account and the try"
)]
async fn own_account(
    engine: &Arc<Engine>,
    p: &Plugin,
    d: &Download,
    url: &str,
    acc: &AccountCreds,
    proxy: Option<&ProxyProfile>,
    job: &Job<'_>,
    cancel: &CancellationToken,
) -> Result<Result<Outcome, Failure>, Failure> {
    let e = match call(engine, p, d, url, Some(acc), proxy, job, cancel).await? {
        Ok(r) => {
            let route = route(engine, p, Some(acc), proxy, r);
            return Ok(Ok(Outcome::Route(Box::new(route))));
        }
        Err(e) => e,
    };
    // The hoster itself says the file is gone: no multihoster will find it.
    if e.kind == ErrorKind::Offline {
        return Ok(Ok(Outcome::Failed(e.into())));
    }
    let message = crate::i18n::plain(&e.message);
    tracing::info!(id = d.id, hoster = %p.id, "account failed: {message}");
    if e.kind == ErrorKind::Account {
        // `call` checked it again. When no other account has traffic either, the link waits,
        // which costs no attempt; else the retry takes the other one.
        let next = engine.pick_account(&p.id, proxy).await?;
        if let Some(until) = next.as_ref().and_then(no_traffic_until) {
            return Ok(Err(wait_for_pause(until, e.message)));
        }
    }
    Ok(Err(e.into()))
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
    note_free_reason(engine, d, ready.missed.reason()).await?;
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

/// Why the link loads without premium although a multihoster lists its hoster.
async fn note_free_reason(
    engine: &Engine,
    d: &Download,
    reason: Option<String>,
) -> Result<(), Failure> {
    let changed = sqlx::query(
        "UPDATE downloads SET free_reason = ?1 WHERE id = ?2 AND free_reason IS NOT ?1",
    )
    .bind(reason)
    .bind(d.id)
    .execute(&engine.db)
    .await?;
    if changed.rows_affected() > 0 {
        engine.events.changed(Topic::Downloads);
    }
    Ok(())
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

/// The link waits until the multihoster's pause for its hoster ends.
fn wait_for_pause(until: i64, message: String) -> Failure {
    let secs = (until - crate::util::now_ms()).max(1000) / 1000;
    Failure::Wait(message, secs as u64)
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
