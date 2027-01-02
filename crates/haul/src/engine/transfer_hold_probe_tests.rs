//! Timed parallel probe tests (RapidGator Option B / K2S 2h unlock), fallback without an active
//! transfer, and bypass tests for paid accounts, proxies, and mirrors.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use super::super::engine_tests::range_server;
use super::super::{AddLinks, HosterRoute};
use super::{gated_server, setup_engine, wait_status};
use crate::db::{self, status};
use crate::util::now_ms;

#[tokio::test(flavor = "multi_thread")]
async fn timed_probe_backs_off_gently_when_rejected_and_wakes_on_finish() {
    let calls = Arc::new(AtomicU64::new(0));
    let counter = calls.clone();
    let app = axum::Router::new().route(
        "/probe",
        axum::routing::get(move || {
            let n = counter.fetch_add(1, Ordering::SeqCst);
            async move {
                if n == 0 {
                    "ok"
                } else {
                    "busy"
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
        r#"var __plugin = {{ default: {{ id: "rg", name: "RapidGator", version: 1, serial: true,
            maxFreeDownloads: 1, freeParallelAfterSecs: 1,
            matches: [/https?:\/\/rg\.test\//],
            async resolve(link, ctx) {{
                const r = await ctx.http.get("{api}/probe");
                if (r.body === "busy") {{
                    const e = new Error("one file at a time");
                    e.haulKind = "temporary"; e.haulWait = 900; e.haulScope = "hoster"; e.haulParallel = true;
                    throw e;
                }}
                return {{ url: link.split("?to=")[1], free: true }};
            }} }} }};"#
    );
    let dir = tempfile::tempdir().unwrap();
    let e = setup_engine(dir.path(), &[("rg", code)], 2).await;
    e.transfer_holds.set_probe_backoff_ms(60_000);
    let pkg = e
        .add_links(AddLinks {
            links: format!("https://rg.test/1?to={gated}\nhttps://rg.test/2?to={gated}"),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let ids = e.package_ids(pkg).await.unwrap();
    wait_status(&e, ids[0], status::DOWNLOADING).await;
    for _ in 0..100 {
        if calls.load(Ordering::SeqCst) >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    tokio::time::sleep(Duration::from_millis(150)).await;
    let second = db::get_download(&e.db, ids[1]).await.unwrap().unwrap();
    assert_eq!(
        (second.status.as_str(), second.attempts),
        (status::QUEUED, 0)
    );
    assert_eq!(second.retry_at, None);
    assert_eq!(second.error, None);
    assert!(e.hoster_waits.lock().unwrap().is_empty());
    let block = e
        .transfer_holds
        .blocking_for(
            &HosterRoute {
                hoster: "rg".into(),
                proxy_id: None,
            },
            Some(1),
            now_ms(),
        )
        .unwrap();
    assert!(block.retry_at.is_some_and(|t| t > now_ms() + 30_000));

    // Finishing #1 wakes #2 immediately without waiting for the backoff.
    let _ = release_tx.send(true);
    wait_status(&e, ids[0], status::FINISHED).await;
    for _ in 0..100 {
        if calls.load(Ordering::SeqCst) >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn timed_probe_success_runs_second_and_still_holds_third() {
    let (release_tx, release_rx) = watch::channel(false);
    let gated = gated_server(release_rx).await;
    let code =
        r#"var __plugin = { default: { id: "rg", name: "RapidGator", version: 1, serial: true,
        maxFreeDownloads: 1, freeParallelAfterSecs: 1,
        matches: [/https?:\/\/rg\.test\//],
        async resolve(link) { return { url: link.split("?to=")[1], free: true }; } } };"#
            .to_string();
    let dir = tempfile::tempdir().unwrap();
    let e = setup_engine(dir.path(), &[("rg", code)], 3).await;
    let pkg = e
        .add_links(AddLinks {
            links: format!(
                "https://rg.test/1?to={gated}\nhttps://rg.test/2?to={gated}\nhttps://rg.test/3?to={gated}"
            ),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let ids = e.package_ids(pkg).await.unwrap();
    wait_status(&e, ids[0], status::DOWNLOADING).await;
    // Immediately after #1 starts, both #2 and #3 are queued.
    assert_eq!(
        db::get_download(&e.db, ids[1])
            .await
            .unwrap()
            .unwrap()
            .status,
        status::QUEUED
    );
    assert_eq!(
        db::get_download(&e.db, ids[2])
            .await
            .unwrap()
            .unwrap()
            .status,
        status::QUEUED
    );
    // After 1s, #2 probes and succeeds; #3 remains queued until #2's timer elapses.
    wait_status(&e, ids[1], status::DOWNLOADING).await;
    assert_eq!(
        db::get_download(&e.db, ids[2])
            .await
            .unwrap()
            .unwrap()
            .status,
        status::QUEUED
    );
    let _ = release_tx.send(true);
    wait_status(&e, ids[0], status::FINISHED).await;
    wait_status(&e, ids[1], status::FINISHED).await;
    wait_status(&e, ids[2], status::FINISHED).await;
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn parallel_limit_without_active_transfer_falls_back_to_hoster_wait() {
    let code = r#"var __plugin = { default: { id: "rg", version: 1, serial: true,
        maxFreeDownloads: 1, matches: [/https?:\/\/rg\.test\//],
        async resolve() {
            const e = new Error("one file at a time");
            e.haulKind = "temporary"; e.haulWait = 900; e.haulScope = "hoster"; e.haulParallel = true;
            throw e;
        } } };"#
        .to_string();
    let dir = tempfile::tempdir().unwrap();
    let e = setup_engine(dir.path(), &[("rg", code)], 2).await;
    let pkg = e
        .add_links(AddLinks {
            links: "https://rg.test/1".into(),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    for _ in 0..100 {
        let d = db::get_download(&e.db, id).await.unwrap().unwrap();
        if let Some(at) = d.retry_at {
            let left = at - now_ms();
            assert!((890_000..=900_000).contains(&left), "{left}");
            assert!(e.hoster_waits.lock().unwrap().contains_key("rg"));
            e.shutdown().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    panic!("fallback 15-minute hoster wait was not set");
}

#[tokio::test(flavor = "multi_thread")]
async fn paid_account_proxy_and_mirror_bypass_free_transfer_hold() {
    let (release_tx, release_rx) = watch::channel(false);
    let gated = gated_server(release_rx).await;
    let fast = format!(
        "{}/file.bin",
        range_server(Arc::new(vec![7; 100]), Arc::default()).await
    );
    let one = r#"var __plugin = { default: { id: "one", version: 1, serial: true,
        maxFreeDownloads: 1, matches: [/https?:\/\/one\.test\//],
        async resolve(link, ctx) { return { url: link.split("?to=")[1], free: !ctx.account.get() }; } } };"#
        .to_string();
    let other = r#"var __plugin = { default: { id: "other", version: 1,
        matches: [/https?:\/\/other\.test\//],
        async resolve(link) { return { url: link.split("?to=")[1], free: true }; } } };"#
        .to_string();
    let dir = tempfile::tempdir().unwrap();
    let e = setup_engine(dir.path(), &[("one", one), ("other", other)], 4).await;
    let proxy_url = crate::proxy::tests::proxy_server(Arc::new(AtomicU64::new(0))).await;
    let proxy: i64 = sqlx::query_scalar(
        "INSERT INTO proxies(name, url, created_at) VALUES('p', ?, 0) RETURNING id",
    )
    .bind(proxy_url)
    .fetch_one(&e.db)
    .await
    .unwrap();
    let p1 = e
        .add_links(AddLinks {
            links: format!("https://one.test/1?to={gated}"),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id1 = e.package_ids(p1).await.unwrap()[0];
    wait_status(&e, id1, status::DOWNLOADING).await;
    let p2 = e
        .add_links(AddLinks {
            links: format!("https://one.test/2?to={fast}"),
            start: true,
            proxy: Some(proxy),
            ..Default::default()
        })
        .await
        .unwrap();
    let id2 = e.package_ids(p2).await.unwrap()[0];
    wait_status(&e, id2, status::FINISHED).await;

    // A direct download with a primary link on the held hoster and an unblocked mirror succeeds.
    let p3 = e
        .add_links(AddLinks {
            links: format!("https://one.test/3?to={fast}"),
            start: false,
            ..Default::default()
        })
        .await
        .unwrap();
    let id3 = e.package_ids(p3).await.unwrap()[0];
    sqlx::query(
        "INSERT INTO download_mirrors(download_id, url, plugin_id, online) VALUES(?, ?, 'other', 'online')",
    )
    .bind(id3)
    .bind(format!("https://other.test/3?to={fast}"))
    .execute(&e.db)
    .await
    .unwrap();
    e.start_package(p3).await.unwrap();
    wait_status(&e, id3, status::FINISHED).await;

    // Adding an enabled premium account allows parallel downloads on the same hoster/route.
    sqlx::query(
        "INSERT INTO accounts(plugin_id, user, secret, enabled, status, premium, created_at)
         VALUES('one', 'u', ?, 1, 'valid', 1, 0)",
    )
    .bind(e.secrets.encrypt("pw").unwrap())
    .execute(&e.db)
    .await
    .unwrap();
    let p4 = e
        .add_links(AddLinks {
            links: format!("https://one.test/4?to={fast}"),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id4 = e.package_ids(p4).await.unwrap()[0];
    wait_status(&e, id4, status::FINISHED).await;

    let _ = release_tx.send(true);
    wait_status(&e, id1, status::FINISHED).await;
    e.shutdown().await;
}
