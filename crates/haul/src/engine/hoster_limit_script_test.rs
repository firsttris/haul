
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;
use crate::engine::engine_tests::{engine_with, range_server, wait_for};
use crate::plugins::PluginManager;
use crate::engine::script_tests::{script, choose, appears, RECORD};
use crate::db::status;
use crate::engine::AddLinks;

#[tokio::test(flavor = "multi_thread")]
async fn hoster_limit_reached_event_fires_when_all_limited_and_nothing_active() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let base = crate::engine::script_tests::data();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "record.sh", RECORD);
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(&e, "record.sh", true, "hoster.limit").await;

    // Trigger hoster limit
    let until = crate::util::now_ms() + 60000;
    // We need a queued download that has a free_reason
    e.add_links(
        &base,
        "test-hoster",
        vec!["http://test-hoster/file1".to_string()],
        None,
        None,
    ).await;
    
    // Set the free_reason for the download
    sqlx::query("UPDATE downloads SET free_reason = 'limit' WHERE status = ?")
        .bind(status::QUEUED)
        .execute(&e.db)
        .await
        .unwrap();

    e.set_hoster_wait("test-hoster", until, "limit");

    // The event should have fired because no downloads were active
    appears(out.join("hoster.limit.done")).await;
    
    let json: serde_json::Value =
        serde_json::from_str(&appears(out.join("hoster.limit.json")).await).unwrap();
    assert_eq!(json["event"], "hoster.limit");
    
    e.shutdown().await;
}
