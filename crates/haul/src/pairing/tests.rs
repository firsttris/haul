use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt;

use super::{CODE_MS, MAX_CODES};
use crate::api::App;
use crate::auth::tests::app_from;
use crate::crypto::sha256_hex;
use crate::util::now_ms;

type Header = (header::HeaderName, String);

fn person() -> Header {
    (header::COOKIE, "haul_session=person".into())
}

fn bearer(token: &str) -> Header {
    (header::AUTHORIZATION, format!("Bearer {token}"))
}

async fn haul(dir: &std::path::Path) -> (Router, Arc<App>) {
    haul_with(dir, |_| {}).await
}

async fn haul_with(
    dir: &std::path::Path,
    change: impl FnOnce(&mut crate::config::Config),
) -> (Router, Arc<App>) {
    let app = app_from(dir, change).await;
    sqlx::query("INSERT INTO sessions(token_hash, expires_at) VALUES(?, ?)")
        .bind(sha256_hex("person"))
        .bind(now_ms() + 86_400_000)
        .execute(&app.engine.db)
        .await
        .unwrap();
    (crate::api::router(app.clone()), app)
}

async fn call(r: &Router, method: Method, uri: &str, who: &[Header], body: Value) -> (u16, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json");
    for (name, value) in who {
        req = req.header(name, value);
    }
    let req = req.body(Body::from(body.to_string())).unwrap();
    let resp = r.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

async fn ask(r: &Router, who: &[Header]) -> (u16, Value) {
    let body = json!({ "name": "Browser extension" });
    call(r, Method::POST, "/extension/codes", who, body).await
}

async fn code(r: &Router) -> String {
    let (status, answer) = ask(r, &[person()]).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["expiresIn"], CODE_MS / 1000);
    answer["code"].as_str().unwrap().to_string()
}

async fn redeem(r: &Router, code: &str, browser: &str) -> (u16, Value) {
    let body = json!({ "browser": browser });
    call(r, Method::POST, "/extension/connect", &[bearer(code)], body).await
}

async fn works(r: &Router, token: &str) -> bool {
    let (status, _) = call(r, Method::GET, "/packages", &[bearer(token)], Value::Null).await;
    status == StatusCode::OK.as_u16()
}

#[tokio::test]
async fn a_code_becomes_a_token_of_its_own_once() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = haul(dir.path()).await;
    let first = code(&r).await;
    // The code is no token.
    assert!(!works(&r, &first).await);
    let (status, answer) = redeem(&r, &first, "Brave, Linux").await;
    assert_eq!(status, 200, "{answer}");
    let token = answer["token"].as_str().unwrap().to_string();
    assert!(works(&r, &token).await);

    let (status, _) = redeem(&r, &first, "Brave, Linux").await;
    assert_eq!(status, 403);

    // A second browser of the same kind: its own token, the first one stays.
    let (_, second) = redeem(&r, &code(&r).await, "Brave, Linux").await;
    let second = second["token"].as_str().unwrap().to_string();
    assert!(works(&r, &token).await && works(&r, &second).await);

    let (_, list) = call(&r, Method::GET, "/tokens", &[person()], Value::Null).await;
    let names: Vec<_> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        names,
        [
            "Browser extension, Brave, Linux",
            "Browser extension, Brave, Linux 2"
        ]
    );
    // Removed in the list like any other.
    let uri = format!("/tokens/{}", list[0]["id"]);
    let (status, _) = call(&r, Method::DELETE, &uri, &[person()], Value::Null).await;
    assert_eq!(status, 204);
    assert!(!works(&r, &token).await && works(&r, &second).await);
    app.engine.shutdown().await;
}

#[tokio::test]
async fn connecting_leaves_the_token_made_by_hand_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = haul(dir.path()).await;
    crate::db::set_setting(&app.engine.db, "auth.api_token", &sha256_hex("by-hand"))
        .await
        .unwrap();
    let (status, _) = redeem(&r, &code(&r).await, "Firefox, Windows").await;
    assert_eq!(status, 200);
    assert!(works(&r, "by-hand").await);
    app.engine.shutdown().await;
}

