//! Archives extracted while their package still loads (`early.rs`, #188).

use std::path::Path;
use std::sync::Arc;

use super::engine_tests::engine_with;
use super::script_extract_tests::seven;
use super::script_tests::{choose, script, settle};
use super::{extract, Engine};
use crate::db::{self, status, Settings};
use crate::plugins::PluginManager;

/// The engine with the setting on, a script that logs the events, and 7-Zip.
pub(super) async fn early_engine(
    dir: &Path,
    change: fn(&mut Settings),
) -> Option<(Arc<Engine>, String)> {
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return None;
    };
    let out = dir.join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir, &out, "log.sh", "echo \"$HAUL_EVENT\" >> \"$OUT/log\"");
    let e = engine_with(dir, PluginManager::new(vec![], None)).await;
    let events = "extract.started,extract.failed,package.finished";
    choose(&e, "log.sh", true, events).await;
    let mut settings = Settings {
        extract_early: true,
        ..e.settings()
    };
    change(&mut settings);
    e.update_settings(settings).await.unwrap();
    std::fs::create_dir_all(e.cfg.done_dir.join("Season")).unwrap();
    Some((e, seven))
}

/// Puts `<name>.7z.001`, `.002`, … with `<name>.txt` into the folder; the volumes' names.
pub(super) fn archive(e: &Engine, seven: &str, dir: &Path, name: &str) -> Vec<String> {
    let folder = e.cfg.done_dir.join("Season");
    let file = format!("{name}.txt");
    std::fs::write(dir.join(&file), [7u8; 1500]).unwrap();
    let ok = std::process::Command::new(seven)
        .current_dir(dir)
        .args(["a", "-mx0", "-v1000b"])
        .arg(folder.join(format!("{name}.7z")))
        .arg(&file)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let volumes: Vec<String> = (1..)
        .map(|i| format!("{name}.7z.{i:03}"))
        .take_while(|n| folder.join(n).exists())
        .collect();
    assert_eq!(volumes.len(), 2);
    volumes
}

pub(super) async fn package(e: &Engine) -> i64 {
    sqlx::query(
        "INSERT INTO packages(name, target_dir, collector, created_at)
         VALUES ('Season', 'Season', 0, 0)",
    )
    .execute(&e.db)
    .await
    .unwrap()
    .last_insert_rowid()
}

pub(super) async fn download(e: &Engine, pkg: i64, name: &str, state: &str) {
    sqlx::query(
        "INSERT INTO downloads(package_id, url, status, name, online, finished_at, created_at)
         VALUES (?, 'https://x.test/' || ?3, ?2, ?3, 'online', 5, 0)",
    )
    .bind(pkg)
    .bind(state)
    .bind(name)
    .execute(&e.db)
    .await
    .unwrap();
}

/// The file ends, and with it the package if it was the last.
pub(super) async fn finish(e: &Arc<Engine>, pkg: i64, name: &str) {
    let mut db = e.db.acquire().await.unwrap();
    sqlx::query("UPDATE downloads SET status = ? WHERE name = ?")
        .bind(status::FINISHED)
        .bind(name)
        .execute(&mut *db)
        .await
        .unwrap();
    extract::expect_extraction(&mut db, pkg, true)
        .await
        .unwrap();
    drop(db);
    e.clone().on_download_finished(pkg).await;
}

pub(super) async fn state(e: &Engine, pkg: i64) -> (Option<String>, bool) {
    let p = db::get_package(&e.db, pkg).await.unwrap().unwrap();
    (p.extract, p.extracted)
}

/// A package with two episodes; the last volume of the second still loads.
pub(super) async fn season(e: &Engine, seven: &str, dir: &Path) -> i64 {
    let one = archive(e, seven, dir, "e1");
    let two = archive(e, seven, dir, "e2");
    let pkg = package(e).await;
    for name in one.iter().chain(&two[..1]) {
        download(e, pkg, name, status::FINISHED).await;
    }
    download(e, pkg, &two[1], status::DOWNLOADING).await;
    // Not there while it loads.
    let folder = e.cfg.done_dir.join("Season");
    std::fs::rename(folder.join(&two[1]), dir.join(&two[1])).unwrap();
    pkg
}

