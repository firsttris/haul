use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Method, Request};
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::api::App;
use crate::config::{Config, Defaults};
use crate::events::Events;
use crate::plugins::PluginManager;

const PLUGIN: &str = r#"
    var __plugin = { default: { id: "t", name: "T", version: 2, matches: [/https?:\/\/t\.example\/(\w+)/i],
        async resolve(link) { return { url: link }; } } };
"#;

async fn app(dir: &std::path::Path, password: Option<&str>) -> (Router, Arc<App>) {
    app_with(dir, password, |_| ()).await
}

async fn app_with(
    dir: &std::path::Path,
    password: Option<&str>,
    change: impl FnOnce(&mut Config),
) -> (Router, Arc<App>) {
    let mut cfg = Config::from_env_with(Defaults {
        config_dir: dir.join("config"),
        tmp_dir: dir.join("tmp"),
        done_dir: dir.join("done"),
        listen: "127.0.0.1:0".parse().unwrap(),
        app_secret: Some("test".into()),
    })
    .unwrap();
    cfg.config_dir = dir.join("config");
    cfg.cnl_listen = None;
    cfg.initial_user = password.map(|p| ("admin".into(), p.into()));
    change(&mut cfg);
    std::fs::create_dir_all(dir.join("plugins")).unwrap();
    std::fs::create_dir_all(&cfg.config_dir).unwrap();
    std::fs::write(dir.join("plugins/t.js"), PLUGIN).unwrap();
    let db = crate::db::connect(&cfg.db_path()).await.unwrap();
    let hash = crate::crypto::sha256_hex("token");
    crate::db::set_setting(&db, "auth.api_token", &hash)
        .await
        .unwrap();
    let events = Events::new();
    let captchas = Arc::new(crate::captcha::Captchas::new(events.clone()));
    let plugins = Arc::new(PluginManager::new(vec![(dir.join("plugins"), false)], None));
    plugins.reload().await;
    let engine = crate::engine::Engine::new(db, cfg, plugins, events)
        .await
        .unwrap();
    let app = Arc::new(App {
        engine,
        captchas,
        login_limiter: Default::default(),
        setup_code: Default::default(),
    });
    crate::auth::ensure_initial_user(&app).await.unwrap();
    (crate::api::router(app.clone()), app)
}

async fn ask(r: &Router, token: &str, password: &str) -> (u16, String) {
    let resp = send(r, token, password).await;
    let status = resp.status().as_u16();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

async fn send(r: &Router, token: &str, password: &str) -> axum::response::Response {
    let req = Request::builder()
        .method(Method::POST)
        .uri("/export")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "password": password }).to_string()))
        .unwrap();
    r.clone().oneshot(req).await.unwrap()
}

async fn add_account(app: &App, user: &str, enabled: bool, status: &str) {
    let secret = app.engine.secrets.encrypt("hunter2").unwrap();
    insert(app, "t", user, &secret, enabled, status).await;
}

async fn insert(app: &App, plugin: &str, user: &str, secret: &str, enabled: bool, status: &str) {
    sqlx::query("INSERT INTO accounts(plugin_id, user, secret, enabled, status, created_at) VALUES(?, ?, ?, ?, ?, 0)")
        .bind(plugin)
        .bind(user)
        .bind(secret)
        .bind(enabled)
        .bind(status)
        .execute(&app.engine.db)
        .await
        .unwrap();
}

#[tokio::test]
async fn the_export_has_usable_accounts_and_plugin_code() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = app(dir.path(), Some("initial-password")).await;
    add_account(&app, "bob", true, "ok").await;
    add_account(&app, "off", false, "ok").await;
    add_account(&app, "wrong", true, "invalid").await;

    let (status, body) = ask(&r, "token", "initial-password").await;
    assert_eq!(status, 200, "{body}");
    let export: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(export["format"], 1);
    assert_eq!(export["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(export["accounts"][0]["user"], "bob");
    assert_eq!(export["accounts"][0]["secret"], "hunter2");
    assert_eq!(export["accounts"][0]["pluginId"], "t");
    assert_eq!(export["plugins"][0]["id"], "t");
    assert_eq!(export["plugins"][0]["matches"][0]["flags"], "i");
    assert_eq!(export["plugins"][0]["code"], PLUGIN);
    assert!(export["prelude"]
        .as_str()
        .unwrap()
        .contains("__haul_invoke"));
    app.engine.shutdown().await;
}

#[tokio::test]
async fn a_token_without_the_password_gets_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = app(dir.path(), Some("initial-password")).await;
    add_account(&app, "bob", true, "ok").await;
    for password in ["", "guess"] {
        let (status, body) = ask(&r, "token", password).await;
        assert_eq!(status, 403);
        assert!(!body.contains("hunter2"));
    }
    assert_eq!(ask(&r, "other", "initial-password").await.0, 401);
    // Guessing is locked like at the login, and then the right one waits as well.
    for _ in 0..20 {
        ask(&r, "token", "guess").await;
    }
    assert_eq!(ask(&r, "token", "initial-password").await.0, 429);
    app.engine.shutdown().await;
}

