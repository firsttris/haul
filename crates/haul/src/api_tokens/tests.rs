use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::api::App;
use crate::config::{Config, Defaults};
use crate::engine::Engine;
use crate::events::Events;
use crate::plugins::PluginManager;

/// The session of the web interface; everything else in `call` is an API token.
const PERSON: &str = "person";

/// The API with `extension` as the token of the browser extension and `PERSON` logged in.
async fn api(dir: &std::path::Path) -> (Router, Arc<Engine>) {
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
    cfg.initial_user = None;
    std::fs::create_dir_all(&cfg.config_dir).unwrap();
    let db = crate::db::connect(&cfg.db_path()).await.unwrap();
    let hash = crate::crypto::sha256_hex("extension");
    crate::db::set_setting(&db, "auth.api_token", &hash)
        .await
        .unwrap();
    sqlx::query("INSERT INTO sessions(token_hash, expires_at) VALUES(?, ?)")
        .bind(crate::crypto::sha256_hex(PERSON))
        .bind(i64::MAX)
        .execute(&db)
        .await
        .unwrap();
    let events = Events::new();
    let captchas = Arc::new(crate::captcha::Captchas::new(events.clone()));
    let plugins = Arc::new(PluginManager::new(vec![], None));
    let engine = Engine::new(db, cfg, plugins, events).await.unwrap();
    let app = Arc::new(App {
        engine: engine.clone(),
        captchas,
        login_limiter: Default::default(),
        setup_code: Default::default(),
        pairing: Default::default(),
    });
    (crate::api::router(app), engine)
}

async fn call(r: &Router, who: &str, method: Method, uri: &str, body: Value) -> (u16, Value) {
    let login = match who {
        PERSON => (header::COOKIE, format!("haul_session={who}")),
        token => (header::AUTHORIZATION, format!("Bearer {token}")),
    };
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(login.0, login.1)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = r.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

async fn status(r: &Router, token: &str) -> StatusCode {
    let (status, _) = call(r, token, Method::GET, "/packages", Value::Null).await;
    StatusCode::from_u16(status).unwrap()
}

#[tokio::test]
async fn every_program_has_its_own_token() {
    let dir = tempfile::tempdir().unwrap();
    let (r, engine) = api(dir.path()).await;
    let create = |name: &str| {
        let (r, body) = (r.clone(), json!({ "name": name }));
        async move { call(&r, PERSON, Method::POST, "/tokens", body).await }
    };
    let (code, quasarr) = create(" Quasarr ").await;
    assert_eq!(code, 200, "{quasarr}");
    let (_, script) = create("Script").await;
    let (quasarr_token, script_token) = (
        quasarr["token"].as_str().unwrap(),
        script["token"].as_str().unwrap(),
    );
    for token in ["extension", quasarr_token, script_token] {
        assert_eq!(status(&r, token).await, StatusCode::OK);
    }
    assert_eq!(status(&r, "guess").await, StatusCode::UNAUTHORIZED);

    // Listed by name, with the last use, and without the token or its hash.
    let (_, list) = call(&r, PERSON, Method::GET, "/tokens", Value::Null).await;
    assert_eq!(list[0]["name"], "Quasarr");
    assert!(list[0]["lastUsedAt"].is_i64(), "{list}");
    let hash = crate::crypto::sha256_hex(quasarr_token);
    let text = list.to_string();
    assert!(!text.contains(quasarr_token) && !text.contains(&hash));

    // Removing one, or a new one for the extension, leaves the others alone.
    let uri = format!("/tokens/{}", script["id"]);
    let (code, _) = call(&r, PERSON, Method::DELETE, &uri, Value::Null).await;
    assert_eq!(code, 204);
    assert_eq!(status(&r, script_token).await, StatusCode::UNAUTHORIZED);
    let (code, _) = call(&r, PERSON, Method::DELETE, &uri, Value::Null).await;
    assert_eq!(code, 404);
    let rotate = "/settings/api-token";
    let (code, _) = call(&r, PERSON, Method::POST, rotate, Value::Null).await;
    assert_eq!(code, 200);
    assert_eq!(status(&r, "extension").await, StatusCode::UNAUTHORIZED);
    assert_eq!(status(&r, quasarr_token).await, StatusCode::OK);
    engine.shutdown().await;
}

#[tokio::test]
async fn a_token_needs_a_free_name() {
    let dir = tempfile::tempdir().unwrap();
    let (r, engine) = api(dir.path()).await;
    let long = "x".repeat(101);
    for (name, want) in [
        ("Quasarr", 200),
        ("quasarr", 409),
        ("  ", 400),
        (&long, 400),
    ] {
        let body = json!({ "name": name });
        let (code, answer) = call(&r, PERSON, Method::POST, "/tokens", body).await;
        assert_eq!(code, want, "{name}: {answer}");
    }
    engine.shutdown().await;
}

/// Whoever got hold of a token must not outlive its removal with a second one, nor lock out the
/// other programs.
#[tokio::test]
async fn a_token_makes_and_removes_no_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let (r, engine) = api(dir.path()).await;
    let body = json!({ "name": "Quasarr" });
    let (_, quasarr) = call(&r, PERSON, Method::POST, "/tokens", body).await;
    let token = quasarr["token"].as_str().unwrap();
    let own = format!("/tokens/{}", quasarr["id"]);
    for (method, uri) in [
        (Method::POST, "/tokens"),
        (Method::POST, "/settings/api-token"),
        (Method::DELETE, &own),
    ] {
        let body = json!({ "name": "second" });
        let (code, answer) = call(&r, token, method, uri, body).await;
        assert_eq!(code, 403, "{uri}: {answer}");
    }
    for token in ["extension", token] {
        assert_eq!(status(&r, token).await, StatusCode::OK);
    }
    engine.shutdown().await;
}
