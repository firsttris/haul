//! Folder links and link protectors: replacing a link by the ones behind it.

use std::sync::Arc;

use anyhow::Result;

use super::Engine;
use crate::db::{self, status, Download};
use crate::events::Topic;
use crate::plugins::{ErrorKind, PluginError};
use crate::util::{self, now_ms};

/// What replaces a crawled link: its files, or the link itself with an error.
struct NewLink {
    url: String,
    name: String,
    size: Option<i64>,
    /// `online` when name and size came from the hoster: the link counts as checked.
    online: &'static str,
    error: Option<String>,
    password: Option<String>,
    hash: Option<String>,
    subdir: Option<String>,
}

/// Which package names `crawl_package` may replace with the folder name: the ones it set itself.
pub(super) struct Rename {
    pub(super) name: Option<String>,
    pub(super) dir: Option<String>,
}

impl Engine {
    /// Expands the folder links of a package (status `crawling`) through their plugin's
    /// `crawl`, like JD's link crawler: each link is replaced by the files behind it. A failing
    /// crawl keeps the link, with the error, so it stays visible. Links deleted meanwhile are
    /// skipped.
    #[expect(clippy::too_many_lines, reason = "older than the check, to be split")]
    pub(super) async fn crawl_package(self: &Arc<Self>, pkg_id: i64, rename: Rename) -> Result<()> {
        let links: Vec<Download> = db::package_downloads(&self.db, pkg_id)
            .await?
            .into_iter()
            .filter(|d| d.status == status::CRAWLING)
            .collect();
        let mut folder_name = None;
        let proxy = self.package_proxy(pkg_id).await;
        for d in links {
            let password = crate::captcha::Password::new(d.password.clone());
            let job = crate::plugins::Job {
                name: None,
                password: &password,
                slot: None,
                free_fallback: true,
            };
            let result = match self.plugins.find_for(&d.url).filter(|p| p.has_crawl) {
                // The profile of the package is gone: no request goes out without it.
                Some(_) if proxy.is_err() => Err(PluginError::fatal(
                    proxy
                        .as_ref()
                        .err()
                        .map(|e| format!("{e:#}"))
                        .unwrap_or_default(),
                )),
                Some(plugin) => {
                    let proxy = proxy.as_ref().ok().and_then(Option::as_ref);
                    let acc = if plugin.crawl_with_account {
                        self.pick_account(&plugin.id, proxy).await.ok().flatten()
                    } else {
                        None
                    };
                    let r = self
                        .plugins
                        .crawl(&plugin, &d.url, acc.as_ref(), proxy, &job)
                        .await;
                    if let Some(a) = &acc {
                        self.save_session(&plugin.id, a.id, proxy).await;
                        if let Err(e) = &r {
                            self.recheck_rejected_account(a.id, e).await;
                        }
                    }
                    r
                }
                // The plugin is gone (reloaded without it): keep the link as it is.
                None => Ok(crate::plugins::CrawlResult {
                    package_name: None,
                    files: vec![crate::plugins::CrawledFile {
                        url: d.url.clone(),
                        name: None,
                        size: None,
                        hash: None,
                        path: None,
                    }],
                }),
            };
            let Some(pkg) = db::get_package(&self.db, pkg_id).await? else {
                return Ok(());
            };
            // The package may have been started from the Linksammler meanwhile.
            let target = if pkg.collector {
                status::COLLECTED
            } else {
                status::QUEUED
            };
            let links = match result {
                Ok(r) if !r.files.is_empty() => {
                    folder_name = folder_name.or(r.package_name.filter(|n| !n.trim().is_empty()));
                    r.files
                        .into_iter()
                        .map(|f| NewLink {
                            online: if f.name.is_some() {
                                "online"
                            } else {
                                "unknown"
                            },
                            name: f
                                .name
                                .as_deref()
                                .map(util::sanitize_filename)
                                .or_else(|| util::filename_from_url(&f.url))
                                .unwrap_or_else(|| "download".into()),
                            url: f.url,
                            size: f.size,
                            error: None,
                            // JD: the crawler gives its files the folder's password.
                            password: password.get(),
                            hash: f.hash.filter(|h| h.usable()).map(|h| h.to_db()),
                            subdir: f
                                .path
                                .as_deref()
                                .map(util::sanitize_rel_dir)
                                .filter(|p| !p.is_empty()),
                        })
                        .collect()
                }
                Ok(_) => vec![NewLink {
                    error: Some(crate::msg!("server_links_folderEmpty")),
                    password: password.get(),
                    ..NewLink::keep(&d)
                }],
                Err(e) => {
                    let site = crate::cloudflare::site_of(&d.url);
                    tracing::warn!(id = d.id, url = %site, "crawl: {}", crate::i18n::plain(&e.message));
                    vec![NewLink {
                        online: if e.kind == ErrorKind::Offline {
                            "offline"
                        } else {
                            "unknown"
                        },
                        error: Some(e.message),
                        password: password.get(),
                        ..NewLink::keep(&d)
                    }]
                }
            };
            self.replace_link(&d, &links, target).await?;
            if target == status::QUEUED {
                self.wake();
            }
        }
        if let Some(folder) = folder_name {
            self.rename_after_crawl(pkg_id, &rename, &folder).await?;
        }
        Ok(())
    }

