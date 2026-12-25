use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

use super::super::engine_tests::{engine, range_server, wait_for};
use super::super::worker::{finish_file, Failure};
use super::super::{Active, AddLinks, HosterRoute};
use super::*;

/// Two of 40 downloads load, the others wait; also returns the requests the server got.
async fn two_of_forty(dir: &std::path::Path) -> (Arc<Engine>, Vec<i64>, Arc<AtomicU64>) {
    let requests = Arc::new(AtomicU64::new(0));
    let base = range_server(Arc::new(vec![7; 20 << 20]), requests.clone()).await;
    let e = engine(dir).await;
    let mut settings = e.settings();
    (settings.max_parallel, settings.connections_per_file) = (2, 1);
    settings.speed_limit_kib = 1024;
    e.update_settings(settings).await.unwrap();
    let links: Vec<_> = (0..40).map(|n| format!("{base}/file.bin?{n}")).collect();
    let links = AddLinks {
        links: links.join("\n"),
        start: true,
        ..Default::default()
    };
    let pkg = e.add_links(links).await.unwrap();
    let ids = e.package_ids(pkg).await.unwrap();
    for id in &ids[..2] {
        wait_for(&e, *id, status::DOWNLOADING).await;
    }
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    (e, ids, requests)
}

/// A worker that only ends when it is told, and the token that says it should.
fn stuck(e: &Engine, id: i64) -> (watch::Sender<bool>, CancellationToken) {
    let (gone, exited) = watch::channel(false);
    let cancel = CancellationToken::new();
    let active = Active {
        route: HosterRoute {
            hoster: "x.test".into(),
            proxy_id: None,
        },
        cancel: cancel.clone(),
        progress: Default::default(),
        exited,
        task: tokio::spawn(async {}).abort_handle(),
    };
    e.active.lock().unwrap().insert(id, active);
    (gone, cancel)
}

#[tokio::test(flavor = "multi_thread")]
async fn pausing_all_starts_none_of_those_that_wait() {
    let dir = tempfile::tempdir().unwrap();
    let (e, ids, requests) = two_of_forty(dir.path()).await;
    e.pause(&ids).await.unwrap();
    assert_eq!(e.active_count(), 0);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    let paused = e.ids_with_status(&[status::PAUSED]).await.unwrap();
    assert_eq!(paused, ids);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_package_starts_none_of_its_downloads() {
    let dir = tempfile::tempdir().unwrap();
    let (e, ids, requests) = two_of_forty(dir.path()).await;
    assert!(e.tmp_path(ids[0]).exists());
    e.delete(&ids).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    assert_eq!(std::fs::read_dir(&e.cfg.tmp_dir).unwrap().count(), 0);
    for table in ["downloads", "packages", "segments"] {
        let sql = format!("SELECT COUNT(*) FROM {table}");
        let left: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_one(&e.db)
            .await
            .unwrap();
        assert_eq!(left, 0, "{table}");
    }
    e.shutdown().await;
}

/// While it waits for the one that loads, the user resumes all.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_being_deleted_cannot_be_resumed() {
    let dir = tempfile::tempdir().unwrap();
    let (e, ids, requests) = two_of_forty(dir.path()).await;
    let (gone, cancel) = stuck(&e, 1000);
    let mut all = ids.clone();
    all.push(1000);
    let deleting = tokio::spawn({
        let e = e.clone();
        async move { e.delete(&all).await }
    });
    cancel.cancelled().await;
    e.resume(&ids).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    e.active.lock().unwrap().remove(&1000);
    gone.send(true).unwrap();
    deleting.await.unwrap().unwrap();
    assert_eq!(e.active_count(), 0);
    assert_eq!(std::fs::read_dir(&e.cfg.tmp_dir).unwrap().count(), 0);
    e.shutdown().await;
}

