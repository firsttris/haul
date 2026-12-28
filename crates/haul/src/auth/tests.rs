use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::api::App;
use crate::config::{Config, Defaults};
use crate::engine::Engine;
use crate::events::Events;
use crate::plugins::PluginManager;

async fn app(dir: &std::path::Path) -> (Router, Arc<Engine>) {
    let app = app_with(dir, Some(("admin", "initial-password")), None).await;
    let engine = app.engine.clone();
    (crate::api::router(app), engine)
}

pub(super) async fn app_with(
    dir: &std::path::Path,
    user: Option<(&str, &str)>,
    desktop_token: Option<&str>,
) -> Arc<App> {
    app_from(dir, |cfg| {
        cfg.initial_user = user.map(|(name, password)| (name.into(), password.into()));
        cfg.desktop_token = desktop_token.map(str::to_string);
    })
    .await
}

pub(crate) async fn app_from(dir: &std::path::Path, change: impl FnOnce(&mut Config)) -> Arc<App> {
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
    change(&mut cfg);
    std::fs::create_dir_all(&cfg.config_dir).unwrap();
    let db = crate::db::connect(&cfg.db_path()).await.unwrap();
    let events = Events::new();
    let captchas = Arc::new(crate::captcha::Captchas::new(events.clone()));
    let plugins = Arc::new(PluginManager::new(vec![], None));
    let engine = Engine::new(db, cfg, plugins, events).await.unwrap();
    let app = Arc::new(App {
        engine,
        captchas,
        login_limiter: Default::default(),
        setup_code: Default::default(),
        pairing: Default::default(),
    });
    crate::auth::ensure_initial_user(&app).await.unwrap();
    app
}

