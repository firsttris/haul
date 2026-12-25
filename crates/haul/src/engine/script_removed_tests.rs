//! `package.finished` when the extraction takes the archives' downloads off the list (#189).

use super::engine_tests::engine_with;
use super::script_extract_tests::{package_with_archive, seven};
use super::script_tests::{appears, choose, script, settle};
use super::{extract, Engine};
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