#[tokio::test]
async fn only_the_logged_in_user_gets_a_code() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = haul(dir.path()).await;
    let token = json!({ "name": "Quasarr" });
    let (_, made) = call(&r, Method::POST, "/tokens", &[person()], token).await;
    let program = bearer(made["token"].as_str().unwrap());
    assert_eq!(ask(&r, &[]).await.0, 401);
    // A stolen token must not make itself a second one.
    assert_eq!(ask(&r, &[program]).await.0, 403);
    // A form or a `text/plain` post of another page is no JSON.
    let req = Request::post("/extension/codes")
        .header(person().0, person().1)
        .header(header::CONTENT_TYPE, "text/plain")
        .body(Body::from(r#"{"name":"x"}"#))
        .unwrap();
    let resp = r.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    for name in ["", "  ", &"x".repeat(41)] {
        let body = json!({ "name": name });
        let (status, _) = call(&r, Method::POST, "/extension/codes", &[person()], body).await;
        assert_eq!(status, 400, "{name}");
    }
    app.engine.shutdown().await;
}

#[tokio::test]
async fn a_code_expires_and_is_kept_as_a_hash() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = haul(dir.path()).await;
    let old = app.pairing.issue("x".into(), None, now_ms() - CODE_MS - 1);
    assert_eq!(redeem(&r, &old, "Chrome").await.0, 403);
    let fresh = code(&r).await;
    let kept: Vec<String> = {
        let pending = app.pairing.pending.lock().unwrap();
        pending.iter().map(|p| p.hash.clone()).collect()
    };
    assert!(kept.contains(&sha256_hex(&fresh)) && !kept.contains(&fresh));
    app.engine.shutdown().await;
}

#[tokio::test]
async fn a_code_ends_with_the_session_that_asked() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = haul(dir.path()).await;
    let code = code(&r).await;
    let (status, _) = call(&r, Method::POST, "/auth/logout", &[person()], Value::Null).await;
    assert_eq!(status, 204);
    assert_eq!(redeem(&r, &code, "Chrome").await.0, 403);
    app.engine.shutdown().await;
}

#[tokio::test]
async fn only_so_many_codes_wait_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = haul(dir.path()).await;
    let first = code(&r).await;
    for _ in 0..MAX_CODES {
        code(&r).await;
    }
    assert_eq!(app.pairing.pending.lock().unwrap().len(), MAX_CODES);
    assert_eq!(redeem(&r, &first, "x").await.0, 403);
    app.engine.shutdown().await;
}

#[tokio::test]
async fn the_name_of_the_browser_is_cleaned() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = haul(dir.path()).await;
    redeem(&r, &code(&r).await, "  \n ").await;
    redeem(&r, &code(&r).await, &format!("a\u{0}{}", "b".repeat(200))).await;
    let (_, list) = call(&r, Method::GET, "/tokens", &[person()], Value::Null).await;
    assert_eq!(
        list[0]["name"],
        format!("Browser extension, a{}", "b".repeat(49))
    );
    assert_eq!(list[1]["name"], "Browser extension, Browser");
    app.engine.shutdown().await;
}

/// Forward auth: the code is asked for with the proxy's login, from Haul's own page only, and
/// exchanged past the proxy's single sign-on with the `Bearer` header alone.
#[tokio::test]
async fn works_with_the_login_of_a_reverse_proxy() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = haul_with(dir.path(), |cfg| {
        cfg.forward_auth =
            crate::auth::ForwardAuth::parse(Some("x-auth-user"), Some("127.0.0.1")).unwrap();
    })
    .await;
    // The requests arrive from the proxy's address.
    let r = r.layer(axum::middleware::from_fn(
        |mut req: axum::extract::Request, next: axum::middleware::Next| async move {
            let peer: std::net::SocketAddr = "127.0.0.1:5".parse().unwrap();
            req.extensions_mut()
                .insert(axum::extract::ConnectInfo(peer));
            next.run(req).await
        },
    ));
    let user = (header::HeaderName::from_static("x-auth-user"), "me".into());
    let other = (
        header::HeaderName::from_static("sec-fetch-site"),
        "cross-site".into(),
    );
    assert_eq!(ask(&r, &[user.clone(), other]).await.0, 403);
    let (status, answer) = ask(&r, &[user]).await;
    assert_eq!(status, 200, "{answer}");
    let (status, answer) = redeem(&r, answer["code"].as_str().unwrap(), "Edge").await;
    assert_eq!(status, 200, "{answer}");
    assert!(works(&r, answer["token"].as_str().unwrap()).await);
    // A removed token does not go on through the proxy's login, which the browser holds too.
    let removed = bearer(&crate::crypto::random_token());
    let user = (header::HeaderName::from_static("x-auth-user"), "me".into());
    let (status, _) = call(&r, Method::GET, "/packages", &[removed, user], Value::Null).await;
    assert_eq!(status, 401);
    app.engine.shutdown().await;
}

/// A stranger on the network, without a login, sends wrong codes all the time.
#[tokio::test]
async fn a_stranger_cannot_stop_the_user_from_connecting() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = haul(dir.path()).await;
    for _ in 0..50 {
        assert_eq!(redeem(&r, "guess", "x").await.0, 403);
    }
    let (status, answer) = redeem(&r, &code(&r).await, "Chrome").await;
    assert_eq!(status, 200, "{answer}");
    app.engine.shutdown().await;
}
