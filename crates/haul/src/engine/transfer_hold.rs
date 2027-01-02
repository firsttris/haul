//! Free-transfer concurrency holds per `(hoster, proxy_id)` route.
//!
//! Keeps `serial` strictly for the `resolve()` phase (API rate limits, captchas) while tracking
//! active **free** transfers separately. When a hoster only allows N simultaneous free transfers
//! (statically via `maxFreeDownloads`, or learned dynamically from `{ parallel: true }`), queued
//! free downloads wait on the active transfer(s) instead of polling every 15 minutes.
//!
//! For hosters where a very long free transfer unlocks a second slot (e.g. RapidGator after
//! 10 hours, Keep2Share after 2 hours in JD), `freeParallelAfterSecs` lets exactly one queued
//! download probe once that timer elapses; if rejected while the transfer is still running, the
//! next probe backs off by `probe_backoff_ms` (default 1 hour) instead of looping in `hoster_waits`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Mutex;

use anyhow::Result;

use super::accounts::TRAFFIC_REFRESH_MS;
use super::{multihoster, Engine};
use crate::db;
use crate::plugins::{Plugin, PluginManager};
use crate::util::now_ms;

/// Default backoff before retrying a timed parallel probe that was still rejected while active.
pub(super) const PROBE_BACKOFF_MS: i64 = 60 * 60 * 1000;

/// Hoster and proxy profile: another exit IP is another guest for the hoster.
#[derive(Clone, PartialEq, Eq, Hash, sqlx::FromRow, serde::Serialize)]
pub(crate) struct HosterRoute {
    /// The plugin's id, or the link's host for one no plugin knows (a multihoster may load it).
    pub(crate) hoster: String,
    pub(crate) proxy_id: Option<i64>,
}

/// Information about the active transfer currently blocking queued free downloads on a route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BlockInfo {
    pub(crate) download_id: i64,
    /// When a timed parallel probe is next allowed (ms); `None` if it waits until completion.
    pub(crate) retry_at: Option<i64>,
}

struct ActiveTransfer {
    download_id: i64,
    next_probe_at: Option<i64>,
}

#[derive(Default)]
struct RouteHolds {
    active: Vec<ActiveTransfer>,
    /// Learned when a plugin throws `{ parallel: true }` while `active.len()` transfers run.
    dynamic_cap: Option<usize>,
    /// Download ID currently performing a timed parallel probe (prevents a thundering herd).
    probing: Option<i64>,
}

impl RouteHolds {
    fn effective_cap(&self, max_free: Option<usize>) -> Option<usize> {
        match (max_free, self.dynamic_cap) {
            (Some(a), Some(b)) => Some(a.min(b).max(1)),
            (Some(a), None) => Some(a.max(1)),
            (None, Some(b)) => Some(b.max(1)),
            (None, None) => None,
        }
    }

    fn blocking(&self, max_free: Option<usize>, now: i64) -> Option<BlockInfo> {
        let cap = self.effective_cap(max_free)?;
        if self.active.len() < cap {
            return None;
        }
        let last = self.active.last()?;
        if self.probing.is_some() {
            return Some(BlockInfo {
                download_id: last.download_id,
                retry_at: None,
            });
        }
        match last.next_probe_at {
            Some(t) if t <= now => None,
            Some(t) => Some(BlockInfo {
                download_id: last.download_id,
                retry_at: Some(t),
            }),
            None => Some(BlockInfo {
                download_id: last.download_id,
                retry_at: None,
            }),
        }
    }
}

pub(crate) struct TransferHolds {
    routes: Mutex<HashMap<HosterRoute, RouteHolds>>,
    probe_backoff_ms: AtomicI64,
}

impl Default for TransferHolds {
    fn default() -> Self {
        Self::new()
    }
}

