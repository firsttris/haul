use std::sync::Arc;

use axum::routing::get;
use tokio::sync::Semaphore;

use super::super::engine_tests::engine_with;
use super::super::AddLinks;
use super::*;
use crate::events::Event;
use crate::plugins::PluginManager;

/// Hundreds of links take minutes: what is known already is shown while the rest is checked.
#[tokio::test(flavor = "multi_thread")]
async fn results_are_told_before_the_last_link_is_checked() {
    let gate = Arc::new(Semaphore::new(0));
    let held = gate.clone();
    let slow = move || async move {
        let _ = held.acquire().await;
        "file"
    };
    let app = axum::Router::new()
        .route("/quick.bin", get(|| async { "file" }))
        .route("/slow.bin", get(slow));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let pkg = e
        .add_links(AddLinks {
            links: format!("{base}/quick.bin\n{base}/slow.bin"),
            // Its links are only checked when asked for
            source: Some("cnl".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let ids = e.package_ids(pkg).await.unwrap();
    let mut events = e.events.subscribe();
    // What adding them tells is over
    while tokio::time::timeout(NEWS_EVERY / 4, events.recv())
        .await
        .is_ok()
    {}
    let check = tokio::spawn({
        let e = e.clone();
        async move { e.check_package(pkg).await }
    });

    let told = tokio::time::timeout(NEWS_EVERY * 3, events.recv()).await;
    let told = told.expect("nothing told while a link is still being checked");
    assert!(matches!(
        told.unwrap(),
        Event::Changed {
            view: Some(View::Collector),
            ..
        }
    ));
    let mut online = Vec::new();
    for id in ids {
        online.push(db::get_download(&e.db, id).await.unwrap().unwrap().online);
    }
    assert_eq!(online, ["online", "unknown"]);

    // Nothing new, nothing told
    tokio::time::sleep(NEWS_EVERY * 2).await;
    assert!(events.try_recv().is_err());
    gate.add_permits(10);
    check.await.unwrap().unwrap();
    assert!(events.try_recv().is_ok());
    e.shutdown().await;
}
