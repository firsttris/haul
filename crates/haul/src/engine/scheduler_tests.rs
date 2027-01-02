use crate::db::{self, status};
use crate::engine::engine_tests::engine;
use crate::util::now_ms;

async fn add_download_with_state(
    e: &std::sync::Arc<crate::engine::Engine>,
    url: &str,
    plugin_id: &str,
    dl_status: &str,
    retry_at: Option<i64>,
    error: Option<&str>,
    proxy_id: Option<i64>,
) -> i64 {
    let name = format!("Pkg-{plugin_id}-{dl_status}");
    let pkg: i64 = sqlx::query_scalar(
        "INSERT INTO packages(name, target_dir, source, collector, proxy_id, created_at)
         VALUES(?, ?, 'manual', 0, ?, 0) RETURNING id",
    )
    .bind(&name)
    .bind(&name)
    .bind(proxy_id)
    .fetch_one(&e.db)
    .await
    .unwrap();
    sqlx::query_scalar(
        "INSERT INTO downloads(package_id, url, plugin_id, name, status, online, retry_at, error, hold, created_at)
         VALUES(?, ?, ?, 'file.bin', ?, 'unknown', ?, ?, 1, 0) RETURNING id",
    )
    .bind(pkg)
    .bind(url)
    .bind(plugin_id)
    .bind(dl_status)
    .bind(retry_at)
    .bind(error)
    .fetch_one(&e.db)
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn hoster_waits_clear_on_ip_change() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;

    let plugin = "rapidgator";
    e.set_hoster_wait(plugin, now_ms() + 100_000, "IP change wait");
    assert!(e.hoster_wait(plugin).is_some());

    e.clear_hoster_waits_for_ip_change().await.unwrap();
    assert!(e.hoster_wait(plugin).is_none());

    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ip_change_reset_is_selective_to_limited_direct_queued_downloads() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;

    let proxy_id: i64 = sqlx::query_scalar(
        "INSERT INTO proxies(name, url, created_at) VALUES('vpn', 'http://127.0.0.1:8888', 0) RETURNING id",
    )
    .fetch_one(&e.db)
    .await
    .unwrap();

    let future = now_ms() + 120_000;
    let past = now_ms() - 5_000;

    let direct_limited = add_download_with_state(
        &e,
        "https://rapidgator.test/1",
        "rapidgator",
        status::QUEUED,
        Some(future),
        Some("IP limit"),
        None,
    )
    .await;
    let proxied_limited = add_download_with_state(
        &e,
        "https://rapidgator.test/2",
        "rapidgator",
        status::QUEUED,
        Some(future),
        Some("IP limit"),
        Some(proxy_id),
    )
    .await;
    let paused_limited = add_download_with_state(
        &e,
        "https://rapidgator.test/3",
        "rapidgator",
        status::PAUSED,
        Some(future),
        Some("paused"),
        None,
    )
    .await;
    let failed_limited = add_download_with_state(
        &e,
        "https://rapidgator.test/4",
        "rapidgator",
        status::FAILED,
        Some(future),
        Some("failed"),
        None,
    )
    .await;
    let downloading_limited = add_download_with_state(
        &e,
        "https://rapidgator.test/5",
        "rapidgator",
        status::DOWNLOADING,
        Some(future),
        Some("running"),
        None,
    )
    .await;
    let other_plugin_wait = add_download_with_state(
        &e,
        "https://other.test/6",
        "other",
        status::QUEUED,
        Some(future),
        Some("disk full"),
        None,
    )
    .await;
    let null_retry = add_download_with_state(
        &e,
        "https://rapidgator.test/7",
        "rapidgator",
        status::QUEUED,
        None,
        Some("kept"),
        None,
    )
    .await;
    let past_retry = add_download_with_state(
        &e,
        "https://rapidgator.test/8",
        "rapidgator",
        status::QUEUED,
        Some(past),
        Some("old err"),
        None,
    )
    .await;

    e.set_hoster_wait("rapidgator", future, "IP limit");
    let changed = e.clear_hoster_waits_for_ip_change().await.unwrap();
    assert_eq!(changed, 1);
    assert!(e.hoster_wait("rapidgator").is_none());

    let d = db::get_download(&e.db, direct_limited)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((d.retry_at, d.error.as_deref()), (None, None));

    for (id, expected_retry, expected_err) in [
        (proxied_limited, Some(future), Some("IP limit")),
        (paused_limited, Some(future), Some("paused")),
        (failed_limited, Some(future), Some("failed")),
        (downloading_limited, Some(future), Some("running")),
        (other_plugin_wait, Some(future), Some("disk full")),
        (null_retry, None, Some("kept")),
        (past_retry, Some(past), Some("old err")),
    ] {
        let row = db::get_download(&e.db, id).await.unwrap().unwrap();
        assert_eq!(
            (row.retry_at, row.error.as_deref()),
            (expected_retry, expected_err),
            "download {id}"
        );
    }

    e.shutdown().await;
}
