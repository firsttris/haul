use std::sync::Arc;

use axum::http::{HeaderMap, Method, StatusCode};
use serde_json::json;

use super::super::tests::{app_with, send};
use super::{notice, SetupCode};
use crate::api::App;

const PASSWORD: &str = "a-long-password";

async fn setup(app: &Arc<App>, code: Option<&str>) -> StatusCode {
    let mut body = json!({ "user": "admin", "password": PASSWORD });
    if let Some(code) = code {
        body["code"] = json!(code);
    }
    let router = crate::api::router(app.clone());
    send(
        &router,
        Method::POST,
        "/auth/setup",
        Some(body),
        HeaderMap::new(),
    )
    .await
    .0
}

async fn users(app: &App) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM settings WHERE key = 'auth.user'")
        .fetch_one(&app.engine.db)
        .await
        .unwrap()
}

#[tokio::test]
async fn the_first_visitor_needs_the_code() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_with(dir.path(), None, None).await;
    let code = app.setup_code.current().expect("a code without a user");
    for wrong in [None, Some(""), Some("AAAA-AAAA-AAAA")] {
        assert_eq!(setup(&app, wrong).await, StatusCode::FORBIDDEN, "{wrong:?}");
    }
    assert_eq!(users(&app).await, 0);

    // Typed by hand: small letters and spaces are fine
    let typed = format!(" {} ", code.to_lowercase().replace('-', " "));
    assert_eq!(setup(&app, Some(&typed)).await, StatusCode::NO_CONTENT);
    assert_eq!(app.setup_code.current(), None, "only for one user");
    assert_eq!(setup(&app, Some(&code)).await, StatusCode::CONFLICT);
    app.engine.shutdown().await;
}

#[tokio::test]
async fn guessing_the_code_is_locked() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_with(dir.path(), None, None).await;
    for _ in 0..5 {
        assert_eq!(setup(&app, Some("guess")).await, StatusCode::FORBIDDEN);
    }
    let code = app.setup_code.current().unwrap();
    assert_eq!(
        setup(&app, Some(&code)).await,
        StatusCode::TOO_MANY_REQUESTS
    );
    app.engine.shutdown().await;
}

/// Codes sent all at once must not slip past the lock while they wait for the database.
#[tokio::test(flavor = "multi_thread")]
async fn parallel_guesses_of_the_code_are_limited_too() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_with(dir.path(), None, None).await;
    let guesses = (0..20).map(|_| setup(&app, Some("guess")));
    let answers = futures::future::join_all(guesses).await;
    let checked = answers
        .iter()
        .filter(|status| **status == StatusCode::FORBIDDEN)
        .count();
    assert_eq!(checked, 5, "guesses that were checked");
    app.engine.shutdown().await;
}

#[tokio::test]
async fn no_code_with_a_user_or_on_the_desktop() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_with(dir.path(), Some(("admin", PASSWORD)), None).await;
    assert_eq!(app.setup_code.current(), None, "HAUL_USER made the user");
    app.engine.shutdown().await;
    // The next start, without HAUL_USER: the user is in the database
    let app = app_with(dir.path(), None, None).await;
    assert_eq!(app.setup_code.current(), None);
    app.engine.shutdown().await;

    let dir = tempfile::tempdir().unwrap();
    let app = app_with(dir.path(), None, Some("token")).await;
    assert_eq!(app.setup_code.current(), None);
    assert_eq!(setup(&app, None).await, StatusCode::FORBIDDEN);
    app.engine.shutdown().await;
}

#[test]
fn a_code_is_easy_to_read_and_new_every_time() {
    let codes = SetupCode::default();
    assert!(!codes.matches(""), "no code: nothing fits");
    let (first, second) = (codes.create(), codes.create());
    assert_ne!(first, second);
    assert!(!codes.matches(&first) && codes.matches(&second));
    assert_eq!(second.len(), 14);
    assert!(second.split('-').all(|group| group.len() == 4));
    assert!(!second.contains(['0', 'O', '1', 'I']));
}

/// install.sh takes the code from the English line; people look for the German one too.
#[test]
fn the_notice_shows_the_code_on_lines_of_its_own() {
    let notice = notice("K7QM-2XRD-94TB");
    let lines: Vec<&str> = notice.lines().map(str::trim).collect();
    assert!(lines.contains(&"Haul setup code:   K7QM-2XRD-94TB"));
    assert!(lines.contains(&"Einrichtungscode:  K7QM-2XRD-94TB"));
}
