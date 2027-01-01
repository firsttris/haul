//! An API token can be taken back: what it did must not go on after that.

use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, BodyDataStream};
use axum::http::{Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use tokio_stream::StreamExt;
use tower::ServiceExt;

use super::tests::app_with;
use crate::api::App;
use crate::crypto::sha256_hex;
use crate::util::now_ms;

const PERSON: (&str, &str) = ("cookie", "haul_session=person");
const PROGRAM: (&str, &str) = ("authorization", "Bearer program");

async fn haul(dir: &std::path::Path, desktop: Option<&str>) -> (Router, Arc<App>) {
    let app = app_with(dir, None, desktop).await;
    let db = &app.engine.db;
    crate::db::set_setting(db, "auth.api_token", &sha256_hex("program"))
        .await
        .unwrap();
    for session in ["person", "other"] {
        sqlx::query("INSERT INTO sessions(token_hash, expires_at) VALUES(?, ?)")
            .bind(sha256_hex(session))
            .bind(now_ms() + 30 * 86_400_000)
            .execute(db)
            .await
            .unwrap();
    }
    (crate::api::router(app.clone()), app)
}

async fn call(r: &Router, who: (&str, &str), what: &str, body: &Value) -> axum::response::Response {
    let (method, uri) = what.split_once(' ').unwrap();
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(who.0, who.1);
    let req = req.header("content-type", "application/json");
    let body = Body::from(body.to_string());
    r.clone().oneshot(req.body(body).unwrap()).await.unwrap()
}

/// Where downloads, messages and captchas go stays as the person set it.
#[tokio::test]
async fn a_token_does_not_change_where_things_go() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = haul(dir.path(), None).await;
    let proxy = json!({ "name": "vpn", "url": "http://127.0.0.1:1" });
    let ntfy = json!({ "service": "ntfy", "address": "https://ntfy.sh/haul", "kinds": ["failed"], "lang": "en" });
    let solver = json!({ "provider": "custom", "address": "http://solver:1", "kinds": ["image"], "key": "k" });
    let set = [
        ("POST /proxies", &proxy),
        ("PUT /settings", &json!({ "defaultProxy": 1 })),
        ("PATCH /proxies/1", &proxy),
        ("PUT /settings/notifications", &ntfy),
        ("PUT /settings/captcha-solver", &solver),
    ];
    for (what, body) in set {
        let status = call(&r, PERSON, what, body).await.status();
        assert!(status.is_success(), "{what}: {status}");
    }

    let other = json!({ "name": "other", "url": "http://127.0.0.1:2" });
    let refused = [
        ("POST /proxies", &other),
        ("PATCH /proxies/1", &other),
        ("DELETE /proxies/1", &Value::Null),
        ("PUT /settings", &json!({ "defaultProxy": null })),
        ("PUT /settings/notifications", &json!({ "service": "" })),
        ("PUT /settings/captcha-solver", &json!({ "provider": "" })),
    ];
    for (what, body) in refused {
        let status = call(&r, PROGRAM, what, body).await.status();
        assert_eq!(status, StatusCode::FORBIDDEN, "{what}");
    }

    // The other settings, also sent back whole, and what the browser extension reads
    let mut all = serde_json::to_value(app.engine.settings()).unwrap();
    all["maxParallel"] = json!(7);
    for (what, body) in [
        ("PUT /settings", &all),
        ("PUT /settings", &json!({ "maxRetries": 9 })),
        ("GET /proxies", &Value::Null),
    ] {
        assert_eq!(call(&r, PROGRAM, what, body).await.status(), 200, "{what}");
    }
    let now = app.engine.settings();
    let kept = (now.default_proxy, now.max_parallel, now.max_retries);
    assert_eq!(kept, (Some(1), 7, 9));
    app.engine.shutdown().await;
}

