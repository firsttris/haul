//! A download that does not fit on the disk waits, instead of filling it up.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::get;
use futures::StreamExt;

use super::engine_tests::{engine_with, range_server, wait_for};
use super::{AddLinks, Engine};
use crate::db::{self, status, Download};
use crate::disk::Space;
use crate::plugins::PluginManager;

async fn engine(dir: &tempfile::TempDir) -> Arc<Engine> {
    engine_with(dir.path(), PluginManager::new(vec![], None)).await
}

async fn add(e: &Arc<Engine>, link: &str) -> i64 {
    let links = AddLinks {
        links: link.into(),
        start: true,
        ..Default::default()
    };
    let pkg = e.add_links(links).await.unwrap();
    db::package_downloads(&e.db, pkg).await.unwrap()[0].id
}

/// Lets the download try again at once, until `end`.
async fn tries(e: &Engine, id: i64, end: impl Fn(&Download) -> bool) -> Download {
    for _ in 0..400 {
        let d = db::get_download(&e.db, id).await.unwrap().unwrap();
        if end(&d) {
            return d;
        }
        if d.status == status::QUEUED && d.retry_at.is_some_and(|at| at > 0) {
            look_again(e, id).await;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{:?}", db::get_download(&e.db, id).await.unwrap());
}

async fn look_again(e: &Engine, id: i64) {
    sqlx::query("UPDATE downloads SET retry_at = 0 WHERE id = ?")
        .bind(id)
        .execute(&e.db)
        .await
        .unwrap();
    e.wake();
}

fn no_room(d: &Download) -> bool {
    let told = d.error.as_deref().unwrap_or_default();
    d.status == status::QUEUED && told.contains("\"server_download_noRoom\"")
}

/// Looks again a few times; whether it still waits.
async fn keeps_waiting(e: &Engine, id: i64) -> bool {
    for _ in 0..5 {
        look_again(e, id).await;
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    no_room(&tries(e, id, |d| d.status != status::RESOLVING).await)
}

/// Pretends free bytes on a disk per folder.
fn free(e: &Engine, tmp: u64, done: u64) {
    disks(e, (tmp, 1, 1), (done, 2, 2));
}

/// Free bytes, device and mount of the two folders.
fn disks(e: &Engine, tmp: (u64, u64, u64), done: (u64, u64, u64)) {
    let space = |(free, device, mount)| Space {
        total: 10_000,
        free,
        device,
        mount,
    };
    *e.faked_space.lock().unwrap() = vec![
        (e.cfg.tmp_dir.clone(), space(tmp)),
        (e.done_dir(), space(done)),
    ];
}

/// Serves `size` bytes without range support; the first answer breaks off after `cut`.
async fn plain_server(size: usize, cut: usize, requests: Arc<AtomicU64>) -> String {
    let file = get(move || {
        let first = requests.fetch_add(1, Ordering::SeqCst) == 0;
        async move {
            let sent = if first { cut } else { size };
            let chunks = (0..sent)
                .step_by(65536)
                .map(move |at| Ok::<_, std::io::Error>(vec![7u8; 65536.min(sent - at)]))
                .chain((sent < size).then(|| Err(std::io::Error::other("cut"))));
            Response::builder()
                .header("content-length", size)
                .body(Body::from_stream(futures::stream::iter(chunks)))
                .unwrap()
        }
    });
    let app = axum::Router::new().route("/file.bin", file);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    base
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_waits_until_there_is_room() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(&dir).await;
    let requests = Arc::new(AtomicU64::new(0));
    let base = range_server(Arc::new(vec![7; 1000]), requests.clone()).await;
    // A hundredth of the 10,000 bytes stays free.
    free(&e, 1050, 5000);
    let id = add(&e, &format!("{base}/file.bin")).await;
    let d = tries(&e, id, no_room).await;
    assert_eq!(d.attempts, 0, "waiting is no failed attempt");
    assert!(!e.tmp_path(id).exists(), "nothing is written");

    // Its size is known now: no request (for a hoster: no captcha) as long as it does not fit.
    let asked = requests.load(Ordering::SeqCst);
    assert!(keeps_waiting(&e, id).await);
    assert_eq!(requests.load(Ordering::SeqCst), asked);

    free(&e, 5000, 5000);
    look_again(&e, id).await;
    wait_for(&e, id, status::FINISHED).await;
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_size_from_the_list_is_no_reason_to_wait() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(&dir).await;
    let base = range_server(Arc::new(vec![7; 1000]), Arc::default()).await;
    free(&e, 2000, 5000);
    let links = AddLinks {
        links: format!("{base}/file.bin"),
        ..Default::default()
    };
    let pkg = e.add_links(links).await.unwrap();
    // The hoster's page said "4 KB".
    sqlx::query("UPDATE downloads SET size = 4096")
        .execute(&e.db)
        .await
        .unwrap();
    e.start_package(pkg).await.unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    wait_for(&e, id, status::FINISHED).await;
    e.shutdown().await;
}

/// Without ranges it starts over, in the room of what it had loaded.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_loaded_already_is_room() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(&dir).await;
    let size = 12 << 20;
    let base = plain_server(size, 10 << 20, Arc::default()).await;
    let id = add(&e, &format!("{base}/file.bin")).await;
    tries(&e, id, |d| d.attempts > 0).await;
    let part = crate::disk::occupied(&e.tmp_path(id));
    assert!(part > 1 << 20, "{part}");
    free(&e, size as u64 - part + 200, size as u64 * 2);
    tries(&e, id, |d| d.status == status::FINISHED).await;
    e.shutdown().await;
}

/// The server no longer resumes and the part is gone: no request per look all the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_part_is_no_room() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(&dir).await;
    let requests = Arc::new(AtomicU64::new(0));
    let base = plain_server(1000, 1000, requests.clone()).await;
    free(&e, 500, 5000);
    let id = add(&e, &format!("{base}/file.bin")).await;
    tries(&e, id, no_room).await;
    sqlx::query("UPDATE downloads SET bytes_done = 900")
        .execute(&e.db)
        .await
        .unwrap();
    let asked = requests.load(Ordering::SeqCst);
    assert!(keeps_waiting(&e, id).await);
    assert_eq!(requests.load(Ordering::SeqCst), asked);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_disk_of_the_finished_files_needs_room_too() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(&dir).await;
    let base = range_server(Arc::new(vec![7; 1000]), Arc::default()).await;
    free(&e, 5000, 900);
    let id = add(&e, &format!("{base}/file.bin")).await;
    let error = tries(&e, id, no_room).await.error.unwrap();
    assert!(
        error.contains(&e.done_dir().display().to_string()),
        "{error}"
    );
    e.shutdown().await;
}

/// Two volumes of a container on one disk: the finished file is copied, not renamed.
#[tokio::test(flavor = "multi_thread")]
async fn two_mounts_of_one_disk_need_the_room_twice() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(&dir).await;
    let base = range_server(Arc::new(vec![7; 1000]), Arc::default()).await;
    disks(&e, (1500, 1, 1), (1500, 1, 2));
    let id = add(&e, &format!("{base}/file.bin")).await;
    tries(&e, id, no_room).await;
    // One mount: enough.
    disks(&e, (1500, 1, 1), (1500, 1, 1));
    look_again(&e, id).await;
    wait_for(&e, id, status::FINISHED).await;
    e.shutdown().await;
}

