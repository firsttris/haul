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
    let req = Request::builder()
        .method(Method::POST)
        .uri("/export")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "password": password }).to_string()))
        .unwrap();
    let resp = r.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

async fn add_account(app: &App, user: &str, enabled: bool, status: &str) {
    let secret = app.engine.secrets.encrypt("hunter2").unwrap();
    sqlx::query("INSERT INTO accounts(plugin_id, user, secret, enabled, status, created_at) VALUES('t', ?, ?, ?, ?, 0)")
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
