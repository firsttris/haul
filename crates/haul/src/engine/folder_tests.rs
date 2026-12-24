//! Changing the folder of a package that has started already.

use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

use super::engine_tests::{engine_with, range_server, wait_for};
use super::{AddLinks, Engine};
use crate::db::{self, status};
use crate::plugins::PluginManager;

async fn engine(dir: &Path) -> Arc<Engine> {
    let e = engine_with(dir, PluginManager::new(vec![], None)).await;
    let mut settings = e.settings();
    settings.auto_extract = false;
    e.update_settings(settings).await.unwrap();
    e
}

/// A package in the folder `Old` with `files` that are finished.
async fn finished(e: &Arc<Engine>, files: &[&str]) -> i64 {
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

fn write(e: &Engine, rel: &str, text: &str) {
    let path = e.done_dir().join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read(e: &Engine, rel: &str) -> Option<String> {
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
        sqlx::query("UPDATE packages SET extract = ?")
            .bind(state)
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
