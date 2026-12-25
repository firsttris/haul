//! Asking the hosters whether links are online, their names and sizes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use futures::StreamExt;

use super::{video, worker, Engine};
use crate::db::{self, status, Download};
use crate::events::Topic;
use crate::plugins::{ErrorKind, PluginManager};
use crate::proxy::ProxyProfile;
use crate::util::{self};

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
        let proxy = self.package_proxy(package_id).await?;
        let downloads = db::package_downloads(&self.db, package_id)
            .await?
            .into_iter()
            .filter(|d| d.status != status::CRAWLING)
            .filter(|d| probe_direct || self.plugins.find_for(&d.url).is_some())
            .filter(|d| !only_unknown || (d.online == "unknown" && d.error.is_none()));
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
        futures::stream::iter(links)
            .map(|d| async move {
                if limits.of(&d).is_some() {
                    return Some(d);
                }
                match self.check_download(&d, proxy).await {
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
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use axum::http::StatusCode;

    use super::*;
    use crate::engine::engine_tests::engine_with;
    use crate::engine::AddLinks;
    use crate::plugins::PluginManager;

    const LINKS: usize = 40;

    /// Checks `LINKS` links of a hoster that turns requests away for `limited` after the first
    /// one and names a wait of `wait` seconds. Returns how many it turned away and the downloads.
    async fn check_limited(limited: Duration, wait: u64) -> (usize, Vec<Download>) {
        let (since, refused) = (
            Arc::new(std::sync::OnceLock::new()),
            Arc::new(AtomicUsize::new(0)),
        );
        let count = refused.clone();
        let app = axum::Router::new().fallback(move || {
            let limit = since.get_or_init(Instant::now).elapsed() < limited;
            count.fetch_add(limit as usize, Ordering::SeqCst);
            async move {
                if limit {
                    StatusCode::TOO_MANY_REQUESTS
                } else {
                    StatusCode::OK
                }
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hoster = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("plugins");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let code = format!(
            r#"var __plugin = {{ default: {{ id: "busy", version: 1, matches: [/busy\.test/],
                async check(link, ctx) {{
                    if ((await ctx.http.get("{hoster}/")).status === 200) return {{ online: true }};
                    throw Object.assign(new Error("too many"), {{ haulKind: "temporary", haulWait: {wait}, haulScope: "hoster" }});
                }},
                async resolve() {{ throw new Error("not used"); }},
            }} }};"#
        );
        std::fs::write(plugin_dir.join("busy.js"), code).unwrap();
        let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
        let e = engine_with(dir.path(), plugins).await;
        let links: Vec<_> = (0..LINKS)
            .map(|n| format!("https://busy.test/{n}"))
            .collect();
        let add = AddLinks {
            links: links.join("\n"),
            source: Some("cnl".into()),
            ..Default::default()
        };
        let pkg = e.add_links(add).await.unwrap();
        // Loaded only once the check that comes with adding is over: it found no plugin to ask.
        tokio::time::sleep(Duration::from_millis(500)).await;
        e.plugins.reload().await;
        e.check_package(pkg).await.unwrap();
        let downloads = db::package_downloads(&e.db, pkg).await.unwrap();
        e.shutdown().await;
        (refused.load(Ordering::SeqCst), downloads)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_check_waits_for_a_limited_hoster() {
        let (refused, downloads) = check_limited(Duration::from_millis(700), 1).await;
        assert!(refused <= PARALLEL, "{refused} requests into the limit");
        for d in downloads {
            assert_eq!((d.online.as_str(), d.error), ("online", None));
        }
    }

    /// The links stay unknown, without an error for those that were not asked about.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_check_gives_up_on_a_long_or_endless_limit() {
        for (wait, rounds) in [(86_000, 1), (1, ROUNDS)] {
            let (refused, downloads) = check_limited(Duration::MAX, wait).await;
            assert!(
                refused <= rounds * PARALLEL,
                "{refused} requests into the limit"
            );
            assert!(downloads.iter().all(|d| d.online == "unknown"));
            let named = downloads.iter().filter(|d| d.error.is_some()).count();
            assert!((1..=refused).contains(&named), "{named}");
        }
    }
}