/// btrfs and XFS: the copy shares its blocks with the original.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_shares_its_blocks_needs_no_room() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(&dir).await;
    let base = range_server(Arc::new(vec![7; 1000]), Arc::default()).await;
    disks(&e, (1500, 1, 1), (1500, 1, 2));
    e.faked_clones.store(true, Ordering::Relaxed);
    let id = add(&e, &format!("{base}/file.bin")).await;
    wait_for(&e, id, status::FINISHED).await;
    e.shutdown().await;
}

/// Serves a file of `size` bytes that never gets done: only the first of them arrive.
async fn endless_server(size: u64) -> String {
    let file = get(move |headers: HeaderMap| async move {
        let range = headers.get("range").and_then(|v| v.to_str().ok());
        let range = range
            .and_then(|v| v.strip_prefix("bytes=")?.split_once('-'))
            .unwrap_or_default();
        let start: u64 = range.0.parse().unwrap_or(0);
        let end: u64 = range.1.parse().unwrap_or(size - 1);
        let first = futures::stream::iter([Ok::<_, std::io::Error>(vec![7u8; 1000])]);
        Response::builder()
            .status(206)
            .header("content-range", format!("bytes {start}-{end}/{size}"))
            .header("content-length", end - start + 1)
            .body(Body::from_stream(first.chain(futures::stream::pending())))
            .unwrap()
    });
    let app = axum::Router::new().route("/file.bin", file);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    base
}

