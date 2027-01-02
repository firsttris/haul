use std::collections::VecDeque;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use tokio::net::TcpListener;

use super::engine_tests::engine;
use super::ip_watch::{fetch_ip, retry_delay, IpState, IpWatcher};
use crate::db::{self, status, IpCheckFamily};
use crate::release;
use crate::util::now_ms;

async fn spawn_responses(responses: Vec<(StatusCode, String)>) -> (String, Arc<AtomicUsize>) {
    let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
    let hits = Arc::new(AtomicUsize::new(0));
    let q = queue.clone();
    let h = hits.clone();
    let app = Router::new().route(
        "/",
        get(move || {
            let q = q.clone();
            let h = h.clone();
            async move {
                h.fetch_add(1, Ordering::SeqCst);
                let (code, body) = q
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or((StatusCode::INTERNAL_SERVER_ERROR, String::new()));
                Response::builder()
                    .status(code)
                    .body(Body::from(body))
                    .unwrap()
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, hits)
}

async fn setup_limited_direct_download(
    e: &Arc<crate::engine::Engine>,
    plugin: &str,
    enable_watch: bool,
    family: IpCheckFamily,
) -> i64 {
    let mut s = e.settings();
    s.restart_on_ip_change = enable_watch;
    s.ip_change_family = family;
    e.update_settings(s).await.unwrap();

    let pkg: i64 = sqlx::query_scalar(
        "INSERT INTO packages(name, target_dir, source, collector, created_at)
         VALUES('Limited', 'Limited', 'manual', 0, 0) RETURNING id",
    )
    .fetch_one(&e.db)
    .await
    .unwrap();
    let until = now_ms() + 120_000;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO downloads(package_id, url, plugin_id, name, status, online, retry_at, error, created_at)
         VALUES(?, ?, ?, 'file.bin', ?, 'unknown', ?, 'hoster limit', 0) RETURNING id",
    )
    .bind(pkg)
    .bind(format!("https://{plugin}.test/file.bin"))
    .bind(plugin)
    .bind(status::QUEUED)
    .bind(until)
    .fetch_one(&e.db)
    .await
    .unwrap();
    e.set_hoster_wait(plugin, until, "hoster limit");
    id
}

#[test]
fn ip_state_transitions_and_family_retention() {
    let mut state = IpState::default();
    let v4_a = Ipv4Addr::new(203, 0, 113, 1);
    let v4_b = Ipv4Addr::new(203, 0, 113, 2);
    let v6_a: Ipv6Addr = "2001:db8::1".parse().unwrap();
    let v6_b: Ipv6Addr = "2001:db8::2".parse().unwrap();

    assert_eq!(state.record_v4(v4_a), None);
    assert_eq!(state.record_v4(v4_a), None);
    assert_eq!(state.record_v4(v4_b), Some(v4_a));

    assert_eq!(state.record_v6(v6_a), None);
    assert_eq!(state.record_v6(v6_a), None);
    assert_eq!(state.record_v6(v6_b), Some(v6_a));
    assert_eq!(state.last_ipv4, Some(v4_b));

    state.retain_family(IpCheckFamily::Ipv4);
    assert_eq!(state.last_ipv4, Some(v4_b));
    assert_eq!(state.last_ipv6, None);

    state.record_v6(v6_a);
    state.retain_family(IpCheckFamily::Ipv6);
    assert_eq!(state.last_ipv4, None);
    assert_eq!(state.last_ipv6, Some(v6_a));

    state.clear();
    assert_eq!((state.last_ipv4, state.last_ipv6), (None, None));
}

#[test]
fn retry_delay_backs_off_to_five_times_base() {
    let base = Duration::from_secs(60);
    assert_eq!(retry_delay(base, 0), Duration::from_secs(60));
    assert_eq!(retry_delay(base, 1), Duration::from_secs(60));
    assert_eq!(retry_delay(base, 2), Duration::from_secs(120));
    assert_eq!(retry_delay(base, 3), Duration::from_secs(300));
    assert_eq!(retry_delay(base, 10), Duration::from_secs(300));
}

#[tokio::test]
async fn fetch_ip_validates_strictly_and_falls_back() {
    let client = release::own_client();

    let (v4_url, _) = spawn_responses(vec![(StatusCode::OK, "203.0.113.5\n".into())]).await;
    assert_eq!(
        fetch_ip::<Ipv4Addr>(&client, &[v4_url]).await.unwrap(),
        Ipv4Addr::new(203, 0, 113, 5)
    );

    let (v6_url, _) = spawn_responses(vec![(StatusCode::OK, " 2001:db8::1 \n".into())]).await;
    assert_eq!(
        fetch_ip::<Ipv6Addr>(&client, &[v6_url]).await.unwrap(),
        "2001:db8::1".parse::<Ipv6Addr>().unwrap()
    );

    for bad in [
        (StatusCode::OK, "2001:db8::1\n".into()),
        (StatusCode::OK, "<html>login</html>".into()),
        (StatusCode::OK, r#"{"ip":"203.0.113.5"}"#.into()),
        (StatusCode::OK, String::new()),
        (StatusCode::OK, "203.0.113.5 extra".into()),
        (StatusCode::OK, format!("203.0.113.5{}", " ".repeat(70))),
        (StatusCode::INTERNAL_SERVER_ERROR, "203.0.113.5".into()),
        (StatusCode::TOO_MANY_REQUESTS, "203.0.113.5".into()),
    ] {
        let (url, _) = spawn_responses(vec![bad]).await;
        assert!(fetch_ip::<Ipv4Addr>(&client, &[url]).await.is_err());
    }

    let (wrong_v6, _) = spawn_responses(vec![(StatusCode::OK, "203.0.113.5\n".into())]).await;
    assert!(fetch_ip::<Ipv6Addr>(&client, &[wrong_v6]).await.is_err());

    let app = Router::new().route(
        "/",
        get(|| async {
            let chunks = vec![Ok::<_, std::io::Error>("203.0.113.5 ".repeat(8))];
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/plain")
                .body(Body::from_stream(futures::stream::iter(chunks)))
                .unwrap()
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let streamed = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    assert!(fetch_ip::<Ipv4Addr>(&client, &[streamed]).await.is_err());

    let (bad_first, _) =
        spawn_responses(vec![(StatusCode::INTERNAL_SERVER_ERROR, "err".into())]).await;
    let (html_second, _) = spawn_responses(vec![(StatusCode::OK, "<html>no</html>".into())]).await;
    let (wrong_family, _) = spawn_responses(vec![(StatusCode::OK, "2001:db8::1".into())]).await;
    let (good, _) = spawn_responses(vec![(StatusCode::OK, "198.51.100.7\n".into())]).await;
    assert_eq!(
        fetch_ip::<Ipv4Addr>(&client, &[bad_first, html_second, wrong_family, good])
            .await
            .unwrap(),
        Ipv4Addr::new(198, 51, 100, 7)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn watcher_sends_no_traffic_when_disabled_or_idle() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let (url, hits) = spawn_responses(vec![(StatusCode::OK, "203.0.113.1\n".into())]).await;

    setup_limited_direct_download(&e, "limit", false, IpCheckFamily::Ipv4).await;
    let watcher = Arc::new(IpWatcher::with_config(
        e.clone(),
        vec![url.clone()],
        vec![],
        Duration::from_millis(20),
    ));
    let task = tokio::spawn(watcher.run());
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // Enable without any hoster waits -> still zero traffic.
    e.clear_hoster_waits_for_ip_change().await.unwrap();
    let mut s = e.settings();
    s.restart_on_ip_change = true;
    e.update_settings(s).await.unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    e.begin_shutdown();
    task.await.unwrap();
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn watcher_baseline_error_and_change_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let (url, hits) = spawn_responses(vec![
        (StatusCode::OK, "203.0.113.1\n".into()),
        (StatusCode::OK, "203.0.113.1\n".into()),
        (StatusCode::INTERNAL_SERVER_ERROR, "oops".into()),
        (StatusCode::OK, "<html>portal</html>".into()),
        (StatusCode::OK, "203.0.113.2\n".into()),
    ])
    .await;

    let id = setup_limited_direct_download(&e, "limit", true, IpCheckFamily::Ipv4).await;
    let watcher = IpWatcher::with_config(e.clone(), vec![url], vec![], Duration::from_secs(60));

    // Baseline captured -> no restart.
    assert!(watcher.probe_once(IpCheckFamily::Ipv4).await);
    assert!(e.hoster_wait("limit").is_some());
    assert!(db::get_download(&e.db, id)
        .await
        .unwrap()
        .unwrap()
        .retry_at
        .is_some());

    // Unchanged -> no restart.
    assert!(watcher.probe_once(IpCheckFamily::Ipv4).await);
    assert!(e.hoster_wait("limit").is_some());

    // 500 error & HTML -> ignored, baseline preserved.
    assert!(!watcher.probe_once(IpCheckFamily::Ipv4).await);
    assert!(!watcher.probe_once(IpCheckFamily::Ipv4).await);
    assert!(e.hoster_wait("limit").is_some());

    // Real change -> hoster_wait and direct download retry_at/error cleared.
    assert!(watcher.probe_once(IpCheckFamily::Ipv4).await);
    assert!(e.hoster_wait("limit").is_none());
    let d = db::get_download(&e.db, id).await.unwrap().unwrap();
    assert_eq!((d.retry_at, d.error.as_deref()), (None, None));
    assert_eq!(hits.load(Ordering::SeqCst), 5);

    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn watcher_respects_active_transfer_guard_and_both_families() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let id = setup_limited_direct_download(&e, "limit", true, IpCheckFamily::Both).await;

    let (v4_url, _) = spawn_responses(vec![
        (StatusCode::OK, "203.0.113.1\n".into()),
        (StatusCode::OK, "203.0.113.1\n".into()),
    ])
    .await;
    let (v6_url, _) = spawn_responses(vec![
        (StatusCode::OK, "2001:db8::1\n".into()),
        (StatusCode::OK, "2001:db8::2\n".into()),
    ])
    .await;
    let watcher = IpWatcher::with_config(
        e.clone(),
        vec![v4_url],
        vec![v6_url],
        Duration::from_secs(60),
    );
    assert!(watcher.has_eligible_hoster_waits().await);

    // Another direct download of the same hoster is actively downloading -> ineligible.
    let pkg: i64 = sqlx::query_scalar(
        "INSERT INTO packages(name, target_dir, source, collector, created_at)
         VALUES('Running', 'Running', 'manual', 0, 0) RETURNING id",
    )
    .fetch_one(&e.db)
    .await
    .unwrap();
    let running_id: i64 = sqlx::query_scalar(
        "INSERT INTO downloads(package_id, url, plugin_id, name, status, online, created_at)
         VALUES(?, 'https://limit.test/running.bin', 'limit', 'running.bin', ?, 'unknown', 0) RETURNING id",
    )
    .bind(pkg)
    .bind(status::DOWNLOADING)
    .fetch_one(&e.db)
    .await
    .unwrap();
    assert!(!watcher.has_eligible_hoster_waits().await);

    sqlx::query("UPDATE downloads SET status = ? WHERE id = ?")
        .bind(status::FINISHED)
        .bind(running_id)
        .execute(&e.db)
        .await
        .unwrap();
    assert!(watcher.has_eligible_hoster_waits().await);

    // First probe captures baseline for both families.
    assert!(watcher.probe_once(IpCheckFamily::Both).await);
    assert!(e.hoster_wait("limit").is_some());

    // Second probe: IPv4 unchanged, IPv6 changed -> triggers restart.
    assert!(watcher.probe_once(IpCheckFamily::Both).await);
    assert!(e.hoster_wait("limit").is_none());
    let d = db::get_download(&e.db, id).await.unwrap().unwrap();
    assert_eq!((d.retry_at, d.error.as_deref()), (None, None));

    e.shutdown().await;
}

/// A connection that stays open keeps the old route, and with it the old address.
#[tokio::test]
async fn every_probe_opens_a_new_connection() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let peers = Arc::new(Mutex::new(std::collections::HashSet::new()));
    let seen = peers.clone();
    let app = Router::new().route(
        "/",
        get(
            move |axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<
                std::net::SocketAddr,
            >| async move {
                seen.lock().unwrap().insert(peer);
                "203.0.113.1"
            },
        ),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let app = app.into_make_service_with_connect_info::<std::net::SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let watcher = IpWatcher::with_config(e.clone(), vec![url], vec![], Duration::from_secs(60));
    for _ in 0..3 {
        assert!(watcher.probe_once(IpCheckFamily::Ipv4).await);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(peers.lock().unwrap().len(), 3);
    e.shutdown().await;
}
