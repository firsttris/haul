//! Archives extracted early (`early.rs`) and what comes at the end of the package: races, shared
//! folders, failures on the way (#188).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::early_tests::{
    archive, download, early_engine, finish, last_volume, package, season, state,
};
use super::script_removed_tests::waiting_7z;
use super::script_tests::{appears, settle};
use super::{extract, Active, HosterRoute};
use crate::db::{self, status, Settings};
use crate::events::Events;

fn log(dir: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(dir.join("out/log")).unwrap_or_default();
    text.lines().map(str::to_string).collect()
}

/// Puts an archive of one file, `<file's stem>.txt`, into the folder.
fn single(seven: &str, dir: &Path, folder: &Path, file: &str, args: &[&str]) {
    let text = format!("{}.txt", file.split('.').next().unwrap());
    std::fs::write(dir.join(&text), "text").unwrap();
    let ok = std::process::Command::new(seven)
        .current_dir(dir)
        .arg("a")
        .args(args)
        .arg(folder.join(file))
        .arg(&text)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(ok);
}

/// The last file ends in the moment in which the volumes of an earlier archive leave the list.
#[tokio::test(flavor = "multi_thread")]
async fn the_last_file_ends_while_the_extracted_volumes_leave_the_list() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let Some((e, seven)) = early_engine(dir.path(), |s| s.remove_archive_downloads = true).await
    else {
        return;
    };
    let pkg = season(&e, &seven, dir.path()).await;
    let first = db::package_downloads(&e.db, pkg).await.unwrap()[0].id;
    // Holds `delete` at its first volume, where it waits for the worker.
    let (gone, exited) = watch::channel(false);
    let cancel = CancellationToken::new();
    let task = tokio::spawn(async {});
    e.active.lock().unwrap().insert(
        first,
        Active {
            route: HosterRoute {
                hoster: "x.test".into(),
                proxy_id: None,
            },
            cancel: cancel.clone(),
            progress: Default::default(),
            exited,
            task: task.abort_handle(),
        },
    );
    let early = tokio::spawn(e.clone().on_download_finished(pkg));
    tokio::time::timeout(Duration::from_secs(20), cancel.cancelled())
        .await
        .expect("the volumes leave the list");
    let (e2, d2) = (e.clone(), dir.path().to_path_buf());
    let last = tokio::spawn(async move { last_volume(&e2, &d2, pkg).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    e.active.lock().unwrap().remove(&first);
    gone.send(true).unwrap();
    early.await.unwrap();
    last.await.unwrap();
    settle().await;
    assert!(e.cfg.done_dir.join("Season/e2.txt").exists());
    assert_eq!(log(dir.path()), ["extract.started", "package.finished"]);
    e.shutdown().await;
}

/// Two packages share a folder and an archive whose last two volumes end together: the end of
/// the one that did not extract it leaves the other archives in the folder alone.
async fn shared_archive(early: bool) {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let Some((e, seven)) = early_engine(dir.path(), |s| s.delete_archives = true).await else {
        return;
    };
    let settings = Settings {
        extract_early: early,
        ..e.settings()
    };
    e.update_settings(settings).await.unwrap();
    let folder = e.cfg.done_dir.join("Season");
    let one = archive(&e, &seven, dir.path(), "e1");
    let other = archive(&e, &seven, dir.path(), "other");
    let (a, b) = (package(&e).await, package(&e).await);
    download(&e, a, &one[0], status::FINISHED).await;
    download(&e, b, &one[1], status::FINISHED).await;
    download(&e, b, "e1.nfo", status::DOWNLOADING).await;

    e.clone().on_download_finished(b).await;
    assert_eq!(folder.join("e1.txt").exists(), early);
    let mut db = e.db.acquire().await.unwrap();
    extract::expect_extraction(&mut db, a, true).await.unwrap();
    drop(db);
    e.clone().on_download_finished(a).await;
    assert!(folder.join("e1.txt").exists());
    assert_eq!(state(&e, a).await, (Some("done".into()), true));
    assert!(
        !folder.join("other.txt").exists(),
        "extracted a foreign archive"
    );
    assert!(folder.join(&other[0]).exists(), "deleted a foreign archive");
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shared_archive_extracted_early_by_the_other_package() {
    shared_archive(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shared_archive_with_the_setting_off() {
    shared_archive(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn each_package_in_a_folder_tells_its_start_once() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let Some((e, seven)) = early_engine(dir.path(), |_| {}).await else {
        return;
    };
    std::fs::write(e.cfg.done_dir.join("Season/bad.7z"), b"7z but not really").unwrap();
    let (a, b) = (package(&e).await, package(&e).await);
    download(&e, a, "bad.7z", status::FINISHED).await;
    download(&e, a, "bad.nfo", status::DOWNLOADING).await;
    e.clone().on_download_finished(a).await;
    settle().await;
    assert_eq!(log(dir.path()), ["extract.started"]);

    for name in archive(&e, &seven, dir.path(), "e1") {
        download(&e, b, &name, status::FINISHED).await;
    }
    e.clone().on_download_finished(b).await;
    settle().await;
    let told = ["extract.started", "extract.started", "package.finished"];
    assert_eq!(log(dir.path()), told);

    finish(&e, a, "bad.nfo").await;
    settle().await;
    assert_eq!(log(dir.path())[3..], ["extract.failed"]);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_is_forgotten_with_its_package() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let Some((e, seven)) = early_engine(dir.path(), |_| {}).await else {
        return;
    };
    let folder = e.cfg.done_dir.join("Season");
    std::fs::write(folder.join("e1.7z.001"), b"7z but not really").unwrap();
    let old = package(&e).await;
    download(&e, old, "e1.7z.001", status::FINISHED).await;
    download(&e, old, "e1.nfo", status::DOWNLOADING).await;
    e.clone().on_download_finished(old).await;
    e.delete(&e.package_ids(old).await.unwrap()).await.unwrap();
    std::fs::remove_file(folder.join("e1.7z.001")).unwrap();

    let new = package(&e).await;
    for name in archive(&e, &seven, dir.path(), "e1") {
        download(&e, new, &name, status::FINISHED).await;
    }
    download(&e, new, "e1.nfo", status::DOWNLOADING).await;
    e.clone().on_download_finished(new).await;
    assert!(folder.join("e1.txt").exists());
    finish(&e, new, "e1.nfo").await;
    settle().await;
    let told = ["extract.started", "extract.started", "package.finished"];
    assert_eq!(log(dir.path()), told);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_folder_after_a_failure_does_not_tell_the_start_twice() {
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
    e.change_folder(pkg, "Elsewhere").await.unwrap();
    finish(&e, pkg, "bad.nfo").await;
    settle().await;
    assert_eq!(log(dir.path()), ["extract.started", "extract.failed"]);
    assert!(e.early.lock().await.is_empty());
    e.shutdown().await;
}

/// An archive of one file needs no names of the others.
#[tokio::test(flavor = "multi_thread")]
async fn an_unnamed_download_does_not_hold_back_a_single_file_archive() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let Some((e, seven)) = early_engine(dir.path(), |_| {}).await else {
        return;
    };
    let folder = e.cfg.done_dir.join("Season");
    single(&seven, dir.path(), &folder, "e1.zip", &[]);
    let pkg = package(&e).await;
    download(&e, pkg, "e1.zip", status::FINISHED).await;
    download(&e, pkg, "ry772kx58yfh", status::QUEUED).await;
    e.clone().on_download_finished(pkg).await;
    assert!(folder.join("e1.txt").exists());
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_password_question_while_the_package_loads() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let Some((e, seven)) = early_engine(dir.path(), |_| {}).await else {
        return;
    };
    let captchas = Arc::new(crate::captcha::Captchas::new(Events::new()));
    e.plugins.set_captchas(captchas.clone());
    let folder = e.cfg.done_dir.join("Season");
    single(&seven, dir.path(), &folder, "e1.7z", &["-psecret"]);
    let pkg = package(&e).await;
    download(&e, pkg, "e1.7z", status::FINISHED).await;
    download(&e, pkg, "e1.nfo", status::DOWNLOADING).await;
    let early = e.clone().on_download_finished(pkg);
    let ended = tokio::time::timeout(Duration::from_secs(10), early).await;
    assert!(ended.is_ok(), "asks: {}", captchas.list().len());
    assert_eq!(state(&e, pkg).await, (None, false));
    e.shutdown().await;
}

/// The package's own choice counts before the setting.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_that_is_not_to_be_extracted_stays_as_it_is() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let Some((e, seven)) = early_engine(dir.path(), |_| {}).await else {
        return;
    };
    let pkg = season(&e, &seven, dir.path()).await;
    sqlx::query("UPDATE packages SET auto_extract = 0 WHERE id = ?")
        .bind(pkg)
        .execute(&e.db)
        .await
        .unwrap();
    e.clone().on_download_finished(pkg).await;
    assert!(!e.cfg.done_dir.join("Season/e1.txt").exists());
    e.shutdown().await;
}

/// The end of the first package waits for the early extraction of the second one, which takes the
/// archive they share, and with it the first package, off the list.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_emptied_by_another_ones_early_extraction_is_finished() {
    let _path = extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let Some((e, seven)) = early_engine(dir.path(), |s| s.remove_archive_downloads = true).await
    else {
        return;
    };
    let one = archive(&e, &seven, dir.path(), "e1");
    let (a, b) = (package(&e).await, package(&e).await);
    download(&e, a, &one[0], status::FINISHED).await;
    download(&e, b, &one[1], status::FINISHED).await;
    download(&e, b, "e1.nfo", status::DOWNLOADING).await;
    let out = dir.path().join("out");
    waiting_7z(dir.path(), &seven);
    let second = tokio::spawn(e.clone().on_download_finished(b));
    appears(out.join("running")).await;
    let first = tokio::spawn(e.clone().on_download_finished(a));
    tokio::time::sleep(Duration::from_millis(200)).await;
    std::fs::write(out.join("go"), "").unwrap();
    second.await.unwrap();
    first.await.unwrap();
    std::env::remove_var("HAUL_7Z");
    settle().await;
    assert!(e.cfg.done_dir.join("Season/e1.txt").exists());
    assert!(db::get_package(&e.db, a).await.unwrap().is_none());
    assert_eq!(log(dir.path()), ["extract.started", "package.finished"]);
    e.shutdown().await;
}
