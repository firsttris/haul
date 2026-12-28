//! The desktop mode: only 127.0.0.1, no login only in the desktop mode, a second start.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use tower::ServiceExt;

use super::instance::{self, Running};
use super::{on_loopback, parse_args, Args};
use crate::api::App;
use crate::config::{Config, Defaults};
use crate::engine::Engine;
use crate::events::Events;
use crate::plugins::PluginManager;

async fn router(dir: &std::path::Path, desktop_token: Option<&str>) -> Router {
    Router::new().nest("/api", crate::api::router(app(dir, desktop_token).await))
}

async fn app(dir: &std::path::Path, desktop_token: Option<&str>) -> Arc<App> {
    let defaults = Defaults {
        config_dir: dir.join("config"),
        tmp_dir: dir.join("tmp"),
        done_dir: dir.join("done"),
        listen: "127.0.0.1:0".parse().unwrap(),
        app_secret: Some("test".into()),
    };
    let mut cfg = Config::from_env_with(defaults).unwrap();
    cfg.config_dir = dir.join("config");
    cfg.cnl_listen = None;
    cfg.initial_user = None;
    cfg.desktop_token = desktop_token.map(str::to_string);
    std::fs::create_dir_all(&cfg.config_dir).unwrap();
    let db = crate::db::connect(&cfg.db_path()).await.unwrap();
    let plugins = Arc::new(PluginManager::new(vec![], None));
    let events = Events::new();
    let captchas = Arc::new(crate::captcha::Captchas::new(events.clone()));
    let engine = Engine::new(db, cfg, plugins, events).await.unwrap();
    Arc::new(App {
        engine,
        captchas,
        login_limiter: Default::default(),
        setup_code: Default::default(),
        pairing: Default::default(),
    })
}

async fn call(
    r: &Router,
    method: Method,
    uri: &str,
    body: Option<&str>,
    cookie: Option<&str>,
) -> (StatusCode, Option<String>, String) {
    let mut req = Request::builder().method(method).uri(uri);
    if body.is_some() {
        req = req.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(c) = cookie {
        req = req.header(header::COOKIE, c);
    }
    let req = req
        .body(Body::from(body.unwrap_or_default().to_string()))
        .unwrap();
    let resp = r.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let set_cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string());
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        set_cookie,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
}

