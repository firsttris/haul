//! Asking the hosters whether links are online, their names and sizes.

mod found;
#[cfg(test)]
mod news_tests;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use futures::StreamExt;
use tokio::time::MissedTickBehavior;

use self::found::{store, Found};
use super::{video, worker, Engine};
use crate::db::{self, status, Download};
use crate::events::Topic;
use crate::plugins::{ErrorKind, Plugin, PluginManager, CHECK_MANY};
use crate::proxy::ProxyProfile;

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

/// Which links of a package are checked.
pub(super) enum Which {
    All,
    /// Those nothing is known about yet; `probe_direct`: with an HTTP request also those no
    /// plugin handles.
    New {
        probe_direct: bool,
    },
    /// New links, and plugin links without a size yet: names a link before mirrors are grouped
    /// when links are added to a package that has already started.
    NewAndSizeless,
}

impl Which {
    fn probes_direct(&self) -> bool {
        matches!(self, Self::All | Self::New { probe_direct: true })
    }

    fn covers(&self, d: &Download, plugin: Option<&Plugin>) -> bool {
        let new = d.online == "unknown" && d.error.is_none();
        match self {
            Self::All => true,
            Self::New { probe_direct } => new && (*probe_direct || plugin.is_some()),
            // A link waiting for its hoster's limit may still have no size: its check can
            // name it without touching the limit of the download.
            Self::NewAndSizeless => plugin.is_some() && (new || d.size.is_none()),
        }
    }
}

impl Engine {
    /// Online check for all downloads of a package: plugin `check` or an HTTP probe.
    pub async fn check_package(self: &Arc<Self>, package_id: i64) -> Result<()> {
        self.check_downloads(package_id, Which::All).await
    }

    pub(super) async fn check_downloads(
        self: &Arc<Self>,
        package_id: i64,
        which: Which,
    ) -> Result<()> {
        if which.probes_direct() && self.package_proxy(package_id).await?.is_none() {
            video::sort_out(self, package_id).await?;
        }
        let mut downloads = db::package_downloads(&self.db, package_id).await?;
        downloads.retain(|d| d.status != status::CRAWLING);
        let checked: Vec<i64> = downloads.iter().map(|d| d.id).collect();
        let downloads = downloads
            .into_iter()
            .filter(|d| which.covers(d, self.plugins.find_for(&d.url).as_deref()));
        let news = AtomicBool::new(false);
        let checks = self.check_in_rounds(package_id, downloads.collect(), &checked, &news);
        tokio::pin!(checks);
        let mut news_due = tokio::time::interval(NEWS_EVERY);
        news_due.set_missed_tick_behavior(MissedTickBehavior::Delay);
        news_due.tick().await; // the first one comes at once

        // Tells both lists: links of the package may have been started meanwhile. It never waits
        // here, where the checks stand still with the database connections it would wait for.
        let result = loop {
            tokio::select! {
                result = &mut checks => break result,
                _ = news_due.tick() => if news.swap(false, Ordering::Relaxed) {
                    self.events.changed(Topic::Downloads);
                }
            }
        };
        let settled = super::mirror::settle_after_check(self, package_id, &checked).await;
        self.events.changed(Topic::Downloads);
        result?;
        settled
    }

    /// Asks about `links`. A hoster that says it is limited is left alone for the rest of the
    /// round; its links that remain get another round once the wait it named is over. Sets `news`
    /// with every result.
    async fn check_in_rounds(
        self: &Arc<Self>,
        package_id: i64,
        mut links: Vec<Download>,
        checked: &[i64],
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
            // The wait can take half an hour: nothing is held for it.
            super::mirror::settle_after_check(self, package_id, checked).await?;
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
        futures::stream::iter(self.grouped(links))
            .map(|group| self.check_group(group, proxy, limits, news))
            .buffer_unordered(PARALLEL)
            .flat_map(futures::stream::iter)
            .collect()
            .await
    }