/// While one of 20 MB runs, there is no room for a second one: on neither disk.
#[tokio::test(flavor = "multi_thread")]
async fn running_downloads_have_booked_their_room() {
    let size = 20 << 20;
    let (tight, wide) = (size * 3 / 2, size * 9);
    for (tmp, done) in [(tight, wide), (wide, tight)] {
        let dir = tempfile::tempdir().unwrap();
        let e = engine(&dir).await;
        let base = endless_server(size).await;
        free(&e, tmp, done);
        let first = add(&e, &format!("{base}/file.bin?1")).await;
        wait_for(&e, first, status::DOWNLOADING).await;
        let second = add(&e, &format!("{base}/file.bin?2")).await;
        tries(&e, second, no_room).await;
        let first = db::get_download(&e.db, first).await.unwrap().unwrap();
        assert_eq!(first.error, None);
        e.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_at_once_do_not_keep_each_other_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(&dir).await;
    let size = 5 << 20;
    let base = range_server(Arc::new(vec![7; size as usize]), Arc::default()).await;
    free(&e, size * 3 / 2, size * 9);
    let links = AddLinks {
        links: format!("{base}/file.bin?1\n{base}/file.bin?2"),
        start: true,
        ..Default::default()
    };
    let pkg = e.add_links(links).await.unwrap();
    for id in e.package_ids(pkg).await.unwrap() {
        tries(&e, id, |d| d.status == status::FINISHED).await;
    }
    e.shutdown().await;
}

/// Puts a file with the size its hoster lists into the queue.
async fn listed(e: &Engine, link: &str, size: i64) -> i64 {
    let id = sqlx::query_scalar(
        "INSERT INTO packages(id, name, target_dir, collector, created_at) VALUES (1, 'P', 'P', 0, 0)
         ON CONFLICT DO NOTHING;
         INSERT INTO downloads(package_id, url, status, name, size, created_at)
         VALUES (1, ?, 'queued', 'file.bin', ?, 0) RETURNING id",
    )
    .bind(link)
    .bind(size)
    .fetch_one(&e.db)
    .await
    .unwrap();
    e.wake();
    id
}

/// Asking the hoster for each file of the queue could cost a captcha each.
#[tokio::test(flavor = "multi_thread")]
async fn a_full_disk_asks_no_hoster_for_the_whole_queue() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(&dir).await;
    let requests = Arc::new(AtomicU64::new(0));
    let asked = || requests.load(Ordering::SeqCst);
    let base = range_server(Arc::new(vec![7; 1000]), requests.clone()).await;
    let link = |n: usize| format!("{base}/file.bin?{n}");
    free(&e, 900, 5000);
    let first = listed(&e, &link(0), 1200).await;
    tries(&e, first, no_room).await;
    assert_eq!(asked(), 1);

    let waits_unasked = |d: &Download| {
        let told = d.error.as_deref().unwrap_or_default();
        d.status == status::QUEUED && told.contains("\"server_download_noRoomListed\"")
    };
    let mut ids = vec![first];
    for n in 1..6 {
        ids.push(listed(&e, &link(n), 1200).await);
    }
    for id in &ids[1..] {
        tries(&e, *id, waits_unasked).await;
        look_again(&e, *id).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(asked(), 1);
    // One that fits by the list is asked for.
    let small = listed(&e, &link(6), 100).await;
    tries(&e, small, no_room).await;
    assert_eq!(asked(), 2);
    // The list can be wrong: after a while the next one is asked for.
    *e.folders.told_no_room.lock().unwrap() = None;
    look_again(&e, ids[1]).await;
    tries(&e, ids[1], no_room).await;
    assert_eq!(asked(), 3);
    look_again(&e, ids[2]).await;
    tries(&e, ids[2], waits_unasked).await;
    assert_eq!(asked(), 3);

    free(&e, 5000, 50_000);
    for id in ids.into_iter().chain([small]) {
        tries(&e, id, |d| d.status == status::FINISHED).await;
    }
    e.shutdown().await;
}

/// A network drive that went away: pausing must not wait for it.
#[tokio::test(flavor = "multi_thread")]
#[expect(clippy::await_holding_lock, reason = "it is what hangs")]
async fn a_disk_that_hangs_does_not_hold_up_pausing() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(&dir).await;
    let base = range_server(Arc::new(vec![7; 1000]), Arc::default()).await;
    let hangs = e.faked_space.lock().unwrap();
    let id = add(&e, &format!("{base}/file.bin")).await;
    wait_for(&e, id, status::RESOLVING).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let from = Instant::now();
    e.pause(&[id]).await.unwrap();
    let took = from.elapsed();
    drop(hangs);
    e.shutdown().await;
    assert!(took < Duration::from_secs(3), "{took:?}");
}
