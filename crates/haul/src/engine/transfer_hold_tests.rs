//! Free-transfer dependencies (`TransferHolds`): single-file free hosters wait on the active
//! transfer instead of looping in `hoster_waits`, expose `waitingOn` in `/api/packages`,
//! unlimited `serial` hosters transfer in parallel, and dynamic parallel limits learn the cap.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;
use tower::ServiceExt;

use super::engine_tests::{engine_with, range_server};
use super::{AddLinks, Engine, HosterRoute};
use crate::api::App;
use crate::db::{self, status, Settings};
use crate::plugins::PluginManager;
use crate::util::now_ms;

#[path = "transfer_hold_probe_tests.rs"]
mod probe_tests;

/// A server that keeps each download open until `release` flips to `true`, then sends the rest.
pub(super) async fn gated_server(release: watch::Receiver<bool>) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            let mut release = release.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf).await;
                let _ = s
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n")
                    .await;
                let _ = s.write_all(&[1u8; 10]).await;
                let _ = release.wait_for(|open| *open).await;
                let _ = s.write_all(&[2u8; 90]).await;
            });
        }
    });
    format!("http://{addr}/f.bin")
}

pub(super) async fn setup_engine(
    dir: &Path,
    plugins_code: &[(&str, String)],
    max_parallel: u32,
) -> Arc<Engine> {
    let pdir = dir.join("plugins");
    std::fs::create_dir_all(&pdir).unwrap();
    for (name, code) in plugins_code {
        std::fs::write(pdir.join(format!("{name}.js")), code).unwrap();
    }
    let plugins = PluginManager::new(vec![(pdir, true)], None);
    plugins.reload().await;
    assert!(plugins.errors().is_empty(), "{:?}", plugins.errors());
    let e = engine_with(dir, plugins).await;
    e.update_settings(Settings {
        max_parallel,
        ..e.settings()
    })
    .await
    .unwrap();
    e
}