#[tokio::test]
async fn without_a_password_there_is_no_export() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = app(dir.path(), None).await;
    let (status, _) = ask(&r, "token", "").await;
    assert_eq!(status, 403);
    app.engine.shutdown().await;
}

/// After a new `APP_SECRET` an account that was not entered again stays on `checking`.
#[tokio::test]
async fn one_unreadable_login_does_not_block_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = app(dir.path(), Some("initial-password")).await;
    add_account(&app, "bob", true, "ok").await;
    insert(&app, "t", "old", "not decryptable", true, "checking").await;

    let (status, body) = ask(&r, "token", "initial-password").await;
    assert_eq!(status, 200, "{body}");
    let export: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(export["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(export["accounts"][0]["user"], "bob");
    assert_eq!(export["unreadable"].as_array().unwrap().len(), 1);
    assert_eq!(export["unreadable"][0]["user"], "old");
    assert_eq!(export["unreadable"][0]["pluginId"], "t");
    app.engine.shutdown().await;
}

#[tokio::test]
async fn forward_auth_refuses_the_password_from_before() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = app_with(dir.path(), Some("initial-password"), |cfg| {
        cfg.forward_auth =
            crate::auth::ForwardAuth::parse(Some("Remote-User"), Some("172.18.0.10")).unwrap();
    })
    .await;
    add_account(&app, "bob", true, "ok").await;
    let hash = crate::db::get_setting(&app.engine.db, "auth.password").await;
    assert!(hash.unwrap().is_some(), "the old password is still saved");
    let (status, body) = ask(&r, "token", "initial-password").await;
    assert_eq!(status, 403);
    assert!(!body.contains("hunter2"));
    app.engine.shutdown().await;
}

#[tokio::test]
async fn a_login_without_its_plugin_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = app(dir.path(), Some("initial-password")).await;
    let secret = app.engine.secrets.encrypt("hunter2").unwrap();
    insert(&app, "removed", "bob", &secret, true, "ok").await;
    let (status, body) = ask(&r, "token", "initial-password").await;
    assert_eq!(status, 200, "{body}");
    assert!(!body.contains("hunter2"));
    app.engine.shutdown().await;
}

#[tokio::test]
async fn no_paths_of_the_server_in_the_export() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = app(dir.path(), Some("initial-password")).await;
    let (status, body) = ask(&r, "token", "initial-password").await;
    assert_eq!(status, 200, "{body}");
    let export: Value = serde_json::from_str(&body).unwrap();
    assert!(export["plugins"][0]["file"].is_null());
    assert!(!body.contains(dir.path().to_str().unwrap()));
    app.engine.shutdown().await;
}

#[tokio::test]
async fn nobody_on_the_way_keeps_the_export() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = app(dir.path(), Some("initial-password")).await;
    let resp = send(&r, "token", "initial-password").await;
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
    app.engine.shutdown().await;
}

/// Clients outside Haul run the plugins on this prelude and provide its `__host_*` functions.
#[test]
fn a_change_of_the_contract_does_not_go_unnoticed() {
    assert_eq!(
        crate::crypto::sha256_hex(crate::plugins::host::PRELUDE),
        "500bbed78780137d698a31182bb6043e7d31b3c2f1368341fe75ee22257b9eb0",
        "prelude.js changed. Could a client that knows only the old `__host_*` functions still run \
         the plugins? If not, raise FORMAT in export.rs. Then update docs/plugins.md (\"Running \
         plugins outside Haul\") and this hash."
    );
    let docs = include_str!("../../../../docs/plugins.md");
    let names = crate::plugins::host::PRELUDE
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|word| word.starts_with("__host_") && *word != "__host_");
    for name in names {
        assert!(docs.contains(name), "{name} is missing in docs/plugins.md");
    }
}