#[tokio::test]
async fn desktop_window_logs_in_with_the_token_only() {
    let dir = tempfile::tempdir().unwrap();
    let r = router(dir.path(), Some("secret-token")).await;

    let (status, _, body) = call(&r, Method::GET, "/api/auth/state", None, None).await;
    assert_eq!(status, StatusCode::OK);
    let state: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(state["desktop"], true);
    assert_eq!(state["setupRequired"], false, "no login to create");
    assert_eq!(state["loggedIn"], false);

    // Without the window's session every route of the API stays closed
    for uri in [
        "/api/packages",
        "/api/settings",
        "/api/files",
        "/api/cnl/flash",
    ] {
        let (status, _, _) = call(&r, Method::GET, uri, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
    }
    let (status, _, _) = call(
        &r,
        Method::PUT,
        "/api/desktop/autostart",
        Some(r#"{"enabled":true}"#),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // No user to create in the desktop mode
    let (status, _, _) = call(
        &r,
        Method::POST,
        "/api/auth/setup",
        Some(r#"{"user":"eve","password":"password123"}"#),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _, _) = call(&r, Method::POST, "/api/desktop/quit", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, cookie, _) = call(
        &r,
        Method::POST,
        "/api/auth/desktop",
        Some(r#"{"token":"wrong"}"#),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(cookie.is_none());

    let (status, cookie, _) = call(
        &r,
        Method::POST,
        "/api/auth/desktop",
        Some(r#"{"token":"secret-token"}"#),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let cookie = cookie.expect("session cookie");
    let (status, _, _) = call(&r, Method::GET, "/api/packages", None, Some(&cookie)).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, body) = call(&r, Method::GET, "/api/settings", None, Some(&cookie)).await;
    assert_eq!(status, StatusCode::OK);
    let settings: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(settings["autostart"].is_boolean(), "{body}");
}

#[tokio::test]
async fn server_mode_has_no_desktop_login() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), None).await;
    let code = app.setup_code.create();
    let r = Router::new().nest("/api", crate::api::router(app));
    let (_, _, body) = call(&r, Method::GET, "/api/auth/state", None, None).await;
    let state: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(state["desktop"], false);
    assert_eq!(state["setupRequired"], true, "the server asks for a login");
    // Neither an empty nor any token opens a session on a server
    for token in ["", "secret-token"] {
        let (status, cookie, _) = call(
            &r,
            Method::POST,
            "/api/auth/desktop",
            Some(&format!(r#"{{"token":"{token}"}}"#)),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{token:?}");
        assert!(cookie.is_none());
    }
    // The autostart belongs to the desktop
    let (status, cookie, _) = call(
        &r,
        Method::POST,
        "/api/auth/setup",
        Some(&format!(
            r#"{{"user":"ana","password":"password123","code":"{code}"}}"#
        )),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let cookie = cookie.unwrap();
    let (status, _, _) = call(
        &r,
        Method::PUT,
        "/api/desktop/autostart",
        Some(r#"{"enabled":true}"#),
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) = call(&r, Method::POST, "/api/desktop/quit", None, Some(&cookie)).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a server is not quit from the UI"
    );
    let (_, _, body) = call(&r, Method::GET, "/api/settings", None, Some(&cookie)).await;
    let settings: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(settings["autostart"].is_null(), "{body}");
}

#[test]
fn listens_on_loopback_whatever_haul_listen_says() {
    for listen in ["0.0.0.0:9000", "192.168.1.5:9000", "127.0.0.1:9000"] {
        let addr = on_loopback(listen.parse().unwrap());
        assert_eq!(addr.to_string(), "127.0.0.1:9000", "{listen}");
    }
}

#[tokio::test]
async fn takes_the_next_port_when_one_is_taken() {
    // A port taken on 127.0.0.1 (another program), the next one free
    let taken = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = taken.local_addr().unwrap().port();
    let l = instance::bind(port).await.unwrap();
    let addr = l.local_addr().unwrap();
    assert!(addr.ip().is_loopback(), "{addr}");
    assert!(
        addr.port() > port && addr.port() < port + instance::PORT_ATTEMPTS,
        "{addr}"
    );
}

#[tokio::test]
async fn second_start_finds_the_running_instance() {
    let dir = tempfile::tempdir().unwrap();
    let first = instance::lock(dir.path())
        .unwrap()
        .expect("first start gets the lock");
    // flock is per open file: a second open, as a second process makes, does not get it
    assert!(instance::lock(dir.path()).unwrap().is_none());
    let running = Running {
        port: 8081,
        token: "abc".into(),
    };
    running.write(dir.path()).unwrap();
    let found = Running::wait_for(dir.path()).await.unwrap();
    assert_eq!(found, running);
    assert_eq!(found.url(), "http://127.0.0.1:8081/#desktop=abc");
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(dir.path().join("instance.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600, "only the user reads the token");
    // After the first has ended, the next start is the first again
    drop(first);
    assert!(instance::lock(dir.path()).unwrap().is_some());
}

#[test]
fn args() {
    let a = |v: &[&str]| parse_args(&v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>());
    assert_eq!(a(&[]).unwrap(), Args::default());
    assert_eq!(
        a(&["--hidden", "--port", "9000"]).unwrap(),
        Args {
            hidden: true,
            port: Some(9000),
            version: false
        }
    );
    assert_eq!(a(&["--port=9001"]).unwrap().port, Some(9001));
    assert!(a(&["--port"]).is_err());
    assert!(a(&["--nope"]).is_err());
}

/// Autostart (`--hidden`) while Haul runs already (it outlived the last logout, a second
/// session): it starts nothing and opens no window either.
#[tokio::test]
async fn hidden_second_start_opens_no_window() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let _first = instance::lock(&data).unwrap().expect("first start");
    Running {
        port: 8081,
        token: "abc".into(),
    }
    .write(&data)
    .unwrap();
    let marker = dir.path().join("window-opened");
    let browser = dir.path().join("browser.sh");
    std::fs::write(
        &browser,
        format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&browser, std::fs::Permissions::from_mode(0o755)).unwrap();
    let saved: Vec<_> = ["HAUL_CONFIG_DIR", "HAUL_BROWSER"]
        .iter()
        .map(|k| (*k, std::env::var_os(k)))
        .collect();
    std::env::set_var("HAUL_CONFIG_DIR", &data);
    std::env::set_var("HAUL_BROWSER", &browser);
    let result = super::main(&["--hidden".to_string()]).await;
    for (k, v) in saved {
        match v {
            Some(v) => std::env::set_var(k, v),
            None => std::env::remove_var(k),
        }
    }
    result.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(!marker.exists(), "--hidden opened a window");
}