pub(super) async fn wait_status(e: &Engine, id: i64, want: &str) {
    for _ in 0..400 {
        if db::get_download(&e.db, id).await.unwrap().unwrap().status == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!(
        "download {id} stayed {:?}",
        db::get_download(&e.db, id).await.unwrap().unwrap().status
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn one_free_download_holds_the_second_and_reports_waiting_on() {
    let hits = Arc::new(AtomicU64::new(0));
    let counter = hits.clone();
    let app = axum::Router::new().route(
        "/hit",
        axum::routing::get(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            async { "ok" }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let (release_tx, release_rx) = watch::channel(false);
    let gated = gated_server(release_rx).await;
    let fast = format!(
        "{}/file.bin",
        range_server(Arc::new(vec![7; 100]), Arc::default()).await
    );
    let code = format!(
        r#"var __plugin = {{ default: {{ id: "one", name: "One", version: 1, serial: true,
            maxFreeDownloads: 1, matches: [/https?:\/\/one\.test\//],
            async resolve(link, ctx) {{
                await ctx.http.get("{api}/hit");
                return {{ url: link.split("?to=")[1], free: true }};
            }} }} }};"#
    );
    let dir = tempfile::tempdir().unwrap();
    let e = setup_engine(dir.path(), &[("one", code)], 3).await;
    let token = crate::crypto::sha256_hex("test-tok");
    crate::db::set_setting(&e.db, "auth.api_token", &token)
        .await
        .unwrap();
    let web = Arc::new(App {
        captchas: Arc::new(crate::captcha::Captchas::new(e.events.clone())),
        engine: e.clone(),
        login_limiter: Default::default(),
        setup_code: Default::default(),
    });
    let router = crate::api::router(web);

    let pkg = e
        .add_links(AddLinks {
            links: format!("https://one.test/1?to={gated}\nhttps://one.test/2?to={fast}\n{fast}"),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let ids = e.package_ids(pkg).await.unwrap();
    wait_status(&e, ids[0], status::DOWNLOADING).await;
    // The unrelated direct download behind #2 still runs and finishes.
    wait_status(&e, ids[2], status::FINISHED).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let second = db::get_download(&e.db, ids[1]).await.unwrap().unwrap();
    assert_eq!(second.status, status::QUEUED);
    assert_eq!(second.retry_at, None);
    assert_eq!(second.error, None);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert!(e.hoster_waits.lock().unwrap().is_empty());

    // `/packages/{id}` exposes `waitingOn` for the held download.
    let req = Request::get(format!("/packages/{pkg}"))
        .header("authorization", "Bearer test-tok")
        .body(Body::empty())
        .unwrap();
    let resp = router.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), 200);
    let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    let json: Value = serde_json::from_slice(&body).unwrap();
    let held = json["downloads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == ids[1])
        .unwrap();
    assert_eq!(held["waitingOn"]["downloadId"], ids[0]);
    assert_eq!(held["waitingOn"]["hoster"], "One");
    assert!(held["waitingOn"].get("retryAt").is_none());

    let _ = release_tx.send(true);
    wait_status(&e, ids[0], status::FINISHED).await;
    wait_status(&e, ids[1], status::FINISHED).await;
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    assert!(e
        .transfer_holds
        .blocking_for(
            &HosterRoute {
                hoster: "one".into(),
                proxy_id: None
            },
            Some(1),
            now_ms(),
        )
        .is_none());
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pausing_the_blocking_download_releases_the_next_one() {
    let (_release_tx, release_rx) = watch::channel(false);
    let gated = gated_server(release_rx).await;
    let fast = format!(
        "{}/file.bin",
        range_server(Arc::new(vec![7; 100]), Arc::default()).await
    );
    let code = r#"var __plugin = { default: { id: "one", version: 1, serial: true,
        maxFreeDownloads: 1, matches: [/https?:\/\/one\.test\//],
        async resolve(link) { return { url: link.split("?to=")[1], free: true }; } } };"#
        .to_string();
    let dir = tempfile::tempdir().unwrap();
    let e = setup_engine(dir.path(), &[("one", code)], 2).await;
    let pkg = e
        .add_links(AddLinks {
            links: format!("https://one.test/1?to={gated}\nhttps://one.test/2?to={fast}"),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let ids = e.package_ids(pkg).await.unwrap();
    wait_status(&e, ids[0], status::DOWNLOADING).await;
    assert_eq!(
        db::get_download(&e.db, ids[1])
            .await
            .unwrap()
            .unwrap()
            .status,
        status::QUEUED
    );
    e.pause(&[ids[0]]).await.unwrap();
    wait_status(&e, ids[1], status::FINISHED).await;
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn serial_plugin_without_max_free_transfers_in_parallel() {
    let (release_tx, release_rx) = watch::channel(false);
    let gated = gated_server(release_rx).await;
    let code = r#"var __plugin = { default: { id: "go", version: 1, serial: true,
        matches: [/https?:\/\/go\.test\//],
        async resolve(link) { return { url: link.split("?to=")[1], free: true }; } } };"#
        .to_string();
    let dir = tempfile::tempdir().unwrap();
    let e = setup_engine(dir.path(), &[("go", code)], 3).await;
    let pkg = e
        .add_links(AddLinks {
            links: format!("https://go.test/1?to={gated}\nhttps://go.test/2?to={gated}"),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let ids = e.package_ids(pkg).await.unwrap();
    wait_status(&e, ids[0], status::DOWNLOADING).await;
    wait_status(&e, ids[1], status::DOWNLOADING).await;
    let _ = release_tx.send(true);
    wait_status(&e, ids[0], status::FINISHED).await;
    wait_status(&e, ids[1], status::FINISHED).await;
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn dynamic_parallel_limit_creates_dependency_for_unlimited_hoster() {
    let calls = Arc::new(AtomicU64::new(0));
    let counter = calls.clone();
    let app = axum::Router::new().route(
        "/hit",
        axum::routing::get(move || {
            let n = counter.fetch_add(1, Ordering::SeqCst);
            async move {
                if n == 1 {
                    "limit"
                } else {
                    "ok"
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let (release_tx, release_rx) = watch::channel(false);
    let gated = gated_server(release_rx).await;
    let code = format!(
        r#"var __plugin = {{ default: {{ id: "dyn", version: 1,
            matches: [/https?:\/\/dyn\.test\//],
            async resolve(link, ctx) {{
                const r = await ctx.http.get("{api}/hit");
                if (r.body === "limit") {{
                    const e = new Error("slots full");
                    e.haulKind = "temporary"; e.haulWait = 300; e.haulScope = "hoster"; e.haulParallel = true;
                    throw e;
                }}
                return {{ url: link.split("?to=")[1], free: true }};
            }} }} }};"#
    );
    let dir = tempfile::tempdir().unwrap();
    let e = setup_engine(dir.path(), &[("dyn", code)], 1).await;
    let pkg = e
        .add_links(AddLinks {
            links: format!("https://dyn.test/1?to={gated}\nhttps://dyn.test/2?to={gated}"),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let ids = e.package_ids(pkg).await.unwrap();
    wait_status(&e, ids[0], status::DOWNLOADING).await;
    e.update_settings(Settings {
        max_parallel: 2,
        ..e.settings()
    })
    .await
    .unwrap();
    e.wake();
    for _ in 0..100 {
        if calls.load(Ordering::SeqCst) >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    tokio::time::sleep(Duration::from_millis(150)).await;
    let second = db::get_download(&e.db, ids[1]).await.unwrap().unwrap();
    assert_eq!(
        (second.status.as_str(), second.retry_at),
        (status::QUEUED, None)
    );
    assert!(e.hoster_waits.lock().unwrap().is_empty());

    let _ = release_tx.send(true);
    wait_status(&e, ids[0], status::FINISHED).await;
    wait_status(&e, ids[1], status::FINISHED).await;
    e.shutdown().await;
}
