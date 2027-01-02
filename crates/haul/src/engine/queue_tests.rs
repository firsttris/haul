//! The scheduler starts downloads by the limits of the moment, not by those from before it
//! read the queue.

use std::sync::Arc;

use super::engine_tests::engine_with;
use super::{Engine, HosterRoute, Queued};
use crate::db::{status, Settings};
use crate::plugins::PluginManager;
use crate::util::now_ms;

/// Three queued downloads of the hoster `limit`, as the scheduler read them.
async fn queue(e: &Arc<Engine>) -> Vec<Queued> {
    let pkg: i64 = sqlx::query_scalar(
        "INSERT INTO packages(name, target_dir, collector, created_at) VALUES ('P', 'P', 0, 0) RETURNING id",
    )
    .fetch_one(&e.db)
    .await
    .unwrap();
    let mut queued = Vec::new();
    for i in 0..3 {
        // Waiting, so that only the test starts them and not the engine's own scheduler.
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO downloads(package_id, url, plugin_id, status, name, retry_at, created_at)
             VALUES (?, ?, 'limit', ?, 'f', ?, 0) RETURNING id",
        )
        .bind(pkg)
        .bind(format!("https://limit.test/f/{i}"))
        .bind(status::QUEUED)
        .bind(now_ms() + 600_000)
        .fetch_one(&e.db)
        .await
        .unwrap();
        queued.push(Queued {
            id,
            plugin_id: Some("limit".into()),
            route: HosterRoute {
                hoster: "limit".into(),
                proxy_id: None,
            },
            mirrored: false,
        });
    }
    queued
}

// One thread: a started worker keeps its slot until the test awaits something.
#[tokio::test]
async fn slots_taken_away_while_the_queue_was_read_stay_free() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let queued = queue(&e).await;
    let one = Settings {
        max_parallel: 1,
        ..e.settings()
    };
    e.update_settings(one).await.unwrap();
    e.start_queued(&queued, &Default::default());
    assert_eq!(e.active_count(), 1);
    e.shutdown().await;
}

#[tokio::test]
async fn a_hoster_limit_met_while_the_queue_was_read_holds() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let mut queued = queue(&e).await;
    queued[2].plugin_id = Some("other".into());
    queued[2].route.hoster = "other".into();
    e.set_hoster_wait("limit", now_ms() + 600_000, "one download at a time");
    e.start_queued(&queued, &Default::default());
    let active: Vec<i64> = e.active.lock().unwrap().keys().copied().collect();
    assert_eq!(active, [queued[2].id], "only the other hoster's download");
    // Over: the hoster's downloads start again.
    e.set_hoster_wait("limit", now_ms() - 1, "");
    e.start_queued(&queued, &Default::default());
    assert_eq!(e.active_count(), 3);
    e.shutdown().await;
}
