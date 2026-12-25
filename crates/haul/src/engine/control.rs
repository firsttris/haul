//! Starting, pausing, resuming and deleting downloads.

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
            "UPDATE downloads SET status = ?, attempts = 0, retry_at = NULL, error = NULL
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
        let list = serde_json::to_string(ids)?;
        // First all of them, or the slot of the first goes to the next that waits. Not the
        // finished ones: their package would count as unfinished for a moment, and a last file
        // ending just then would not complete it.
        let unfinished: Vec<i64> = sqlx::query_scalar(
            "UPDATE downloads SET status = ?
             WHERE id IN (SELECT value FROM json_each(?)) AND status != ? RETURNING id",
        )
        .bind(status::PAUSED)
        .bind(&list)
        .bind(status::FINISHED)
        .fetch_all(&self.db)
        .await?;
        self.stop_workers(ids).await;
        self.remove_cut_short(&unfinished).await?;
        for id in unfinished {
            let _ = tokio::fs::remove_file(self.tmp_path(id)).await;
            video::remove_work(self, id).await;
        }
        let mut tx = self.db.begin().await?;
        sqlx::query("DELETE FROM downloads WHERE id IN (SELECT value FROM json_each(?))")
            .bind(&list)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM packages WHERE NOT EXISTS (SELECT 1 FROM downloads d WHERE d.package_id = packages.id)")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        self.events.changed(Topic::Downloads);
        Ok(())
    }

    /// Removes what was already copied into the package folder of loaded files that never
    /// arrived there: the server stopped meanwhile.
    async fn remove_cut_short(&self, ids: &[i64]) -> Result<()> {
        let loaded: Vec<Download> = sqlx::query_as(
            "SELECT * FROM downloads WHERE id IN (SELECT value FROM json_each(?))
             AND bytes_done > 0 AND (kind = 'video' OR size IS NULL OR bytes_done >= size)",
        )
        .bind(serde_json::to_string(ids)?)
        .fetch_all(&self.db)
        .await?;
        for d in loaded {
            if let Some(pkg) = db::get_package(&self.db, d.package_id).await? {
                let copy = place::partial(&self.download_dir(&pkg, &d), d.id);
                let _ = tokio::fs::remove_file(copy).await;
            }
        }
        Ok(())
    }

    pub async fn clear_finished(&self) -> Result<()> {
        let ids = self.ids_with_status(&[status::FINISHED]).await?;
        self.delete(&ids).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use axum::body::Body;
    use axum::http::{header, Request};
    use tokio::sync::watch;
    use tokio_util::sync::CancellationToken;
    use tower::ServiceExt;

    use super::super::engine_tests::{engine, range_server, wait_for};
    use super::super::{Active, AddLinks, HosterRoute};
    use super::*;

    /// Two of 40 downloads load, the others wait; also returns the requests the server got.
    async fn two_of_forty(dir: &std::path::Path) -> (Arc<Engine>, Vec<i64>, Arc<AtomicU64>) {
        let requests = Arc::new(AtomicU64::new(0));
        let base = range_server(Arc::new(vec![7; 20 << 20]), requests.clone()).await;
        let e = engine(dir).await;
        let mut settings = e.settings();
        (settings.max_parallel, settings.connections_per_file) = (2, 1);
        settings.speed_limit_kib = 1024;
        e.update_settings(settings).await.unwrap();
        let links: Vec<_> = (0..40).map(|n| format!("{base}/file.bin?{n}")).collect();
        let links = AddLinks {
            links: links.join("\n"),
            start: true,
            ..Default::default()
        };
        let pkg = e.add_links(links).await.unwrap();
        let ids = e.package_ids(pkg).await.unwrap();
        for id in &ids[..2] {
            wait_for(&e, *id, status::DOWNLOADING).await;
        }
        assert_eq!(requests.load(Ordering::SeqCst), 2);
        (e, ids, requests)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pausing_all_starts_none_of_those_that_wait() {
        let dir = tempfile::tempdir().unwrap();
        let (e, ids, requests) = two_of_forty(dir.path()).await;
        e.pause(&ids).await.unwrap();
        assert_eq!(e.active_count(), 0);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(requests.load(Ordering::SeqCst), 2);
        let paused = e.ids_with_status(&[status::PAUSED]).await.unwrap();
        assert_eq!(paused, ids);
        e.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn deleting_a_package_starts_none_of_its_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let (e, ids, requests) = two_of_forty(dir.path()).await;
        assert!(e.tmp_path(ids[0]).exists());
        e.delete(&ids).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(requests.load(Ordering::SeqCst), 2);
        assert_eq!(std::fs::read_dir(&e.cfg.tmp_dir).unwrap().count(), 0);
        for table in ["downloads", "packages", "segments"] {
            let sql = format!("SELECT COUNT(*) FROM {table}");
            let left: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
                .fetch_one(&e.db)
                .await
                .unwrap();
            assert_eq!(left, 0, "{table}");
        }
        e.shutdown().await;
    }

    /// The server stopped in the middle of the copy into the package folder.
    #[tokio::test]
    async fn deleting_removes_a_copy_that_was_cut_short() {
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path()).await;
        let insert = "INSERT INTO packages(id, name, target_dir, created_at) VALUES (1, 'P', 'P', 0);
             INSERT INTO downloads(id, package_id, url, status, name, subdir, size, bytes_done, created_at)
             VALUES (1, 1, 'http://x.test/1', 'paused', 'a', 'CD1', 9, 9, 0),
                    (2, 1, 'http://x.test/2', 'paused', 'b', 'CD1', 9, 9, 0)";
        sqlx::raw_sql(insert).execute(&e.db).await.unwrap();
        let folder = dir.path().join("done/P/CD1");
        std::fs::create_dir_all(&folder).unwrap();
        for name in [".haul-move-1", ".haul-move-2", "other"] {
            std::fs::write(folder.join(name), "half").unwrap();
        }
        e.delete(&[1]).await.unwrap();
        let there = |name: &str| folder.join(name).exists();
        assert_eq!(
            [".haul-move-1", ".haul-move-2", "other"].map(there),
            [false, true, true]
        );
        e.shutdown().await;
    }

    /// A browser that goes away does not leave half of the work undone.
    #[tokio::test]
    async fn deleting_goes_on_without_the_browser() {
        let dir = tempfile::tempdir().unwrap();
        let app = crate::auth::tests::app_from(dir.path(), |_| {}).await;
        let e = app.engine.clone();
        let insert =
            "INSERT INTO packages(id, name, target_dir, created_at) VALUES (1, 'P', 'P', 0);
             INSERT INTO downloads(id, package_id, url, status, name, created_at)
             VALUES (1, 1, 'http://x.test/f', 'finished', 'f', 0)";
        sqlx::raw_sql(insert).execute(&e.db).await.unwrap();
        sqlx::query("INSERT INTO sessions(token_hash, expires_at) VALUES (?, ?)")
            .bind(crate::crypto::sha256_hex("token"))
            .bind(now_ms() + 600_000)
            .execute(&e.db)
            .await
            .unwrap();
        // Holds `delete` where it waits for the worker.
        let (gone, exited) = watch::channel(false);
        let cancel = CancellationToken::new();
        let task = tokio::spawn(async {});
        let active = Active {
            route: HosterRoute {
                hoster: "x.test".into(),
                proxy_id: None,
            },
            cancel: cancel.clone(),
            progress: Default::default(),
            exited,
            task: task.abort_handle(),
        };
        e.active.lock().unwrap().insert(1, active);
        let mut events = e.events.subscribe();
        let request = Request::post("/downloads/clear-finished")
            .header(header::COOKIE, "haul_session=token")
            .body(Body::empty())
            .unwrap();
        tokio::select! {
            r = crate::api::router(app).oneshot(request) => panic!("{r:?}"),
            () = cancel.cancelled() => {}
        }
        while events.try_recv().is_ok() {}
        e.active.lock().unwrap().remove(&1);
        gone.send(true).unwrap();
        let told = tokio::time::timeout(Duration::from_secs(5), events.recv()).await;
        let changed = crate::events::Event::Changed {
            topic: Topic::Downloads,
        };
        let told = told.expect("the UI is told").unwrap();
        assert_eq!(format!("{told:?}"), format!("{changed:?}"));
        assert_eq!(e.package_ids(1).await.unwrap(), Vec::<i64>::new());
        assert!(db::get_package(&e.db, 1).await.unwrap().is_none());
        e.shutdown().await;
    }

    #[tokio::test]
    async fn pause_and_resume_leave_the_other_downloads_alone() {
        let dir = tempfile::tempdir().unwrap();
        // Without the scheduler and the crawler, which would go on with some of them.
        let app = crate::auth::tests::app_from(dir.path(), |_| {}).await;
        let e = &app.engine;
        let states =
            "('collected'), ('crawling'), ('queued'), ('paused'), ('finished'), ('failed')";
        let insert = format!(
            "INSERT INTO packages(id, name, target_dir, created_at) VALUES (1, 'P', 'P', 0);
             INSERT INTO downloads(package_id, url, status, name, attempts, error, retry_at, created_at)
             SELECT 1, 'http://x.test/f', column1, column1, 3, 'x', 9e15, 0 FROM (VALUES {states})"
        );
        sqlx::raw_sql(sqlx::AssertSqlSafe(insert))
            .execute(&e.db)
            .await
            .unwrap();
        let ids = e.package_ids(1).await.unwrap();
        // The state each has now, and whether its attempts start over.
        let now = async || {
            let rows: Vec<(String, bool)> = sqlx::query_as(
                "SELECT status, attempts = 0 AND error IS NULL AND retry_at IS NULL FROM downloads ORDER BY id",
            )
            .fetch_all(&e.db)
            .await
            .unwrap();
            rows.into_iter()
                .map(|(s, new)| if new { format!("{s} again") } else { s })
                .collect::<Vec<_>>()
        };
        e.pause(&ids).await.unwrap();
        let paused = [
            "collected",
            "crawling",
            "paused",
            "paused",
            "finished",
            "failed",
        ];
        assert_eq!(now().await, paused);
        e.resume(&ids[..5]).await.unwrap();
        let resumed = [
            "collected",
            "crawling",
            "queued again",
            "queued again",
            "finished",
            "failed",
        ];
        assert_eq!(now().await, resumed);
    }
}