/// The server stopped in the middle of the copy into the package folder.
#[tokio::test]
async fn deleting_removes_a_copy_that_was_cut_short() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let insert = "INSERT INTO packages(id, name, target_dir, created_at) VALUES (1, 'P', 'P', 0);
         INSERT INTO downloads(id, package_id, url, status, name, subdir, size, bytes_done, created_at)
         VALUES (1, 1, 'http://x.test/1', 'paused', 'a', 'CD1', 9, 9, 0),
                (2, 1, 'http://x.test/2', 'paused', 'b', 'CD1', 9, 9, 0)";
    sqlx::raw_sql(insert).execute(&e.db).await.unwrap();
    let folder = dir.path().join("done/P/CD1");
    std::fs::create_dir_all(&folder).unwrap();
    for name in [".haul-move-1", ".haul-move-2", "other"] {
        std::fs::write(folder.join(name), "half").unwrap();
    }
    e.delete(&[1]).await.unwrap();
    let there = |name: &str| folder.join(name).exists();
    assert_eq!(
        [".haul-move-1", ".haul-move-2", "other"].map(there),
        [false, true, true]
    );
    e.shutdown().await;
}

/// A browser that goes away does not leave half of the work undone.
#[tokio::test]
async fn deleting_goes_on_without_the_browser() {
    let dir = tempfile::tempdir().unwrap();
    let app = crate::auth::tests::app_from(dir.path(), |_| {}).await;
    let e = app.engine.clone();
    let insert = "INSERT INTO packages(id, name, target_dir, created_at) VALUES (1, 'P', 'P', 0);
         INSERT INTO downloads(id, package_id, url, status, name, created_at)
         VALUES (1, 1, 'http://x.test/f', 'finished', 'f', 0)";
    sqlx::raw_sql(insert).execute(&e.db).await.unwrap();
    sqlx::query("INSERT INTO sessions(token_hash, expires_at) VALUES (?, ?)")
        .bind(crate::crypto::sha256_hex("token"))
        .bind(now_ms() + 600_000)
        .execute(&e.db)
        .await
        .unwrap();
    // Holds `delete` where it waits for the worker.
    let (gone, cancel) = stuck(&e, 1);
    let mut events = e.events.subscribe();
    let request = Request::post("/downloads/clear-finished")
        .header(header::COOKIE, "haul_session=token")
        .body(Body::empty())
        .unwrap();
    tokio::select! {
        r = crate::api::router(app).oneshot(request) => panic!("{r:?}"),
        () = cancel.cancelled() => {}
    }
    while events.try_recv().is_ok() {}
    e.active.lock().unwrap().remove(&1);
    gone.send(true).unwrap();
    let told = tokio::time::timeout(Duration::from_secs(5), events.recv()).await;
    let changed = crate::events::Event::Changed {
        topic: Topic::Downloads,
        view: None,
    };
    let told = told.expect("the UI is told").unwrap();
    assert_eq!(format!("{told:?}"), format!("{changed:?}"));
    assert_eq!(e.package_ids(1).await.unwrap(), Vec::<i64>::new());
    assert!(db::get_package(&e.db, 1).await.unwrap().is_none());
    e.shutdown().await;
}

