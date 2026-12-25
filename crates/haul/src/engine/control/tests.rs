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
