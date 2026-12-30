//! The turns of the queue by themselves, without extractors.

use std::sync::Arc;
use std::time::Duration;

use super::queue::Queue;
use crate::events::Events;

#[tokio::test]
async fn the_turns_follow_the_limit() {
    let queue = Arc::new(Queue::new(Events::new(), 2));
    let begin = || queue.begin(None, &Default::default());
    let (a, b, c, d) = (begin(), begin(), begin(), begin());
    let (first, second) = (a.turn().await.unwrap(), b.turn().await.unwrap());
    let (third, fourth) = (c.turn(), d.turn());
    tokio::pin!(third, fourth);
    assert!(futures::poll!(&mut third).is_pending());
    assert!(futures::poll!(&mut fourth).is_pending());

    // Twice, and there and back: the limit is what was set last.
    for limit in [1, 2, 1, 1] {
        queue.set_limit(limit);
    }
    drop(first);
    assert!(futures::poll!(&mut third).is_pending(), "one still runs");
    drop(second);
    let third = third.await.unwrap();
    assert!(futures::poll!(&mut fourth).is_pending());
    queue.set_limit(2);
    let fourth = fourth.await.unwrap();

    // With free turns.
    drop((third, fourth));
    queue.set_limit(1);
    let _only = a.turn().await.unwrap();
    let next = b.turn();
    tokio::pin!(next);
    assert!(futures::poll!(&mut next).is_pending());
}

/// The limit goes down while a free turn is on its way to one that gives up just then.
#[tokio::test]
async fn a_turn_nobody_took_does_not_exceed_the_limit() {
    let queue = Arc::new(Queue::new(Events::new(), 2));
    let begin = || queue.begin(None, &Default::default());
    let (a, b, c, d) = (begin(), begin(), begin(), begin());
    let (first, second) = (a.turn().await.unwrap(), b.turn().await.unwrap());
    let mut third = Box::pin(c.turn());
    let mut fourth = Box::pin(d.turn());
    assert!(futures::poll!(&mut third).is_pending());
    assert!(futures::poll!(&mut fourth).is_pending());
    drop(first);
    queue.set_limit(1);
    drop(third);
    assert!(
        futures::poll!(&mut fourth).is_pending(),
        "the second one runs"
    );
    drop(second);
    let next = tokio::time::timeout(Duration::from_secs(5), fourth).await;
    assert!(next.unwrap().is_ok());
}

/// A package waits when none of its extractions runs; the list is told when that changes, not more.
#[tokio::test]
async fn a_package_with_a_running_extraction_does_not_wait() {
    let events = Events::new();
    let mut told = events.subscribe();
    let queue = Arc::new(Queue::new(events, 1));
    let begin = || queue.begin(Some(7), &Default::default());
    let (runs, next) = (begin(), begin());
    let turn = runs.turn().await.unwrap();
    {
        let waiting = next.turn();
        tokio::pin!(waiting);
        assert!(futures::poll!(&mut waiting).is_pending());
        assert_eq!(queue.waits(7), Some(false));
    }
    assert!(told.try_recv().is_err());
    drop(turn);
    drop(runs);
    let other = queue.begin(None, &Default::default());
    let _turn = other.turn().await.unwrap();
    {
        let waiting = next.turn();
        tokio::pin!(waiting);
        assert!(futures::poll!(&mut waiting).is_pending());
        assert!(queue.waits(7) == Some(true) && queue.waits(8).is_none());
        assert!(told.try_recv().is_ok() && told.try_recv().is_err());
    }
    assert_eq!(queue.waits(7), Some(false));
    assert!(told.try_recv().is_ok());
}

/// A free turn needs no waiting, and a stopped one takes none.
#[tokio::test]
async fn a_free_turn_is_taken_at_once_but_not_by_a_stopped_one() {
    let events = Events::new();
    let mut told = events.subscribe();
    let queue = Arc::new(Queue::new(events, 1));
    let job = queue.begin(Some(1), &Default::default());
    drop(job.turn().await.unwrap());
    assert!(told.try_recv().is_err());
    queue.cancel(&[1]);
    assert!(job.turn().await.is_err());
}

/// The first in line keeps its place when the limit goes down just before its turn.
#[tokio::test]
async fn the_first_in_line_stays_first() {
    let queue = Arc::new(Queue::new(Events::new(), 2));
    let begin = || queue.begin(None, &Default::default());
    let (a, b, c, d) = (begin(), begin(), begin(), begin());
    let (first, second) = (a.turn().await.unwrap(), b.turn().await.unwrap());
    let (third, fourth) = (c.turn(), d.turn());
    tokio::pin!(third, fourth);
    assert!(futures::poll!(&mut third).is_pending());
    assert!(futures::poll!(&mut fourth).is_pending());
    drop(first);
    queue.set_limit(1);
    assert!(futures::poll!(&mut third).is_pending());
    drop(second);
    assert!(futures::poll!(&mut fourth).is_pending(), "third is first");
    assert!(futures::poll!(&mut third).is_ready());
}

/// The package's extraction that ran ends; its other one still waits behind another package's.
#[tokio::test]
async fn the_list_is_told_when_only_waiting_ones_are_left() {
    let events = Events::new();
    let mut told = events.subscribe();
    let queue = Arc::new(Queue::new(events, 1));
    let begin = |package| queue.begin(package, &Default::default());
    let (runs, other, next) = (begin(Some(7)), begin(None), begin(Some(7)));
    let turn = runs.turn().await.unwrap();
    let (others, waiting) = (other.turn(), next.turn());
    tokio::pin!(others, waiting);
    assert!(futures::poll!(&mut others).is_pending());
    assert!(futures::poll!(&mut waiting).is_pending());
    drop(turn);
    let _others = others.await.unwrap();
    assert!(told.try_recv().is_err());
    drop(runs);
    assert_eq!(queue.waits(7), Some(true));
    assert!(told.try_recv().is_ok());
}

/// The first in line gives up while a turn is free: the next one is woken for it.
#[tokio::test]
async fn one_that_gives_up_lets_the_next_one_go() {
    let queue = Arc::new(Queue::new(Events::new(), 1));
    let begin = || queue.begin(None, &Default::default());
    let (a, b, c) = (begin(), begin(), begin());
    let turn = a.turn().await.unwrap();
    let mut first = Box::pin(b.turn());
    assert!(futures::poll!(&mut first).is_pending());
    let next = tokio::spawn(async move { c.turn().await.is_ok() });
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(turn);
    // It looks, and is not the first.
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(first);
    let next = tokio::time::timeout(Duration::from_secs(5), next).await;
    assert!(next.expect("nobody woke it").unwrap());
}

/// Many threads, some give up, the limit changes all the time: nobody is forgotten.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn no_wake_up_is_lost() {
    let turns = Arc::new(super::turns::Turns::new(1));
    let mut tasks = tokio::task::JoinSet::new();
    for task in 0..16 {
        let turns = turns.clone();
        tasks.spawn(async move {
            for i in 0..10_000 {
                if (task + i) % 3 == 0 {
                    let _ = futures::poll!(Box::pin(turns.next()));
                } else {
                    let _turn = turns.next().await;
                    tokio::task::yield_now().await;
                }
                if i % 5 == 0 {
                    turns.set_limit(i / 5 % 2 + 1);
                }
            }
        });
    }
    let all = async { while tasks.join_next().await.is_some() {} };
    let all = tokio::time::timeout(Duration::from_secs(60), all).await;
    assert!(all.is_ok(), "one still waits");
}
