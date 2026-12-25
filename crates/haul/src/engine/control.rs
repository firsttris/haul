//! Starting, pausing, resuming and deleting downloads.

use std::collections::HashSet;

use anyhow::Result;

use super::{place, video, Engine};
use crate::db::{self, status, Download};
use crate::events::Topic;
use crate::util::now_ms;

impl Engine {
    /// Moves a package from the Linksammler into the queue.
    pub async fn start_package(&self, id: i64) -> Result<()> {
        sqlx::query("UPDATE packages SET collector = 0 WHERE id = ?")
            .bind(id)
            .execute(&self.db)
            .await?;
        sqlx::query("UPDATE downloads SET status = ? WHERE package_id = ? AND status = ? AND online != 'offline'")
            .bind(status::QUEUED)
            .bind(id)
            .bind(status::COLLECTED)
            .execute(&self.db)
            .await?;
        self.events.changed(Topic::Downloads);
        self.wake();
        Ok(())
    }

    /// Starts only the checked downloads of a Linksammler package. They move into a new package
    /// with the same name, folder, archive passwords and proxy; the unchecked ones stay behind in
    /// the Linksammler. All of them checked (or a package already started): the whole package.
    /// Returns the package that was started.
    pub async fn start_selected(&self, id: i64, only: &[i64]) -> Result<i64> {
        let pkg = db::get_package(&self.db, id)
            .await?
            .ok_or_else(|| anyhow::anyhow!(crate::msg!("server_package_notFound")))?;
        let all = self.package_ids(id).await?;
        let chosen: Vec<i64> = all.iter().copied().filter(|d| only.contains(d)).collect();
        if chosen.is_empty() {
            anyhow::bail!(crate::msg!("server_package_noFileSelected"));
        }
        if chosen.len() == all.len() || !pkg.collector {
            self.start_package(id).await?;
            return Ok(id);
        }
        let mut tx = self.db.begin().await?;
        let new_id = sqlx::query(
            "INSERT INTO packages(name, target_dir, source, source_page, passwords, collector, proxy_id,
             auto_extract, delete_archives, remove_archive_downloads, ask_archive_password,
             category, external_id, created_at)
             SELECT name, target_dir, source, source_page, passwords, 0, proxy_id,
             auto_extract, delete_archives, remove_archive_downloads, ask_archive_password,
             category, external_id, ?
             FROM packages WHERE id = ?",
        )
        .bind(now_ms())
        .bind(id)
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
        for d in &chosen {
            sqlx::query("UPDATE downloads SET package_id = ? WHERE id = ? AND package_id = ?")
                .bind(new_id)
                .bind(d)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("UPDATE downloads SET status = ? WHERE package_id = ? AND status = ? AND online != 'offline'")
            .bind(status::QUEUED)
            .bind(new_id)
            .bind(status::COLLECTED)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        self.events.changed(Topic::Downloads);
        self.wake();
        Ok(new_id)
    }

    /// All at once: with one after the other, the slot of the first went to the next that waits.
    pub async fn pause(&self, ids: &[i64]) -> Result<()> {
        let paused: Vec<i64> = sqlx::query_scalar(
            "UPDATE downloads SET status = ?
             WHERE id IN (SELECT value FROM json_each(?)) AND status IN (?, ?, ?) RETURNING id",
        )
        .bind(status::PAUSED)
        .bind(serde_json::to_string(ids)?)
        .bind(status::QUEUED)
        .bind(status::RESOLVING)
        .bind(status::DOWNLOADING)
        .fetch_all(&self.db)
        .await?;
        self.stop_workers(&paused).await;
        self.events.changed(Topic::Downloads);
        Ok(())
    }

    pub async fn resume(&self, ids: &[i64]) -> Result<()> {
        sqlx::query(
            "UPDATE downloads SET status = ?, attempts = 0, furthest = 0, retry_at = NULL, error = NULL
             WHERE id IN (SELECT value FROM json_each(?)) AND status IN (?, ?)",
        )
        .bind(status::QUEUED)
        .bind(serde_json::to_string(ids)?)
        .bind(status::PAUSED)
        .bind(status::FAILED)
        .execute(&self.db)
        .await?;
        self.events.changed(Topic::Downloads);
        self.wake();
        Ok(())
    }

