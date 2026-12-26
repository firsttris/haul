//! Step 1 of a download: which plugin, with which account, turns the link into a direct URL.
//!
//! The order follows JD's account handling: the hoster's own premium account first, then the
//! multihoster accounts (debrid services) whose list has the hoster, then the hoster plugin
//! without premium (free, or a free account). With `disable_free_downloads` a link a premium
//! account or multihoster covers does not go free: it waits for the limit that one names or fails
//! with its refusal. A multihoster that fails hands the link on to the next one; a link no plugin
//! knows is downloaded as it is.

use std::sync::Arc;

use reqwest::Client;
use tokio_util::sync::CancellationToken;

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

pub(super) async fn resolve(
    engine: &Arc<Engine>,
    d: &Download,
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

    let missed =
        match through_multihoster(engine, d, hoster.as_deref(), proxy, &job, cancel).await? {
            Ok(route) => return Ok(route),
            Err(missed) => missed,
        };

    if let Some(e) = own_error {
        return Err(e.into());
    }
    let missed = if disable_free {
        missed.waiting()
    } else {
        missed
    };
    match &hoster {
        Some(p) if p.account_required && own.is_none() => Err(no_account(p, missed)),
        Some(p) => {
            without_premium(engine, d, missed, disable_free).await?;
            // The engine decided this link may load free: the plugin's own fallback is allowed.
            let free = Job {
                free_fallback: true,
                ..job
            };
            match call(engine, p, d, own.as_ref(), proxy, &free, cancel).await? {
                Ok(r) => Ok(route(engine, p, own.as_ref(), proxy, r)),
                Err(e) => Err(e.into()),
            }
        }
        None => match (missed.error, missed.paused) {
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

/// Why no multihoster took the link; both empty when none lists its hoster.
#[derive(Default)]
struct Missed {
    /// What the first one said that was asked.
    error: Option<PluginError>,
    /// The earliest time one can be asked again, of those left out and those that named a time
    /// now, with its message.
    paused: Option<(i64, String)>,
}

impl Missed {
    /// Without free downloads a named time counts before the refusal of another multihoster.
    fn waiting(mut self) -> Self {
        if self.paused.is_some() {
            self.error = None;
        }
        self
    }

    fn reason(self) -> Option<String> {
        let paused = self.paused.map(|(_, message)| message);
        self.error.map(|e| e.message).or(paused)
    }
}

/// Step 2: the multihosters that list the hoster, one after the other.
async fn through_multihoster(
    engine: &Arc<Engine>,
    d: &Download,
    hoster: Option<&Plugin>,
    proxy: Option<&ProxyProfile>,
    job: &Job<'_>,
    cancel: &CancellationToken,
) -> Result<Result<Route, Missed>, Failure> {
    let candidates = engine.multihoster_accounts(&d.url, hoster, proxy).await?;
    let mut missed = Missed {
        paused: candidates.paused,
        ..Default::default()
    };
    for c in candidates.usable {
        match call(engine, &c.plugin, d, Some(&c.account), proxy, job, cancel).await? {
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
                    let until = crate::util::now_ms() + secs as i64 * 1000;
                    if missed.paused.as_ref().is_none_or(|(t, _)| until < *t) {
                        missed.paused = Some((until, e.message.clone()));
                    }
                }
                missed.error.get_or_insert(e);
            }
        }
    }
    Ok(Err(missed))
}

/// Before step 3: with free downloads switched off (`disable_free_downloads`) a link a multihoster
/// lists waits for the limit it named or fails with its refusal; else notes why the link loads
/// without premium.
async fn without_premium(
    engine: &Engine,
    d: &Download,
    missed: Missed,
    disable_free: bool,
) -> Result<(), Failure> {
    if disable_free {
        if let Some((until, message)) = missed.paused {
            return Err(wait_for_pause(until, message));
        }
        if let Some(e) = missed.error {
            return Err(multihoster_failure(e));
        }
    }
    let Some(reason) = missed.reason() else {
        return Ok(());
    };
    sqlx::query("UPDATE downloads SET free_reason = ? WHERE id = ?")
        .bind(reason)
        .bind(d.id)
        .execute(&engine.db)
        .await?;
    engine.events.changed(Topic::Downloads);
    Ok(())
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
fn no_account(p: &Plugin, missed: Missed) -> Failure {
    match (missed.error, missed.paused) {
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
