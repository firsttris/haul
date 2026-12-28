//! The status of a whole package, and that no extraction is lost between the last file and it.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request};
use tower::ServiceExt;

use super::engine_tests::engine_with;
use super::package_state::{PackageState, PackageStatus};
use super::{extract, worker, Engine};
use crate::db::{self, status};
use crate::plugins::PluginManager;

async fn engine(dir: &Path) -> Arc<Engine> {
    engine_with(dir, PluginManager::new(vec![], None)).await
}

/// A file as the tests describe it: status, size and loaded bytes.
type File = (&'static str, Option<i64>, i64);

/// In the Linksammler, where the scheduler leaves the downloads alone, unless `started`.
async fn package(e: &Engine, started: bool, extract: Option<&str>, files: &[File]) -> i64 {
    let pkg: i64 = sqlx::query_scalar(
        "INSERT INTO packages(name, target_dir, collector, extract, created_at)
         VALUES ('Film', 'Quasarr/Film', ?, ?, 0) RETURNING id",
    )
    .bind(!started)
    .bind(extract)
    .fetch_one(&e.db)
    .await
    .unwrap();
    for (i, (status, size, done)) in files.iter().enumerate() {
        sqlx::query(
            "INSERT INTO downloads(package_id, url, status, name, size, bytes_done, retry_at, created_at)
             VALUES (?, ?, ?, ?, ?, ?, 9000000000000, 0)",
        )
        .bind(pkg)
        .bind(format!("https://x.test/{i}"))
        .bind(status)
        .bind(format!("film.{i}.bin"))
        .bind(size)
        .bind(done)
        .execute(&e.db)
        .await
        .unwrap();
    }
    pkg
}

async fn state(e: &Engine, pkg: i64) -> PackageState {
    let mut tx = e.db.begin().await.unwrap();
    let p: db::Package = sqlx::query_as("SELECT * FROM packages WHERE id = ?")
        .bind(pkg)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let d: Vec<db::Download> = sqlx::query_as("SELECT * FROM downloads WHERE package_id = ?")
        .bind(pkg)
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    e.package_state(&p, &d)
}

#[tokio::test]
async fn one_status_for_the_whole_package() {
    use PackageStatus::*;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let done: File = (status::FINISHED, Some(10), 10);
    let of = |status: &'static str| -> File { (status, Some(10), 0) };
    let cases: [(bool, Option<&str>, Vec<File>, PackageStatus); 16] = [
        (false, None, vec![of(status::COLLECTED)], Collected),
        (false, None, vec![of(status::CRAWLING), done], Crawling),
        (true, None, vec![of(status::CRAWLING), done], Crawling),
        (true, None, vec![of(status::QUEUED), done], Queued),
        (true, None, vec![of(status::RESOLVING), done], Downloading),
        // While something still loads, a failed or paused file does not decide.
        (
            true,
            None,
            vec![of(status::DOWNLOADING), of(status::FAILED)],
            Downloading,
        ),
        (
            true,
            None,
            vec![of(status::QUEUED), of(status::FAILED)],
            Queued,
        ),
        (
            true,
            None,
            vec![of(status::PAUSED), of(status::FAILED)],
            Paused,
        ),
        (true, None, vec![of(status::FAILED), done], Failed),
        // Offline when the package was started: left behind.
        (true, None, vec![of(status::COLLECTED), done], Failed),
        (true, Some("pending"), vec![done], Extracting),
        (true, Some("running"), vec![done], Extracting),
        (true, Some("failed"), vec![done], Failed),
        (true, Some("done"), vec![done], Finished),
        (true, None, vec![done], Finished),
        (true, None, vec![], Paused),
    ];
    for (started, extract, files, want) in cases {
        let pkg = package(&e, started, extract, &files).await;
        let got = state(&e, pkg).await.status;
        assert_eq!(got, want, "started={started} {extract:?} {files:?}");
        // The engine runs too: nothing of an earlier case may take a slot.
        sqlx::query("DELETE FROM packages")
            .execute(&e.db)
            .await
            .unwrap();
    }
    e.shutdown().await;
}

/// `GET /api/packages` as a program reads it, with an API token.
#[tokio::test]
async fn the_api_tells_status_folder_speed_and_time_left() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    // No scheduler and no ticker: the speed below stays as it is set.
    e.shutdown().await;
    db::set_setting(&e.db, "auth.api_token", &crate::crypto::sha256_hex("t"))
        .await
        .unwrap();
    let files = [
        (status::DOWNLOADING, Some(1000), 400),
        (status::QUEUED, Some(500), 0),
        (status::FINISHED, Some(300), 300),
    ];
    let pkg = package(&e, true, None, &files).await;
    let loading = e.package_ids(pkg).await.unwrap()[0];
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let captchas = Arc::new(crate::captcha::Captchas::new(e.events.clone()));
    let app = Arc::new(crate::api::App {
        engine: e.clone(),
        captchas,
        login_limiter: Default::default(),
        setup_code: Default::default(),
        pairing: Default::default(),
    });
    let router = crate::api::router(app);
    let read = || async {
        let req = Request::get("/packages")
            .header(header::AUTHORIZATION, "Bearer t")
            .body(Body::empty())
            .unwrap();
        let body = router.clone().oneshot(req).await.unwrap().into_body();
        let bytes = axum::body::to_bytes(body, 1 << 20).await.unwrap();
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()[0].take()
    };

    e.speeds.lock().unwrap().insert(loading, 100);
    let p = read().await;
    assert_eq!(p["status"], "downloading");
    assert_eq!(p["speed"], 100);
    assert_eq!(p["eta"], 11); // 600 + 500 bytes, the finished file does not count
    let folder = e.cfg.done_dir.join("Quasarr/Film").display().to_string();
    assert_eq!(p["folder"], folder);
    assert_eq!(p["downloads"].as_array().unwrap().len(), 3);

    // Standing still, or a size the hoster does not tell: no guess.
    e.speeds.lock().unwrap().clear();
    assert_eq!(read().await["eta"], serde_json::Value::Null);
    e.speeds.lock().unwrap().insert(loading, 100);
    sqlx::query("UPDATE downloads SET size = NULL WHERE status = 'queued'")
        .execute(&e.db)
        .await
        .unwrap();
    assert_eq!(read().await["eta"], serde_json::Value::Null);
}

