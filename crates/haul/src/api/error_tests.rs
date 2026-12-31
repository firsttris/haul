//! What an error tells the client.

use anyhow::{anyhow, Context};
use axum::body::Body;
use axum::http::Request;
use serde_json::{json, Value};
use tower::ServiceExt;

use super::ApiError;

/// Texts written for the user still reach them, here what to do when an account cannot be
/// decrypted (`POST /accounts/{id}/check`).
#[test]
fn messages_for_the_user_are_kept() {
    let msg = crate::msg!("server_crypto_cannotDecrypt");
    let plain: ApiError = anyhow!(msg.clone()).into();
    assert_eq!(plain.message, msg);
}

/// Everything around them stays in the log.
#[test]
fn internal_details_are_not_sent() {
    let internal = crate::msg!("server_api_internalError");
    let e: ApiError = anyhow!("open /config/haul.db: denied").into();
    assert_eq!(e.message, internal);
    let msg = crate::msg!("server_proxy_gone");
    let e: ApiError = Err::<(), _>(anyhow!(msg.clone()))
        .context("reading /config/haul.db")
        .unwrap_err()
        .into();
    assert_eq!(e.message, msg);
}

/// The API as `main.rs` serves it, for somebody who is logged in.
pub(super) async fn call(
    dir: &std::path::Path,
    requests: &[(&str, &str, &str)],
) -> Vec<(u16, Value)> {
    let app = crate::auth::tests::app_from(dir, |cfg| cfg.initial_user = None).await;
    sqlx::query("INSERT INTO sessions(token_hash, expires_at) VALUES(?, ?)")
        .bind(crate::crypto::sha256_hex("person"))
        .bind(crate::util::now_ms() + 86_400_000 * 30)
        .execute(&app.engine.db)
        .await
        .unwrap();
    let router = axum::Router::new()
        .nest("/api", super::router(app))
        .fallback(crate::ui::serve);
    let mut answers = Vec::new();
    for (method, uri, body) in requests {
        let req = Request::builder()
            .method(*method)
            .uri(format!("/api{uri}"))
            .header("cookie", "haul_session=person")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let resp = router.clone().oneshot(req).await.unwrap();
        let status = resp.status().as_u16();
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        let text = String::from_utf8_lossy(&bytes);
        let answer = serde_json::from_str(&text).unwrap_or_else(|_| text.into());
        answers.push((status, answer));
    }
    answers
}