/// The second episode's last volume arrives.
pub(super) async fn last_volume(e: &Arc<Engine>, dir: &Path, pkg: i64) {
    let to = e.cfg.done_dir.join("Season/e2.7z.002");
    std::fs::rename(dir.join("e2.7z.002"), to).unwrap();
    finish(e, pkg, "e2.7z.002").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_archive_is_extracted_while_the_rest_loads_and_only_once() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let Some((e, seven)) = early_engine(dir.path(), |_| {}).await else {
        return;
    };
    let folder = e.cfg.done_dir.join("Season");
    let pkg = season(&e, &seven, dir.path()).await;

    e.clone().on_download_finished(pkg).await;
    assert!(folder.join("e1.txt").exists());
    assert!(!folder.join("e2.txt").exists());
    assert_eq!(state(&e, pkg).await, (None, true));

    // Renamed or watched and deleted in the meantime: it does not come back.
    std::fs::remove_file(folder.join("e1.txt")).unwrap();
    last_volume(&e, dir.path(), pkg).await;
    assert!(folder.join("e2.txt").exists());
    assert!(!folder.join("e1.txt").exists());
    assert_eq!(state(&e, pkg).await, (Some("done".into()), true));
    settle().await;
    let log = std::fs::read_to_string(dir.path().join("out/log")).unwrap();
    assert_eq!(log, "extract.started\npackage.finished\n");
    // By hand everything is extracted again.
    e.extract_package(pkg).await.unwrap();
    assert!(folder.join("e1.txt").exists());
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn it_waits_for_the_whole_package_while_the_setting_is_off() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let Some((e, seven)) = early_engine(dir.path(), |s| s.extract_early = false).await else {
        return;
    };
    let pkg = season(&e, &seven, dir.path()).await;
    e.clone().on_download_finished(pkg).await;
    assert!(!e.cfg.done_dir.join("Season/e1.txt").exists());
    assert_eq!(state(&e, pkg).await, (None, false));
    e.shutdown().await;
}

/// Deleted archives free the disk on the way, and the end does not mistake another package's
/// archive in the same folder for its own.
#[tokio::test(flavor = "multi_thread")]
async fn the_end_leaves_other_archives_alone_when_its_own_are_deleted() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let Some((e, seven)) = early_engine(dir.path(), |s| s.delete_archives = true).await else {
        return;
    };
    let folder = e.cfg.done_dir.join("Season");
    let other = archive(&e, &seven, dir.path(), "other");
    let pkg = package(&e).await;
    for name in archive(&e, &seven, dir.path(), "e1") {
        download(&e, pkg, &name, status::FINISHED).await;
    }
    download(&e, pkg, "e1.nfo", status::DOWNLOADING).await;

    e.clone().on_download_finished(pkg).await;
    assert!(folder.join("e1.txt").exists());
    assert!(!folder.join("e1.7z.001").exists());

    finish(&e, pkg, "e1.nfo").await;
    assert_eq!(state(&e, pkg).await, (Some("done".into()), true));
    assert!(!folder.join("other.txt").exists());
    assert!(folder.join(&other[0]).exists());
    e.shutdown().await;
}

/// A link whose name is not known yet may be a further volume.
#[tokio::test(flavor = "multi_thread")]
async fn an_unnamed_download_holds_back_a_split_archive() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let Some((e, seven)) = early_engine(dir.path(), |_| {}).await else {
        return;
    };
    let pkg = package(&e).await;
    for name in archive(&e, &seven, dir.path(), "e1") {
        download(&e, pkg, &name, status::FINISHED).await;
    }
    download(&e, pkg, "ry772kx58yfh", status::QUEUED).await;
    e.clone().on_download_finished(pkg).await;
    assert!(!e.cfg.done_dir.join("Season/e1.txt").exists());
    e.shutdown().await;
}

/// A damaged archive is tried once on the way; the end says what is wrong.
#[tokio::test(flavor = "multi_thread")]
async fn a_failure_on_the_way_is_told_at_the_end() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let Some((e, _)) = early_engine(dir.path(), |_| {}).await else {
        return;
    };
    std::fs::write(e.cfg.done_dir.join("Season/bad.7z"), b"7z but not really").unwrap();
    let pkg = package(&e).await;
    download(&e, pkg, "bad.7z", status::FINISHED).await;
    download(&e, pkg, "bad.nfo", status::DOWNLOADING).await;
    e.clone().on_download_finished(pkg).await;
    assert_eq!(state(&e, pkg).await, (None, false));
    assert_eq!(e.early.lock().await.len(), 1);

    finish(&e, pkg, "bad.nfo").await;
    assert_eq!(state(&e, pkg).await, (Some("failed".into()), false));
    assert!(e.early.lock().await.is_empty());
    settle().await;
    let log = std::fs::read_to_string(dir.path().join("out/log")).unwrap();
    assert_eq!(log, "extract.started\nextract.failed\n");
    e.shutdown().await;
}

/// The last file ends while an earlier archive is still being extracted.
#[tokio::test(flavor = "multi_thread")]
async fn the_end_waits_for_an_archive_in_progress() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let Some((e, seven)) = early_engine(dir.path(), |s| s.remove_archive_downloads = true).await
    else {
        return;
    };
    let pkg = season(&e, &seven, dir.path()).await;
    tokio::join!(
        e.clone().on_download_finished(pkg),
        last_volume(&e, dir.path(), pkg)
    );
    let folder = e.cfg.done_dir.join("Season");
    assert!(folder.join("e1.txt").exists() && folder.join("e2.txt").exists());
    assert!(db::get_package(&e.db, pkg).await.unwrap().is_none());
    settle().await;
    let log = std::fs::read_to_string(dir.path().join("out/log")).unwrap();
    assert_eq!(log, "extract.started\npackage.finished\n");
    e.shutdown().await;
}
