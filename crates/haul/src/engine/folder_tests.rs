//! Changing the folder of a package that has started already.

use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

use super::engine_tests::{engine_with, range_server, wait_for};
use super::{AddLinks, Engine};
use crate::db::{self, status};
use crate::plugins::PluginManager;

pub(super) async fn engine(dir: &Path) -> Arc<Engine> {
    let e = engine_with(dir, PluginManager::new(vec![], None)).await;
    let mut settings = e.settings();
    settings.auto_extract = false;
    e.update_settings(settings).await.unwrap();
    e
}

/// A package in the folder `Old` with `files` that are finished.
pub(super) async fn finished(e: &Arc<Engine>, files: &[&str]) -> i64 {
    let links: Vec<_> = files
        .iter()
        .map(|f| format!("http://127.0.0.1:9/{f}"))
        .collect();
    let pkg = e
        .add_links(AddLinks {
            links: links.join("\n"),
            target_dir: Some("Old".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    sqlx::query("UPDATE packages SET collector = 0 WHERE id = ?")
        .bind(pkg)
        .execute(&e.db)
        .await
        .unwrap();
    sqlx::query("UPDATE downloads SET status = ? WHERE package_id = ?")
        .bind(status::FINISHED)
        .bind(pkg)
        .execute(&e.db)
        .await
        .unwrap();
    for f in files {
        write(e, &format!("Old/{f}"), f);
    }
    pkg
}

pub(super) fn write(e: &Engine, rel: &str, text: &str) {
    let path = e.done_dir().join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

pub(super) fn read(e: &Engine, rel: &str) -> Option<String> {
    std::fs::read_to_string(e.done_dir().join(rel)).ok()
}

async fn folder(e: &Engine, pkg: i64) -> String {
    let pkg = db::get_package(&e.db, pkg).await.unwrap().unwrap();
    pkg.target_dir
}

#[tokio::test(flavor = "multi_thread")]
async fn finished_files_move_along_and_others_stay() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let pkg = finished(&e, &["a.bin", "b.bin", "gone.bin"]).await;
    sqlx::query("UPDATE downloads SET subdir = 'CD1/Extras' WHERE name = 'b.bin'")
        .execute(&e.db)
        .await
        .unwrap();
    std::fs::remove_file(e.done_dir().join("Old/b.bin")).unwrap();
    std::fs::remove_file(e.done_dir().join("Old/gone.bin")).unwrap();
    write(&e, "Old/CD1/Extras/b.bin", "b");
    write(&e, "Old/mine.txt", "mine");

    e.change_folder(pkg, "../Films/New").await.unwrap();
    assert_eq!(folder(&e, pkg).await, "Films/New");
    assert_eq!(read(&e, "Films/New/a.bin").as_deref(), Some("a.bin"));
    assert_eq!(read(&e, "Films/New/CD1/Extras/b.bin").as_deref(), Some("b"));
    assert_eq!(read(&e, "Old/mine.txt").as_deref(), Some("mine"));
    assert!(!e.done_dir().join("Old/CD1").exists(), "empty folders go");
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let pkg = finished(&e, &["a.bin", "b.bin"]).await;
    write(&e, "New/b.bin", "mine");
    let error = e.change_folder(pkg, "New").await.unwrap_err().to_string();
    assert!(error.contains("New/b.bin"), "{error}");
    assert_eq!(folder(&e, pkg).await, "Old");
    assert_eq!(read(&e, "Old/a.bin").as_deref(), Some("a.bin"));
    assert_eq!(read(&e, "New/b.bin").as_deref(), Some("mine"));
    assert_eq!(read(&e, "New/a.bin"), None);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_cannot_be_moved_brings_the_others_back() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let pkg = finished(&e, &["a.bin", "b.bin"]).await;
    // `New/Sub` is a file, so there can be no folder of that name.
    sqlx::query("UPDATE downloads SET subdir = 'Sub' WHERE name = 'b.bin'")
        .execute(&e.db)
        .await
        .unwrap();
    write(&e, "Old/Sub/b.bin", "b");
    write(&e, "New/Sub", "a file");
    e.change_folder(pkg, "New").await.unwrap_err();
    assert_eq!(folder(&e, pkg).await, "Old");
    assert_eq!(read(&e, "Old/a.bin").as_deref(), Some("a.bin"));
    assert_eq!(read(&e, "Old/Sub/b.bin").as_deref(), Some("b"));
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_package_that_is_or_was_extracted_stays() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let pkg = finished(&e, &["a.bin"]).await;
    for (state, says) in [
        ("pending", "server_api_extracting"),
        ("running", "server_api_extracting"),
        ("done", "server_package_extracted"),
    ] {
        sqlx::query("UPDATE packages SET extract = ?, extracted = ?")
            .bind(state)
            .bind(state == "done")
            .execute(&e.db)
            .await
            .unwrap();
        let error = e.change_folder(pkg, "New").await.unwrap_err().to_string();
        assert!(error.contains(says), "{state}: {error}");
        assert_eq!(read(&e, "Old/a.bin").as_deref(), Some("a.bin"));
    }
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_download_ends_in_the_new_folder() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let base = range_server(Arc::new(vec![7; 20 << 20]), Arc::new(AtomicU64::new(0))).await;
    let pkg = e
        .add_links(AddLinks {
            links: format!("{base}/file.bin"),
            target_dir: Some("Old".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    wait_for(&e, id, status::DOWNLOADING).await;
    e.change_folder(pkg, "New").await.unwrap();
    wait_for(&e, id, status::FINISHED).await;
    assert!(e.done_dir().join("New/file.bin").is_file());
    assert!(!e.done_dir().join("Old").exists());
    e.shutdown().await;
}

fn zip(dir: &Path, name: &str, inner: &str) {
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join(inner), inner).unwrap();
    let ok = std::process::Command::new("python3")
        .current_dir(&src)
        .args(["-I", "-m", "zipfile", "-c"])
        .arg(dir.join(name))
        .arg(inner)
        .status()
        .unwrap();
    assert!(ok.success());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_extracted_package_stays_also_without_its_archives() {
    let _path = super::extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let mut s = e.settings();
    s.delete_archives = true;
    e.update_settings(s).await.unwrap();
    let pkg = finished(&e, &["film.zip"]).await;
    zip(dir.path(), "film.zip", "film.mkv");
    std::fs::copy(
        dir.path().join("film.zip"),
        e.done_dir().join("Old/film.zip"),
    )
    .unwrap();
    e.extract_package(pkg).await.unwrap();
    assert_eq!(read(&e, "Old/film.mkv").as_deref(), Some("film.mkv"));
    assert_eq!(read(&e, "Old/film.zip"), None);
    let p = db::get_package(&e.db, pkg).await.unwrap().unwrap();
    assert_eq!(p.extract.as_deref(), Some("done"));
    e.change_folder(pkg, "New").await.unwrap_err();
    assert_eq!(folder(&e, pkg).await, "Old");
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_partly_extracted_package_stays() {
    let _path = super::extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let pkg = finished(&e, &["a.zip", "b.part1.rar", "b.part3.rar"]).await;
    zip(dir.path(), "a.zip", "film.mkv");
    std::fs::copy(dir.path().join("a.zip"), e.done_dir().join("Old/a.zip")).unwrap();
    // A volume is missing.
    assert!(e.extract_package(pkg).await.is_err());
    assert!(read(&e, "Old/film.mkv").is_some());
    e.change_folder(pkg, "New").await.unwrap_err();
    assert!(e.done_dir().join("Old/a.zip").is_file());
    e.shutdown().await;
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_long_copy_of_another_package_is_not_waited_for() {
    let dir = tempfile::tempdir().unwrap();
    let shm = tempfile::tempdir_in("/dev/shm").unwrap();
    let e = engine(dir.path()).await;
    let busy = finished(&e, &["big.bin"]).await;
    let fifo = shm.path().join("big");
    let copy = copying(&e, busy, fifo.clone(), "big.bin").await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let other = e
        .add_links(AddLinks {
            links: "http://127.0.0.1:9/other.bin".into(),
            target_dir: Some("Other".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let changed = e.change_folder(other, "Films").await;
    std::fs::write(&fifo, "x").unwrap();
    assert!(copy.await.unwrap());
    changed.expect("a package in the link grabber gets a new folder");
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_another_package_loaded_since_stays() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let first = finished(&e, &["a.bin"]).await;
    std::fs::remove_file(e.done_dir().join("Old/a.bin")).unwrap(); // deleted under "Done"
    let second = finished(&e, &["a.bin"]).await; // loaded again
    e.change_folder(first, "New").await.unwrap();
    assert!(
        read(&e, "Old/a.bin").is_some(),
        "file of the second package was taken"
    );
    e.change_folder(second, "Newer").await.unwrap();
    assert!(read(&e, "Newer/a.bin").is_some());
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_to_nowhere_is_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let pkg = finished(&e, &["a.bin"]).await;
    std::fs::create_dir_all(e.done_dir().join("New")).unwrap();
    std::os::unix::fs::symlink("/mnt/offline/a.bin", e.done_dir().join("New/a.bin")).unwrap();
    e.change_folder(pkg, "New").await.unwrap_err();
    assert!(std::fs::symlink_metadata(e.done_dir().join("New/a.bin"))
        .unwrap()
        .is_symlink());
    e.shutdown().await;
}

/// `name` of the package on its way from another disk: the copy from the pipe `fifo` lasts until
/// somebody writes to it.
#[cfg(target_os = "linux")]
async fn copying(
    e: &Arc<Engine>,
    pkg: i64,
    fifo: std::path::PathBuf,
    name: &'static str,
) -> tokio::task::JoinHandle<bool> {
    std::fs::remove_file(e.done_dir().join("Old").join(name)).unwrap();
    let d = db::package_downloads(&e.db, pkg).await.unwrap().remove(0);
    sqlx::query("UPDATE downloads SET status = 'downloading' WHERE id = ?")
        .bind(d.id)
        .execute(&e.db)
        .await
        .unwrap();
    let p = db::get_package(&e.db, pkg).await.unwrap().unwrap();
    assert!(std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());
    let e = e.clone();
    tokio::spawn(async move {
        super::worker::finish_file(&e, &d, p, &fifo, name.into(), 1, &Default::default())
            .await
            .is_ok()
    })
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_is_being_copied_ends_in_the_new_folder() {
    let dir = tempfile::tempdir().unwrap();
    let shm = tempfile::tempdir_in("/dev/shm").unwrap();
    let e = engine(dir.path()).await;
    let pkg = finished(&e, &["big.bin"]).await;
    let fifo = shm.path().join("big");
    let copy = copying(&e, pkg, fifo.clone(), "big.bin").await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let e2 = e.clone();
    let change = tokio::spawn(async move { e2.change_folder(pkg, "New").await });
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    std::fs::write(&fifo, "x").unwrap();
    assert!(copy.await.unwrap());
    change.await.unwrap().unwrap();
    assert_eq!(read(&e, "New/big.bin").as_deref(), Some("x"));
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_loaded_twice_moves_once() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let pkg = finished(&e, &["a.bin", "b.bin"]).await;
    sqlx::query("UPDATE downloads SET name = 'a.bin'")
        .execute(&e.db)
        .await
        .unwrap();
    e.change_folder(pkg, "New").await.unwrap();
    assert!(read(&e, "New/a.bin").is_some());
    e.shutdown().await;
}
