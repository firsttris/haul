//! How long a login lasts.

use axum::http::{header, HeaderMap, Method, StatusCode};

use super::tests::{app_with, send};
use crate::crypto::sha256_hex;
use crate::util::now_ms;

const DAY: i64 = 86_400_000;

/// Who opens Haul every few weeks is not asked for the password again and again.
#[tokio::test]
async fn a_session_in_use_does_not_end() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_with(dir.path(), None, None).await;
    let (r, db) = (crate::api::router(app.clone()), app.engine.db.clone());
    for (session, days) in [("new", 20), ("old", 10), ("ended", -1)] {
        sqlx::query("INSERT INTO sessions(token_hash, expires_at) VALUES(?, ?)")
            .bind(sha256_hex(session))
            .bind(now_ms() + days * DAY)
            .execute(&db)
            .await
            .unwrap();
    }
    let ask = async |session: &str| {
        let cookie = format!("haul_session={session}").parse().unwrap();
        let headers = HeaderMap::from_iter([(header::COOKIE, cookie)]);
        let (status, answer) = send(&r, Method::GET, "/packages", None, headers).await;
        let cookie = answer.get(header::SET_COOKIE);
        (status, cookie.map(|c| c.to_str().unwrap().to_string()))
    };
    let days_left = async |session: &str| {
        let end: i64 = sqlx::query_scalar("SELECT expires_at FROM sessions WHERE token_hash = ?")
            .bind(sha256_hex(session))
            .fetch_one(&db)
            .await
            .unwrap();
        (end - now_ms() + DAY / 2) / DAY
    };

    let (status, cookie) = ask("old").await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("the browser would forget the session");
    assert!(cookie.starts_with("haul_session=old;"), "{cookie}");
    assert!(cookie.contains("HttpOnly") && cookie.contains("Max-Age=2592000"));
    assert_eq!(days_left("old").await, 30);

    // Not with every request
    assert_eq!(ask("new").await, (StatusCode::OK, None));
    assert_eq!(days_left("new").await, 20);
    assert_eq!(ask("ended").await, (StatusCode::UNAUTHORIZED, None));
    app.engine.shutdown().await;
}
