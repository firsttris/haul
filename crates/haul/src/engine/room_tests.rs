//! A download that does not fit on the disk waits, instead of filling it up.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use super::engine_tests::{engine_with, range_server, wait_for};
use super::{AddLinks, Engine};
use crate::db::{self, status, Download};
use crate::plugins::PluginManager;

async fn add(e: &Arc<Engine>, link: &str) -> i64 {
    let links = AddLinks {
        links: link.into(),
        start: true,
        ..Default::default()
    };
    let pkg = e.add_links(links).await.unwrap();
    db::package_downloads(&e.db, pkg).await.unwrap()[0].id
}

async fn waits(e: &Engine, id: i64) -> Download {
    for _ in 0..400 {
        let d = db::get_download(&e.db, id).await.unwrap().unwrap();
        if d.status == status::QUEUED && d.error.is_some() {
            return d;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{:?}", db::get_download(&e.db, id).await.unwrap());
}

fn free(e: &Engine, tmp: u64, done: u64) {
    *e.free_space.lock().unwrap() = vec![(e.cfg.tmp_dir.clone(), tmp), (e.done_dir(), done)];
}

async fn ask_again(e: &Engine, id: i64) {
    sqlx::query("UPDATE downloads SET retry_at = 0 WHERE id = ?")
        .bind(id)
        .execute(&e.db)
        .await
        .unwrap();
    e.wake();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_waits_until_there_is_room() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let requests = Arc::new(AtomicU64::new(0));
    let base = range_server(Arc::new(vec![7; 1000]), requests.clone()).await;
    free(&e, 900, 5000);
    let id = add(&e, &format!("{base}/file.bin")).await;
    let d = waits(&e, id).await;
    assert!(d.error.unwrap().contains("server_download_noRoom"));
    assert_eq!(d.attempts, 0, "waiting is no failed attempt");
    assert!(!e.tmp_path(id).exists(), "nothing is written");

    // The size is known now: no request (for a hoster: no captcha) as long as it does not fit.
    let asked = requests.load(Ordering::SeqCst);
    sqlx::query("UPDATE downloads SET error = NULL")
        .execute(&e.db)
        .await
        .unwrap();
    ask_again(&e, id).await;
    waits(&e, id).await;
    assert_eq!(requests.load(Ordering::SeqCst), asked);

    free(&e, 5000, 5000);
    ask_again(&e, id).await;
    wait_for(&e, id, status::FINISHED).await;
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_disk_of_the_finished_files_needs_room_too() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let base = range_server(Arc::new(vec![7; 1000]), Arc::new(AtomicU64::new(0))).await;
    free(&e, 5000, 900);
    let id = add(&e, &format!("{base}/file.bin")).await;
    let error = waits(&e, id).await.error.unwrap();
    assert!(
        error.contains(&e.done_dir().display().to_string()),
        "{error}"
    );
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn running_downloads_have_booked_their_room() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    // Slow enough to still run when the second one asks (64 KB in 5 ms).
    let size = 20 << 20;
    let base = range_server(Arc::new(vec![7; size]), Arc::new(AtomicU64::new(0))).await;
    free(&e, size as u64 * 3 / 2, size as u64 * 9);
    let first = add(&e, &format!("{base}/file.bin?1")).await;
    wait_for(&e, first, status::DOWNLOADING).await;
    let second = add(&e, &format!("{base}/file.bin?2")).await;
    waits(&e, second).await;
    let first = db::get_download(&e.db, first).await.unwrap().unwrap();
    assert_eq!(first.error, None);
    e.shutdown().await;
}