/// External IP probing is off by default and only a person may enable it or change its family.
#[tokio::test]
async fn a_token_does_not_change_ip_check_settings() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = haul(dir.path(), None).await;

    let got = call(&r, PERSON, "GET /settings", &Value::Null).await;
    assert_eq!(got.status(), StatusCode::OK);
    let body = axum::body::to_bytes(got.into_body(), 16_384).await.unwrap();
    let view: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(view["restartOnIpChange"], json!(false));
    assert_eq!(view["ipChangeFamily"], json!("ipv4"));

    let enable = json!({ "restartOnIpChange": true, "ipChangeFamily": "both" });
    assert_eq!(
        call(&r, PERSON, "PUT /settings", &enable).await.status(),
        StatusCode::OK
    );
    let now = app.engine.settings();
    assert!(now.restart_on_ip_change);
    assert_eq!(now.ip_change_family, crate::db::IpCheckFamily::Both);

    for refused in [
        json!({ "restartOnIpChange": false }),
        json!({ "ipChangeFamily": "ipv6" }),
    ] {
        assert_eq!(
            call(&r, PROGRAM, "PUT /settings", &refused).await.status(),
            StatusCode::FORBIDDEN,
            "{refused}"
        );
    }

    let allowed = json!({
        "restartOnIpChange": true,
        "ipChangeFamily": "both",
        "maxParallel": 5,
    });
    assert_eq!(
        call(&r, PROGRAM, "PUT /settings", &allowed).await.status(),
        StatusCode::OK
    );
    let after = app.engine.settings();
    assert!(after.restart_on_ip_change);
    assert_eq!(after.ip_change_family, crate::db::IpCheckFamily::Both);
    assert_eq!(after.max_parallel, 5);
    app.engine.shutdown().await;
}

/// The files of every later download would go there, such as into the autostart folder.
#[tokio::test]
async fn a_token_does_not_move_the_download_folder() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = haul(dir.path(), Some("window")).await;
    let before = app.engine.done_dir();
    let body = json!({ "path": dir.path().join("elsewhere") });
    let answer = call(&r, PROGRAM, "PUT /desktop/download-folder", &body).await;
    assert_eq!(answer.status(), StatusCode::FORBIDDEN);
    assert_eq!(app.engine.done_dir(), before);
    app.engine.shutdown().await;
}

async fn events(r: &Router, who: (&str, &str)) -> BodyDataStream {
    let answer = call(r, who, "GET /events", &Value::Null).await;
    assert_eq!(answer.status(), 200);
    answer.into_body().into_data_stream()
}

/// Whether the events end soon, whatever still comes before that.
async fn end(events: &mut BodyDataStream) -> bool {
    let rest = async { while events.next().await.is_some() {} };
    let wait = Duration::from_millis(500);
    tokio::time::timeout(wait, rest).await.is_ok()
}

#[tokio::test]
async fn the_live_events_end_with_their_login() {
    let dir = tempfile::tempdir().unwrap();
    let (r, app) = haul(dir.path(), None).await;
    let made = call(&r, PERSON, "POST /tokens", &json!({ "name": "Script" })).await;
    let made = axum::body::to_bytes(made.into_body(), 4096).await.unwrap();
    let made: Value = serde_json::from_slice(&made).unwrap();
    let script = format!("Bearer {}", made["token"].as_str().unwrap());

    let mut person = events(&r, PERSON).await;
    let mut other = events(&r, ("cookie", "haul_session=other")).await;
    let mut program = events(&r, PROGRAM).await;
    let mut script = events(&r, ("authorization", &script)).await;

    let remove = format!("DELETE /tokens/{}", made["id"]);
    call(&r, PERSON, &remove, &Value::Null).await;
    assert!(end(&mut script).await, "the token is gone");
    assert!(!end(&mut program).await, "another token");

    call(&r, PERSON, "POST /settings/api-token", &Value::Null).await;
    assert!(end(&mut program).await, "the token was replaced");

    let other_person = ("cookie", "haul_session=other");
    call(&r, other_person, "POST /auth/logout", &Value::Null).await;
    assert!(end(&mut other).await, "logged out");
    assert!(!end(&mut person).await, "another session");
    app.engine.shutdown().await;
}
