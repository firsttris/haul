//! Asking the hosters whether links are online, their names and sizes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use futures::StreamExt;
use tokio::time::MissedTickBehavior;

use super::{video, worker, Engine};
use crate::db::{self, status, Download};
use crate::events::View;
use crate::plugins::{ErrorKind, PluginManager};
use crate::proxy::ProxyProfile;
use crate::util::{self};

/// How often a running check tells its results: with each the UI fetches the whole list.
const NEWS_EVERY: Duration = Duration::from_secs(2);

/// How many links of a package are checked at once.
const PARALLEL: usize = 4;
/// How often in a row a check waits for a limited hoster without getting one link checked.
const ROUNDS: usize = 3;

/// The longest wait a check sits out; the links of a hoster that names more stay unknown.
const PATIENCE: Duration = Duration::from_secs(30 * 60);

/// The hosters that said in this round that they are limited, and until when.
struct Limits<'a> {
    plugins: &'a PluginManager,
    waits: Mutex<HashMap<String, Limit>>,
}

#[derive(Clone, Copy)]
struct Limit {
    until: Instant,
    /// Longer than [`PATIENCE`].
    long: bool,
}

impl Limits<'_> {
    fn hoster(&self, d: &Download) -> Option<String> {
        Some(self.plugins.find_for(&d.url)?.id.clone())
    }

    fn per_hoster(&self, links: &[Download]) -> HashMap<String, usize> {
        let mut count = HashMap::new();
        for hoster in links.iter().filter_map(|d| self.hoster(d)) {
            *count.entry(hoster).or_default() += 1;
        }
        count
    }

    fn holds(&self, d: &Download) -> bool {
        let waits = self.waits.lock().unwrap();
        !waits.is_empty() && self.hoster(d).is_some_and(|h| waits.contains_key(&h))
    }

    fn set(&self, d: &Download, wait: Duration) {
        if let Some(hoster) = self.hoster(d) {
            let limit = Limit {
                until: Instant::now() + wait.min(PATIENCE),
                long: wait > PATIENCE,
            };
            self.waits.lock().unwrap().insert(hoster, limit);
        }
    }
}

impl Engine {
    /// Online check for all downloads of a package: plugin `check` or an HTTP probe.
    pub async fn check_package(self: &Arc<Self>, package_id: i64) -> Result<()> {
        self.check_downloads(package_id, false, true).await
    }

    /// `probe_direct`: also check links no plugin handles, with an HTTP request.
    pub(super) async fn check_downloads(
        self: &Arc<Self>,
        package_id: i64,
        only_unknown: bool,
        probe_direct: bool,
    ) -> Result<()> {
        let downloads = db::package_downloads(&self.db, package_id)
            .await?
            .into_iter()
            .filter(|d| d.status != status::CRAWLING)
            .filter(|d| probe_direct || self.plugins.find_for(&d.url).is_some())
            .filter(|d| !only_unknown || (d.online == "unknown" && d.error.is_none()));
        let news = AtomicBool::new(false);
        let checks = self.check_in_rounds(package_id, downloads.collect(), &news);
        tokio::pin!(checks);
        let mut news_due = tokio::time::interval(NEWS_EVERY);
        news_due.set_missed_tick_behavior(MissedTickBehavior::Delay);
        news_due.tick().await; // the first one comes at once
        let result = loop {
            tokio::select! {
                result = &mut checks => break result,
                _ = news_due.tick() => if news.swap(false, Ordering::Relaxed) {
                    self.tell_checked(package_id).await?;
                }
            }
        };
        self.tell_checked(package_id).await?;
        result
    }

    /// The package may have been started or removed while its links are checked.
    async fn tell_checked(&self, package_id: i64) -> Result<()> {
        if let Some(pkg) = db::get_package(&self.db, package_id).await? {
            self.events.list_changed(View::of(pkg.collector));
        }
        Ok(())
    }

    /// Asks about `links`. A hoster that says it is limited is left alone for the rest of the
    /// round; its links that remain get another round once the wait it named is over. Sets `news`
    /// with every result.
    async fn check_in_rounds(
        &self,
        package_id: i64,
        mut links: Vec<Download>,
        news: &AtomicBool,
    ) -> Result<()> {
        // Per hoster: when it may be asked again, and how many waits in a row were in vain.
        let mut waits: HashMap<String, (Instant, usize)> = HashMap::new();
        while !links.is_empty() {
            let limits = Limits {
                plugins: &self.plugins,
                waits: Mutex::default(),
            };
            let now = Instant::now();
            let (due, mut later): (Vec<_>, Vec<_>) = links.into_iter().partition(|d| {
                let wait = limits.hoster(d).and_then(|h| waits.get(&h).copied());
                wait.is_none_or(|(until, _)| until <= now)
            });
            // Before each round: a proxy the package got meanwhile is not to be gone around.
            let proxy = self.package_proxy(package_id).await?;
            let asked = limits.per_hoster(&due);
            let left = self.check_round(due, proxy.as_ref(), &limits, news).await;
            let open = limits.per_hoster(&left);
            let limited = limits.waits.lock().unwrap().clone();
            for (hoster, limit) in &limited {
                let before = waits.get(hoster).map_or(0, |(_, in_vain)| *in_vain);
                let in_vain = match open.get(hoster) < asked.get(hoster) {
                    true => 0,
                    false => before + 1,
                };
                waits.insert(hoster.clone(), (limit.until, in_vain));
            }
            later.extend(left.into_iter().filter(|d| {
                let hoster = limits.hoster(d).unwrap_or_default();
                limited.get(&hoster).is_some_and(|limit| !limit.long)
                    && waits.get(&hoster).is_some_and(|(_, n)| *n < ROUNDS)
            }));
            let until = |d: &Download| Some(waits.get(&limits.hoster(d)?)?.0);
            let Some(next) = later.iter().filter_map(until).min() else {
                return Ok(());
            };
            tokio::select! {
                () = self.shutdown.cancelled() => return Ok(()),
                () = tokio::time::sleep_until(next.into()) => {}
            }
            links = self.still_waiting(package_id, later).await;
        }
        Ok(())
    }

