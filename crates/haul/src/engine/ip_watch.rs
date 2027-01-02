//! Tracks external IP changes and restarts hoster-limited direct downloads.

use std::fmt::Display;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Result};
use reqwest::{Client, Response};
use tokio::time::Instant;

use crate::db::{status, IpCheckFamily};
use crate::engine::Engine;
use crate::release;
use crate::util::now_ms;

pub(crate) const IPV4_ENDPOINTS: &[&str] = &[
    "https://api.ipify.org",
    "https://ipv4.icanhazip.com",
    "https://checkip.amazonaws.com",
];
pub(crate) const IPV6_ENDPOINTS: &[&str] =
    &["https://api6.ipify.org", "https://ipv6.icanhazip.com"];

const POLL_INTERVAL: Duration = Duration::from_secs(60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BODY_BYTES: usize = 64;

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub(crate) struct IpState {
    pub(crate) last_ipv4: Option<Ipv4Addr>,
    pub(crate) last_ipv6: Option<Ipv6Addr>,
}

impl IpState {
    fn record<T: PartialEq + Copy>(last: &mut Option<T>, seen: T) -> Option<T> {
        match *last {
            None => {
                *last = Some(seen);
                None
            }
            Some(old) if old == seen => None,
            Some(old) => {
                *last = Some(seen);
                Some(old)
            }
        }
    }

    pub(crate) fn record_v4(&mut self, ip: Ipv4Addr) -> Option<Ipv4Addr> {
        Self::record(&mut self.last_ipv4, ip)
    }

    pub(crate) fn record_v6(&mut self, ip: Ipv6Addr) -> Option<Ipv6Addr> {
        Self::record(&mut self.last_ipv6, ip)
    }

    pub(crate) fn clear(&mut self) {
        self.last_ipv4 = None;
        self.last_ipv6 = None;
    }

    pub(crate) fn retain_family(&mut self, family: IpCheckFamily) {
        match family {
            IpCheckFamily::Ipv4 => self.last_ipv6 = None,
            IpCheckFamily::Ipv6 => self.last_ipv4 = None,
            IpCheckFamily::Both => {}
        }
    }
}

/// Conservative retry delay when all endpoints for a family fail: 1x -> 2x -> 5x (cap).
pub(crate) fn retry_delay(base: Duration, consecutive_failures: u32) -> Duration {
    match consecutive_failures {
        0 | 1 => base,
        2 => base.saturating_mul(2),
        _ => base.saturating_mul(5),
    }
}

async fn read_capped_text(mut resp: Response) -> Result<String> {
    if resp
        .content_length()
        .is_some_and(|n| n > MAX_BODY_BYTES as u64)
    {
        return Err(anyhow!("IP response exceeds {MAX_BODY_BYTES} bytes"));
    }
    let mut buf = Vec::with_capacity(MAX_BODY_BYTES);
    while let Some(chunk) = resp.chunk().await? {
        if buf.len().saturating_add(chunk.len()) > MAX_BODY_BYTES {
            return Err(anyhow!("IP response exceeds {MAX_BODY_BYTES} bytes"));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8(buf)?)
}

pub(crate) async fn fetch_ip<T>(client: &Client, endpoints: &[String]) -> Result<T>
where
    T: FromStr,
    T::Err: Display,
{
    for endpoint in endpoints {
        let attempt = tokio::time::timeout(REQUEST_TIMEOUT, async {
            let resp = client.get(endpoint).send().await?.error_for_status()?;
            let text = read_capped_text(resp).await?;
            text.trim()
                .parse::<T>()
                .map_err(|e| anyhow!("invalid IP address: {e}"))
        })
        .await;
        match attempt {
            Ok(Ok(ip)) => return Ok(ip),
            Ok(Err(e)) => tracing::debug!(endpoint, error = %e, "IP probe failed"),
            Err(_) => tracing::debug!(endpoint, "IP probe timed out"),
        }
    }
    Err(anyhow!("all IP endpoints failed"))
}

/// Opens a new connection for every probe: one that stays open keeps the old route, and with it the
/// old address.
fn client() -> Client {
    release::own_client_builder()
        .pool_max_idle_per_host(0)
        .build()
        .expect("HTTP client")
}

pub(crate) struct IpWatcher {
    engine: Arc<Engine>,
    client: Client,
    ipv4_endpoints: Vec<String>,
    ipv6_endpoints: Vec<String>,
    poll_interval: Duration,
    state: Mutex<IpState>,
}

impl IpWatcher {
    pub(crate) fn new(engine: Arc<Engine>) -> Self {
        Self {
            engine,
            client: client(),
            ipv4_endpoints: IPV4_ENDPOINTS.iter().map(|s| (*s).to_string()).collect(),
            ipv6_endpoints: IPV6_ENDPOINTS.iter().map(|s| (*s).to_string()).collect(),
            poll_interval: POLL_INTERVAL,
            state: Mutex::new(IpState::default()),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_config(
        engine: Arc<Engine>,
        ipv4_endpoints: Vec<String>,
        ipv6_endpoints: Vec<String>,
        poll_interval: Duration,
    ) -> Self {
        Self {
            engine,
            client: client(),
            ipv4_endpoints,
            ipv6_endpoints,
            poll_interval,
            state: Mutex::new(IpState::default()),
        }
    }

    pub(crate) async fn has_eligible_hoster_waits(&self) -> bool {
        let now = now_ms();
        let plugins: Vec<String> = {
            let waits = self.engine.hoster_waits.lock().unwrap();
            let active = self.engine.active.lock().unwrap();
            waits
                .iter()
                .filter(|(plugin, wait)| {
                    wait.until > now
                        && !active
                            .values()
                            .any(|a| a.route.hoster == **plugin && a.route.proxy_id.is_none())
                })
                .map(|(plugin, _)| plugin.clone())
                .collect()
        };
        if plugins.is_empty() {
            return false;
        }
        let Ok(json) = serde_json::to_string(&plugins) else {
            return false;
        };
        sqlx::query_scalar::<_, i64>(
            "SELECT EXISTS(
                SELECT 1
                FROM downloads d
                JOIN packages p ON p.id = d.package_id
                WHERE d.status = ?
                  AND d.plugin_id IN (SELECT value FROM json_each(?))
                  AND d.retry_at IS NOT NULL
                  AND d.retry_at > ?
                  AND p.proxy_id IS NULL
                  AND NOT EXISTS (
                      SELECT 1
                      FROM downloads r
                      JOIN packages rp ON rp.id = r.package_id
                      WHERE r.plugin_id = d.plugin_id
                        AND r.status IN (?, ?)
                        AND rp.proxy_id IS NULL
                  )
            )",
        )
        .bind(status::QUEUED)
        .bind(json)
        .bind(now)
        .bind(status::RESOLVING)
        .bind(status::DOWNLOADING)
        .fetch_one(&self.engine.db)
        .await
        .is_ok_and(|found| found != 0)
    }

    /// Probes the configured address family once; returns whether at least one probe succeeded.
    pub(crate) async fn probe_once(&self, family: IpCheckFamily) -> bool {
        let mut any_ok = false;
        let mut changed: Option<(IpAddr, IpAddr)> = None;

        if matches!(family, IpCheckFamily::Ipv4 | IpCheckFamily::Both) {
            if let Ok(ip) = fetch_ip::<Ipv4Addr>(&self.client, &self.ipv4_endpoints).await {
                any_ok = true;
                if let Some(old) = self.state.lock().unwrap().record_v4(ip) {
                    changed = Some((IpAddr::V4(old), IpAddr::V4(ip)));
                }
            }
        }
        if matches!(family, IpCheckFamily::Ipv6 | IpCheckFamily::Both) {
            if let Ok(ip) = fetch_ip::<Ipv6Addr>(&self.client, &self.ipv6_endpoints).await {
                any_ok = true;
                if let Some(old) = self.state.lock().unwrap().record_v6(ip) {
                    changed = Some((IpAddr::V6(old), IpAddr::V6(ip)));
                }
            }
        }
        if let Some((old, new)) = changed {
            match self.engine.clear_hoster_waits_for_ip_change().await {
                Ok(restarted) => tracing::info!(
                    old_ip = %old,
                    new_ip = %new,
                    restarted,
                    "external IP changed; restarted hoster-limited downloads"
                ),
                Err(e) => tracing::warn!("clearing hoster waits after IP change: {e:#}"),
            }
        }
        any_ok
    }

    async fn wait_idle(&self) -> bool {
        tokio::select! {
            _ = self.engine.shutdown.cancelled() => false,
            _ = self.engine.ip_watch_wake.notified() => true,
        }
    }

    async fn wait_remaining(&self, remaining: Duration) -> bool {
        tokio::select! {
            _ = self.engine.shutdown.cancelled() => false,
            _ = self.engine.ip_watch_wake.notified() => true,
            _ = tokio::time::sleep(remaining) => true,
        }
    }

    fn reset_state(&self, failures: &mut u32, last_probe: &mut Option<Instant>) {
        self.state.lock().unwrap().clear();
        *failures = 0;
        *last_probe = None;
    }

    pub(crate) async fn run(self: Arc<Self>) {
        let mut failures = 0u32;
        let mut last_probe: Option<Instant> = None;
        let mut last_family: Option<IpCheckFamily> = None;

        while !self.engine.shutdown.is_cancelled() {
            let settings = self.engine.settings();
            if !settings.restart_on_ip_change {
                self.reset_state(&mut failures, &mut last_probe);
                last_family = None;
                if !self.wait_idle().await {
                    break;
                }
                continue;
            }
            self.state
                .lock()
                .unwrap()
                .retain_family(settings.ip_change_family);
            if !self.has_eligible_hoster_waits().await {
                self.reset_state(&mut failures, &mut last_probe);
                last_family = None;
                if !self.wait_idle().await {
                    break;
                }
                continue;
            }
            if last_family == Some(settings.ip_change_family) {
                if let Some(at) = last_probe {
                    let delay = retry_delay(self.poll_interval, failures);
                    if let Some(remaining) = delay.checked_sub(at.elapsed()) {
                        if !remaining.is_zero() {
                            if !self.wait_remaining(remaining).await {
                                break;
                            }
                            continue;
                        }
                    }
                }
            }
            let ok = self.probe_once(settings.ip_change_family).await;
            last_probe = Some(Instant::now());
            last_family = Some(settings.ip_change_family);
            failures = if ok { 0 } else { failures.saturating_add(1) };
        }
    }
}

impl Engine {
    pub(crate) fn wake_ip_watch(&self) {
        self.ip_watch_wake.notify_one();
    }

    pub async fn watch_ip_changes(self: Arc<Self>) {
        Arc::new(IpWatcher::new(self)).run().await;
    }
}
