use axum::body::Body;
use axum::http::{header, Request};
use tower::ServiceExt;

use super::super::engine_tests::engine_with;
use super::super::AddLinks;
use super::*;
use crate::events::Event;
use crate::plugins::PluginManager;

/// The UI clears what its filter shows, which may have changed on the server since.
#[tokio::test]
async fn only_the_finished_of_the_named_downloads_are_cleared() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    e.shutdown.cancel();
    let links = ["a", "b", "c"].map(|f| format!("http://127.0.0.1:9/{f}.bin"));
    let pkg = e
        .add_links(AddLinks {
            links: links.join("\n"),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let ids = e.package_ids(pkg).await.unwrap();
    sqlx::query("UPDATE downloads SET status = 'finished' WHERE id != ?")
        .bind(ids[2])
        .execute(&e.db)
        .await
        .unwrap();

    e.clear_finished(Some(&[ids[0], ids[2]])).await.unwrap();
    assert_eq!(e.package_ids(pkg).await.unwrap(), ids[1..]);
    e.clear_finished(None).await.unwrap();
    assert_eq!(e.package_ids(pkg).await.unwrap(), ids[2..]);
}

/// Clients from before the route took a body send all kinds of empty ones; ids count whatever the
/// content type, and a body that is not understood clears nothing.
#[tokio::test]
async fn what_is_cleared_does_not_depend_on_the_content_type() {
    let dir = tempfile::tempdir().unwrap();
    let app = crate::auth::tests::app_from(dir.path(), |_| {}).await;
    let db = &app.engine.db;
    let insert = "INSERT INTO sessions(token_hash, expires_at) VALUES (?, ?)";
    sqlx::query(insert)
        .bind(crate::crypto::sha256_hex("token"))
        .bind(now_ms() + 600_000)
        .execute(db)
        .await
        .unwrap();
    let form = "application/x-www-form-urlencoded";
    let json = "application/json";
    for (content_type, body, status, left) in [
        ("", "", 204, 0),
        (json, "", 204, 0),
        (json, "{}", 204, 0),
        (form, "", 204, 0),
        (json, r#"{"downloadIds":[1]}"#, 204, 1),
        ("", r#"{"downloadIds":[1]}"#, 204, 1),
        (json, r#"{"downloadIds":[]}"#, 204, 2),
        (json, r#"{"ids":[1]}"#, 400, 2),
        (json, "{bad", 400, 2),
    ] {
        let fill = "DELETE FROM packages;
             INSERT INTO packages(id, name, target_dir, created_at) VALUES (1, 'P', 'P', 0);
             INSERT INTO downloads(id, package_id, url, status, name, created_at)
             VALUES (1, 1, 'http://x.test/a', 'finished', 'a', 0),
                    (2, 1, 'http://x.test/b', 'finished', 'b', 0)";
        sqlx::raw_sql(fill).execute(db).await.unwrap();
        let mut request =
            Request::post("/downloads/clear-finished").header(header::COOKIE, "haul_session=token");
        if !content_type.is_empty() {
            request = request.header(header::CONTENT_TYPE, content_type);
        }
        let request = request.body(Body::from(body)).unwrap();
        let answer = crate::api::router(app.clone()).oneshot(request).await;
        let sent = format!("{content_type} {body}");
        assert_eq!(answer.unwrap().status().as_u16(), status, "{sent}");
        assert_eq!(
            app.engine.package_ids(1).await.unwrap().len(),
            left,
            "{sent}"
        );
    }
    app.engine.shutdown().await;
}

/// A link that failed in the Linksammler is tried again there: its page has to hear of it.
#[tokio::test(flavor = "multi_thread")]
async fn a_link_resumed_in_the_collector_is_told_there() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let pkg = e
        .add_links(AddLinks {
            links: "http://127.0.0.1:9/a.bin".into(),
            source: Some("cnl".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let ids = e.package_ids(pkg).await.unwrap();
    sqlx::query("UPDATE downloads SET status = 'failed'")
        .execute(&e.db)
        .await
        .unwrap();
    let mut events = e.events.subscribe();
    e.resume(&ids).await.unwrap();
    // Asked for, being resolved, not reachable
    let mut told = 0;
    let wait = std::time::Duration::from_secs(10);
    while told < 3 {
        let event = tokio::time::timeout(wait, events.recv()).await.unwrap();
        if let Event::Changed {
            topic: Topic::Downloads,
            view,
        } = event.unwrap()
        {
            assert_ne!(view, Some(View::Queue));
            told += 1;
        }
    }
    e.shutdown().await;
}
