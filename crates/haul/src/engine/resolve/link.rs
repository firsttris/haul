//! The links of a file: the download's own and its mirrors.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::super::worker::{cancellable, save_plugin_pages, Failure};
use super::{wait_for_pause, Route};
use crate::db::{Download, Mirror};
use crate::engine::Engine;
use crate::plugins::{AccountCreds, Job, Plugin, PluginError, Resolved};
use crate::proxy::ProxyProfile;

/// A link of the download or one of its mirrors.
pub(super) struct Link {
    pub(super) url: String,
    mirror: Option<Mirror>,
}

impl Link {
    fn plugin_id(&self, engine: &Engine) -> Option<String> {
        engine.plugins.find_for(&self.url).map(|p| p.id.clone())
    }

    /// The rest of the wait for the link's hoster, if that one is at its limit.
    pub(super) fn hoster_wait(&self, engine: &Engine) -> Option<Failure> {
        let (until, message) = engine.hoster_wait(&self.plugin_id(engine)?)?;
        Some(wait_for_pause(until, message))
    }

    /// Whether this link's hoster currently holds free downloads on `proxy_id`.
    pub(super) fn transfer_blocked(&self, engine: &Engine, proxy_id: Option<i64>) -> bool {
        let Some(plugin_id) = self.plugin_id(engine) else {
            return false;
        };
        let max_free = engine
            .plugins
            .get(&plugin_id)
            .and_then(|p| p.max_free_downloads);
        let route = crate::engine::HosterRoute {
            hoster: plugin_id,
            proxy_id,
        };
        engine
            .transfer_holds
            .blocking_for(&route, max_free, crate::util::now_ms())
            .is_some()
    }

    /// A limit of the hoster holds for this link's hoster, whichever link the download shows.
    pub(super) fn keep_wait(
        &self,
        engine: &Engine,
        download_id: i64,
        proxy_id: Option<i64>,
        f: Failure,
    ) -> Failure {
        match f {
            Failure::ParallelLimit(message, secs) => {
                let Some(plugin) = self.plugin_id(engine) else {
                    return Failure::Wait(message, secs);
                };
                let route = crate::engine::HosterRoute {
                    hoster: plugin.clone(),
                    proxy_id,
                };
                let now = crate::util::now_ms();
                match engine
                    .transfer_holds
                    .on_parallel_limit(&route, download_id, secs, now)
                {
                    None => Failure::TransferWait,
                    Some(wait_secs) => {
                        let until = now + wait_secs as i64 * 1000;
                        engine.set_hoster_wait(&plugin, until, &message);
                        Failure::Wait(message, wait_secs)
                    }
                }
            }
            Failure::HosterWait(message, secs) => {
                if let Some(plugin) = self.plugin_id(engine) {
                    let until = crate::util::now_ms() + secs as i64 * 1000;
                    engine.set_hoster_wait(&plugin, until, &message);
                }
                Failure::Wait(message, secs)
            }
            other => other,
        }
    }
}

/// The download's own link first, then its mirrors that are not known offline; without those that
/// resolved before but did not load the file.
pub(super) async fn links(engine: &Engine, d: &Download) -> Result<Vec<Link>, Failure> {
    let own = Link {
        url: d.url.clone(),
        mirror: None,
    };
    let mirrors = crate::engine::mirror::of(engine, d.id)
        .await?
        .into_iter()
        .filter(|m| m.online != "offline")
        .map(|m| Link {
            url: m.url.clone(),
            mirror: Some(m),
        });
    let failed = engine.mirrors.tries.start(d.id);
    let all = std::iter::once(own).chain(mirrors);
    Ok(all.filter(|l| !failed.contains(&l.url)).collect())
}

/// A mirror that resolved becomes the download's link.
pub(super) async fn routed(
    engine: &Engine,
    d: &mut Download,
    link: Link,
    mut route: Route,
    paid: bool,
) -> Result<Route, Failure> {
    if let Some(m) = link.mirror {
        tracing::info!(
            id = d.id,
            hoster = m.plugin_id.as_deref().unwrap_or("direct"),
            "using mirror"
        );
        crate::engine::mirror::promote(engine, d, m).await?;
    }
    route.free = route.resolved.free.unwrap_or(!paid);
    engine.mirrors.tries.resolved(d.id, &d.url, paid);
    Ok(route)
}

/// The failure to keep when every link failed: the soonest wait, then a retry, a refusal, offline.
pub(super) fn best_failure(failures: Vec<Failure>) -> Failure {
    fn rank(f: &Failure) -> (u8, i64) {
        match f {
            Failure::Wait(_, secs)
            | Failure::HosterWait(_, secs)
            | Failure::ParallelLimit(_, secs) => {
                (0, crate::util::now_ms().saturating_add(*secs as i64 * 1000))
            }
            Failure::TransferWait => (0, i64::MAX),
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
pub(super) async fn call(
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

pub(super) fn route(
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
        free: r.free.unwrap_or(false),
        plugin_id: Some(plugin.id.clone()),
        resolved: r,
        client: clients.follow,
    }
}
