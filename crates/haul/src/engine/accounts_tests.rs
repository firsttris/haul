//! Direct account refresh, selection order, and exhausted-account handling.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::routing::get;

use super::{REFRESH_MS, TRAFFIC_REFRESH_MS};
use crate::db::{self, status};
use crate::engine::engine_tests::engine_with;
use crate::engine::multihoster_tests::{add_account, download, file_server, until_error};
use crate::engine::{AddLinks, Engine};
use crate::plugins::PluginManager;
use crate::util::now_ms;

async fn setup_with_counter(
    dir: &std::path::Path,
    base: &str,
    hoster_body: &str,
    check_body: &str,
    check_url: &str,
    resolve_url: &str,
) -> Arc<Engine> {
    let plugin_dir = dir.join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("h.js"),
        format!(
            r#"var __plugin = {{ default: {{ id: "h", version: 1, matches: [/https?:\/\/h\.test\//],
                domains: ["h.test"],
                async resolve(link, ctx) {{
                    await ctx.http.get("{resolve_url}");
                    {hoster_body}
                    return {{ url: "{base}/file.bin?via=h-" + (ctx.account.get() ? "account" : "free") }};
                }},
                async checkAccount(ctx) {{
                    await ctx.http.get("{check_url}");
                    {check_body}
                }},
            }}}};"#
        ),
    )
    .unwrap();
    std::fs::write(
        plugin_dir.join("mh.js"),
        format!(
            r#"var __plugin = {{ default: {{ id: "mh", version: 1, matches: [], multihoster: true, accountRequired: true,
                async resolve(link) {{
                    return {{ url: "{base}/file.bin?via=mh" }};
                }},
                async checkAccount() {{ return {{ valid: true, premium: true, hosts: ["h.test"] }}; }},
            }}}};"#
        ),
    )
    .unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    engine_with(dir, plugins).await
}

