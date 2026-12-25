//! Starting, pausing, resuming and deleting downloads.

use std::collections::HashSet;

use anyhow::Result;

use super::{video, Engine};
use crate::db::{self, status};
use crate::events::{Topic, View};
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

    pub async fn pause(&self, ids: &[i64]) -> Result<()> {
        for &id in ids {
            let res =
                sqlx::query("UPDATE downloads SET status = ? WHERE id = ? AND status IN (?, ?, ?)")
                    .bind(status::PAUSED)
                    .bind(id)
                    .bind(status::QUEUED)
                    .bind(status::RESOLVING)
                    .bind(status::DOWNLOADING)
                    .execute(&self.db)
                    .await?;
            if res.rows_affected() > 0 {
                self.stop_worker(id).await;
            }
        }
        self.events.changed(Topic::Downloads);
        Ok(())
    }

    pub async fn resume(&self, ids: &[i64]) -> Result<()> {
        for &id in ids {
            sqlx::query(
                "UPDATE downloads SET status = ?, attempts = 0, retry_at = NULL, error = NULL
                 WHERE id = ? AND status IN (?, ?)",
            )
            .bind(status::QUEUED)
            .bind(id)
            .bind(status::PAUSED)
            .bind(status::FAILED)
            .execute(&self.db)
            .await?;
        }
        self.events.changed(Topic::Downloads);
        self.wake();
        Ok(())
    }

    /// Tells the list a download is in. Not always the queue: a failed link of the Linksammler can
    /// be started on its own (`resume`).
    pub(super) async fn download_changed(&self, id: i64) {
        let collector = sqlx::query_scalar(
            "SELECT p.collector FROM packages p JOIN downloads d ON d.package_id = p.id WHERE d.id = ?",
        )
        .bind(id)
        .fetch_optional(&self.db)
        .await;
        match collector {
            Ok(Some(collector)) => self.events.list_changed(View::of(collector)),
            _ => self.events.changed(Topic::Downloads), // removed meanwhile
        }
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
        for &id in ids {
            // Not a finished one: its package would count as unfinished for a moment, and a last
            // file ending just then would not complete it.
            sqlx::query("UPDATE downloads SET status = ? WHERE id = ? AND status != ?")
                .bind(status::PAUSED)
                .bind(id)
                .bind(status::FINISHED)
                .execute(&self.db)
                .await?;
            self.stop_worker(id).await;
            let _ = tokio::fs::remove_file(self.tmp_path(id)).await;
            video::remove_work(self, id).await;
            sqlx::query("DELETE FROM downloads WHERE id = ?")
                .bind(id)
                .execute(&self.db)
                .await?;
        }
        sqlx::query("DELETE FROM packages WHERE NOT EXISTS (SELECT 1 FROM downloads d WHERE d.package_id = packages.id)")
            .execute(&self.db)
            .await?;
        self.events.changed(Topic::Downloads);
        Ok(())
    }

    /// Takes finished downloads out of the list; `only`: those of these, else all.
    pub async fn clear_finished(&self, only: Option<&[i64]>) -> Result<()> {
        let mut ids = self.ids_with_status(&[status::FINISHED]).await?;
        if let Some(only) = only {
            let only: HashSet<_> = only.iter().collect();
            ids.retain(|id| only.contains(id));
        }
        self.delete(&ids).await
    }
}

#[cfg(test)]
mod tests;
