//! Slow by the time of day and by hand.

use std::sync::Arc;

use jiff::Timestamp;

use super::engine_tests::engine_with;
use super::Engine;
use crate::plugins::PluginManager;

const FAST: (bool, u32) = (false, 5000);
const SLOW: (bool, u32) = (true, 300);

async fn engine(dir: &tempfile::TempDir) -> Arc<Engine> {
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let mut s = e.settings();
    (s.speed_limit_kib, s.slow_limit_kib) = (FAST.1, SLOW.1);
    e.update_settings(s).await.unwrap();
    e
}

async fn slow_daily(e: &Engine, from: u16, to: u16) {
    let mut s = e.settings();
    (s.slow_daily, s.slow_from, s.slow_to) = (true, from * 60, to * 60);
    s.time_zone = "Europe/Berlin".into();
    e.update_settings(s).await.unwrap();
}

fn at(time: &str) -> Timestamp {
    time.parse().unwrap()
}

fn speed(e: &Engine, time: &str) -> (bool, u32) {
    e.apply_speed(at(time));
    e.speed_now()
}

#[tokio::test]
async fn slow_at_the_times_of_the_browsers_zone() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(&dir).await;
    assert_eq!(speed(&e, "2026-01-15T12:00Z"), FAST, "no times set");
    slow_daily(&e, 8, 22).await;
    // Berlin is an hour ahead in winter and two in summer.
    for (time, expected) in [
        ("2026-01-15T06:59:59Z", FAST),
        ("2026-01-15T07:00Z", SLOW),
        ("2026-01-15T20:59Z", SLOW),
        ("2026-01-15T21:00Z", FAST),
        ("2026-07-15T05:59Z", FAST),
        ("2026-07-15T06:00Z", SLOW),
        ("2026-07-15T20:00Z", FAST),
    ] {
        assert_eq!(speed(&e, time), expected, "{time}");
    }
    e.shutdown().await;
}

#[tokio::test]
async fn slow_over_midnight() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(&dir).await;
    slow_daily(&e, 22, 6).await;
    for (time, expected) in [
        ("2026-01-15T20:59Z", FAST),
        ("2026-01-15T21:00Z", SLOW),
        ("2026-01-16T04:59Z", SLOW),
        ("2026-01-16T05:00Z", FAST),
    ] {
        assert_eq!(speed(&e, time), expected, "{time}");
    }
    e.shutdown().await;
}

#[tokio::test]
async fn switched_by_hand_until_the_times_take_over() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(&dir).await;
    slow_daily(&e, 8, 22).await;
    e.switch_speed_at(false, at("2026-01-15T12:00Z"))
        .await
        .unwrap();
    assert_eq!(e.speed_now(), FAST);
    assert_eq!(speed(&e, "2026-01-15T20:00Z"), FAST);
    assert_eq!(speed(&e, "2026-01-15T21:00Z"), FAST);
    assert_eq!(
        speed(&e, "2026-01-16T07:00Z"),
        SLOW,
        "the next day as usual"
    );
    e.shutdown().await;
}

#[tokio::test]
async fn switched_by_hand_without_times_it_stays_also_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(&dir).await;
    e.switch_speed_at(true, at("2026-01-15T12:00Z"))
        .await
        .unwrap();
    // Saving the settings does not undo it, and a new limit holds at once.
    let mut s = e.settings();
    s.slow_limit_kib = 200;
    e.update_settings(s).await.unwrap();
    assert_eq!(speed(&e, "2026-03-15T12:00Z"), (true, 200));
    e.shutdown().await;
    drop(e);
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    assert_eq!(e.speed_now(), (true, 200));
    e.switch_speed_at(false, at("2026-03-16T12:00Z"))
        .await
        .unwrap();
    assert_eq!(e.speed_now(), FAST);
    e.shutdown().await;
}
