//! What a check found out about a link, and how it is saved.

use anyhow::Result;
use sqlx::SqliteConnection;

use crate::db::Download;
use crate::plugins::{CheckResult, Plugin};
use crate::util;

pub(super) struct Found {
    pub(super) online: &'static str,
    pub(super) name: Option<String>,
    pub(super) size: Option<i64>,
    pub(super) hash: Option<String>,
    pub(super) error: Option<String>,
}

impl Found {
    pub(super) fn nothing(online: &'static str, error: Option<String>) -> Self {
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

/// Saves what was found. Name, size and checksum stay once something of the file is loaded: they
/// are those of the file then, and another size would start it over. A queued link that waits for
/// its next try keeps the reason.
pub(super) async fn store(
    db: &mut SqliteConnection,
    d: &Download,
    plugin: Option<&Plugin>,
    found: Found,
) -> Result<()> {
    sqlx::query(
        "UPDATE downloads SET online = ?1, plugin_id = ?2,
         name = CASE WHEN bytes_done > 0 OR status IN ('downloading','paused','finished') THEN name ELSE COALESCE(?3, name) END,
         size = CASE WHEN bytes_done > 0 OR status IN ('downloading','paused','finished') THEN size ELSE COALESCE(?4, size) END,
         hash = CASE WHEN bytes_done > 0 OR status IN ('downloading','paused','finished') THEN hash ELSE COALESCE(?5, hash) END,
         error = CASE WHEN status = 'collected' OR (status = 'queued' AND retry_at IS NULL) THEN ?6 ELSE error END WHERE id = ?7",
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
