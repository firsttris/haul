//! `package.finished` when the extraction takes the archives' downloads off the list (#189).

use super::engine_tests::{engine_with, range_server, wait_for};
use super::script_extract_tests::{package_with_archive, seven};
use super::script_queue_tests::{add, LOG};
use super::script_tests::{appears, choose, script, settle};
use super::{extract, AddLinks, Engine};
use crate::db::{self, status, Settings};
use crate::plugins::PluginManager;
use std::path::Path;
use std::sync::Arc;

/// An engine that removes the extracted downloads, and a script that counts the finishes.
async fn removing_engine(dir: &Path) -> Arc<Engine> {
    let out = dir.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let count = "echo \"$HAUL_PACKAGE_NAME\" >> \"$OUT/count\"";
    script(dir, &out, "count.sh", count);
    let e = engine_with(dir, PluginManager::new(vec![], None)).await;
    choose(&e, "count.sh", true, "package.finished").await;
    e.update_settings(Settings {
        remove_archive_downloads: true,
        ..e.settings()
    })
    .await
    .unwrap();
    e
}

#[tokio::test(flavor = "multi_thread")]
async fn a_package_emptied_by_its_extraction_is_finished_once() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let e = removing_engine(dir.path()).await;
    let count = dir.path().join("out/count");
    let pkg = package_with_archive(&e, &seven, dir.path(), true).await;
    // Its last two downloads end together.
    tokio::join!(
        e.clone().on_download_finished(pkg),
        e.clone().on_download_finished(pkg)
    );
    assert!(db::get_package(&e.db, pkg).await.unwrap().is_none());
    assert_eq!(appears(count.clone()).await, "Film\n");
    settle().await;
    assert_eq!(std::fs::read_to_string(count).unwrap(), "Film\n");
    e.shutdown().await;
}

/// An archive added to a finished package leaves only the older file behind, which was told.
#[tokio::test(flavor = "multi_thread")]
async fn an_archive_added_later_finishes_the_package_again() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let e = removing_engine(dir.path()).await;
    let pkg = package_with_archive(&e, &seven, dir.path(), true).await;
    sqlx::query(
        "INSERT INTO downloads(package_id, url, status, name, finished_at, created_at)
         VALUES (?, 'https://x.test/nfo', ?, 'film.nfo', 3, 0)",
    )
    .bind(pkg)
    .bind(status::FINISHED)
    .execute(&e.db)
    .await
    .unwrap();
    sqlx::query("UPDATE packages SET finished_notified = 3")
        .execute(&e.db)
        .await
        .unwrap();
    e.clone().on_download_finished(pkg).await;
    assert_eq!(db::package_downloads(&e.db, pkg).await.unwrap().len(), 1);
    assert_eq!(appears(dir.path().join("out/count")).await, "Film\n");
    e.shutdown().await;
}

/// 7-Zip that says when it runs (`running`) and then waits for `go`; both in `out`.
pub(super) fn waiting_7z(dir: &Path, seven: &str) {
    use std::os::unix::fs::PermissionsExt;
    let out = dir.join("out");
    let (slow, out) = (dir.join("7z"), out.display());
    let text = format!(
        "#!/bin/sh\ntouch '{out}/running'\nwhile [ ! -f '{out}/go' ]; do sleep 0.05; done\nexec '{seven}' \"$@\"\n"
    );
    std::fs::write(&slow, text).unwrap();
    std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("HAUL_7Z", &slow);
}

/// The automatic extraction is switched off between the ends of the last two files.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_told_during_its_extraction_is_not_told_again_when_emptied() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let e = removing_engine(dir.path()).await;
    let pkg = package_with_archive(&e, &seven, dir.path(), true).await;
    waiting_7z(dir.path(), &seven);
    let first = tokio::spawn(e.clone().on_download_finished(pkg));
    appears(out.join("running")).await;
    e.update_settings(Settings {
        auto_extract: false,
        ..e.settings()
    })
    .await
    .unwrap();
    e.clone().on_download_finished(pkg).await;
    assert_eq!(appears(out.join("count")).await, "Film\n");
    std::fs::write(out.join("go"), "").unwrap();
    first.await.unwrap();
    std::env::remove_var("HAUL_7Z");
    assert!(db::get_package(&e.db, pkg).await.unwrap().is_none());
    settle().await;
    assert_eq!(
        std::fs::read_to_string(out.join("count")).unwrap(),
        "Film\n"
    );
    e.shutdown().await;
}

