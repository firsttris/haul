//! Several archives in one package: each one stands for itself.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::captcha::Captchas;
use crate::db::{self, status, Settings};
use crate::engine::early_tests::{archive, download, package, state};
use crate::engine::engine_tests::engine_with;
use crate::engine::script_extract_tests::seven;
use crate::engine::{extract, Engine};
use crate::events::Events;
use crate::plugins::PluginManager;

async fn engine(dir: &Path) -> (Arc<Engine>, Arc<Captchas>) {
    let plugins = PluginManager::new(vec![], None);
    let captchas = Arc::new(Captchas::new(Events::new()));
    plugins.set_captchas(captchas.clone());
    let e = engine_with(dir, plugins).await;
    std::fs::create_dir_all(e.cfg.done_dir.join("Season")).unwrap();
    (e, captchas)
}

/// The second of three archives is damaged: the others are extracted, and only it stays, on the
/// disk and in the list.
#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_archive_does_not_keep_the_others_packed() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = engine(dir.path()).await;
    e.update_settings(Settings {
        delete_archives: true,
        remove_archive_downloads: true,
        ..e.settings()
    })
    .await
    .unwrap();
    let folder = e.cfg.done_dir.join("Season");
    let pkg = package(&e).await;
    for name in ["e1", "e2", "e3"] {
        for volume in archive(&e, &seven, dir.path(), name) {
            download(&e, pkg, &volume, status::FINISHED).await;
        }
    }
    let damaged = folder.join("e2.7z.001");
    let mut bytes = std::fs::read(&damaged).unwrap();
    bytes[500..600].fill(0);
    std::fs::write(&damaged, bytes).unwrap();

    let error = e.extract_package(pkg).await.unwrap_err().to_string();
    assert!(error.contains("e2.7z.001"), "{error}");
    assert!(!error.contains("e1.7z") && !error.contains("e3.7z"));
    assert_eq!(state(&e, pkg).await, (Some("failed".into()), true));
    let mut files = crate::files::file_names(&folder);
    files.sort();
    assert_eq!(files, ["e1.txt", "e2.7z.001", "e2.7z.002", "e3.txt"]);
    let listed = db::package_downloads(&e.db, pkg).await.unwrap();
    let listed: Vec<_> = listed.into_iter().map(|d| d.name).collect();
    assert_eq!(listed, ["e2.7z.001", "e2.7z.002"]);
    e.shutdown().await;
}

/// Who does not answer the question for the first archive is not asked for each of the others.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_nobody_answers_comes_once() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (e, captchas) = engine(dir.path()).await;
    let pkg = package(&e).await;
    std::fs::write(dir.path().join("film.txt"), "film").unwrap();
    for name in ["e1.7z", "e2.7z"] {
        let ok = std::process::Command::new(&seven)
            .current_dir(dir.path())
            .args(["a", "-psecret"])
            .arg(e.cfg.done_dir.join("Season").join(name))
            .arg("film.txt")
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(ok);
        download(&e, pkg, name, status::FINISHED).await;
    }
    let run = tokio::spawn({
        let e = e.clone();
        async move { e.extract_package(pkg).await }
    });
    let mut asked = 0;
    while !run.is_finished() {
        for question in captchas.list() {
            asked += 1;
            captchas.cancel(&question.id);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(asked, 1);
    let error = run.await.unwrap().unwrap_err().to_string();
    assert!(
        error.contains("e1.7z") && error.contains("e2.7z"),
        "{error}"
    );
    e.shutdown().await;
}

/// Packs `file`, which contains its own name, into `archive`.
fn pack(seven: &str, dir: &Path, archive: &Path, file: &str) {
    std::fs::write(dir.join(file), file).unwrap();
    let ok = std::process::Command::new(seven)
        .current_dir(dir)
        .arg("a")
        .arg(archive)
        .arg(file)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(ok);
}

/// Two archives whose names differ only in case: both are extracted before "Delete archives"
/// removes them.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn archives_that_differ_in_case_are_both_extracted() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = engine(dir.path()).await;
    let settings = Settings {
        delete_archives: true,
        ..e.settings()
    };
    e.update_settings(settings).await.unwrap();
    let folder = e.cfg.done_dir.join("Season");
    let pkg = package(&e).await;
    for (name, file) in [("A.zip", "one.txt"), ("a.zip", "two.txt")] {
        pack(&seven, dir.path(), &folder.join(name), file);
        download(&e, pkg, name, status::FINISHED).await;
    }
    e.extract_package(pkg).await.unwrap();
    let mut files = crate::files::file_names(&folder);
    files.sort();
    assert_eq!(files, ["one.txt", "two.txt"]);
    e.shutdown().await;
}

/// An archive with a file of its own name inside: what came out of it stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_named_like_its_archive_is_kept() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = engine(dir.path()).await;
    let settings = Settings {
        delete_archives: true,
        ..e.settings()
    };
    e.update_settings(settings).await.unwrap();
    let folder = e.cfg.done_dir.join("Season");
    let pkg = package(&e).await;
    pack(&seven, dir.path(), &folder.join("Film.7z"), "Film.7z");
    download(&e, pkg, "Film.7z", status::FINISHED).await;
    e.extract_package(pkg).await.unwrap();
    let kept = std::fs::read_to_string(folder.join("Film.7z")).unwrap();
    assert_eq!(kept, "Film.7z");
    e.shutdown().await;
}

/// On a file system that ignores case `film.7z` out of `Film.7z` takes the archive's place: it
/// is not deleted then, nor anywhere else.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_named_like_its_archive_but_for_the_case_is_kept() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = engine(dir.path()).await;
    let settings = Settings {
        delete_archives: true,
        ..e.settings()
    };
    e.update_settings(settings).await.unwrap();
    let folder = e.cfg.done_dir.join("Season");
    let pkg = package(&e).await;
    pack(&seven, dir.path(), &folder.join("Film.7z"), "film.7z");
    download(&e, pkg, "Film.7z", status::FINISHED).await;
    e.extract_package(pkg).await.unwrap();
    assert!(folder.join("Film.7z").exists());
    e.shutdown().await;
}
