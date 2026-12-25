//! `queue.finished` when downloads are deleted: told once by whoever finds the queue empty, if
//! something ended by itself since the last open download.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::super::engine_tests::{engine, range_server, wait_for};
use super::super::script_tests::{choose, script, settle};
use super::super::{extract, Active, AddLinks, Engine, HosterRoute};
use super::add;
use crate::db::{self, status, Settings};

/// An engine, and the queue's events the scripts got.
async fn told(dir: &Path) -> (Arc<Engine>, impl Fn() -> String) {
    let out = dir.join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(
        dir,
        &out,
        "log.sh",
        "echo \"$HAUL_EVENT\" >> \"$OUT/events\"",
    );
    let e = engine(dir).await;
    choose(&e, "log.sh", true, "queue.started,queue.finished").await;
    (e, move || {
        std::fs::read_to_string(out.join("events")).unwrap_or_default()
    })
}

/// Starts a download with one connection.
async fn start(e: &Arc<Engine>, link: String) -> i64 {
    let links = AddLinks {
        links: link,
        package_name: Some("P".into()),
        start: true,
        ..Default::default()
    };
    let pkg = e.add_links(links).await.unwrap();
    e.package_ids(pkg).await.unwrap()[0]
}

/// Whoever deletes a wrong link does not want the machine to shut down.
#[tokio::test(flavor = "multi_thread")]
async fn deleting_the_last_download_is_not_the_end_of_the_queue() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let base = range_server(Arc::new(vec![7; 4 << 20]), Arc::default()).await;
    let (e, events) = told(dir.path()).await;
    let slow = |kib| Settings {
        speed_limit_kib: kib,
        ..e.settings()
    };
    for (paused, before) in [
        (false, "queue.started\n"),
        (true, "queue.started\nqueue.started\n"),
    ] {
        e.update_settings(slow(512)).await.unwrap();
        let links = AddLinks {
            links: format!("{base}/file.bin"),
            start: true,
            ..Default::default()
        };
        let pkg = e.add_links(links).await.unwrap();
        let ids = e.package_ids(pkg).await.unwrap();
        wait_for(&e, ids[0], status::DOWNLOADING).await;
        if paused {
            e.pause(&ids).await.unwrap();
        }
        e.delete(&ids).await.unwrap();
        settle().await;
        // Another end of something, like that of a folder link, does not bring it either.
        e.script_state.ended();
        e.check_queue_end().await;
        settle().await;
        assert_eq!(events(), before);
    }
    // One that finishes tells it as ever.
    e.update_settings(slow(0)).await.unwrap();
    add(&e, &base, "Done", &["file.bin"]).await;
    for _ in 0..100 {
        if events().ends_with("finished\n") {
            break;
        }
        settle().await;
    }
    let end = "queue.started\nqueue.started\nqueue.started\nqueue.finished\n";
    assert_eq!(events(), end);
    e.shutdown().await;
}

/// One is deleted and still stops (a copy to another disk: up to 15 s) while the last one ends.
#[tokio::test(flavor = "multi_thread")]
async fn the_last_one_ends_while_another_stops() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let (e, events) = told(dir.path()).await;
    let base = range_server(Arc::new(vec![7; 2 << 20]), Arc::default()).await;
    sqlx::raw_sql("INSERT INTO packages(id, name, target_dir, created_at) VALUES (50, 'X', 'X', 0);
        INSERT INTO downloads(id, package_id, url, status, name, created_at) VALUES (50, 50, 'http://x.test/f', 'downloading', 'a', 0)")
        .execute(&e.db).await.unwrap();
    let (gone, exited) = watch::channel(false);
    let cancel = CancellationToken::new();
    e.active.lock().unwrap().insert(
        50,
        Active {
            route: HosterRoute {
                hoster: "x.test".into(),
                proxy_id: None,
            },
            cancel: cancel.clone(),
            progress: Default::default(),
            exited,
            task: tokio::spawn(async {}).abort_handle(),
        },
    );
    let id = start(&e, format!("{base}/file.bin")).await;
    wait_for(&e, id, status::DOWNLOADING).await;
    let deleting = tokio::spawn({
        let e = e.clone();
        async move { e.delete(&[50]).await }
    });
    cancel.cancelled().await;
    wait_for(&e, id, status::FINISHED).await;
    settle().await;
    e.active.lock().unwrap().remove(&50);
    gone.send(true).unwrap();
    deleting.await.unwrap().unwrap();
    settle().await;
    e.shutdown().await;
    assert_eq!(events(), "queue.started\nqueue.finished\n");
}

/// A failed one is taken off the list around the moment in which the last one ends.
#[tokio::test(flavor = "multi_thread")]
async fn the_end_is_told_once() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let (e, events) = told(dir.path()).await;
    let base = range_server(Arc::new(vec![7; 300_000]), Arc::default()).await;
    let rounds = 60;
    for n in 0..rounds {
        let failed: i64 = sqlx::query_scalar("INSERT INTO packages(name, target_dir, created_at) VALUES ('F', 'F', 0);
            INSERT INTO downloads(package_id, url, status, name, created_at) VALUES (last_insert_rowid(), 'http://x.test/f', 'failed', 'a', 0) RETURNING id")
            .fetch_one(&e.db).await.unwrap();
        let id = start(&e, format!("{base}/file.bin?{n}")).await;
        loop {
            let s = db::get_download(&e.db, id).await.unwrap().unwrap().status;
            if s == status::FINISHED {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        tokio::time::sleep(Duration::from_micros(n * 211 % 6000)).await;
        e.delete(&[failed]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    settle().await;
    settle().await;
    e.shutdown().await;
    let events = events();
    let n = |w: &str| events.lines().filter(|l| *l == w).count();
    assert_eq!(
        (n("queue.started"), n("queue.finished")),
        (rounds as usize, rounds as usize)
    );
}

/// Both orders in which the end of a file and a deletion can look at the queue.
#[tokio::test]
async fn only_what_ended_last_by_itself_tells_the_end() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let (e, events) = told(dir.path()).await;
    let insert = "INSERT INTO packages(id, name, target_dir, created_at) VALUES (1, 'P', 'P', 0);
         INSERT INTO downloads(id, package_id, url, status, name, created_at)
         VALUES (1, 1, 'http://x.test/1', 'finished', 'a', 0),
                (2, 1, 'http://x.test/2', 'paused', 'b', 0),
                (3, 1, 'http://x.test/3', 'failed', 'c', 0)";
    sqlx::raw_sql(insert).execute(&e.db).await.unwrap();
    let pkg = db::get_package(&e.db, 1).await.unwrap().unwrap();
    let d = db::get_download(&e.db, 1).await.unwrap().unwrap();
    // The first ends while the second is open, which is deleted later.
    e.started_script_events(&pkg, &d);
    e.script_state.begin_completing();
    e.script_state.end_completing();
    e.check_queue_end().await;
    e.delete(&[2]).await.unwrap();
    settle().await;
    assert_eq!(events(), "queue.started\n");
    // It ends, and before it looks itself, the deletion does.
    e.started_script_events(&pkg, &d);
    e.script_state.begin_completing();
    e.script_state.end_completing();
    e.delete(&[3]).await.unwrap();
    e.check_queue_end().await;
    settle().await;
    let end = "queue.started\nqueue.started\nqueue.finished\n";
    assert_eq!(events(), end);
    e.shutdown().await;
}
