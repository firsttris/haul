//! Asking the hosters whether links are online, their names and sizes.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use futures::StreamExt;
use tokio::time::MissedTickBehavior;

use super::{video, worker, Engine};
use crate::db::{self, status, Download};
use crate::events::View;
use crate::plugins::ErrorKind;
use crate::proxy::ProxyProfile;
use crate::util::{self};

/// How often a running check tells its results: with each the UI fetches the whole list.
const NEWS_EVERY: Duration = Duration::from_secs(2);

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
        let mut checks = futures::stream::iter(downloads)
            .map(|d| {
                let this = self.clone();
                let proxy = proxy.clone();
                async move {
                    if let Err(e) = this.check_download(&d, proxy.as_ref()).await {
                        tracing::debug!(id = d.id, "check failed: {e:#}");
                    }
                }
            })
            .buffer_unordered(4);
        let mut news = false;
        let mut news_due = tokio::time::interval(NEWS_EVERY);
        news_due.set_missed_tick_behavior(MissedTickBehavior::Delay);
        news_due.tick().await; // the first one comes at once
        loop {
            tokio::select! {
                checked = checks.next() => match checked {
                    Some(()) => news = true,
                    None => break,
                },
                _ = news_due.tick(), if news => {
                    news = false;
                    self.tell_checked(package_id).await?;
                }
            }
        }
        self.tell_checked(package_id).await
    }

    /// The package may have been started or removed while its links are checked.
    async fn tell_checked(&self, package_id: i64) -> Result<()> {
        if let Some(pkg) = db::get_package(&self.db, package_id).await? {
            self.events.list_changed(View::of(pkg.collector));
        }
        Ok(())
    }

    async fn check_download(&self, d: &Download, proxy: Option<&ProxyProfile>) -> Result<()> {
        let plugin = self.plugins.find_for(&d.url);
        // yt-dlp does not go through proxy profiles (yet): a link is not shown to it then.
        if plugin.is_none()
            && proxy.is_none()
            && d.kind.as_deref() != Some(db::KIND_FILE)
            && video::check(self, d).await?
        {
            return Ok(());
        }
        let mut hash = None;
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
                    Err(e) => ("unknown", None, None, Some(e.message)),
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
        Ok(())
    }
}

#[cfg(test)]
mod tests;