pub(super) async fn send(
    r: &Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
    extra: HeaderMap,
) -> (StatusCode, HeaderMap) {
    let mut req = Request::builder().method(method).uri(uri);
    for (k, v) in &extra {
        req = req.header(k, v);
    }
    let body = match body {
        Some(v) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let resp = r.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = resp.status();
    (status, resp.headers().clone())
}

fn session_cookie(headers: &HeaderMap) -> String {
    headers
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn login_cookie_is_secure_behind_https_proxy() {
    let dir = tempfile::tempdir().unwrap();
    let (r, engine) = app(dir.path()).await;
    let creds = json!({ "user": "admin", "password": "initial-password" });
    let (status, headers) = send(
        &r,
        Method::POST,
        "/auth/login",
        Some(creds.clone()),
        HeaderMap::new(),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let cookie = headers.get(header::SET_COOKIE).unwrap().to_str().unwrap();
    assert!(!cookie.contains("Secure"));
    let mut https = HeaderMap::new();
    https.insert("x-forwarded-proto", "https".parse().unwrap());
    let (status, headers) = send(&r, Method::POST, "/auth/login", Some(creds), https).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let cookie = headers.get(header::SET_COOKIE).unwrap().to_str().unwrap();
    assert!(cookie.contains("Secure"), "{cookie}");
    engine.shutdown().await;
}

#[tokio::test]
async fn password_change_ends_every_session() {
    let dir = tempfile::tempdir().unwrap();
    let (r, engine) = app(dir.path()).await;
    let mut headers = HeaderMap::new();
    let (status, set) = send(
        &r,
        Method::POST,
        "/auth/login",
        Some(json!({ "user": "admin", "password": "initial-password" })),
        headers.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    headers.insert(header::COOKIE, session_cookie(&set).parse().unwrap());

    let (status, _) = send(&r, Method::GET, "/packages", None, headers.clone()).await;
    assert_eq!(status, StatusCode::OK);

    let change = json!({ "current": "initial-password", "new": "a-longer-password" });
    let (status, _) = send(
        &r,
        Method::POST,
        "/auth/password",
        Some(change),
        headers.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // The cookie that changed the password is dead too.
    let (status, _) = send(&r, Method::GET, "/packages", None, headers).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // And the old password no longer signs in.
    let (status, _) = send(
        &r,
        Method::POST,
        "/auth/login",
        Some(json!({ "user": "admin", "password": "initial-password" })),
        HeaderMap::new(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = send(
        &r,
        Method::POST,
        "/auth/login",
        Some(json!({ "user": "admin", "password": "a-longer-password" })),
        HeaderMap::new(),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    engine.shutdown().await;
}

#[tokio::test]
async fn too_many_wrong_passwords_lock_the_login() {
    let dir = tempfile::tempdir().unwrap();
    let (r, engine) = app(dir.path()).await;
    for _ in 0..5 {
        let (status, _) = send(
            &r,
            Method::POST,
            "/auth/login",
            Some(json!({ "user": "admin", "password": "wrong-password" })),
            HeaderMap::new(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, _) = send(
        &r,
        Method::POST,
        "/auth/login",
        Some(json!({ "user": "admin", "password": "initial-password" })),
        HeaderMap::new(),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    engine.shutdown().await;
}

/// Guesses sent all at once must not slip past the lock while they wait for the hash gate.
#[tokio::test(flavor = "multi_thread")]
async fn parallel_guesses_are_limited_too() {
    let dir = tempfile::tempdir().unwrap();
    let (r, engine) = app(dir.path()).await;
    let wrong = json!({ "user": "admin", "password": "wrong-password" });
    let answers = futures::future::join_all((0..20).map(|_| {
        send(
            &r,
            Method::POST,
            "/auth/login",
            Some(wrong.clone()),
            HeaderMap::new(),
        )
    }))
    .await;
    let checked = answers
        .iter()
        .filter(|(status, _)| *status == StatusCode::UNAUTHORIZED)
        .count();
    // Five lock it; one more may already be hashing next to the fifth.
    assert!(checked <= 6, "{checked} guesses were checked");
    engine.shutdown().await;
}

/// The browser gives up during setup: no user may stay behind without a password, or neither
/// the setup nor the login works any more.
#[tokio::test]
async fn an_aborted_setup_can_be_repeated() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_with(dir.path(), None, None).await;
    let (r, engine) = (crate::api::router(app.clone()), app.engine.clone());
    let code = app.setup_code.current();
    let setup = json!({ "user": "admin", "password": "a-long-password", "code": code });
    {
        let _busy = crate::auth::hashing::HASH_GATE
            .clone()
            .acquire_many_owned(2)
            .await;
        let request = send(
            &r,
            Method::POST,
            "/auth/setup",
            Some(setup.clone()),
            HeaderMap::new(),
        );
        let aborted = tokio::time::timeout(std::time::Duration::from_millis(300), request).await;
        assert!(aborted.is_err(), "setup waits for the hash gate");
    }
    let (status, _) = send(
        &r,
        Method::POST,
        "/auth/setup",
        Some(setup),
        HeaderMap::new(),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    engine.shutdown().await;
}

#[tokio::test]
async fn switched_off_shows_no_new_version() {
    let dir = tempfile::tempdir().unwrap();
    let (r, engine) = app(dir.path()).await;
    let creds = json!({ "user": "admin", "password": "initial-password" });
    let (_, set) = send(
        &r,
        Method::POST,
        "/auth/login",
        Some(creds),
        HeaderMap::new(),
    )
    .await;
    engine.newer.set("999.0.1");
    for (on, want) in [(true, json!("999.0.1")), (false, Value::Null)] {
        let mut s = engine.settings();
        s.check_version = on;
        engine.update_settings(s).await.unwrap();
        let req = Request::get("/settings")
            .header(header::COOKIE, session_cookie(&set))
            .body(Body::empty())
            .unwrap();
        let answer = r.clone().oneshot(req).await.unwrap().into_body();
        let body = axum::body::to_bytes(answer, 1 << 20).await.unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["newVersion"], want, "check on: {on}");
    }
}

/// A program with an API token must not find out the password, nor set one.
#[tokio::test]
async fn an_api_token_does_not_change_the_password() {
    let dir = tempfile::tempdir().unwrap();
    let (r, engine) = app(dir.path()).await;
    let token = crate::crypto::sha256_hex("token");
    crate::db::set_setting(&engine.db, "auth.api_token", &token)
        .await
        .unwrap();
    let bearer = HeaderMap::from_iter([(header::AUTHORIZATION, "Bearer token".parse().unwrap())]);
    for current in ["wrong-password", "initial-password"] {
        let change = json!({ "current": current, "new": "a-longer-password" });
        let to = "/auth/password";
        let (status, _) = send(&r, Method::POST, to, Some(change), bearer.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
}

/// Wrong ones count towards the lock of the login, also for who holds a session.
#[tokio::test]
async fn the_current_password_cannot_be_guessed() {
    let dir = tempfile::tempdir().unwrap();
    let (r, _engine) = app(dir.path()).await;
    let creds = json!({ "user": "admin", "password": "initial-password" });
    let login = send(
        &r,
        Method::POST,
        "/auth/login",
        Some(creds),
        HeaderMap::new(),
    );
    let (_, headers) = login.await;
    let cookie = session_cookie(&headers).parse().unwrap();
    let cookie = HeaderMap::from_iter([(header::COOKIE, cookie)]);
    let mut last = StatusCode::OK;
    for _ in 0..12 {
        let change = json!({ "current": "wrong-password", "new": "a-longer-password" });
        let to = "/auth/password";
        (last, _) = send(&r, Method::POST, to, Some(change), cookie.clone()).await;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
}

/// The Cloudflare solver gets the hosters' cookies; the other settings stay open to programs.
#[tokio::test]
async fn an_api_token_does_not_redirect_the_cloudflare_solver() {
    let dir = tempfile::tempdir().unwrap();
    let (r, engine) = app(dir.path()).await;
    let token = crate::crypto::sha256_hex("token");
    crate::db::set_setting(&engine.db, "auth.api_token", &token)
        .await
        .unwrap();
    let creds = json!({ "user": "admin", "password": "initial-password" });
    let login = send(
        &r,
        Method::POST,
        "/auth/login",
        Some(creds),
        HeaderMap::new(),
    );
    let cookie = session_cookie(&login.await.1).parse().unwrap();
    let person = HeaderMap::from_iter([(header::COOKIE, cookie)]);
    let program = HeaderMap::from_iter([(header::AUTHORIZATION, "Bearer token".parse().unwrap())]);
    let put = async |who: &HeaderMap, address: &str, parallel: u32| {
        let mut settings = serde_json::to_value(engine.settings()).unwrap();
        settings["cloudflareSolver"] = address.into();
        settings["maxParallel"] = parallel.into();
        let sent = send(&r, Method::PUT, "/settings", Some(settings), who.clone());
        sent.await.0
    };
    assert_eq!(put(&person, "http://byparr:8191", 3).await, StatusCode::OK);
    let refused = put(&program, "http://other:8191", 3).await;
    assert_eq!(refused, StatusCode::FORBIDDEN);
    assert_eq!(put(&program, "", 3).await, StatusCode::FORBIDDEN);
    assert_eq!(put(&program, "http://byparr:8191", 7).await, StatusCode::OK);
    let now = engine.settings();
    assert_eq!(now.cloudflare_solver, "http://byparr:8191");
    assert_eq!(now.max_parallel, 7);
}
