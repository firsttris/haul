//! Extraction settings that a package brings along (`POST /api/links`).

use std::path::Path;
use std::sync::Arc;

use crate::db::{self, status, Settings};
use crate::engine::engine_tests::engine_with;
use crate::engine::{extract, AddLinks, Engine};
use crate::plugins::PluginManager;

pub(super) fn seven() -> Option<String> {
    extract::available_tools()
        .into_iter()
        .map(|t| t.describe())
        .find(|p| p.ends_with("7z") || p.ends_with("7zz") || p.ends_with("7za"))
}

/// Adds a package as a program does; its archive (protected with `secret` if so) is there.
pub(super) async fn package(
    e: &Arc<Engine>,
    seven: &str,
    dir: &Path,
    name: &str,
    protected: bool,
    options: &str,
) -> i64 {
    let mut body: serde_json::Value = serde_json::from_str(options).unwrap();
    // Nobody listens there: the check of the link ends at once.
    body["links"] = format!("http://127.0.0.1:9/{name}.7z").into();
    body["packageName"] = name.into();
    let req: AddLinks = serde_json::from_value(body).unwrap();
    let pkg = e.add_links(req).await.unwrap();
    sqlx::query("UPDATE packages SET collector = 0 WHERE id = ?")
        .bind(pkg)
        .execute(&e.db)
        .await
        .unwrap();
    sqlx::query("UPDATE downloads SET status = ?, name = ? WHERE package_id = ?")
        .bind(status::FINISHED)
        .bind(format!("{name}.7z"))
        .bind(pkg)
        .execute(&e.db)
        .await
        .unwrap();
    let folder = e.cfg.done_dir.join(name);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(dir.join("film.txt"), "film").unwrap();
    let ok = std::process::Command::new(seven)
        .current_dir(dir)
        .arg("a")
        .args(protected.then_some("-psecret"))
        .arg(folder.join(format!("{name}.7z")))
        .arg("film.txt")
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(ok);
    pkg
}

#[tokio::test(flavor = "multi_thread")]
async fn a_package_brings_its_own_extraction_settings() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    // The user's own choice: extract nothing, keep the archives.
    let users = Settings {
        auto_extract: false,
        ..e.settings()
    };
    e.update_settings(users).await.unwrap();
    let there = |file: &str| e.cfg.done_dir.join(file).exists();

    let own = r#"{"autoExtract": true, "deleteArchives": true}"#;
    let a = package(&e, &seven, dir.path(), "A", false, own).await;
    e.clone().on_download_finished(a).await;
    assert!(there("A/film.txt"));
    assert!(!there("A/A.7z"), "deleteArchives of the package");

    // Without options the settings count, also after another package brought its own.
    let b = package(&e, &seven, dir.path(), "B", false, "{}").await;
    e.clone().on_download_finished(b).await;
    assert!(!there("B/film.txt"));
    e.extract_package(b).await.unwrap();
    assert!(there("B/film.txt") && there("B/B.7z"));

    // And the other way round: `false` holds against a setting that is on.
    let on = Settings {
        auto_extract: true,
        delete_archives: true,
        remove_archive_downloads: true,
        ..e.settings()
    };
    e.update_settings(on).await.unwrap();
    let keep = r#"{"deleteArchives": false, "removeArchiveDownloads": false}"#;
    let c = package(&e, &seven, dir.path(), "C", false, keep).await;
    e.clone().on_download_finished(c).await;
    assert!(there("C/film.txt") && there("C/C.7z"));
    assert_eq!(e.package_ids(c).await.unwrap().len(), 1);
    let off = r#"{"autoExtract": false}"#;
    let d = package(&e, &seven, dir.path(), "D", false, off).await;
    e.clone().on_download_finished(d).await;
    assert!(!there("D/film.txt"));
    e.shutdown().await;
}

/// A program that runs alone gets the failure instead of a question nobody answers.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_can_fail_instead_of_asking_for_the_password() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let plugins = PluginManager::new(vec![], None);
    let captchas = Arc::new(crate::captcha::Captchas::new(crate::events::Events::new()));
    plugins.set_captchas(captchas.clone());
    let e = engine_with(dir.path(), plugins).await;
    assert!(e.settings().ask_archive_password);
    let quiet = r#"{"askArchivePassword": false}"#;
    let pkg = package(&e, &seven, dir.path(), "P", true, quiet).await;
    let extraction = e.extract_package(pkg);
    let ended = tokio::time::timeout(std::time::Duration::from_secs(20), extraction).await;
    assert!(ended.expect("it asks for the password").is_err());
    assert!(captchas.list().is_empty());
    e.shutdown().await;
}