    /// One group per link, but all links of a plugin with `checkMany` in one. So are those of a
    /// `serial` one: it takes one call at a time anyway, and downloads get their turn in between.
    fn grouped(&self, links: Vec<Download>) -> Vec<Vec<Download>> {
        let mut groups: Vec<Vec<Download>> = Vec::new();
        let mut of_plugin = HashMap::new();
        for d in links {
            let plugin = self.plugins.find_for(&d.url);
            let plugin = plugin.filter(|p| p.has_check_many || p.serial);
            let known = plugin.map(|p| *of_plugin.entry(p.id.clone()).or_insert(groups.len()));
            match known.and_then(|n| groups.get_mut(n)) {
                Some(group) => group.push(d),
                None => groups.push(vec![d]),
            }
        }
        groups
    }

    /// Asks about the links of a group, [`CHECK_MANY`] at a time if the plugin can; returns those
    /// left for a limited hoster.
    async fn check_group(
        &self,
        group: Vec<Download>,
        proxy: Option<&ProxyProfile>,
        limits: &Limits<'_>,
        news: &AtomicBool,
    ) -> Vec<Download> {
        let mut left = Vec::new();
        let plugin = group.first().and_then(|d| self.plugins.find_for(&d.url));
        let at_once = match plugin.is_some_and(|p| p.has_check_many) {
            true => CHECK_MANY,
            false => 1,
        };
        for links in group.chunks(at_once) {
            if limits.holds(&links[0]) {
                left.extend_from_slice(links);
                continue;
            }
            let checked = match links {
                [d] => self.check_download(d, proxy).await,
                _ => self.check_many(links, proxy).await,
            };
            news.store(true, Ordering::Relaxed);
            match checked {
                Ok(None) => {}
                Ok(Some(wait)) => {
                    limits.set(&links[0], wait);
                    left.extend_from_slice(links);
                }
                Err(e) => tracing::debug!(id = links[0].id, "check failed: {e:#}"),
            }
        }
        left
    }

    /// Asks about several links of one plugin at once. `Some`: the hoster is limited, for that
    /// long.
    async fn check_many(
        &self,
        links: &[Download],
        proxy: Option<&ProxyProfile>,
    ) -> Result<Option<Duration>> {
        let Some(plugin) = self.plugins.find_for(&links[0].url) else {
            return Ok(None);
        };
        let urls: Vec<&str> = links.iter().map(|d| d.url.as_str()).collect();
        let answer = self.plugins.check_many(&plugin, &urls, proxy).await;
        let mut tx = self.db.begin().await?;
        let limited = match answer {
            Ok(found) => {
                let found = found.into_iter().chain(std::iter::repeat_with(|| None));
                for (d, r) in links.iter().zip(found) {
                    let found = r.map_or_else(|| Found::nothing("unknown", None), Found::from);
                    store(&mut tx, d, Some(&plugin), found).await?;
                }
                None
            }
            // Never "offline": the error is about the request, not about each link.
            Err(e) => {
                for d in links {
                    let found = Found::nothing("unknown", Some(e.message.clone()));
                    store(&mut tx, d, Some(&plugin), found).await?;
                }
                e.wait_secs.filter(|_| e.hoster_wide)
            }
        };
        tx.commit().await?;
        Ok(limited.map(Duration::from_secs))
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
        let mut limited = None;
        let found = match &plugin {
            // Like JD's and pyLoad's link check: anonymous, without the premium session.
            // Logged in, hosters like ddownload redirect the file page straight to the file
            // ("direct downloads"), so name and size never show up.
            Some(p) if p.has_check => match self.plugins.check(p, &d.url, None, proxy).await {
                Ok(r) => r.into(),
                Err(e) if e.kind == ErrorKind::Offline => {
                    Found::nothing("offline", Some(e.message))
                }
                Err(e) => {
                    limited = e.wait_secs.filter(|_| e.hoster_wide);
                    Found::nothing("unknown", Some(e.message))
                }
            },
            Some(_) => Found::nothing("unknown", None),
            None => match worker::probe_direct(&self.plugins.direct_clients(proxy).follow, &d.url)
                .await
            {
                Ok(p) => Found {
                    name: p.name,
                    size: p.size,
                    ..Found::nothing("online", None)
                },
                Err(e) => {
                    let offline = e.to_string().contains("404") || e.to_string().contains("410");
                    let online = if offline { "offline" } else { "unknown" };
                    Found::nothing(online, Some(format!("{e:#}")))
                }
            },
        };
        let mut db = self.db.acquire().await?;
        store(&mut db, d, plugin.as_deref(), found).await?;
        Ok(limited.map(Duration::from_secs))
    }
}