async fn counter_server() -> (String, Arc<AtomicU64>, Arc<AtomicU64>) {
    let checks = Arc::new(AtomicU64::new(0));
    let resolves = Arc::new(AtomicU64::new(0));
    let c = checks.clone();
    let r = resolves.clone();
    let app = axum::Router::new()
        .route(
            "/check",
            get(move || {
                c.fetch_add(1, Ordering::SeqCst);
                async { "ok" }
            }),
        )
        .route(
            "/resolve",
            get(move || {
                r.fetch_add(1, Ordering::SeqCst);
                async { "ok" }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), checks, resolves)
}

async fn set_account_state(e: &Engine, id: i64, traffic_left: Option<i64>, checked_at: i64) {
    sqlx::query("UPDATE accounts SET traffic_left = ?, checked_at = ? WHERE id = ?")
        .bind(traffic_left)
        .bind(checked_at)
        .bind(id)
        .execute(&e.db)
        .await
        .unwrap();
}

async fn wait_for_check_after(e: &Engine, id: i64, after: i64) -> db::Account {
    for _ in 0..100 {
        let a = db::get_account(&e.db, id).await.unwrap().unwrap();
        if a.checked_at.is_some_and(|t| t > after) {
            return a;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("account {id} was not refreshed");
}

#[tokio::test(flavor = "multi_thread")]
async fn finite_traffic_account_refreshes_after_30m_and_only_once_under_concurrency() {
    let (ctrl, checks, _) = counter_server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = setup_with_counter(
        dir.path(),
        "http://127.0.0.1:9",
        "",
        "return { valid: true, premium: true, trafficLeft: 0 };",
        &format!("{ctrl}/check"),
        &format!("{ctrl}/resolve"),
    )
    .await;
    let acc = add_account(&e, "h", "me").await;
    let before = now_ms() - TRAFFIC_REFRESH_MS - 60_000;
    set_account_state(&e, acc, Some(500), before).await;
    checks.store(0, Ordering::SeqCst);

    let (a, b, c) = tokio::join!(
        e.pick_account("h", None),
        e.pick_account("h", None),
        e.pick_account("h", None),
    );
    assert!(a.is_ok() && b.is_ok() && c.is_ok());

    let refreshed = wait_for_check_after(&e, acc, before).await;
    assert_eq!(refreshed.traffic_left, Some(0));
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(checks.load(Ordering::SeqCst), 1);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unlimited_account_waits_12h_before_refresh() {
    let (ctrl, checks, _) = counter_server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = setup_with_counter(
        dir.path(),
        "http://127.0.0.1:9",
        "",
        "return { valid: true, premium: true };",
        &format!("{ctrl}/check"),
        &format!("{ctrl}/resolve"),
    )
    .await;
    let acc = add_account(&e, "h", "me").await;
    let fresh_enough = now_ms() - TRAFFIC_REFRESH_MS - 60_000;
    set_account_state(&e, acc, None, fresh_enough).await;
    checks.store(0, Ordering::SeqCst);

    e.pick_account("h", None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(checks.load(Ordering::SeqCst), 0);

    let stale = now_ms() - REFRESH_MS - 60_000;
    set_account_state(&e, acc, None, stale).await;
    e.pick_account("h", None).await.unwrap();
    wait_for_check_after(&e, acc, stale).await;
    assert_eq!(checks.load(Ordering::SeqCst), 1);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pick_account_prefers_positive_then_unlimited_then_exhausted() {
    let (ctrl, _, _) = counter_server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = setup_with_counter(
        dir.path(),
        "http://127.0.0.1:9",
        "",
        "return { valid: true, premium: true };",
        &format!("{ctrl}/check"),
        &format!("{ctrl}/resolve"),
    )
    .await;
    let now = now_ms();
    let exhausted = add_account(&e, "h", "exhausted").await;
    let unlimited = add_account(&e, "h", "unlimited").await;
    let positive = add_account(&e, "h", "positive").await;
    set_account_state(&e, exhausted, Some(0), now).await;
    set_account_state(&e, unlimited, None, now).await;
    set_account_state(&e, positive, Some(100), now).await;

    assert_eq!(
        e.pick_account("h", None).await.unwrap().unwrap().user,
        "positive"
    );
    sqlx::query("UPDATE accounts SET enabled = 0 WHERE id = ?")
        .bind(positive)
        .execute(&e.db)
        .await
        .unwrap();
    assert_eq!(
        e.pick_account("h", None).await.unwrap().unwrap().user,
        "unlimited"
    );
    sqlx::query("UPDATE accounts SET enabled = 0 WHERE id = ?")
        .bind(unlimited)
        .execute(&e.db)
        .await
        .unwrap();
    assert_eq!(
        e.pick_account("h", None).await.unwrap().unwrap().user,
        "exhausted"
    );
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn freshly_exhausted_account_skips_direct_plugin_and_uses_multihoster() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let (ctrl, _, resolves) = counter_server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = setup_with_counter(
        dir.path(),
        &base,
        "",
        "return { valid: true, premium: true, trafficLeft: 0 };",
        &format!("{ctrl}/check"),
        &format!("{ctrl}/resolve"),
    )
    .await;
    let own = add_account(&e, "h", "me").await;
    add_account(&e, "mh", "multi").await;
    set_account_state(&e, own, Some(0), now_ms()).await;

    download(&e, "https://h.test/f/1", status::FINISHED).await;
    assert_eq!(*seen.lock().unwrap(), ["mh"]);
    assert_eq!(resolves.load(Ordering::SeqCst), 0);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn freshly_exhausted_account_without_multihoster_waits_with_no_traffic() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let (ctrl, _, resolves) = counter_server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = setup_with_counter(
        dir.path(),
        &base,
        "",
        "return { valid: true, premium: true, trafficLeft: 0 };",
        &format!("{ctrl}/check"),
        &format!("{ctrl}/resolve"),
    )
    .await;
    // With free downloads the plugin is asked: it may load as a guest.
    let mut settings = e.settings();
    settings.disable_free_downloads = true;
    e.update_settings(settings).await.unwrap();
    let own = add_account(&e, "h", "me").await;
    set_account_state(&e, own, Some(0), now_ms()).await;

    let pkg = e
        .add_links(AddLinks {
            links: "https://h.test/f/1".into(),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    let d = until_error(&e, id).await;
    assert_eq!((d.status.as_str(), d.attempts), (status::QUEUED, 0));
    assert!(d.retry_at.is_some_and(|t| t > now_ms() + 60_000));
    assert!(
        d.error
            .as_deref()
            .is_some_and(|err| err.contains("server_download_noTraffic")),
        "{:?}",
        d.error
    );
    assert_eq!(resolves.load(Ordering::SeqCst), 0);
    assert!(seen.lock().unwrap().is_empty());
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_exhausted_account_is_retried_and_refreshed() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let (ctrl, checks, resolves) = counter_server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = setup_with_counter(
        dir.path(),
        &base,
        "",
        "return { valid: true, premium: true, trafficLeft: 999 };",
        &format!("{ctrl}/check"),
        &format!("{ctrl}/resolve"),
    )
    .await;
    let own = add_account(&e, "h", "me").await;
    let stale = now_ms() - TRAFFIC_REFRESH_MS - 60_000;
    set_account_state(&e, own, Some(0), stale).await;
    checks.store(0, Ordering::SeqCst);

    download(&e, "https://h.test/f/1", status::FINISHED).await;
    assert_eq!(*seen.lock().unwrap(), ["h-account"]);
    assert_eq!(resolves.load(Ordering::SeqCst), 1);
    let refreshed = wait_for_check_after(&e, own, stale).await;
    assert_eq!(refreshed.traffic_left, Some(999));
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn account_error_rechecks_traffic_to_zero_and_falls_back_to_multihoster() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let (ctrl, checks, _) = counter_server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = setup_with_counter(
        dir.path(),
        &base,
        r#"if (ctx.account.get()) { const e = new Error("daily limit reached"); e.haulKind = "account"; throw e; }"#,
        "return { valid: true, premium: true, trafficLeft: 0 };",
        &format!("{ctrl}/check"),
        &format!("{ctrl}/resolve"),
    )
    .await;
    let own = add_account(&e, "h", "me").await;
    add_account(&e, "mh", "multi").await;
    set_account_state(&e, own, Some(1000), now_ms()).await;
    checks.store(0, Ordering::SeqCst);

    download(&e, "https://h.test/f/1", status::FINISHED).await;
    assert_eq!(*seen.lock().unwrap(), ["mh"]);
    let updated = db::get_account(&e.db, own).await.unwrap().unwrap();
    assert_eq!(updated.traffic_left, Some(0));
    assert_eq!(checks.load(Ordering::SeqCst), 1);
    e.shutdown().await;
}