#[tokio::test]
async fn pause_and_resume_leave_the_other_downloads_alone() {
    let dir = tempfile::tempdir().unwrap();
    // Without the scheduler and the crawler, which would go on with some of them.
    let app = crate::auth::tests::app_from(dir.path(), |_| {}).await;
    let e = &app.engine;
    let states = "('collected'), ('crawling'), ('queued'), ('paused'), ('finished'), ('failed')";
    let insert = format!(
        "INSERT INTO packages(id, name, target_dir, created_at) VALUES (1, 'P', 'P', 0);
         INSERT INTO downloads(package_id, url, status, name, attempts, error, retry_at, created_at)
         SELECT 1, 'http://x.test/f', column1, column1, 3, 'x', 9e15, 0 FROM (VALUES {states})"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(insert))
        .execute(&e.db)
        .await
        .unwrap();
    let ids = e.package_ids(1).await.unwrap();
    // The state each has now, and whether its attempts start over.
    let now = async || {
        let rows: Vec<(String, bool)> = sqlx::query_as(
            "SELECT status, attempts = 0 AND error IS NULL AND retry_at IS NULL FROM downloads ORDER BY id",
        )
        .fetch_all(&e.db)
        .await
        .unwrap();
        rows.into_iter()
            .map(|(s, new)| if new { format!("{s} again") } else { s })
            .collect::<Vec<_>>()
    };
    e.pause(&ids).await.unwrap();
    let paused = [
        "collected",
        "crawling",
        "paused",
        "paused",
        "finished",
        "failed",
    ];
    assert_eq!(now().await, paused);
    e.resume(&ids[..5]).await.unwrap();
    let resumed = [
        "collected",
        "crawling",
        "queued again",
        "queued again",
        "finished",
        "failed",
    ];
    assert_eq!(now().await, resumed);
}

/// Its last byte came just before: the file must not appear without a row in the list.
#[tokio::test]
async fn a_deleted_download_does_not_reach_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let insert = "INSERT INTO packages(id, name, target_dir, created_at) VALUES (1, 'P', 'P', 0);
         INSERT INTO downloads(id, package_id, url, status, name, created_at)
         VALUES (1, 1, 'http://x.test/1', 'paused', 'a', 0)";
    sqlx::raw_sql(insert).execute(&e.db).await.unwrap();
    let d = db::get_download(&e.db, 1).await.unwrap().unwrap();
    let pkg = db::get_package(&e.db, 1).await.unwrap().unwrap();
    e.delete(&[1]).await.unwrap();
    let part = e.tmp_path(1);
    std::fs::create_dir_all(part.parent().unwrap()).unwrap();
    std::fs::write(&part, "a").unwrap();
    let cancel = CancellationToken::new();
    let ended = finish_file(&e, &d, pkg, &part, "a".into(), 1, &cancel).await;
    assert!(matches!(ended, Err(Failure::Cancelled)));
    assert!(!dir.path().join("done/P/a").exists());
    e.shutdown().await;
}

/// Pausing or deleting must not wait for a large file on its way to another disk.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_ends_when_it_is_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let shm = tempfile::tempdir_in("/dev/shm").unwrap();
    let e = engine(dir.path()).await;
    let insert = "INSERT INTO packages(id, name, target_dir, created_at) VALUES (1, 'P', 'P', 0);
         INSERT INTO downloads(id, package_id, url, status, name, created_at)
         VALUES (1, 1, 'http://x.test/1', 'paused', 'a', 0)";
    sqlx::raw_sql(insert).execute(&e.db).await.unwrap();
    let d = db::get_download(&e.db, 1).await.unwrap().unwrap();
    let pkg = db::get_package(&e.db, 1).await.unwrap().unwrap();
    // The copy lasts until somebody writes to the pipe.
    let pipe = shm.path().join("a");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    let cancel = CancellationToken::new();
    let copy = finish_file(&e, &d, pkg, &pipe, "a".into(), 1, &cancel);
    let stop = async {
        while std::fs::read_dir(dir.path().join("done/P")).map_or(0, |d| d.count()) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        cancel.cancel();
    };
    let stopped = async { tokio::join!(copy, stop).0 };
    let stopped = tokio::time::timeout(Duration::from_secs(5), stopped).await;
    // Lets the thread that copies end; it may already do so while this writes.
    let _ = std::fs::write(&pipe, "a");
    let ended = stopped.expect("it goes on");
    assert!(matches!(ended, Err(Failure::Cancelled)), "{ended:?}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let left = std::fs::read_dir(dir.path().join("done/P")).unwrap();
    assert_eq!(left.count(), 0);
    assert!(pipe.exists(), "to be moved once it is resumed");
    e.shutdown().await;
}