/// A failed file, or one offline at the start, loads no more: the others' time left stands
/// without it, also when its size was never known.
#[tokio::test]
async fn the_time_left_is_that_of_the_files_that_still_load() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    e.shutdown().await;
    for gone in [
        (status::FAILED, Some(9000), 0),
        (status::FAILED, None, 0),
        (status::COLLECTED, None, 0),
    ] {
        let pkg = package(
            &e,
            true,
            None,
            &[(status::DOWNLOADING, Some(1000), 400), gone],
        )
        .await;
        let loading = e.package_ids(pkg).await.unwrap()[0];
        e.speeds.lock().unwrap().insert(loading, 100);
        assert_eq!(state(&e, pkg).await.eta, Some(6), "{gone:?}");
    }
}

fn seven() -> Option<String> {
    extract::available_tools()
        .into_iter()
        .map(|t| t.describe())
        .find(|p| p.ends_with("7z") || p.ends_with("7zz") || p.ends_with("7za"))
}

/// Ends the package's only download with `name`, an archive or not, like the worker does.
async fn finish_only_file(e: &Arc<Engine>, seven: &str, dir: &Path, pkg: i64, name: &str) {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let file = dir.join("src").join(name);
    std::fs::write(dir.join("src/film.txt"), "film").unwrap();
    if name.ends_with(".7z") {
        let ok = std::process::Command::new(seven)
            .current_dir(dir.join("src"))
            .args(["a", name, "film.txt"])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(ok);
    } else {
        std::fs::write(&file, "plain").unwrap();
    }
    let p = db::get_package(&e.db, pkg).await.unwrap().unwrap();
    let d = db::package_downloads(&e.db, pkg).await.unwrap().remove(0);
    let size = std::fs::metadata(&file).unwrap().len();
    let ended = worker::finish_file(e, &d, p, &file, name.into(), size, &Default::default()).await;
    assert!(ended.is_ok());
}

