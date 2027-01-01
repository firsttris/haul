//! Hoster-wide limit detection: notifies scripts once when nothing of a hoster can load any more.

use crate::db::{self, status, Download};
use crate::engine::Engine;
use crate::util::now_ms;

/// A hoster-wide wait and whether `hoster.limit` was already sent for this limit.
pub(super) struct HosterWait {
    pub(super) until: i64,
    pub(super) message: String,
    pub(super) told: bool,
}

impl Engine {
    fn has_active_hoster(&self, plugin: &str) -> bool {
        self.active
            .lock()
            .unwrap()
            .values()
            .any(|a| a.route.hoster == plugin)
    }

    fn claim_hoster_limit(&self, plugin: &str) -> bool {
        let now = now_ms();
        let mut waits = self.hoster_waits.lock().unwrap();
        let Some(wait) = waits.get_mut(plugin) else {
            return false;
        };
        if wait.until <= now || wait.told {
            return false;
        }
        wait.told = true;
        true
    }

    /// Tells scripts `hoster.limit` once per limit when nothing of a limited hoster is running
    /// and all of its remaining queued downloads are waiting.
    pub(super) async fn check_hoster_limits(&self) {
        let now = now_ms();
        let untold: Vec<(String, String)> = {
            let waits = self.hoster_waits.lock().unwrap();
            waits
                .iter()
                .filter(|(_, w)| w.until > now && !w.told)
                .map(|(p, w)| (p.clone(), w.message.clone()))
                .collect()
        };
        if untold.is_empty() {
            return;
        }
        let _ = self.apply_hoster_waits().await;
        for (plugin, message) in untold {
            if self.has_active_hoster(&plugin) {
                continue;
            }
            let Some(package_id) = limited_package(self, &plugin).await else {
                continue;
            };
            if self.has_active_hoster(&plugin) || !self.claim_hoster_limit(&plugin) {
                continue;
            }
            if let Ok(Some(pkg)) = db::get_package(&self.db, package_id).await {
                self.hoster_limit_script_event(&pkg, &plugin, &message);
            }
        }
    }
}

async fn limited_package(engine: &Engine, plugin_id: &str) -> Option<i64> {
    let active_downloads: Vec<Download> =
        sqlx::query_as("SELECT * FROM downloads WHERE status IN (?, ?, ?) AND plugin_id = ?")
            .bind(status::QUEUED)
            .bind(status::RESOLVING)
            .bind(status::DOWNLOADING)
            .bind(plugin_id)
            .fetch_all(&engine.db)
            .await
            .unwrap_or_default();

    let first = active_downloads.first()?.package_id;
    let now = now_ms();
    let all_limited = active_downloads
        .iter()
        .all(|d| d.status == status::QUEUED && d.retry_at.is_some_and(|retry_at| retry_at > now));
    all_limited.then_some(first)
}