    /// One pass over `links`; returns those a limited hoster has not answered for.
    async fn check_round(
        &self,
        links: Vec<Download>,
        proxy: Option<&ProxyProfile>,
        limits: &Limits<'_>,
        news: &AtomicBool,
    ) -> Vec<Download> {
        futures::stream::iter(links)
            .map(|d| async move {
                if limits.holds(&d) {
                    return Some(d);
                }
                let checked = self.check_download(&d, proxy).await;
                news.store(true, Ordering::Relaxed);
                match checked {
                    Ok(None) => None,
                    Ok(Some(wait)) => {
                        limits.set(&d, wait);
                        Some(d)
                    }
                    Err(e) => {
                        tracing::debug!(id = d.id, "check failed: {e:#}");
                        None
                    }
                }
            })
            .buffer_unordered(PARALLEL)
            .filter_map(|left| async move { left })
            .collect()
            .await
    }

    /// `links` as they are after a wait, without those deleted, started or moved to
    /// another package (which may have another proxy) meanwhile.
    async fn still_waiting(&self, package_id: i64, links: Vec<Download>) -> Vec<Download> {
        let mut out = Vec::new();
        for d in links {
            match db::get_download(&self.db, d.id).await {
                Ok(Some(d))
                    if d.package_id == package_id
                        && [status::COLLECTED, status::QUEUED].contains(&&*d.status) =>
                {
                    out.push(d)
                }
                _ => {}
            }
        }
        out
    }

    /// Asks about one link. `Some`: its hoster is limited, for that long.
    async fn check_download(
        &self,
        d: &Download,
        proxy: Option<&ProxyProfile>,
    ) -> Result<Option<Duration>> {
        let plugin = self.plugins.find_for(&d.url);
        // yt-dlp does not go through proxy profiles (yet): a link is not shown to it then.
        if plugin.is_none()
            && proxy.is_none()
            && d.kind.as_deref() != Some(db::KIND_FILE)
            && video::check(self, d).await?
        {
            return Ok(None);
        }
        let mut hash = None;
        let mut limited = None;
        let (online, name, size, err) = match &plugin {
            Some(p) if p.has_check => {
                // Like JD's and pyLoad's link check: anonymous, without the premium session.
                // Logged in, hosters like ddownload redirect the file page straight to the file
                // ("direct downloads"), so name and size never show up.
                match self.plugins.check(p, &d.url, None, proxy).await {
                    Ok(r) => {
                        hash = r.hash.filter(|h| h.usable()).map(|h| h.to_db());
                        (
                            if r.online.unwrap_or(true) {
                                "online"
                            } else {
                                "offline"
                            },
                            r.name.map(|n| util::sanitize_filename(&n)),
                            r.size,
                            None,
                        )
                    }
                    Err(e) if e.kind == ErrorKind::Offline => {
                        ("offline", None, None, Some(e.message))
                    }
                    Err(e) => {
                        limited = e.wait_secs.filter(|_| e.hoster_wide);
                        ("unknown", None, None, Some(e.message))
                    }
                }
            }
            Some(_) => ("unknown", None, None, None),
            None => match worker::probe_direct(&self.plugins.direct_clients(proxy).follow, &d.url)
                .await
            {
                Ok(p) => ("online", p.name, p.size, None),
                Err(e) => {
                    let offline = e.to_string().contains("404") || e.to_string().contains("410");
                    (
                        if offline { "offline" } else { "unknown" },
                        None,
                        None,
                        Some(format!("{e:#}")),
                    )
                }
            },
        };
        sqlx::query(
            "UPDATE downloads SET online = ?, name = COALESCE(?, name), size = COALESCE(?, size),
             hash = COALESCE(?, hash), plugin_id = ?,
             error = CASE WHEN status IN ('collected','queued') THEN ? ELSE error END WHERE id = ?",
        )
        .bind(online)
        .bind(name)
        .bind(size)
        .bind(hash)
        .bind(plugin.map(|p| p.id.clone()))
        .bind(err)
        .bind(d.id)
        .execute(&self.db)
        .await?;
        Ok(limited.map(Duration::from_secs))
    }
}

#[cfg(test)]
mod news_tests;
#[cfg(test)]
mod tests;
