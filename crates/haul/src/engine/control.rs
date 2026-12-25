//! Starting, pausing, resuming and deleting downloads.

use std::collections::HashSet;
use std::path::Path;

use anyhow::Result;

use super::{place, video, Engine};
use crate::db::{self, status, Download};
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

    /// Removes downloads and their partial files. Finished files stay on disk; the extraction of
    /// a package that is gone with them ends.
    pub async fn delete(&self, ids: &[i64]) -> Result<()> {
        let packages = self.take_off_list(ids).await?;
        let mut gone = Vec::new();
        for package in packages {
            if db::get_package(&self.db, package).await?.is_none() {
                gone.push(package);
            }
        }
        self.extractions.cancel(&gone);
        Ok(())
    }

    /// [`Self::delete`] for what is done: a running extraction goes on. Returns the packages the
    /// downloads were in.
    pub(super) async fn take_off_list(&self, ids: &[i64]) -> Result<Vec<i64>> {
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
        // Written down until their files are gone: the server may be killed before.
        let unfinished = gone.iter().filter(|d| d.status != status::FINISHED);
        let mut left = Vec::new();
        for d in unfinished {
            // It may be on its way into the package folder: now, or when the server stopped.
            let pkg = packages.iter().find(|p| p.id == d.package_id);
            let copy = pkg
                .filter(|_| d.bytes_done > 0)
                .map(|p| (p, place::partial(&self.download_dir(p, d), d.id)));
            sqlx::query("INSERT INTO deleted_parts(download_id, copy) VALUES (?, ?)")
                .bind(d.id)
                .bind(copy.as_ref().and_then(|(_, copy)| copy.to_str()))
                .execute(&mut *tx)
                .await?;
            left.push((d.id, copy));
        }
        tx.commit().await?;
        self.events.changed(Topic::Downloads);
        self.stop_workers(ids).await;
        let mut done = Vec::new();
        for (id, copy) in &left {
            let file = copy.as_ref().map(|(_, copy)| copy.as_path());
            if self.remove_files(*id, file).await {
                done.push(*id);
            }
            if let Some((pkg, copy)) = copy {
                self.remove_empty_folders(pkg, &[copy]).await;
            }
        }
        self.forget_parts(&done).await?;
        self.check_queue_end().await;
        self.events.changed(Topic::Downloads);
        Ok(packages.iter().map(|p| p.id).collect())
    }

    /// Removes what a deleted download has loaded so far, `copy` too. Returns whether all is gone.
    async fn remove_files(&self, id: i64, copy: Option<&Path>) -> bool {
        video::remove_work(self, id).await;
        let part = self.tmp_path(id);
        let mut gone = !place::is_taken(&video::work_dir(self, id)).await;
        for file in [Some(part.as_path()), copy].into_iter().flatten() {
            let _ = tokio::fs::remove_file(file).await;
            gone &= !place::is_taken(file).await;
        }
        gone
    }

    async fn forget_parts(&self, ids: &[i64]) -> Result<()> {
        sqlx::query(
            "DELETE FROM deleted_parts WHERE download_id IN (SELECT value FROM json_each(?))",
        )
        .bind(serde_json::to_string(ids)?)
        .execute(&self.db)
        .await?;
        Ok(())
    }

    /// Removes the files of deleted downloads that are still there: the server was killed while
    /// they were deleted. Only what is written down, as another Haul may use the same folder.
    pub async fn remove_left_parts(&self) -> Result<()> {
        let left: Vec<(i64, Option<String>)> =
            sqlx::query_as("SELECT download_id, copy FROM deleted_parts")
                .fetch_all(&self.db)
                .await?;
        let mut done = Vec::new();
        for (id, copy) in left {
            let gone = self.remove_files(id, copy.as_deref().map(Path::new)).await;
            tracing::info!(id, gone, "files of a deleted download");
            if gone {
                done.push(id);
            }
        }
        self.forget_parts(&done).await
    }

    /// Takes finished downloads out of the list; `only`: those of these, else all.
    pub async fn clear_finished(&self, only: Option<&[i64]>) -> Result<()> {
        let mut ids = self.ids_with_status(&[status::FINISHED]).await?;
        if let Some(only) = only {
            let only: HashSet<_> = only.iter().collect();
            ids.retain(|id| only.contains(id));
        }
        self.take_off_list(&ids).await?;
        Ok(())
    }
}

#[cfg(test)]
mod list_tests;
#[cfg(test)]
#[path = "control_tests.rs"]
mod tests;
