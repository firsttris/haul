//! Asking the hosters whether links are online, their names and sizes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use futures::StreamExt;
use sqlx::SqliteConnection;

use super::{video, worker, Engine};
use crate::db::{self, status, Download};
use crate::events::Topic;
use crate::plugins::{CheckResult, ErrorKind, Plugin, PluginManager, CHECK_MANY};
use crate::proxy::ProxyProfile;
use crate::util;

/// How many links of a package are checked at once.
const PARALLEL: usize = 4;
/// How often in a row a check waits for a limited hoster without getting one link checked.
const ROUNDS: usize = 3;

/// The longest wait a check sits out; the links of a hoster that names more stay unknown.
const PATIENCE: Duration = Duration::from_secs(30 * 60);

/// The hosters that said in this round that they are limited, and for how long.
struct Limits<'a> {
    plugins: &'a PluginManager,
    waits: Mutex<HashMap<String, Duration>>,
}

impl Limits<'_> {
    fn of(&self, d: &Download) -> Option<Duration> {
        let waits = self.waits.lock().unwrap();
        if waits.is_empty() {
            return None;
        }
        waits.get(&self.plugins.find_for(&d.url)?.id).copied()
    }

    fn set(&self, d: &Download, wait: Duration) {
        if let Some(plugin) = self.plugins.find_for(&d.url) {
            self.waits.lock().unwrap().insert(plugin.id.clone(), wait);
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
    /// Of those only the ones a plugin asks about many at a time.
    NewInBatches,
}

impl Which {
    fn covers(&self, d: &Download, plugin: Option<&Plugin>) -> bool {
        let new = d.online == "unknown" && d.error.is_none();
        match self {
            Self::All => true,
            Self::New { probe_direct } => new && (*probe_direct || plugin.is_some()),
            Self::NewInBatches => new && plugin.is_some_and(|p| p.has_check_many),
        }
    }
}

/// What a check found out about a link.
struct Found {
    online: &'static str,
    name: Option<String>,
    size: Option<i64>,
    hash: Option<String>,
    error: Option<String>,
}

impl Found {
    fn nothing(online: &'static str, error: Option<String>) -> Self {
        Self {
            online,
            name: None,
            size: None,
            hash: None,
            error,
        }
    }
}

impl From<CheckResult> for Found {
    fn from(r: CheckResult) -> Self {
        Self {
            online: if r.online.unwrap_or(true) {
                "online"
            } else {
                "offline"
            },
            name: r.name.map(|n| util::sanitize_filename(&n)),
            size: r.size,
            hash: r.hash.filter(|h| h.usable()).map(|h| h.to_db()),
            error: None,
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
        let proxy = self.package_proxy(package_id).await?;
        let downloads = db::package_downloads(&self.db, package_id)
            .await?
            .into_iter()
            .filter(|d| d.status != status::CRAWLING)
            .filter(|d| which.covers(d, self.plugins.find_for(&d.url).as_deref()));
        self.check_in_rounds(downloads.collect(), proxy.as_ref())
            .await;
        self.events.changed(Topic::Downloads);
        Ok(())
    }

    /// Asks about `links`. A hoster that says it is limited is left alone for the rest of the
    /// round; its links that remain get another round once the wait it named is over.
    async fn check_in_rounds(&self, mut links: Vec<Download>, proxy: Option<&ProxyProfile>) {
        let mut in_vain = 0;
        while !links.is_empty() {
            let asked = links.len();
            let limits = Limits {
                plugins: &self.plugins,
                waits: Mutex::default(),
            };
            links = self.check_round(links, proxy, &limits).await;
            in_vain = if links.len() < asked { 0 } else { in_vain + 1 };
            links.retain(|d| limits.of(d).is_some_and(|wait| wait <= PATIENCE));
            let Some(wait) = links.iter().filter_map(|d| limits.of(d)).max() else {
                return;
            };
            if in_vain == ROUNDS {
                return;
            }
            self.events.changed(Topic::Downloads);
            tokio::select! {
                () = self.shutdown.cancelled() => return,
                () = tokio::time::sleep(wait) => {}
            }
            links = self.still_waiting(links).await;
        }
    }

    /// One pass over `links`; returns those a limited hoster has not answered for.
    async fn check_round(
        &self,
        links: Vec<Download>,
        proxy: Option<&ProxyProfile>,
        limits: &Limits<'_>,
    ) -> Vec<Download> {
        futures::stream::iter(self.grouped(links))
            .map(|group| self.check_group(group, proxy, limits))
            .buffer_unordered(PARALLEL)
            .flat_map(futures::stream::iter)
            .collect()
            .await
    }

    /// One group per link, but all links of a plugin with `checkMany` in one.
    fn grouped(&self, links: Vec<Download>) -> Vec<Vec<Download>> {
        let mut groups: Vec<Vec<Download>> = Vec::new();
        let mut of_plugin = HashMap::new();
        for d in links {
            let plugin = self.plugins.find_for(&d.url).filter(|p| p.has_check_many);
            let known = plugin.map(|p| *of_plugin.entry(p.id.clone()).or_insert(groups.len()));
            match known.and_then(|n| groups.get_mut(n)) {
                Some(group) => group.push(d),
                None => groups.push(vec![d]),
            }
        }
        groups
    }

    /// Asks about the links of a group, [`CHECK_MANY`] at a time; returns those left for a
    /// limited hoster.
    async fn check_group(
        &self,
        group: Vec<Download>,
        proxy: Option<&ProxyProfile>,
        limits: &Limits<'_>,
    ) -> Vec<Download> {
        let mut left = Vec::new();
        for links in group.chunks(CHECK_MANY) {
            if limits.of(&links[0]).is_some() {
                left.extend_from_slice(links);
                continue;
            }
            let checked = match links {
                [d] => self.check_download(d, proxy).await,
                _ => self.check_many(links, proxy).await,
            };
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
        self.events.changed(Topic::Downloads);
        Ok(limited.map(Duration::from_secs))
    }

    /// `links` as they are after a wait, without those deleted or started meanwhile.
    async fn still_waiting(&self, links: Vec<Download>) -> Vec<Download> {
        let mut out = Vec::new();
        for d in links {
            match db::get_download(&self.db, d.id).await {
                Ok(Some(d)) if [status::COLLECTED, status::QUEUED].contains(&&*d.status) => {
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

/// Saves what was found. Name, size and checksum stay once the file is being loaded: they are
/// those of the file then.
async fn store(
    db: &mut SqliteConnection,
    d: &Download,
    plugin: Option<&Plugin>,
    found: Found,
) -> Result<()> {
    sqlx::query(
        "UPDATE downloads SET online = ?1, plugin_id = ?2,
         name = CASE WHEN status IN ('downloading','paused','finished') THEN name ELSE COALESCE(?3, name) END,
         size = CASE WHEN status IN ('downloading','paused','finished') THEN size ELSE COALESCE(?4, size) END,
         hash = CASE WHEN status IN ('downloading','paused','finished') THEN hash ELSE COALESCE(?5, hash) END,
         error = CASE WHEN status IN ('collected','queued') THEN ?6 ELSE error END WHERE id = ?7",
    )
    .bind(found.online)
    .bind(plugin.map(|p| p.id.clone()))
    .bind(found.name)
    .bind(found.size)
    .bind(found.hash)
    .bind(found.error)
    .bind(d.id)
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests;
