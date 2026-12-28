use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request};
use axum::Router;
use serde_json::Value;
use tower::ServiceExt;

use crate::api::App;
use crate::config::{Config, Defaults};
use crate::events::Events;
use crate::plugins::PluginManager;

const PLUGIN: &str = r#"
    var __plugin = { default: { id: "t", name: "T", version: 2, matches: [/https?:\/\/t\.example\/(\w+)/i],
        account: { secretLabel: "API key" }, async checkAccount() { return { valid: true }; },
        async resolve(link) { return { url: link }; } } };
"#;

async fn app(dir: &std::path::Path) -> (Router, Arc<App>) {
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
        pairing: Default::default(),
    });
    (crate::api::router(app.clone()), app)
}

async fn ask(r: &Router, token: &str) -> (u16, String) {
    let req = Request::builder()
        .uri("/plugins/export")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let resp = r.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test]
async fn the_export_has_what_a_client_needs_to_run_the_plugins() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = app(dir.path()).await;
    let (status, body) = ask(&r, "token").await;
    assert_eq!(status, 200, "{body}");
    let export: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(export["format"], 1);
    assert!(!export["userAgent"].as_str().unwrap().is_empty());
    let plugin = &export["plugins"][0];
    assert_eq!(plugin["id"], "t");
    assert_eq!(plugin["matches"][0]["flags"], "i");
    assert_eq!(plugin["account"]["secretLabel"], "API key");
    assert_eq!(plugin["hasCheckAccount"], true);
    assert_eq!(plugin["code"], PLUGIN);
    assert!(export["prelude"]
        .as_str()
        .unwrap()
        .contains("__haul_invoke"));
    app.engine.shutdown().await;
}

#[tokio::test]
async fn no_accounts_and_no_paths_of_the_server_in_the_export() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = app(dir.path()).await;
    let secret = app.engine.secrets.encrypt("hunter2").unwrap();
    sqlx::query("INSERT INTO accounts(plugin_id, user, secret, enabled, status, created_at) VALUES('t', 'bob', ?, 1, 'valid', 0)")
        .bind(&secret)
        .execute(&app.engine.db)
        .await
        .unwrap();
    let (status, body) = ask(&r, "token").await;
    assert_eq!(status, 200, "{body}");
    for hidden in ["bob", "hunter2", &secret, dir.path().to_str().unwrap()] {
        assert!(!body.contains(hidden), "{hidden}");
    }
    app.engine.shutdown().await;
}

#[tokio::test]
async fn without_a_login_there_is_no_export() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = app(dir.path()).await;
    assert_eq!(ask(&r, "other").await.0, 401);
    app.engine.shutdown().await;
}

/// Clients outside Haul run the plugins on this prelude and provide its `__host_*` functions.
#[test]
fn a_change_of_the_contract_does_not_go_unnoticed() {
    assert_eq!(
        crate::crypto::sha256_hex(crate::plugins::host::PRELUDE),
        "ee20184d28621119557c5eb9e103c24c1f4bdff09a8fe26e6c9e3daeb8b14cf7",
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

/// A client chooses and calls the plugins by these fields.
#[tokio::test]
async fn the_export_describes_the_plugin_as_it_is() {
    const FULL: &str = r#"var __plugin = { default: { id: "a", name: "A", version: "1.2",
        matches: [], domains: ["a.example"], accountRequired: true, serial: true,
        crawlWithAccount: true, multihoster: true,
        folders: [/a\/dir/], async check() {}, async checkMany() {}, async crawl() {}, async resolve() {} } };"#;
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = app(dir.path()).await;
    std::fs::write(dir.path().join("plugins/a.js"), FULL).unwrap();
    app.engine.plugins.reload().await;
    let (_, body) = ask(&r, "token").await;
    let export: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(export["userAgent"], crate::plugins::USER_AGENT);
    let (full, plain) = (&export["plugins"][0], &export["plugins"][1]);
    assert_eq!(full["name"], "A");
    assert_eq!(full["version"], "1.2");
    assert_eq!(full["domains"], serde_json::json!(["a.example"]));
    for flag in [
        "accountRequired",
        "serial",
        "crawlWithAccount",
        "multihoster",
        "hasCheck",
        "hasCheckMany",
        "hasCrawl",
    ] {
        assert_eq!(full[flag], true, "{flag}");
        assert_eq!(plain[flag], false, "{flag}");
    }
    assert_eq!(full["folders"][0]["source"], "a\\/dir");
    assert_eq!(plain["folders"], serde_json::json!([]));
    app.engine.shutdown().await;
}
