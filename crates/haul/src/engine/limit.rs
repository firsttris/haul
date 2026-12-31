use std::collections::HashMap;
use std::sync::Mutex;

use crate::db::{status, Download};
use crate::engine::Engine;
use crate::util::now_ms;

/// Hosters whose limit holds for all their downloads (`HosterLimitError`, JD:
/// ERROR_IP_BLOCKED): until when, and the hoster's message.
pub type HosterWaits = Mutex<HashMap<String, (i64, String)>>;

/// Multihoster accounts that cannot take a hoster's links for now: (account, domain) →
/// until, and the service's message.
pub type MultihosterSkips = Mutex<HashMap<(i64, String), (i64, String)>>;

pub async fn is_hoster_limited(engine: &Engine, plugin_id: &str) -> bool {
    // Are all downloads for this hoster, that are not 'FAILED' or 'FINISHED', limited?
    let active_downloads: Vec<Download> =
        sqlx::query_as("SELECT * FROM downloads WHERE status IN (?, ?, ?) AND plugin_id = ?")
            .bind(status::QUEUED)
            .bind(status::RESOLVING)
            .bind(status::DOWNLOADING)
            .bind(plugin_id)
            .fetch_all(&engine.db)
            .await
            .unwrap_or_default();

    if active_downloads.is_empty() {
        tracing::debug!(plugin_id, "is_hoster_limited: no active downloads");
        return false;
    }

    let now = now_ms();
    for d in active_downloads {
        // If a download is running (DOWNLOADING/RESOLVING), the condition is not met
        if d.status == status::DOWNLOADING || d.status == status::RESOLVING {
            tracing::debug!(
                id = d.id,
                status = d.status,
                "is_hoster_limited: download running"
            );
            return false;
        }

        // If a download is QUEUED, it must be limited (retry_at in the future)
        if let Some(retry_at) = d.retry_at {
            if retry_at <= now {
                tracing::debug!(
                    id = d.id,
                    retry_at,
                    now,
                    "is_hoster_limited: download not limited (retry_at <= now)"
                );
                return false;
            }
        } else {
            tracing::debug!(
                id = d.id,
                "is_hoster_limited: download not limited (no retry_at)"
            );
            return false;
        }
    }

    tracing::debug!(plugin_id, "is_hoster_limited: all limited");
    true
}