/// A program cannot render the UI's messages: it gets a code to act on and an English text.
#[tokio::test]
async fn every_error_has_a_code_and_a_text() {
    let dir = tempfile::tempdir().unwrap();
    let requests = [
        ("PATCH", "/packages/99", "{}"),
        ("POST", "/links", r#"{"links":"none"}"#),
        ("GET", "/no-such-route", ""),
        ("POST", "/links", "{"),
        ("POST", "/links", r#"{"links":1}"#),
        ("DELETE", "/packages/abc", ""),
        ("PUT", "/packages", ""),
        ("GET", "/", ""),
    ];
    let answers = call(dir.path(), &requests).await;
    let codes: Vec<_> = answers
        .iter()
        .map(|(status, a)| (*status, a["code"].as_str().unwrap_or("none")))
        .collect();
    let invalid = "server_api_invalidRequest";
    let want = [
        (404, "server_api_notFound"),
        (400, "server_links_noneValid"),
        (404, "server_api_notFound"),
        (400, invalid),
        (422, invalid),
        (400, invalid),
        (405, invalid),
        (404, "server_api_notFound"),
    ];
    assert_eq!(codes, want, "{answers:#?}");
    assert_eq!(answers[0].1["message"], "not found");
    let reason = answers[4].1["message"].as_str().unwrap();
    assert!(reason.contains("links: invalid type"), "{reason}");
    // The UI's own form stays
    let error = answers[0].1["error"].as_str().unwrap();
    assert_eq!(error, crate::msg!("server_api_notFound"));
}

/// Some of the packages may have left the queue; none left is an error.
#[tokio::test]
async fn several_packages_move_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let link = r#"{"links":"http://127.0.0.1:9/a.bin","start":true}"#;
    let requests = [
        ("POST", "/links", link),
        ("POST", "/links", link),
        ("POST", "/links", link),
        ("POST", "/packages/move", r#"{"ids":[3,2,99],"to":"first"}"#),
        ("GET", "/packages?view=queue", ""),
        ("POST", "/packages/move", r#"{"ids":[99],"to":"up"}"#),
        ("POST", "/packages/move", r#"{"ids":[1],"to":"last"}"#),
    ];
    let answers = call(dir.path(), &requests).await;
    assert_eq!(answers[3].0, 204);
    let list = answers[4].1.as_array().unwrap();
    let ids: Vec<_> = list.iter().map(|p| p["id"].as_i64()).collect();
    assert_eq!(ids, [Some(2), Some(3), Some(1)]);
    assert_eq!((answers[5].0, answers[6].0), (404, 422));
}

/// The extension reads `reason`; the rest is as with every other error.
#[tokio::test]
async fn a_refused_captcha_answer_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let requests = [(
        "POST",
        "/captcha/solve",
        r#"{"id":"a","secret":"b","token":"c"}"#,
    )];
    let answers = call(dir.path(), &requests).await;
    let (status, body) = &answers[0];
    assert_eq!(*status, 403);
    assert_eq!(body["reason"], "unknown");
    assert_eq!(body["code"], "server_api_invalidRequest");
    assert_eq!(body["message"].as_str().map(str::is_empty), Some(false));
}

/// Web pages and `haul-cnl` expect the plain text of Click'n'Load.
#[tokio::test]
async fn click_n_load_keeps_its_answers() {
    let dir = tempfile::tempdir().unwrap();
    let app = crate::auth::tests::app_from(dir.path(), |_| {}).await;
    let token = crate::crypto::sha256_hex("program");
    crate::db::set_setting(&app.engine.db, "auth.api_token", &token)
        .await
        .unwrap();
    let req = Request::post("/cnl/flash/add")
        .header("authorization", "Bearer program")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from("urls="))
        .unwrap();
    let resp = super::router(app).oneshot(req).await.unwrap();
    assert_eq!(resp.status(), 400);
    let body = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
    assert_eq!(&body[..], b"failed: no links\r\n");
}

/// The default proxy would be gone, and new packages would go out directly.
#[tokio::test]
async fn settings_left_out_stay_as_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let proxy = r#"{"name":"vpn","url":"http://127.0.0.1:1"}"#;
    let requests = [
        ("POST", "/proxies", proxy),
        ("PUT", "/settings", r#"{"defaultProxy":1,"maxRetries":9}"#),
        ("PUT", "/settings", r#"{"maxParallel":7}"#),
        ("PUT", "/settings", r#"{"maxParallel":"many"}"#),
        ("PUT", "/settings", r#"{"defaultProxy":null}"#),
    ];
    let answers = call(dir.path(), &requests).await;
    let after = &answers[2].1;
    let kept = [
        &after["defaultProxy"],
        &after["maxRetries"],
        &after["maxParallel"],
    ];
    assert_eq!(kept, [&json!(1), &json!(9), &json!(7)], "{answers:#?}");
    assert_eq!(answers[3].0, 422);
    let reason = answers[3].1["message"].as_str().unwrap();
    assert!(reason.contains("maxParallel: invalid type"), "{reason}");
    assert_eq!(answers[4].1["defaultProxy"], Value::Null);
    assert_eq!(answers[4].1["maxParallel"], 7);
}

/// Two programs that each change one setting.
#[tokio::test]
async fn changes_at_the_same_time_all_stay() {
    let dir = tempfile::tempdir().unwrap();
    let app = crate::auth::tests::app_from(dir.path(), |_| {}).await;
    let token = crate::crypto::sha256_hex("program");
    crate::db::set_setting(&app.engine.db, "auth.api_token", &token)
        .await
        .unwrap();
    let router = super::router(app.clone());
    let put = |body: &'static str| {
        let req = Request::put("/settings")
            .header("authorization", "Bearer program")
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap();
        router.clone().oneshot(req)
    };
    let (a, b) = tokio::join!(put(r#"{"maxParallel":7}"#), put(r#"{"maxRetries":9}"#));
    assert_eq!([a.unwrap().status(), b.unwrap().status()], [200, 200]);
    let now = app.engine.settings();
    assert_eq!((now.max_parallel, now.max_retries), (7, 9));
}

/// Without the secret a pending, an ended and an unknown question look the same.
#[tokio::test]
async fn no_oracle_without_the_secret() {
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let app = crate::auth::tests::app_from(dir.path(), |cfg| cfg.initial_user = None).await;
    let router = axum::Router::new().nest("/api", super::router(app.clone()));
    let captchas = app.captchas.clone();
    let _wait = tokio::spawn({
        let c = captchas.clone();
        async move { c.ask_archive_password("a.rar", None, false).await }
    });
    let q = loop {
        if let Some(q) = captchas.list().pop() {
            break q;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    // No session: as the extension and an attacker in the network send it.
    let send = |id: String, secret: String, token: &'static str| {
        let router = router.clone();
        async move {
            let body = json!({ "id": id, "secret": secret, "token": token }).to_string();
            let req = Request::post("/api/captcha/solve")
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap();
            let r = router.oneshot(req).await.unwrap();
            let status = r.status().as_u16();
            let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
            (status, String::from_utf8_lossy(&b).to_string())
        }
    };
    let unknown = send("nosuch".into(), "x".into(), "A").await;
    assert_eq!(unknown.0, 403);
    assert!(unknown.1.contains(r#""reason":"unknown""#));
    assert_eq!(send(q.id.clone(), "x".into(), "A").await, unknown);
    assert_eq!(send(q.id.clone(), "x".into(), "").await, unknown);
    assert!(send(q.id.clone(), q.secret.clone(), "")
        .await
        .1
        .contains(r#""reason":"invalid""#));
    assert_eq!(send(q.id.clone(), q.secret.clone(), "A").await.0, 204);
    assert_eq!(send(q.id.clone(), "x".into(), "A").await, unknown);
    assert_eq!(send(q.id.clone(), String::new(), "A").await, unknown);
    let solved = send(q.id.clone(), q.secret.clone(), "A").await;
    assert_eq!(solved.0, 403);
    assert!(solved.1.contains(r#""reason":"solved""#));
    assert!(!solved.1.contains(&q.secret));
}