    pub async fn ids_with_status(&self, statuses: &[&str]) -> Result<Vec<i64>> {
        let placeholders = vec!["?"; statuses.len()].join(",");
        let sql = format!("SELECT id FROM downloads WHERE status IN ({placeholders})");
        // Only "?" placeholders are put into the SQL.
        let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql));
        for s in statuses {
            q = q.bind(*s);
        }
        Ok(q.fetch_all(&self.db).await?)
    }

    pub async fn package_ids(&self, package_id: i64) -> Result<Vec<i64>> {
        Ok(
            sqlx::query_scalar("SELECT id FROM downloads WHERE package_id = ?")
                .bind(package_id)
                .fetch_all(&self.db)
                .await?,
        )
    }

    /// Removes downloads and their partial files. Finished files stay on disk.
    pub async fn delete(&self, ids: &[i64]) -> Result<()> {
        // The rows first, all at once: while the workers stop, nothing can start one of them
        // again, and the slot of the first does not go to the next that waits.
        let mut tx = self.db.begin().await?;
        let gone: Vec<Download> = sqlx::query_as(
            "DELETE FROM downloads WHERE id IN (SELECT value FROM json_each(?)) RETURNING *",
        )
        .bind(serde_json::to_string(ids)?)
        .fetch_all(&mut *tx)
        .await?;
        let packages: Vec<db::Package> =
            sqlx::query_as("SELECT * FROM packages WHERE id IN (SELECT value FROM json_each(?))")
                .bind(serde_json::to_string(
                    &gone.iter().map(|d| d.package_id).collect::<HashSet<_>>(),
                )?)
                .fetch_all(&mut *tx)
                .await?;
        sqlx::query("DELETE FROM packages WHERE NOT EXISTS (SELECT 1 FROM downloads d WHERE d.package_id = packages.id)")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        self.events.changed(Topic::Downloads);
        self.stop_workers(ids).await;
        for d in gone.iter().filter(|d| d.status != status::FINISHED) {
            let _ = tokio::fs::remove_file(self.tmp_path(d.id)).await;
            video::remove_work(self, d.id).await;
            // It may have been on its way into the package folder: now, or when the server stopped.
            let pkg = packages.iter().find(|p| p.id == d.package_id);
            if let Some(pkg) = pkg.filter(|_| d.bytes_done > 0) {
                let copy = place::partial(&self.download_dir(pkg, d), d.id);
                let _ = tokio::fs::remove_file(&copy).await;
                self.remove_empty_folders(pkg, &[&copy]).await;
            }
        }
        if gone.iter().any(|d| d.status != status::FINISHED) {
            self.end_queue_quietly().await;
        }
        self.events.changed(Topic::Downloads);
        Ok(())
    }

    /// Removes the parts of downloads that are no longer in the list: the server was killed while
    /// they were deleted. Only of those this database has had, by their number.
    pub async fn remove_left_parts(&self) -> Result<()> {
        // Before the list is read: what is there belongs to a download in it, or to none.
        let mut parts = Vec::new();
        let mut files = tokio::fs::read_dir(&self.cfg.tmp_dir).await?;
        while let Some(file) = files.next_entry().await? {
            let name = file.file_name();
            let id = name.to_str().and_then(|n| n.strip_suffix(".part"));
            let id = id.and_then(|id| id.parse::<i64>().ok());
            if let Some(id) = id.filter(|id| self.tmp_path(*id) == file.path()) {
                parts.push(id);
            }
        }
        let left: Vec<i64> = sqlx::query_scalar(
            "SELECT value FROM json_each(?) WHERE value NOT IN (SELECT id FROM downloads)
             AND value <= (SELECT seq FROM sqlite_sequence WHERE name = 'downloads')",
        )
        .bind(serde_json::to_string(&parts)?)
        .fetch_all(&self.db)
        .await?;
        for id in left {
            let removed = tokio::fs::remove_file(self.tmp_path(id)).await;
            tracing::info!(id, ?removed, "part of a deleted download");
        }
        Ok(())
    }

    pub async fn clear_finished(&self) -> Result<()> {
        let ids = self.ids_with_status(&[status::FINISHED]).await?;
        self.delete(&ids).await
    }
}

#[cfg(test)]
#[path = "control_tests.rs"]
mod tests;