/// An extraction that Haul's restart began again, with a file of the package still missing.
#[tokio::test(flavor = "multi_thread")]
async fn the_last_file_ending_during_a_resumed_extraction_finishes_the_package() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let e = removing_engine(dir.path()).await;
    let pkg = package_with_archive(&e, &seven, dir.path(), true).await;
    let late = sqlx::query(
        "INSERT INTO downloads(package_id, url, status, name, created_at)
         VALUES (?, 'https://x.test/nfo', ?, 'film.nfo', 0)",
    )
    .bind(pkg)
    .bind(status::QUEUED)
    .execute(&e.db)
    .await
    .unwrap()
    .last_insert_rowid();
    sqlx::query("UPDATE packages SET extract = 'pending'")
        .execute(&e.db)
        .await
        .unwrap();
    waiting_7z(dir.path(), &seven);
    let resumed = tokio::spawn(e.clone().resume_pending_extractions());
    appears(out.join("running")).await;
    sqlx::query("UPDATE downloads SET status = ?, finished_at = 9 WHERE id = ?")
        .bind(status::FINISHED)
        .bind(late)
        .execute(&e.db)
        .await
        .unwrap();
    e.clone().on_download_finished(pkg).await;
    std::fs::write(out.join("go"), "").unwrap();
    resumed.await.unwrap();
    std::env::remove_var("HAUL_7Z");
    assert_eq!(appears(out.join("count")).await, "Film\n");
    e.shutdown().await;
}

/// Told already, then extracted again after a restart, now with the removal on.
#[tokio::test(flavor = "multi_thread")]
async fn a_told_package_is_not_told_again_when_emptied() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let e = removing_engine(dir.path()).await;
    let pkg = package_with_archive(&e, &seven, dir.path(), true).await;
    // As the database tells it: this run of Haul knows nothing of it.
    sqlx::query(
        "UPDATE packages SET extract = 'pending',
         finished_notified = (SELECT MAX(COALESCE(finished_at, 0)) FROM downloads)",
    )
    .execute(&e.db)
    .await
    .unwrap();
    e.clone().resume_pending_extractions().await;
    assert!(db::get_package(&e.db, pkg).await.unwrap().is_none());
    settle().await;
    assert!(!dir.path().join("out/count").exists());
    e.shutdown().await;
}

/// Another end of the package is told while the volumes leave the list, the newest one first.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_told_while_it_is_emptied_is_not_told_again() {
    let dir = tempfile::tempdir().unwrap();
    let e = removing_engine(dir.path()).await;
    let pkg = sqlx::query(
        "INSERT INTO packages(name, target_dir, collector, created_at) VALUES ('Film', 'Film', 0, 0)",
    )
    .execute(&e.db)
    .await
    .unwrap()
    .last_insert_rowid();
    let mut ids = Vec::new();
    for finished_at in [9, 5] {
        let added = sqlx::query(
            "INSERT INTO downloads(package_id, url, status, name, finished_at, created_at)
             VALUES (?, 'https://x.test/' || ?3, ?2, 'film.7z', ?3, 0)",
        )
        .bind(pkg)
        .bind(status::FINISHED)
        .bind(finished_at)
        .execute(&e.db)
        .await
        .unwrap();
        ids.push(added.last_insert_rowid());
    }
    let extracting = e.finished_package(pkg).await.unwrap();
    e.delete(&ids[..1]).await.unwrap();
    let other = e.finished_package(pkg).await.unwrap();
    e.package_finished_script_event(other).await;
    e.delete(&ids[1..]).await.unwrap();
    e.package_finished_script_event(extracting).await;
    settle().await;
    let count = appears(dir.path().join("out/count")).await;
    assert_eq!(count, "Film\n");
    e.shutdown().await;
}

/// Whoever deletes a wrong link does not want the machine to shut down.
#[tokio::test(flavor = "multi_thread")]
async fn deleting_the_last_download_is_not_the_end_of_the_queue() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "log.sh", LOG);
    let base = range_server(Arc::new(vec![7; 4 << 20]), Arc::default()).await;
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(&e, "log.sh", true, "queue.started,queue.finished").await;
    let slow = |kib| Settings {
        speed_limit_kib: kib,
        ..e.settings()
    };
    let events = || std::fs::read_to_string(out.join("events")).unwrap_or_default();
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
        e.queue_finished_script_event().await;
        settle().await;
        assert_eq!(events(), before);
    }
    // One that finishes tells it as ever.
    e.update_settings(slow(0)).await.unwrap();
    add(&e, &base, "Done", &["file.bin"]).await;
    appears(out.join("queue.finished.done")).await;
    let end = "queue.started\nqueue.started\nqueue.started\nqueue.finished\n";
    assert_eq!(events(), end);
    e.shutdown().await;
}