impl TransferHolds {
    pub(crate) fn new() -> Self {
        Self {
            routes: Mutex::new(HashMap::new()),
            probe_backoff_ms: AtomicI64::new(PROBE_BACKOFF_MS),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_probe_backoff_ms(&self, ms: i64) {
        self.probe_backoff_ms.store(ms, Ordering::Relaxed);
    }

    /// Registers an active free transfer for `route`. Always call BEFORE releasing the resolve
    /// `serial` turn so no second download can slip in between.
    pub(super) fn register_free_transfer(
        &self,
        route: HosterRoute,
        download_id: i64,
        parallel_after_secs: Option<u64>,
        now: i64,
    ) {
        let next_probe_at = parallel_after_secs.map(|s| now.saturating_add(s as i64 * 1000));
        let mut routes = self.routes.lock().unwrap();
        let entry = routes.entry(route).or_default();
        if entry.probing == Some(download_id) {
            entry.probing = None;
        }
        if !entry.active.iter().any(|t| t.download_id == download_id) {
            entry.active.push(ActiveTransfer {
                download_id,
                next_probe_at,
            });
        }
    }

    /// Releases a download's transfer hold (and clears any probe flag it owned).
    /// Returns `true` if a hold or probe was removed.
    pub(super) fn release_transfer(&self, download_id: i64) -> bool {
        let mut routes = self.routes.lock().unwrap();
        let mut changed = false;
        routes.retain(|_, entry| {
            let before = entry.active.len();
            entry.active.retain(|t| t.download_id != download_id);
            if entry.active.len() != before {
                changed = true;
            }
            if entry.probing == Some(download_id) {
                entry.probing = None;
                changed = true;
            }
            !(entry.active.is_empty() && entry.probing.is_none())
        });
        changed
    }

    /// Clears a probe claim if the probing worker stopped or resolved as paid before transferring.
    pub(super) fn clear_probe(&self, download_id: i64) -> bool {
        let mut routes = self.routes.lock().unwrap();
        let mut changed = false;
        routes.retain(|_, entry| {
            if entry.probing == Some(download_id) {
                entry.probing = None;
                changed = true;
            }
            !(entry.active.is_empty() && entry.probing.is_none())
        });
        changed
    }

    /// Whether queued free downloads on `route` are currently blocked.
    pub(crate) fn blocking_for(
        &self,
        route: &HosterRoute,
        max_free: Option<usize>,
        now: i64,
    ) -> Option<BlockInfo> {
        let routes = self.routes.lock().unwrap();
        routes.get(route)?.blocking(max_free, now)
    }

    /// Checks whether `download_id` may start on `route`. When at cap and a timed probe has
    /// elapsed, claims the single probe slot so other queued downloads keep waiting.
    pub(super) fn try_acquire_start(
        &self,
        route: &HosterRoute,
        download_id: i64,
        max_free: Option<usize>,
        now: i64,
    ) -> bool {
        let mut routes = self.routes.lock().unwrap();
        let Some(entry) = routes.get_mut(route) else {
            return true;
        };
        let Some(cap) = entry.effective_cap(max_free) else {
            return true;
        };
        if entry.active.len() < cap {
            return true;
        }
        if entry.probing.is_some() {
            return false;
        }
        let Some(last) = entry.active.last() else {
            return true;
        };
        if last.next_probe_at.is_some_and(|t| t <= now) {
            entry.probing = Some(download_id);
            true
        } else {
            false
        }
    }

    /// Handles a `{ parallel: true }` hoster limit error.
    ///
    /// Returns `Some(fallback_secs)` when no active Haul transfer exists on `route` (caller should
    /// fall back to the normal `HosterWait` / `hoster_waits` path). Returns `None` when handled as
    /// a live dependency on active transfer(s).
    pub(super) fn on_parallel_limit(
        &self,
        route: &HosterRoute,
        download_id: i64,
        fallback_secs: u64,
        now: i64,
    ) -> Option<u64> {
        let mut routes = self.routes.lock().unwrap();
        let Some(entry) = routes.get_mut(route) else {
            return Some(fallback_secs);
        };
        if entry.active.is_empty() {
            if entry.probing == Some(download_id) {
                entry.probing = None;
            }
            return Some(fallback_secs);
        }
        if entry.probing == Some(download_id) {
            entry.probing = None;
            let until = now.saturating_add(self.probe_backoff_ms.load(Ordering::Relaxed));
            for active in &mut entry.active {
                active.next_probe_at = Some(until);
            }
        } else {
            let count = entry.active.len().max(1);
            entry.dynamic_cap = Some(entry.dynamic_cap.map_or(count, |c| c.min(count)).max(1));
        }
        None
    }

    /// Routes currently blocked for free downloads (excluding hosters covered by a paid route).
    pub(super) fn blocked_routes(
        &self,
        plugins: &PluginManager,
        paid: &PaidRoutes,
        now: i64,
    ) -> Vec<HosterRoute> {
        let routes = self.routes.lock().unwrap();
        routes
            .iter()
            .filter(|(route, entry)| {
                let plugin = plugins.get(&route.hoster);
                if paid.covers_hoster(plugin.as_deref()) {
                    return false;
                }
                let max_free = plugin.and_then(|p| p.max_free_downloads);
                entry.blocking(max_free, now).is_some()
            })
            .map(|(route, _)| route.clone())
            .collect()
    }
}

/// Snapshot of enabled accounts that can serve a link through a paid route (own non-free account
/// or non-skipped multihoster), so free-transfer holds never block paid downloads.
#[derive(Default)]
pub(crate) struct PaidRoutes {
    own_plugins: HashSet<String>,
    multihoster_hosts: Vec<String>,
}

impl PaidRoutes {
    pub(crate) fn covers_hoster(&self, plugin: Option<&Plugin>) -> bool {
        let Some(p) = plugin else { return false };
        if self.own_plugins.contains(&p.id) {
            return true;
        }
        if self.multihoster_hosts.is_empty() {
            return false;
        }
        let domains: Vec<String> = p
            .domains
            .iter()
            .map(|d| d.trim().trim_end_matches('.').to_ascii_lowercase())
            .collect();
        multihoster::covering(&self.multihoster_hosts, &domains).is_some()
    }

    pub(crate) fn covers(&self, plugin: Option<&Plugin>, url: &str) -> bool {
        if let Some(p) = plugin {
            if self.own_plugins.contains(&p.id) {
                return true;
            }
        }
        if self.multihoster_hosts.is_empty() {
            return false;
        }
        let domains = multihoster::link_domains(url, plugin);
        multihoster::covering(&self.multihoster_hosts, &domains).is_some()
    }
}

impl Engine {
    /// Snapshot of currently usable paid routes for scheduler/API free-hold checks.
    pub(crate) async fn paid_routes(&self) -> Result<PaidRoutes> {
        let rows = db::accounts_by_priority(&self.db).await?;
        let now = now_ms();
        let skips = self.multihoster_skips.lock().unwrap().clone();
        let mut own_plugins = HashSet::new();
        let mut multihoster_hosts = Vec::new();
        for a in rows
            .into_iter()
            .filter(|a| a.enabled && a.status != "invalid")
        {
            let Some(plugin) = self.plugins.get(&a.plugin_id) else {
                continue;
            };
            if plugin.multihoster {
                for host in a.host_list() {
                    let skipped = skips
                        .get(&(a.id, host.clone()))
                        .is_some_and(|(until, _)| *until > now);
                    if !skipped {
                        multihoster_hosts.push(host);
                    }
                }
                continue;
            }
            let out_of_traffic = a.traffic_left.is_some_and(|t| t <= 0)
                && a.checked_at.is_some_and(|t| t + TRAFFIC_REFRESH_MS > now);
            if a.premium != Some(false) && !out_of_traffic {
                own_plugins.insert(a.plugin_id);
            }
        }
        Ok(PaidRoutes {
            own_plugins,
            multihoster_hosts,
        })
    }
}
