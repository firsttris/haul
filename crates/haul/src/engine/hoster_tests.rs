//! Plugins in the engine: hoster limits, waits, rejected accounts, a real plugin end to end.

use std::sync::atomic::Ordering;

use axum::body::Body;
use axum::http::{header, HeaderMap};
use axum::response::Response;
use axum::routing::get;

use super::engine_tests::{engine_with, wait_for};
use super::*;
use crate::plugins::{ErrorKind, PluginError};
use crate::util::now_ms;

/// With debug logging, a plugin that fails ("direct link not found") leaves the hoster's pages
/// it got in the tmp folder, so one can see what the hoster sent.
#[tokio::test(flavor = "multi_thread")]
async fn failed_plugin_leaves_its_pages_with_debug_logging() {
    // Global, so the plugin runtime's threads see it too (other tests only log more).
    let _ = tracing::subscriber::set_global_default(
        tracing_subscriber::fmt()
            .with_env_filter("haul=debug")
            .with_test_writer()
            .finish(),
    );
    let app = axum::Router::new()
        .route(
            "/f/abc",
            get(|| async { "<html><form id=\"downloadForm\">step one</form></html>" }),
        )
        .route(
            "/f/abc/next",
            axum::routing::post(|| async { "<html>step two, no link</html>" }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hoster = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let code = format!(
        r#"var __plugin = {{ default: {{ id: "pg", version: 1, matches: [/https?:\/\/pg\.test\//],
            async resolve(link, ctx) {{
                await ctx.http.get("{hoster}/f/abc?key=S3cret");
                await ctx.http.post("{hoster}/f/abc/next", "op=download1");
                throw new Error("direct link not found");
            }},
        }}}};"#
    );
    std::fs::write(plugin_dir.join("pg.js"), code).unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let e = engine_with(dir.path(), plugins).await;
    let pkg = e
        .add_links(AddLinks {
            links: "https://pg.test/f/abc".into(),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    let (one, two) = (
        dir.path().join(format!("tmp/{id}.plugin-1.html")),
        dir.path().join(format!("tmp/{id}.plugin-2.html")),
    );
    for _ in 0..200 {
        if two.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let first = std::fs::read_to_string(&one).unwrap();
    assert!(
        first.starts_with(&format!("<!-- GET 200 {hoster}/f/abc -->")),
        "{first}"
    );
    assert!(first.contains("step one"));
    let second = std::fs::read_to_string(&two).unwrap();
    assert!(
        second.starts_with("<!-- POST 200 ") && second.contains("step two"),
        "{second}"
    );
    e.shutdown().await;
}

/// The built Mediafire plugin (skipped if not built) against a local copy of the site:
/// API name check when the link is added, file page with the checkbox captcha, the link
/// base64-encoded on the button, then the real download through the engine.
#[tokio::test(flavor = "multi_thread")]
async fn mediafire_plugin_end_to_end() {
    use base64::Engine as _;
    let bundle = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../plugins/dist/mediafire.js"
    );
    let Ok(code) = std::fs::read_to_string(bundle) else {
        eprintln!("plugins/dist/mediafire.js not built, skipping");
        return;
    };
    let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base = format!("http://127.0.0.1:{port}");
    let scrambled =
        base64::engine::general_purpose::STANDARD.encode(format!("{base}/dl/Film.part1.rar"));
    let size = data.len();
    let body = data.clone();
    let app = axum::Router::new()
        .route(
            "/api/1.5/file/get_info.php",
            get(move |q: axum::extract::Query<HashMap<String, String>>| async move {
                assert_eq!(q.0["quick_key"], "q1w2e3r4t5y6u7i");
                assert_eq!(q.0["response_format"], "json");
                axum::Json(serde_json::json!({"response": {"action": "file/get_info", "result": "Success",
                    "file_info": {"quickkey": "q1w2e3r4t5y6u7i", "filename": "Film.part1.rar",
                        "size": size.to_string(), "privacy": "public", "password_protected": "no"}}}))
            }),
        )
        .route(
            "/file/q1w2e3r4t5y6u7i",
            get(|| async {
                axum::response::Html(
                    r#"<form name="form_captcha" method="post" action="/file/q1w2e3r4t5y6u7i">
                    <input type="hidden" name="security" value="s1"><input type="checkbox" id="customCaptchaCheckbox">
                    <label for="customCaptchaCheckbox">I'm not a robot</label></form>"#,
                )
            })
            .post(move |form: axum::Form<HashMap<String, String>>| async move {
                assert_eq!(form.0["mf_captcha_response"], "1");
                assert_eq!(form.0["security"], "s1");
                axum::response::Html(format!(
                    r#"<a class="input popsok" aria-label="Download file" href="javascript:void(0)" id="downloadButton" data-scrambled-url="{scrambled}">Download</a>"#
                ))
            }),
        )
        .route(
            "/dl/Film.part1.rar",
            get(move |h: HeaderMap| {
                let body = body.clone();
                async move {
                    assert!(h[header::USER_AGENT].to_str().unwrap().starts_with("Mozilla/5.0"));
                    Response::builder()
                        .header(header::CONTENT_TYPE, "application/x-rar-compressed")
                        .header(header::CONTENT_DISPOSITION, "attachment; filename=\"Film.part1.rar\"")
                        .body(Body::from(body))
                        .unwrap()
                }
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let code = code
        .replace("https://www.mediafire.com", &base)
        .replace(r"mediafire\\.com|", &format!(r"127\\.0\\.0\\.1:{port}|"));
    std::fs::write(plugin_dir.join("mediafire.js"), code).unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    assert!(plugins.errors().is_empty(), "{:?}", plugins.errors());
    let e = engine_with(dir.path(), plugins).await;

    let link = format!("{base}/file/q1w2e3r4t5y6u7i/Film.part1.rar/file");
    let pkg = e
        .add_links(AddLinks {
            links: link.clone(),
            start: false,
            ..Default::default()
        })
        .await
        .unwrap();
    // A single file is checked, not crawled.
    let mut d = db::package_downloads(&e.db, pkg).await.unwrap().remove(0);
    for _ in 0..200 {
        if d.online != "unknown" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        d = db::get_download(&e.db, d.id).await.unwrap().unwrap();
    }
    assert_eq!(
        (d.url.as_str(), d.name.as_str(), d.size, d.online.as_str()),
        (link.as_str(), "Film.part1.rar", Some(size as i64), "online"),
        "{:?}",
        d.error
    );
    e.start_package(pkg).await.unwrap();
    let done = wait_for(&e, d.id, status::FINISHED).await;
    let pkg_dir = db::get_package(&e.db, pkg)
        .await
        .unwrap()
        .unwrap()
        .target_dir;
    let written = std::fs::read(dir.path().join("done").join(pkg_dir).join(&done.name)).unwrap();
    assert!(written == data, "file content differs");
    e.shutdown().await;
}

/// A wait the hoster demands (free download limit) schedules the next try exactly then and
/// does not use up an attempt, like JD's ERROR_IP_BLOCKED.
#[tokio::test(flavor = "multi_thread")]
async fn hoster_wait_schedules_the_retry() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("limit.js"),
        r#"var __plugin = { default: { id: "limit", version: 1, matches: [/https?:\/\/limit\.test\//],
            async resolve() { const e = new Error("wait please"); e.haulKind = "temporary"; e.haulWait = 900; throw e; },
        }};"#,
    )
    .unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let e = engine_with(dir.path(), plugins).await;
    let pkg = e
        .add_links(AddLinks {
            links: "https://limit.test/f/1".into(),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    for _ in 0..100 {
        let d = db::get_download(&e.db, id).await.unwrap().unwrap();
        if let Some(retry_at) = d.retry_at {
            let left = retry_at - now_ms();
            assert!((890_000..=900_000).contains(&left), "{left}");
            assert_eq!((d.status.as_str(), d.attempts), (status::QUEUED, 0));
            assert_eq!(d.error.as_deref(), Some("wait please"));
            e.shutdown().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the wait was not recorded");
}

/// An account the hoster rejects during a download is checked again: a bad login is marked
/// invalid and the next try takes another account, a passing limit leaves it in use.
#[tokio::test(flavor = "multi_thread")]
async fn rejected_account_is_checked_and_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("acc.js"),
        r#"var __plugin = { default: { id: "acc", version: 1, accountRequired: true,
            matches: [/https?:\/\/acc\.test\//],
            async resolve(url, ctx) {
                const e = new Error("rejected " + ctx.account.get().user); e.haulKind = "account"; throw e;
            },
            async checkAccount(ctx) { return { valid: ctx.account.get().user === "limited" }; },
        }};"#,
    )
    .unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let e = engine_with(dir.path(), plugins).await;
    for (user, traffic) in [("bad", 2), ("limited", 1)] {
        sqlx::query(
            "INSERT INTO accounts(plugin_id, user, secret, traffic_left, created_at) VALUES('acc', ?, ?, ?, 0)",
        )
        .bind(user)
        .bind(e.secrets.encrypt("pw").unwrap())
        .bind(traffic)
        .execute(&e.db)
        .await
        .unwrap();
    }
    let status_of = |user: &'static str| {
        let e = e.clone();
        async move {
            sqlx::query_scalar::<_, String>("SELECT status FROM accounts WHERE user = ?")
                .bind(user)
                .fetch_one(&e.db)
                .await
                .unwrap()
        }
    };
    let pkg = e
        .add_links(AddLinks {
            links: "https://acc.test/f/1".into(),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    for _ in 0..100 {
        let d = db::get_download(&e.db, id).await.unwrap().unwrap();
        if d.retry_at.is_some() && status_of("bad").await == "invalid" {
            assert_eq!(d.error.as_deref(), Some("rejected bad"));
            assert_eq!(status_of("limited").await, "unchecked");
            let next = e.pick_account("acc", None).await.unwrap().unwrap();
            assert_eq!(next.user, "limited");
            // The other account's rejection is only a limit: the check keeps it.
            e.recheck_rejected_account(
                next.id,
                &PluginError {
                    kind: ErrorKind::Account,
                    message: "limit".into(),
                    wait_secs: None,
                    hoster_wide: false,
                    proxy_down: false,
                },
            )
            .await;
            assert_eq!(status_of("limited").await, "valid");
            e.shutdown().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the rejected account was not marked invalid");
}

/// A hoster account's traffic left is read again once its last check is old.
#[tokio::test(flavor = "multi_thread")]
async fn a_stale_hoster_account_is_checked_again_when_used() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("acc.js"),
        r#"var __plugin = { default: { id: "acc", version: 1, accountRequired: true,
            matches: [/https?:\/\/acc\.test\//], async resolve(url) { return { url }; },
            async checkAccount() { return { valid: true, premium: true, trafficLeft: 0 }; },
        }};"#,
    )
    .unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let e = engine_with(dir.path(), plugins).await;
    sqlx::query(
        "INSERT INTO accounts(plugin_id, user, secret, status, traffic_left, checked_at, created_at)
         VALUES('acc', 'u', ?, 'valid', 647, ?, 0)",
    )
    .bind(e.secrets.encrypt("pw").unwrap())
    .bind(crate::util::now_ms())
    .execute(&e.db)
    .await
    .unwrap();
    let traffic = || async {
        sqlx::query_scalar::<_, i64>("SELECT traffic_left FROM accounts")
            .fetch_one(&e.db)
            .await
            .unwrap()
    };
    // Just checked: left alone.
    e.pick_account("acc", None).await.unwrap().unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(traffic().await, 647);
    sqlx::query("UPDATE accounts SET checked_at = checked_at - 2 * 3600 * 1000")
        .execute(&e.db)
        .await
        .unwrap();
    e.pick_account("acc", None).await.unwrap().unwrap();
    for _ in 0..100 {
        if traffic().await == 0 {
            e.shutdown().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the stale account was not checked again");
}

/// A hoster-wide limit (HosterLimitError) holds every queued download of that hoster
/// without trying each one, like JD's ERROR_IP_BLOCKED; other hosters go on.
#[tokio::test(flavor = "multi_thread")]
async fn hoster_limit_holds_all_its_downloads() {
    // Counts how often the "hoster" is asked.
    let hits = Arc::new(AtomicU64::new(0));
    let counter = hits.clone();
    let app = axum::Router::new().route(
        "/page",
        get(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            async { "limited" }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hoster = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let code = format!(
        r#"var __plugin = {{ default: {{ id: "limit", version: 1, matches: [/https?:\/\/limit\.test\//],
            async resolve(link, ctx) {{
                await ctx.http.get("{hoster}/page");
                const e = new Error("one download at a time"); e.haulKind = "temporary"; e.haulWait = 600; e.haulScope = "hoster";
                throw e;
            }},
        }}}};"#
    );
    std::fs::write(plugin_dir.join("limit.js"), code).unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    assert!(plugins.errors().is_empty(), "{:?}", plugins.errors());
    let e = engine_with(dir.path(), plugins).await;
    let mut s = e.settings();
    s.max_parallel = 1;
    e.update_settings(s).await.unwrap();
    let pkg = e
        .add_links(AddLinks {
            links: "https://limit.test/f/1 https://limit.test/f/2 https://limit.test/f/3".into(),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let ids = e.package_ids(pkg).await.unwrap();
    for _ in 0..100 {
        let all = db::package_downloads(&e.db, pkg).await.unwrap();
        if all.iter().all(|d| d.retry_at.is_some()) {
            for d in &all {
                let left = d.retry_at.unwrap() - now_ms();
                assert!((500_000..=600_000).contains(&left), "{left}");
                assert_eq!((d.status.as_str(), d.attempts), (status::QUEUED, 0));
                assert_eq!(d.error.as_deref(), Some("one download at a time"));
            }
            // Only one download asked the hoster; the others were held back.
            assert_eq!(hits.load(Ordering::SeqCst), 1);
            assert_eq!(all.len(), ids.len());
            e.shutdown().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!(
        "not all downloads of the hoster wait: {:?}",
        db::package_downloads(&e.db, pkg).await.unwrap()
    );
}