/// The file arrives in its folder in the moment in which it is deleted: with it, the folders made
/// for it go again.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn deleting_leaves_no_empty_folder() {
    let dir = tempfile::tempdir().unwrap();
    let shm = tempfile::tempdir_in("/dev/shm").unwrap();
    let e = engine(dir.path()).await;
    let insert = "INSERT INTO packages(id, name, target_dir, created_at) VALUES (1, 'P', 'Films/P', 0);
         INSERT INTO downloads(id, package_id, url, status, name, subdir, size, bytes_done, created_at)
         VALUES (1, 1, 'http://x.test/1', 'downloading', 'a', 'CD1', 1, 1, 0),
                (2, 1, 'http://x.test/2', 'paused', 'b', 'CD2', 9, 0, 0)";
    sqlx::raw_sql(insert).execute(&e.db).await.unwrap();
    std::fs::create_dir_all(dir.path().join("done/Films/P/CD2")).unwrap();
    let d = db::get_download(&e.db, 1).await.unwrap().unwrap();
    let pkg = db::get_package(&e.db, 1).await.unwrap().unwrap();
    // The copy lasts until somebody writes to the pipe.
    let pipe = shm.path().join("a");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    let (gone, cancel) = stuck(&e, 1);
    let copy = tokio::spawn({
        let (e, pipe) = (e.clone(), pipe.clone());
        async move { finish_file(&e, &d, pkg, &pipe, "a".into(), 1, &Default::default()).await }
    });
    let folder = dir.path().join("done/Films/P/CD1");
    while !folder.join(".haul-move-1").exists() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let deleting = tokio::spawn({
        let e = e.clone();
        async move { e.delete(&[1]).await }
    });
    cancel.cancelled().await;
    std::fs::write(&pipe, "a").unwrap();
    copy.await.unwrap().unwrap_err();
    e.active.lock().unwrap().remove(&1);
    gone.send(true).unwrap();
    deleting.await.unwrap().unwrap();
    assert!(!folder.exists());
    assert!(
        dir.path().join("done/Films/P/CD2").exists(),
        "not made for it"
    );
    std::fs::remove_dir(dir.path().join("done/Films/P/CD2")).unwrap();
    // What was loaded, and never got as far as its folder.
    sqlx::raw_sql("UPDATE downloads SET bytes_done = 9")
        .execute(&e.db)
        .await
        .unwrap();
    e.delete(&[2]).await.unwrap();
    assert!(!dir.path().join("done/Films/P").exists());
    assert!(dir.path().join("done/Films").exists(), "not the package's");
    e.shutdown().await;
}

/// The server was killed while a delete waited for its workers.
#[tokio::test]
async fn files_of_deleted_downloads_go_at_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let app = crate::auth::tests::app_from(dir.path(), |_| {}).await;
    let e = app.engine.clone();
    let insert = "INSERT INTO packages(id, name, target_dir, created_at) VALUES (1, 'P', 'P', 0);
         INSERT INTO downloads(id, package_id, url, status, name, size, bytes_done, created_at)
         VALUES (1, 1, 'http://x.test/1', 'paused', 'a', 9, 9, 0),
                (2, 1, 'http://x.test/2', 'paused', 'b', 9, 9, 0),
                (9, 1, 'http://x.test/9', 'finished', 'c', 9, 9, 0);
         DELETE FROM downloads WHERE id = 9";
    sqlx::raw_sql(insert).execute(&e.db).await.unwrap();
    let (tmp, folder) = (e.cfg.tmp_dir.clone(), dir.path().join("done/P"));
    std::fs::create_dir_all(tmp.join("2.video")).unwrap();
    std::fs::create_dir_all(&folder).unwrap();
    // 9: this database had one, but the part belongs to another Haul that uses the folder too.
    let others = [
        tmp.join("1.part"),
        tmp.join("9.part"),
        folder.join(".haul-move-1"),
    ];
    let own = [tmp.join("2.part"), folder.join(".haul-move-2")];
    for file in others.iter().chain(&own) {
        std::fs::write(file, "x").unwrap();
    }
    let (_gone, cancel) = stuck(&e, 2);
    let deleting = tokio::spawn({
        let e = e.clone();
        async move { e.delete(&[2]).await }
    });
    cancel.cancelled().await;
    deleting.abort();
    let _ = deleting.await;
    assert!(own.iter().all(|file| file.exists()));

    e.remove_left_parts().await.unwrap();
    assert!(!own.iter().any(|file| file.exists()));
    assert!(!tmp.join("2.video").exists());
    assert!(others.iter().all(|file| file.exists()));
    // Once is enough, after an ordinary delete too.
    e.delete(&[1]).await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM deleted_parts")
        .fetch_one(&e.db)
        .await
        .unwrap();
    assert_eq!(left, 0);
}