/// Whoever asks between the last file and the extraction must not read `finished`.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_is_not_finished_before_its_extraction() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let extracted = e.cfg.done_dir.join("Quasarr/Film/film.txt");
    for (name, archive) in [("film.7z", true), ("film.mkv", false)] {
        let pkg = package(&e, true, None, &[(status::PAUSED, None, 0)]).await;
        finish_only_file(&e, &seven, dir.path(), pkg, name).await;
        for _ in 0..1000 {
            let got = state(&e, pkg).await.status;
            if got == PackageStatus::Finished {
                break;
            }
            assert_eq!(got, PackageStatus::Extracting, "{name}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(state(&e, pkg).await.status, PackageStatus::Finished);
        assert_eq!(extracted.exists(), archive, "{name}");
        let p = db::get_package(&e.db, pkg).await.unwrap().unwrap();
        assert_eq!(p.extract.as_deref(), archive.then_some("done"), "{name}");
        let _ = std::fs::remove_file(&extracted);
    }
    e.shutdown().await;
}

/// The package's own `autoExtract` counts for that too, not only the setting.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_with_its_own_auto_extract_is_not_finished_before_its_extraction() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let folder = e.cfg.done_dir.join("Quasarr/Film");
    for own in [true, false] {
        let users = db::Settings {
            auto_extract: !own,
            ..e.settings()
        };
        e.update_settings(users).await.unwrap();
        let pkg = package(&e, true, None, &[(status::PAUSED, None, 0)]).await;
        sqlx::query("UPDATE packages SET auto_extract = ? WHERE id = ?")
            .bind(own)
            .bind(pkg)
            .execute(&e.db)
            .await
            .unwrap();
        finish_only_file(&e, &seven, dir.path(), pkg, "film.7z").await;
        let first = state(&e, pkg).await.status;
        let extracted = folder.join("film.txt").exists();
        if own {
            assert!(first == PackageStatus::Extracting || extracted, "{first:?}");
        } else {
            assert_eq!(first, PackageStatus::Finished);
        }
        for _ in 0..1000 {
            if state(&e, pkg).await.status == PackageStatus::Finished {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(folder.join("film.txt").exists(), own);
        let _ = std::fs::remove_dir_all(&folder);
    }
    e.shutdown().await;
}

/// The server stopped after the last file was saved and before its extraction began: the next
/// start extracts it. Before, the package stayed packed for good.
#[tokio::test(flavor = "multi_thread")]
async fn an_extraction_that_never_began_comes_after_a_restart() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let pkg = package(&e, true, None, &[(status::PAUSED, None, 0)]).await;
    finish_only_file(&e, &seven, dir.path(), pkg, "film.7z").await;
    let extracted = e.cfg.done_dir.join("Quasarr/Film/film.txt");
    for _ in 0..1000 {
        if state(&e, pkg).await.status == PackageStatus::Finished {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    e.shutdown().await;
    // Back to what the database holds right after the last file (see `finish_file`).
    std::fs::remove_file(&extracted).unwrap();
    sqlx::query("UPDATE packages SET extract = NULL")
        .execute(&e.db)
        .await
        .unwrap();
    let mut db = e.db.acquire().await.unwrap();
    extract::expect_extraction(&mut db, pkg, true)
        .await
        .unwrap();
    drop(db);

    let e = engine(dir.path()).await;
    for _ in 0..1000 {
        if state(&e, pkg).await.status == PackageStatus::Finished {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(extracted.is_file());
    e.shutdown().await;
}