/// "Clear finished" takes a package off the list while its extraction still runs: what it
/// brought along holds to the end.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_taken_off_the_list_while_extracting_keeps_its_options() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let plugins = PluginManager::new(vec![], None);
    let captchas = Arc::new(crate::captcha::Captchas::new(crate::events::Events::new()));
    plugins.set_captchas(captchas.clone());
    let e = engine_with(dir.path(), plugins).await;
    // The setting is the opposite of what the package wants, both ways.
    for (name, own, kept) in [("Keep", false, true), ("Drop", true, false)] {
        let users = Settings {
            delete_archives: !own,
            ..e.settings()
        };
        e.update_settings(users).await.unwrap();
        e.set_archive_passwords(vec![]).await.unwrap();
        let options = format!(r#"{{"deleteArchives": {own}}}"#);
        let pkg = package(&e, &seven, dir.path(), name, true, &options).await;
        let job = tokio::spawn({
            let e = e.clone();
            async move { e.extract_package(pkg).await.map(|_| ()) }
        });
        // The question for the password holds the extraction until the package is gone.
        let question = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            loop {
                if let Some(q) = captchas.list().pop() {
                    break q;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        e.clear_finished(None).await.unwrap();
        assert!(db::get_package(&e.db, pkg).await.unwrap().is_none());
        assert!(captchas.solve(&question.id, &question.secret, "secret"));
        job.await.unwrap().unwrap();
        let folder = e.cfg.done_dir.join(name);
        assert!(folder.join("film.txt").exists());
        let archive = folder.join(format!("{name}.7z"));
        assert_eq!(archive.exists(), kept, "{name}");
    }
    e.shutdown().await;
}

/// Starting only some files moves them into a new package, which keeps the options.
#[tokio::test]
async fn a_package_started_in_parts_keeps_its_options() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let req = AddLinks {
        links: "http://127.0.0.1:9/a.7z http://127.0.0.1:9/b.7z".into(),
        auto_extract: Some(true),
        delete_archives: Some(true),
        remove_archive_downloads: Some(false),
        ask_archive_password: Some(false),
        source: Some("quasarr".into()),
        category: Some("movies".into()),
        external_id: Some("Quasarr_movies_1".into()),
        ..Default::default()
    };
    let pkg = e.add_links(req).await.unwrap();
    let first = e.package_ids(pkg).await.unwrap()[0];
    let started = e.start_selected(pkg, &[first]).await.unwrap();
    assert_ne!(started, pkg);
    let p = db::get_package(&e.db, started).await.unwrap().unwrap();
    assert_eq!(
        (p.auto_extract, p.delete_archives),
        (Some(true), Some(true))
    );
    assert_eq!(
        (p.remove_archive_downloads, p.ask_archive_password),
        (Some(false), Some(false))
    );
    assert_eq!(
        (p.source, p.category, p.external_id),
        (
            "quasarr".into(),
            Some("movies".into()),
            Some("Quasarr_movies_1".into())
        )
    );
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn package_extracts_nested_archives_without_scanning_existing_files() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let options = r#"{"autoExtract": true, "deleteArchives": true}"#;
    let id = package(&e, &seven, dir.path(), "Nested", false, options).await;
    let done = e.cfg.done_dir.join("Nested");
    let source = dir.path();
    std::fs::create_dir(source.join("sub")).unwrap();
    let pack = |archive: &Path, input: &str| {
        assert!(std::process::Command::new(&seven)
            .current_dir(source)
            .arg("a")
            .arg(archive)
            .arg(input)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap()
            .success());
    };
    pack(&source.join("sub/inner.7z"), "film.txt");
    pack(&done.join("Nested.7z"), "sub/inner.7z");
    std::fs::create_dir(done.join("sub")).unwrap();
    pack(&done.join("sub/unrelated.7z"), "film.txt");

    e.clone().on_download_finished(id).await;

    assert_eq!(
        std::fs::read_to_string(done.join("sub/film.txt")).unwrap(),
        "film"
    );
    assert!(!done.join("sub/inner.7z").exists());
    assert!(!done.join("Nested.7z").exists());
    assert!(done.join("sub/unrelated.7z").exists());
    e.shutdown().await;
}
