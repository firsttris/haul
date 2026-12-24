//! Step 1 of a download: which plugin, with which account, turns the link into a direct URL.
//!
//! The order follows JD's account handling: the hoster's own premium account first, then the
//! multihoster accounts (debrid services) whose list has the hoster, then the hoster plugin
//! without premium (free, or a free account). A multihoster that fails hands the link on to the
//! next one; a link no plugin knows is downloaded as it is.

use std::sync::Arc;

use reqwest::Client;
use tokio_util::sync::CancellationToken;

use super::worker::{cancellable, save_plugin_pages, Failure};
use super::{Engine, Slot};
use crate::captcha::Password;
use crate::db::Download;
use crate::plugins::{AccountCreds, ErrorKind, Job, Plugin, PluginError, Resolved};
use crate::proxy::ProxyProfile;

/// The direct URL, the client that fetches it (with the plugin's cookies) and its connection limit.
pub(super) struct Route {
    pub resolved: Resolved,
    pub client: Client,
    pub max_conns: Option<u32>,
}

pub(super) async fn resolve(
    engine: &Arc<Engine>,
    d: &Download,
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
    let hoster = engine.plugins.find_for(&d.url);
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
        match call(engine, p, d, Some(acc), proxy, &job, cancel).await? {
            Ok(r) => return Ok(route(engine, p, Some(acc), proxy, r)),
            // The hoster itself says the file is gone: no multihoster will find it.
            Err(e) if e.kind == ErrorKind::Offline => return Err(e.into()),
            Err(e) => own_error = Some(e),
        }
    }

    let mut multi_error = None;
    let candidates = engine
        .multihoster_accounts(&d.url, hoster.as_deref(), proxy)
        .await?;
    for c in candidates.usable {
        match call(engine, &c.plugin, d, Some(&c.account), proxy, &job, cancel).await? {
            Ok(r) => {
                tracing::info!(id = d.id, via = %c.plugin.id, "multihoster resolved the link");
                return Ok(route(engine, &c.plugin, Some(&c.account), proxy, r));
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
                multi_error.get_or_insert(e);
            }
        }
    }

    if let Some(e) = own_error {
        return Err(e.into());
    }
    match &hoster {
        Some(p) if p.account_required && own.is_none() => {
            Err(no_account(p, multi_error, candidates.paused))
        }
        Some(p) => match call(engine, p, d, own.as_ref(), proxy, &job, cancel).await? {
            Ok(r) => Ok(route(engine, p, own.as_ref(), proxy, r)),
            Err(e) => Err(e.into()),
        },
        None => match (multi_error, candidates.paused) {
            (Some(e), _) => Err(multihoster_failure(e)),
            // Only a paused multihoster serves this site (a video site): wait for it rather
            // than download the link as it is.
            (None, Some((until, message))) => Err(wait_for_pause(until, message)),
            (None, None) => Ok(Route {
                resolved: direct(&d.url),
                client: engine.plugins.direct_clients(proxy).follow,
                max_conns: None,
            }),
        },
    }
}

/// One `resolve` call of a plugin, with what goes with it: the session and the password are
/// saved, a rejected account is checked again, the pages of a failed call are kept for debugging.
async fn call(
    engine: &Arc<Engine>,
    plugin: &Plugin,
    d: &Download,
    acc: Option<&AccountCreds>,
    proxy: Option<&ProxyProfile>,
    job: &Job<'_>,
    cancel: &CancellationToken,
) -> Result<Result<Resolved, PluginError>, Failure> {
    // A multihoster's call needs no turn at the link's hoster.
    if let Some(slot) = job.slot {
        slot.set_turn(plugin.serial && d.plugin_id.as_deref() == Some(&plugin.id));
    }
    let r = cancellable(
        cancel,
        engine.plugins.resolve(plugin, &d.url, acc, proxy, job),
    )
    .await?;
    if let Some(a) = acc {
        engine.save_session(&plugin.id, a.id, proxy).await;
        if let Err(e) = &r {
            engine.recheck_rejected_account(a.id, e).await;
        }
    }
    // Debug logging: the pages the plugin got from the hoster, saved when it failed.
    let pages = crate::plugins::host::take_pages(&plugin.id, &d.url);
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
