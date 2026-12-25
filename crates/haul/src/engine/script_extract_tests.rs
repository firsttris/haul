//! Scripts and the extraction: `package.finished` comes after it, `extract.failed` instead of it.

use std::path::Path;
use std::time::Duration;

use super::engine_tests::engine_with;
use super::script_tests::{appears, choose, script, settle, RECORD};
use super::{extract, Engine};
use crate::db::{self, status, Settings};
use crate::plugins::PluginManager;

/// A package whose archive is already in its folder, its download finished.
pub(super) async fn package_with_archive(
    e: &Engine,
    seven: &str,
    dir: &Path,
    archive_ok: bool,
) -> i64 {
    let pkg = sqlx::query(
        "INSERT INTO packages(name, target_dir, collector, created_at) VALUES ('Film', 'Film', 0, 0)",
    )
    .execute(&e.db)
    .await
    .unwrap()
    .last_insert_rowid();
    let folder = e.cfg.done_dir.join("Film");
    std::fs::create_dir_all(&folder).unwrap();
    if archive_ok {
        let src = dir.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("film.txt"), "film").unwrap();
        let ok = std::process::Command::new(seven)
            .current_dir(&src)
            .arg("a")
            .arg(folder.join("film.7z"))
            .arg("film.txt")
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(ok);
    } else {
        std::fs::write(folder.join("film.7z"), b"7z but not really").unwrap();
    }
    sqlx::query(
        "INSERT INTO downloads(package_id, url, status, name, finished_at, created_at)
         VALUES (?, 'https://x.test/film', ?, 'film.7z', 5, 0)",
    )
    .bind(pkg)
    .bind(status::FINISHED)
    .execute(&e.db)
    .await
    .unwrap();
    pkg
}

pub(super) fn seven() -> Option<String> {
    extract::available_tools()
        .into_iter()
        .map(|t| t.describe())
        .find(|p| p.ends_with("7z") || p.ends_with("7zz") || p.ends_with("7za"))
}

/// What it saw of the archive when `package.finished` came.
const SEES_EXTRACTED: &str = r#"if [ -f "$HAUL_PACKAGE_FOLDER/film.txt" ]; then echo extracted; else echo packed; fi >> "$OUT/seen"
touch "$OUT/$HAUL_EVENT.done""#;

#[tokio::test(flavor = "multi_thread")]
async fn a_package_is_finished_after_its_extraction() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "seen.sh", SEES_EXTRACTED);
    script(
        dir.path(),
        &out,
        "failed.sh",
        "touch \"$OUT/extract.failed.done\"",
    );
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(&e, "seen.sh", true, "package.finished").await;
    choose(&e, "failed.sh", true, "extract.failed").await;
    let pkg = package_with_archive(&e, &seven, dir.path(), true).await;

    e.clone().on_download_finished(pkg).await;
    appears(out.join("package.finished.done")).await;
    assert_eq!(appears(out.join("seen")).await, "extracted\n");
    settle().await;
    assert!(!out.join("extract.failed.done").exists());
    // The same finish is told once, also when the last downloads end together.
    e.clone().on_download_finished(pkg).await;
    settle().await;
    assert_eq!(
        std::fs::read_to_string(out.join("seen")).unwrap(),
        "extracted\n"
    );
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_extraction_is_its_own_event_and_no_finish() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "record.sh", RECORD);
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(&e, "record.sh", true, "package.finished,extract.failed").await;
    let pkg = package_with_archive(&e, &seven, dir.path(), false).await;

    e.clone().on_download_finished(pkg).await;
    appears(out.join("extract.failed.done")).await;
    let json: serde_json::Value =
        serde_json::from_str(&appears(out.join("extract.failed.json")).await).unwrap();
    assert_eq!(json["package"]["name"], "Film");
    assert!(
        json["error"].as_str().is_some_and(|e| !e.is_empty()),
        "{json}"
    );
    assert!(json.get("file").is_none());
    settle().await;
    assert!(!out.join("package.finished.done").exists());
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_extraction_the_package_is_finished_at_once() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "seen.sh", SEES_EXTRACTED);
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(&e, "seen.sh", true, "package.finished").await;
    e.update_settings(Settings {
        auto_extract: false,
        ..e.settings()
    })
    .await
    .unwrap();
    let pkg = package_with_archive(&e, &seven, dir.path(), true).await;
    e.clone().on_download_finished(pkg).await;
    appears(out.join("package.finished.done")).await;
    assert_eq!(appears(out.join("seen")).await, "packed\n");
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_finished_later_finishes_the_package_again() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "count.sh", "echo x >> \"$OUT/count\"");
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(&e, "count.sh", true, "package.finished").await;
    let pkg = sqlx::query(
        "INSERT INTO packages(name, target_dir, collector, created_at) VALUES ('P', 'P', 0, 0)",
    )
    .execute(&e.db)
    .await
    .unwrap()
    .last_insert_rowid();
    let add = |at: i64| {
        sqlx::query(
            "INSERT INTO downloads(package_id, url, status, name, finished_at, created_at)
             VALUES (?, 'https://x.test/a', ?, 'a.txt', ?, 0)",
        )
        .bind(pkg)
        .bind(status::FINISHED)
        .bind(at)
        .execute(&e.db)
    };
    add(10).await.unwrap();
    // Two downloads ending together ask twice.
    tokio::join!(
        e.clone().on_download_finished(pkg),
        e.clone().on_download_finished(pkg)
    );
    appears(out.join("count")).await;
    settle().await;
    assert_eq!(std::fs::read_to_string(out.join("count")).unwrap(), "x\n");

    add(20).await.unwrap();
    e.clone().on_download_finished(pkg).await;
    for _ in 0..100 {
        if std::fs::read_to_string(out.join("count")).unwrap() == "x\nx\n" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        std::fs::read_to_string(out.join("count")).unwrap(),
        "x\nx\n"
    );
    let _ = db::get_package(&e.db, pkg).await;
    e.shutdown().await;
}

/// Two packages share a folder and a multi-volume archive. Without extraction nothing waits for
/// the other package's volume: the package whose files are all done is finished at once.
#[tokio::test(flavor = "multi_thread")]
async fn without_extraction_a_package_does_not_wait_for_volumes_of_another() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "seen.sh", SEES_EXTRACTED);
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(&e, "seen.sh", true, "package.finished").await;
    e.update_settings(Settings {
        auto_extract: false,
        ..e.settings()
    })
    .await
    .unwrap();
    let folder = e.cfg.done_dir.join("Film");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("film.part1.rar"), b"volume one").unwrap();
    let mut ids = Vec::new();
    for (name, file, state) in [
        ("First", "film.part1.rar", status::FINISHED),
        ("Second", "film.part2.rar", status::DOWNLOADING),
    ] {
        let pkg = sqlx::query(
            "INSERT INTO packages(name, target_dir, collector, created_at) VALUES (?, 'Film', 0, 0)",
        )
        .bind(name)
        .execute(&e.db)
        .await
        .unwrap()
        .last_insert_rowid();
        sqlx::query(
            "INSERT INTO downloads(package_id, url, status, name, finished_at, created_at)
             VALUES (?, ?, ?, ?, 5, 0)",
        )
        .bind(pkg)
        .bind(format!("https://x.test/{file}"))
        .bind(state)
        .bind(file)
        .execute(&e.db)
        .await
        .unwrap();
        ids.push(pkg);
    }
    e.clone().on_download_finished(ids[0]).await;
    tokio::time::timeout(
        Duration::from_secs(5),
        appears(out.join("package.finished.done")),
    )
    .await
    .expect("package.finished for the package whose files are all done");
    e.shutdown().await;
}
