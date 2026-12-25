use super::super::engine_tests::engine_with;
use super::super::AddLinks;
use super::*;
use crate::events::Event;
use crate::plugins::PluginManager;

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
