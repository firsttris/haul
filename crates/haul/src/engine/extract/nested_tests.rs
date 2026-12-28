//! Which archives out of an archive are extracted too.

use std::path::Path;

use super::package_extraction_tests::{package, seven};
use crate::engine::engine_tests::engine_with;
use crate::engine::extract;
use crate::plugins::PluginManager;

fn pack(seven: &str, dir: &Path, options: &[&str], archive: &Path, inputs: &[&str]) {
    let packed = std::process::Command::new(seven)
        .current_dir(dir)
        .arg("a")
        .args(options)
        .arg(archive)
        .args(inputs)
        .stdout(std::process::Stdio::null())
        .status();
    assert!(packed.unwrap().success());
}

/// `inner.7z.001` and `inner.7z.002` with `film.txt`.
fn split_film(seven: &str, dir: &Path) {
    std::fs::write(dir.join("film.txt"), "film".repeat(10)).unwrap();
    let split = ["-v100b", "-mx0"];
    pack(seven, dir, &split, &dir.join("inner.7z"), &["film.txt"]);
    assert!(dir.join("inner.7z.002").exists() && !dir.join("inner.7z.003").exists());
}

/// The archives of a program or a game belong to it: JD does not open them when an `.exe`, `.msi`
/// or `.bat` came out with them (`DeepExtractionBlacklistPatterns`).
#[tokio::test(flavor = "multi_thread")]
async fn the_archives_of_a_program_stay_packed() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let options = r#"{"autoExtract": true, "deleteArchives": true}"#;
    let id = package(&e, &seven, dir.path(), "Game", false, options).await;
    let done = e.cfg.done_dir.join("Game");
    let source = dir.path();
    std::fs::create_dir(source.join("data")).unwrap();
    pack(
        &seven,
        source,
        &[],
        &source.join("data/levels.zip"),
        &["film.txt"],
    );
    std::fs::write(source.join("Game.EXE"), "MZ").unwrap();
    pack(
        &seven,
        source,
        &[],
        &done.join("Game.7z"),
        &["Game.EXE", "data"],
    );

    e.clone().on_download_finished(id).await;

    assert!(done.join("Game.EXE").exists());
    assert!(done.join("data/levels.zip").exists(), "the game needs it");
    assert!(!done.join("data/film.txt").exists());
    assert!(!done.join("Game.7z").exists());
    e.shutdown().await;
}

/// One volume of the inner archive in each downloaded archive. JD looks for the volumes in the
/// folder (`FileArchiveFactory.createPartFileList`), not only among what the last archive held.
#[tokio::test(flavor = "multi_thread")]
async fn volumes_from_several_archives_are_one_nested_set() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let options = r#"{"autoExtract": true, "deleteArchives": true}"#;
    let id = package(&e, &seven, dir.path(), "A", false, options).await;
    sqlx::query(
        "INSERT INTO downloads (package_id, url, name, status, created_at)
         SELECT package_id, url || '2', 'B.7z', status, created_at FROM downloads",
    )
    .execute(&e.db)
    .await
    .unwrap();
    let done = e.cfg.done_dir.join("A");
    let source = dir.path();
    split_film(&seven, source);
    std::fs::remove_file(done.join("A.7z")).unwrap();
    for (outer, volume) in [("A.7z", "inner.7z.001"), ("B.7z", "inner.7z.002")] {
        pack(&seven, source, &[], &done.join(outer), &[volume]);
    }

    e.clone().on_download_finished(id).await;

    let mut files = crate::files::file_names(&done);
    files.sort();
    let state: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT extract, extract_error FROM packages")
            .fetch_one(&e.db)
            .await
            .unwrap();
    assert_eq!(files, ["film.txt"], "{state:?}");
    assert_eq!(state, (Some("done".into()), None));
    e.shutdown().await;
}

/// The archives of a package can be extracted one by one, as they arrive (`early.rs`): the first
/// volume is there from before.
#[tokio::test(flavor = "multi_thread")]
async fn a_volume_from_an_earlier_extraction_completes_a_nested_set() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let options = r#"{"autoExtract": true, "deleteArchives": true}"#;
    let id = package(&e, &seven, dir.path(), "A", false, options).await;
    let done = e.cfg.done_dir.join("A");
    let source = dir.path();
    split_film(&seven, source);
    std::fs::remove_file(done.join("A.7z")).unwrap();
    pack(&seven, source, &[], &done.join("A.7z"), &["inner.7z.002"]);
    std::fs::rename(source.join("inner.7z.001"), done.join("inner.7z.001")).unwrap();

    e.clone().on_download_finished(id).await;

    assert_eq!(crate::files::file_names(&done), ["film.txt"]);
    e.shutdown().await;
}