    /// Swaps a crawled link for its files, in one transaction; nothing if it was deleted.
    async fn replace_link(&self, d: &Download, links: &[NewLink], status: &str) -> Result<()> {
        let mut tx = self.db.begin().await?;
        let gone = sqlx::query("DELETE FROM downloads WHERE id = ? AND status = ?")
            .bind(d.id)
            .bind(status::CRAWLING)
            .execute(&mut *tx)
            .await?
            .rows_affected()
            == 0;
        if gone {
            return Ok(());
        }
        let now = now_ms();
        for l in links {
            // A folder link added to a started package keeps its files waiting for the check
            // that groups mirrors, as the link itself did.
            let hold = d.hold;
            sqlx::query(
                "INSERT INTO downloads(package_id, url, plugin_id, status, name, size, online, error, password, hash, subdir, hold, created_at)
                 VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(d.package_id)
            .bind(&l.url)
            .bind(self.plugins.find_for(&l.url).map(|p| p.id.clone()))
            .bind(status)
            .bind(&l.name)
            .bind(l.size)
            .bind(l.online)
            .bind(&l.error)
            .bind(&l.password)
            .bind(&l.hash)
            .bind(&l.subdir)
            .bind(hold)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        self.events.changed(Topic::Downloads);
        Ok(())
    }

    /// Names the package after the crawled folder, unless the user named it (then or since).
    async fn rename_after_crawl(&self, pkg_id: i64, rename: &Rename, folder: &str) -> Result<()> {
        if let Some(old) = &rename.name {
            sqlx::query("UPDATE packages SET name = ? WHERE id = ? AND name = ?")
                .bind(folder)
                .bind(pkg_id)
                .bind(old)
                .execute(&self.db)
                .await?;
        }
        if let Some(old) = &rename.dir {
            sqlx::query("UPDATE packages SET target_dir = ? WHERE id = ? AND target_dir = ?")
                .bind(util::sanitize_filename(folder))
                .bind(pkg_id)
                .bind(old)
                .execute(&self.db)
                .await?;
        }
        self.events.changed(Topic::Downloads);
        Ok(())
    }

    /// Crawls a package. If it is started, that is work of the queue, and maybe its last: a crawl
    /// that queued nothing.
    pub(super) async fn crawl_for_queue(self: &Arc<Self>, pkg_id: i64, rename: Rename) {
        let started = async || {
            let pkg = db::get_package(&self.db, pkg_id).await;
            pkg.is_ok_and(|p| p.is_some_and(|p| !p.collector))
        };
        let crawling = if started().await {
            Some(self.script_state.crawling())
        } else {
            None
        };
        if let Err(e) = self.crawl_package(pkg_id, rename).await {
            tracing::warn!(pkg_id, "crawl: {e:#}");
        }
        // Started meanwhile.
        if crawling.is_none() && started().await {
            self.script_state.ended();
        }
        drop(crawling);
        self.check_queue_end().await;
    }

    /// Crawls cut short by a restart start over.
    pub(super) async fn resume_crawls(self: Arc<Self>) {
        let pkgs: Vec<i64> =
            match sqlx::query_scalar("SELECT DISTINCT package_id FROM downloads WHERE status = ?")
                .bind(status::CRAWLING)
                .fetch_all(&self.db)
                .await
            {
                Ok(p) => p,
                Err(e) => {
                    tracing::warn!("resume crawls: {e:#}");
                    return;
                }
            };
        for pkg in pkgs {
            // The name given before the restart is unknown now: keep it.
            let rename = Rename {
                name: None,
                dir: None,
            };
            self.crawl_for_queue(pkg, rename).await;
        }
    }
}

impl NewLink {
    fn keep(d: &Download) -> Self {
        Self {
            url: d.url.clone(),
            name: d.name.clone(),
            size: d.size,
            online: "unknown",
            error: None,
            password: d.password.clone(),
            hash: d.hash.clone(),
            subdir: d.subdir.clone(),
        }
    }
}
