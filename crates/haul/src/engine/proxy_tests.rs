//! A package's proxy profile: its downloads go through the proxy, never around it.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;

use super::engine_tests::{engine_with, range_server, wait_for};
use super::multihoster_tests as mh;
use super::{AddLinks, Engine};
use crate::db::{self, status};
use crate::plugins::PluginManager;
use crate::proxy::tests::proxy_server;

async fn add_profile(e: &Engine, name: &str, url: &str) -> i64 {
    sqlx::query_scalar("INSERT INTO proxies(name, url, created_at) VALUES(?, ?, 0) RETURNING id")
        .bind(name)
        .bind(url)
        .fetch_one(&e.db)
        .await
        .unwrap()
}

fn links(base: &str, proxy: Option<i64>, name: &str) -> AddLinks {
    AddLinks {
        links: format!("{base}/file.bin"),
        package_name: Some(name.into()),
        start: true,
        proxy,
        ..Default::default()
    }
}

fn data() -> Arc<Vec<u8>> {
    Arc::new((0..3 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect())
}

#[tokio::test(flavor = "multi_thread")]
async fn package_downloads_through_its_proxy_only() {
    let data = data();
    let origin_hits = Arc::new(AtomicU64::new(0));
    let base = range_server(data.clone(), origin_hits.clone()).await;
    let proxy_hits = Arc::new(AtomicU64::new(0));
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let id = add_profile(&e, "vpn-fr", &proxy_server(proxy_hits.clone()).await).await;

    let via = e.add_links(links(&base, Some(id), "Via")).await.unwrap();
    let via_dl = e.package_ids(via).await.unwrap()[0];
    wait_for(&e, via_dl, status::FINISHED).await;
    let through = proxy_hits.load(Ordering::SeqCst);
    assert!(through > 0, "the transfer did not use the proxy");
    let written = std::fs::read(dir.path().join("done/Via/file.bin")).unwrap();
    assert!(written == *data, "file content differs");

    // `0` is direct: the proxy sees nothing of it.
    let direct = e.add_links(links(&base, Some(0), "Direct")).await.unwrap();
    let direct_dl = e.package_ids(direct).await.unwrap()[0];
    wait_for(&e, direct_dl, status::FINISHED).await;
    assert_eq!(proxy_hits.load(Ordering::SeqCst), through);
    let routes: Vec<Option<i64>> = sqlx::query_scalar("SELECT proxy_id FROM packages ORDER BY id")
        .fetch_all(&e.db)
        .await
        .unwrap();
    assert_eq!(routes, vec![Some(id), None]);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn dead_proxy_waits_and_never_goes_direct() {
    let base = range_server(data(), Arc::default()).await;
    let dead_origin_hits = Arc::new(AtomicU64::new(0));
    let dead_base = range_server(data(), dead_origin_hits.clone()).await;
    // A port nobody listens on.
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let live_hits = Arc::new(AtomicU64::new(0));
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let dead_id = add_profile(&e, "vpn-dead", &dead).await;
    let live_id = add_profile(&e, "vpn-live", &proxy_server(live_hits.clone()).await).await;

    let stuck = e
        .add_links(links(&dead_base, Some(dead_id), "Stuck"))
        .await
        .unwrap();
    let stuck_dl = e.package_ids(stuck).await.unwrap()[0];
    let fine = e
        .add_links(links(&base, Some(live_id), "Fine"))
        .await
        .unwrap();
    let fine_dl = e.package_ids(fine).await.unwrap()[0];

    // The other profile is not affected by the dead one.
    wait_for(&e, fine_dl, status::FINISHED).await;
    let d = loop {
        let d = db::get_download(&e.db, stuck_dl).await.unwrap().unwrap();
        if d.error.is_some() {
            break d;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(d.status, status::QUEUED, "{:?}", d.error);
    assert_eq!(d.attempts, 0, "a dead proxy must not use up attempts");
    assert!(d.retry_at.is_some());
    let message = crate::i18n::plain(d.error.as_deref().unwrap());
    assert!(message.contains("server_proxy_unreachable"), "{message}");
    assert!(message.contains("vpn-dead"), "{message}");
    // Its origin saw nothing: no request went around the dead proxy.
    assert_eq!(
        dead_origin_hits.load(Ordering::SeqCst),
        0,
        "went out directly"
    );
    e.shutdown().await;
}

/// Starting only some files moves them into a new package: it keeps the way out.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_started_in_parts_never_goes_direct() {
    let origin_hits = Arc::new(AtomicU64::new(0));
    let base = range_server(data(), origin_hits.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    // Nobody listens there: whatever reaches the origin went around the proxy.
    let id = add_profile(&e, "vpn-dead", "http://127.0.0.1:9").await;
    let mut req = links(&base, Some(id), "Parts");
    req.links = format!("{base}/file.bin?a {base}/file.bin?b");
    req.start = false;
    let pkg = e.add_links(req).await.unwrap();
    let first = e.package_ids(pkg).await.unwrap()[0];
    let started = e.start_selected(pkg, &[first]).await.unwrap();
    assert_ne!(started, pkg);
    let d = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let d = db::get_download(&e.db, first).await.unwrap().unwrap();
            let ended = [status::FINISHED, status::FAILED].contains(&d.status.as_str());
            if d.retry_at.is_some() || ended || origin_hits.load(Ordering::SeqCst) > 0 {
                break d;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(origin_hits.load(Ordering::SeqCst), 0, "went out directly");
    assert_eq!(d.status, status::QUEUED, "{:?}", d.error);
    let p = db::get_package(&e.db, started).await.unwrap().unwrap();
    assert_eq!(p.proxy_id, Some(id));
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removed_profile_stops_the_download_with_an_error() {
    let origin_hits = Arc::new(AtomicU64::new(0));
    let base = range_server(data(), origin_hits.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let id = add_profile(&e, "gone", "http://127.0.0.1:9").await;
    let mut req = links(&base, Some(id), "Gone");
    req.start = false;
    let pkg = e.add_links(req).await.unwrap();
    sqlx::query("DELETE FROM proxies WHERE id = ?")
        .bind(id)
        .execute(&e.db)
        .await
        .unwrap();
    let dl = e.package_ids(pkg).await.unwrap()[0];
    e.start_package(pkg).await.unwrap();
    let d = wait_for(&e, dl, status::FAILED).await;
    assert!(d.error.unwrap().contains("server_proxy_gone"));
    assert_eq!(origin_hits.load(Ordering::SeqCst), 0, "went out directly");
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn default_profile_applies_when_nothing_is_chosen() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let id = add_profile(&e, "default", "http://127.0.0.1:9").await;
    let mut settings = e.settings();
    settings.default_proxy = Some(id);
    e.update_settings(settings).await.unwrap();
    let req = |proxy| AddLinks {
        links: "http://example.invalid/a.bin".into(),
        proxy,
        ..Default::default()
    };
    e.add_links(req(None)).await.unwrap();
    e.add_links(req(Some(0))).await.unwrap();
    // A profile that does not exist is refused, not read as direct.
    assert!(e.add_links(req(Some(id + 100))).await.is_err());
    let routes: Vec<Option<i64>> = sqlx::query_scalar("SELECT proxy_id FROM packages ORDER BY id")
        .fetch_all(&e.db)
        .await
        .unwrap();
    assert_eq!(routes, vec![Some(id), None]);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn click_n_load_takes_the_proxy_the_extension_sends() {
    let dir = tempfile::tempdir().unwrap();
    let e = Arc::new(engine_with(dir.path(), PluginManager::new(vec![], None)).await);
    let id = add_profile(&e, "vpn-it", "http://127.0.0.1:9").await;
    let post = |proxy: Option<String>| {
        let e = e.clone();
        async move {
            let mut form = std::collections::HashMap::new();
            if let Some(p) = proxy {
                form.insert("proxy".to_string(), p);
            }
            let links = vec!["http://example.invalid/a.bin".to_string()];
            let res = crate::cnl::submit(&e, links, &form, &axum::http::HeaderMap::new()).await;
            assert_eq!(res.status(), axum::http::StatusCode::OK);
        }
    };
    post(Some(id.to_string())).await;
    post(Some("0".into())).await;
    post(None).await;
    let routes: Vec<Option<i64>> = sqlx::query_scalar("SELECT proxy_id FROM packages ORDER BY id")
        .fetch_all(&e.db)
        .await
        .unwrap();
    assert_eq!(routes, vec![Some(id), None, None]);
    e.shutdown().await;
}

/// A proxy that cannot be reached says nothing about the multihoster: it must not pause the
/// multihoster for that hoster, which would hold the downloads of every other route too.
#[tokio::test(flavor = "multi_thread")]
async fn dead_proxy_does_not_pause_the_multihoster_for_others() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let base = mh::file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    // Through the proxy the multihoster's API call fails; the direct one needs no request.
    let e = mh::setup(
        dir.path(),
        &base,
        "",
        r#"if (link.includes("/via-proxy/")) { await ctx.http.get("http://mh.test/api"); }"#,
    )
    .await;
    let acc = mh::add_account(&e, "mh", "me").await;
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let proxy: i64 = sqlx::query_scalar(
        "INSERT INTO proxies(name, url, created_at) VALUES('dead', ?, 0) RETURNING id",
    )
    .bind(&dead)
    .fetch_one(&e.db)
    .await
    .unwrap();

    let pkg = e
        .add_links(AddLinks {
            links: "https://dl.other.test/via-proxy/1".into(),
            start: true,
            proxy: Some(proxy),
            ..Default::default()
        })
        .await
        .unwrap();
    let stuck = e.package_ids(pkg).await.unwrap()[0];
    let d = loop {
        let d = db::get_download(&e.db, stuck).await.unwrap().unwrap();
        if d.error.is_some() {
            break d;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(
        crate::i18n::plain(d.error.as_deref().unwrap()).contains("server_proxy_unreachable"),
        "{:?}",
        d.error
    );
    let skips = e.multihoster_skips.lock().unwrap().clone();
    assert!(
        !skips.contains_key(&(acc, "other.test".to_string())),
        "the dead proxy paused the multihoster for everyone: {skips:?}"
    );
    e.shutdown().await;
}

/// A renamed profile (same address) keeps its cached clients: their proxy errors must still be
/// told apart from the multihoster's own, and name the profile as it is called now.
#[tokio::test(flavor = "multi_thread")]
async fn renamed_dead_proxy_does_not_pause_the_multihoster() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let base = mh::file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = mh::setup(
        dir.path(),
        &base,
        "",
        r#"if (link.includes("/via-proxy/")) { await ctx.http.get("http://mh.test/api"); }"#,
    )
    .await;
    let acc = mh::add_account(&e, "mh", "me").await;
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let proxy: i64 = sqlx::query_scalar(
        "INSERT INTO proxies(name, url, created_at) VALUES('dead', ?, 0) RETURNING id",
    )
    .bind(&dead)
    .fetch_one(&e.db)
    .await
    .unwrap();
    let wait_error = |id: i64| {
        let e = e.clone();
        async move {
            loop {
                let d = db::get_download(&e.db, id).await.unwrap().unwrap();
                if d.error.is_some() {
                    return d;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    };
    let add = |n: u32| {
        let e = e.clone();
        async move {
            let pkg = e
                .add_links(AddLinks {
                    links: format!("https://dl.other.test/via-proxy/{n}"),
                    start: true,
                    proxy: Some(proxy),
                    ..Default::default()
                })
                .await
                .unwrap();
            e.package_ids(pkg).await.unwrap()[0]
        }
    };
    wait_error(add(1).await).await;
    assert!(e.multihoster_skips.lock().unwrap().is_empty());

    sqlx::query("UPDATE proxies SET name = 'renamed' WHERE id = ?")
        .bind(proxy)
        .execute(&e.db)
        .await
        .unwrap();
    let d = wait_error(add(2).await).await;
    let skips = e.multihoster_skips.lock().unwrap().clone();
    assert!(
        !skips.contains_key(&(acc, "other.test".to_string())),
        "the renamed dead proxy paused the multihoster for everyone: {skips:?}"
    );
    let message = crate::i18n::plain(d.error.as_deref().unwrap());
    assert!(message.contains("renamed"), "{message}");
    e.shutdown().await;
}
