//! Moving packages in the queue.

use std::sync::Arc;

use super::engine_tests::engine_with;
use super::{AddLinks, Engine, MoveTo};
use crate::plugins::PluginManager;

/// An engine that starts nothing, with four packages in the queue.
async fn queue(dir: &std::path::Path) -> (Arc<Engine>, [i64; 4]) {
    let e = engine_with(dir, PluginManager::new(vec![], None)).await;
    e.shutdown.cancel();
    let mut ids = [0; 4];
    for id in &mut ids {
        *id = add(&e, true).await;
    }
    (e, ids)
}

async fn add(e: &Arc<Engine>, start: bool) -> i64 {
    let links = "http://127.0.0.1:9/a.bin".into();
    e.add_links(AddLinks {
        links,
        start,
        ..Default::default()
    })
    .await
    .unwrap()
}

/// The packages in the order in which their downloads would start.
async fn order(e: &Engine) -> Vec<i64> {
    let mut packages = Vec::new();
    for next in e.next_queued(20).await.unwrap() {
        let package = sqlx::query_scalar("SELECT package_id FROM downloads WHERE id = ?")
            .bind(next.id)
            .fetch_one(&e.db)
            .await
            .unwrap();
        packages.push(package);
    }
    packages
}

#[tokio::test]
async fn packages_start_in_the_order_they_were_moved_to() {
    let dir = tempfile::tempdir().unwrap();
    let (e, [a, b, c, d]) = queue(dir.path()).await;
    assert_eq!(order(&e).await, [a, b, c, d]);
    assert!(e.move_package(c, MoveTo::First).await.unwrap());
    assert_eq!(order(&e).await, [c, a, b, d]);
    assert!(e.move_package(d, MoveTo::Up).await.unwrap());
    assert_eq!(order(&e).await, [c, a, d, b]);
    assert!(e.move_package(c, MoveTo::Down).await.unwrap());
    assert_eq!(order(&e).await, [a, c, d, b]);
    assert!(e.move_package(b, MoveTo::First).await.unwrap());
    assert_eq!(order(&e).await, [b, a, c, d]);
    // What is added later comes last.
    let new = add(&e, true).await;
    assert_eq!(order(&e).await, [b, a, c, d, new]);
}

/// The link grabber's packages have a place already, the one they get when they are started.
#[tokio::test]
async fn first_is_before_a_package_that_is_started_later() {
    for moved in 0..2 {
        let dir = tempfile::tempdir().unwrap();
        let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
        e.shutdown.cancel();
        let collected = add(&e, false).await;
        let ids = [add(&e, true).await, add(&e, true).await];
        let (first, other) = (ids[moved], ids[1 - moved]);
        assert!(e.move_package(first, MoveTo::First).await.unwrap());
        e.start_package(collected).await.unwrap();
        assert_eq!(order(&e).await, [first, collected, other]);
        assert!(e.move_package(collected, MoveTo::Up).await.unwrap());
        assert_eq!(order(&e).await, [collected, first, other]);
    }
}

/// Every place and direction, from an order nobody has touched.
#[tokio::test]
async fn neighbours_swap_their_places() {
    for at in 0..3 {
        for (moved, to) in [(at, MoveTo::Down), (at + 1, MoveTo::Up)] {
            let dir = tempfile::tempdir().unwrap();
            let (e, mut ids) = queue(dir.path()).await;
            assert!(e.move_package(ids[moved], to).await.unwrap());
            ids.swap(at, at + 1);
            assert_eq!(order(&e).await, ids, "{to:?} from {moved}");
        }
    }
}

#[tokio::test]
async fn the_ends_stay_the_ends() {
    let dir = tempfile::tempdir().unwrap();
    let (e, [a, b, c, d]) = queue(dir.path()).await;
    assert!(e.move_package(a, MoveTo::Up).await.unwrap());
    assert!(e.move_package(d, MoveTo::Down).await.unwrap());
    assert!(e.move_package(a, MoveTo::First).await.unwrap());
    assert_eq!(order(&e).await, [a, b, c, d]);
}

#[tokio::test]
async fn the_link_grabber_has_no_part_in_it() {
    let dir = tempfile::tempdir().unwrap();
    let (e, [a, b, c, d]) = queue(dir.path()).await;
    let collected = add(&e, false).await;
    let last = add(&e, true).await;
    for to in [MoveTo::First, MoveTo::Up, MoveTo::Down] {
        assert!(!e.move_package(collected, to).await.unwrap());
        assert!(!e.move_package(4711, to).await.unwrap());
    }
    // Past the collected one, not into its place.
    assert!(e.move_package(last, MoveTo::Up).await.unwrap());
    assert_eq!(order(&e).await, [a, b, c, last, d]);
}
