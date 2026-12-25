//! How long finished packages stay on the list: for ever, unless the settings give a number of
//! days. Only the list gets shorter: the files stay, and so do the statistics (`stats.rs`).

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;

use super::Engine;
use crate::db::status;
use crate::events::Topic;
use crate::util::now_ms;

const LOOK_EVERY: Duration = Duration::from_secs(60 * 60);
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

impl Engine {
    /// Looks once an hour, until Haul stops.
    pub async fn keep_list_short(self: Arc<Self>) {
        while !self.shutdown.is_cancelled() {
            if let Err(e) = self.remove_old(now_ms()).await {
                tracing::warn!("old packages stay on the list: {e:#}");
            }
            tokio::select! {
                () = self.shutdown.cancelled() => {}
                () = tokio::time::sleep(LOOK_EVERY) => {}
            }
        }
    }

    /// An archive of the package is extracted, also by hand in the Done view.
    pub(super) async fn note_extracted(&self, package_id: Option<i64>) {
        let noted =
            sqlx::query("UPDATE packages SET extracted = 1, extract_ended_at = ? WHERE id = ?")
                .bind(now_ms())
                .bind(package_id)
                .execute(&self.db)
                .await;
        if let Err(e) = noted {
            tracing::warn!("extract: {e}");
        }
    }

    /// Takes off the packages whose last file and extraction were done long enough before `now`.
    /// One with anything left to do or to look at stays: a file that is not there, an extraction
    /// that waits, runs or failed. In one statement, so nothing can start in between.
    async fn remove_old(&self, now: i64) -> Result<()> {
        let days = self.settings().remove_finished_days;
        if days == 0 {
            return Ok(());
        }
        let removed = sqlx::query(
            "DELETE FROM packages
             WHERE COALESCE(extract, '') NOT IN ('pending', 'running', 'failed')
               AND COALESCE(extract_ended_at, 0) <= ?2
               AND EXISTS (SELECT 1 FROM downloads d WHERE d.package_id = packages.id)
               AND NOT EXISTS (SELECT 1 FROM downloads d WHERE d.package_id = packages.id
                               AND (d.status != ?1 OR COALESCE(d.finished_at, d.created_at) > ?2))",
        )
        .bind(status::FINISHED)
        .bind(now - i64::from(days) * DAY_MS)
        .execute(&self.db)
        .await?
        .rows_affected();
        if removed > 0 {
            tracing::info!(
                "{removed} packages finished more than {days} days ago are off the list"
            );
            self.events.changed(Topic::Downloads);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::engine_tests::engine_with;
    use super::super::extract;
    use super::super::script_extract_tests::{package_with_archive, seven};
    use super::*;
    use crate::db::Settings;
    use crate::plugins::PluginManager;

    const NOW: i64 = 1_800_000_000_000;

    /// A package with one download per `(status, days since it was finished)`.
    async fn package(e: &Engine, name: &str, extract: Option<&str>, files: &[(&str, i64)]) {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO packages(name, target_dir, collector, extract, created_at)
             VALUES(?, ?, 0, ?, 0) RETURNING id",
        )
        .bind(name)
        .bind(name)
        .bind(extract)
        .fetch_one(&e.db)
        .await
        .unwrap();
        for (status, days) in files {
            let at = NOW - days * DAY_MS;
            sqlx::query(
                "INSERT INTO downloads(package_id, url, status, name, created_at, finished_at)
                 VALUES(?, 'http://x/a', ?, 'a', 0, ?)",
            )
            .bind(id)
            .bind(status)
            .bind((*status == status::FINISHED).then_some(at))
            .execute(&e.db)
            .await
            .unwrap();
        }
    }

    async fn list(e: &Engine) -> Vec<String> {
        sqlx::query_scalar("SELECT name FROM packages ORDER BY id")
            .fetch_all(&e.db)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn only_what_was_finished_long_ago_leaves_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
        let done = status::FINISHED;
        package(&e, "old", None, &[(done, 9), (done, 8)]).await;
        package(&e, "old, extracted", Some("done"), &[(done, 8)]).await;
        let stay = [
            "last file yesterday",
            "file failed",
            "file paused",
            "waits",
            "runs",
            "extraction failed",
        ];
        package(&e, stay[0], None, &[(done, 9), (done, 1)]).await;
        package(&e, stay[1], None, &[(done, 9), (status::FAILED, 9)]).await;
        package(&e, stay[2], None, &[(done, 9), (status::PAUSED, 9)]).await;
        package(&e, stay[3], Some("pending"), &[(done, 9)]).await;
        package(&e, stay[4], Some("running"), &[(done, 9)]).await;
        package(&e, stay[5], Some("failed"), &[(done, 9)]).await;
        let file = e.done_dir().join("old/a");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "film").unwrap();
        crate::stats::count_finished(&e.db, NOW, 4).await.unwrap();

        // As it comes: everything stays
        e.remove_old(NOW).await.unwrap();
        assert_eq!(list(&e).await.len(), 8);

        let settings = Settings {
            remove_finished_days: 7,
            ..e.settings()
        };
        e.update_settings(settings).await.unwrap();
        e.remove_old(NOW).await.unwrap();
        assert_eq!(list(&e).await, stay);
        let downloads: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM downloads")
            .fetch_one(&e.db)
            .await
            .unwrap();
        assert_eq!(downloads, 9);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "film");
        let days = crate::stats::finished_days(&e.db, NOW, 0).await.unwrap();
        assert_eq!(days.last().unwrap().files, 1);

        e.remove_old(NOW + 5 * DAY_MS).await.unwrap();
        assert_eq!(list(&e).await.len(), 6);
        e.remove_old(NOW + 7 * DAY_MS).await.unwrap();
        assert_eq!(list(&e).await, stay[1..]);
        e.shutdown().await;
    }

    /// Failed for weeks, then the right password: the result has only just come.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_package_extracted_a_moment_ago_stays() {
        let _path = extract::PATH_LOCK.lock().await;
        let Some(seven) = seven() else {
            eprintln!("skipped: 7-Zip is not installed");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
        let settings = Settings {
            remove_finished_days: 7,
            ..e.settings()
        };
        e.update_settings(settings).await.unwrap();
        // Downloaded in 1970
        let id = package_with_archive(&e, &seven, dir.path(), true).await;
        e.extract_package(id).await.unwrap();
        e.remove_old(now_ms()).await.unwrap();
        assert_eq!(list(&e).await, ["Film"]);
        e.remove_old(now_ms() + 8 * DAY_MS).await.unwrap();
        assert!(list(&e).await.is_empty());
        e.shutdown().await;
    }

    /// By hand in the Done view, for example with automatic extraction off.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_archive_extracted_by_hand_counts_too() {
        let _path = extract::PATH_LOCK.lock().await;
        let Some(seven) = seven() else {
            eprintln!("skipped: 7-Zip is not installed");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
        package_with_archive(&e, &seven, dir.path(), true).await;
        e.extract_paths(&["Film/film.7z".into()]).unwrap();
        let ended = async || -> Option<i64> {
            sqlx::query_scalar("SELECT extract_ended_at FROM packages")
                .fetch_one(&e.db)
                .await
                .unwrap()
        };
        let wait = async {
            while ended().await.is_none() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let in_time = tokio::time::timeout(Duration::from_secs(20), wait).await;
        assert!(in_time.is_ok(), "not noted");
        e.shutdown().await;
    }
}
