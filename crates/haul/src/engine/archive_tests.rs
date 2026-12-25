//! Which archives are extracted when, and what stays of them.

use super::engine_tests::{engine, engine_with};
use super::*;

/// Only the checked files of a Linksammler package start: they move into a new package
/// with the same name, folder and archive passwords; the others stay in the Linksammler.
/// The Linksammler's one password field is the download password and the first archive
/// password; given lists and download passwords stay as they are.
#[tokio::test]
async fn one_password_serves_download_and_archive() {
    let _path = super::extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let add = |password: Option<&str>, passwords: Option<&str>, download: Option<&str>| {
        let e = e.clone();
        let (password, passwords, download) = (
            password.map(str::to_string),
            passwords.map(str::to_string),
            download.map(str::to_string),
        );
        async move {
            let pkg = e
                .add_links(AddLinks {
                    links: "http://127.0.0.1:9/a.rar".into(),
                    password,
                    passwords,
                    download_password: download,
                    ..Default::default()
                })
                .await
                .unwrap();
            let p = db::get_package(&e.db, pkg).await.unwrap().unwrap();
            let id = e.package_ids(pkg).await.unwrap()[0];
            let d = db::get_download(&e.db, id).await.unwrap().unwrap();
            (p.passwords, d.password)
        }
    };
    assert_eq!(
        add(Some(" geheim "), None, None).await,
        (Some("geheim".into()), Some("geheim".into()))
    );
    assert_eq!(
        add(Some("geheim"), Some("alt\ngeheim"), Some("dl")).await,
        (Some("alt\ngeheim".into()), Some("dl".into()))
    );
    assert_eq!(
        add(Some("neu"), Some("alt"), None).await,
        (Some("neu\nalt".into()), Some("neu".into()))
    );
    assert_eq!(add(Some("  "), None, None).await, (None, None));
    e.shutdown().await;
}

/// Two packages in one folder (the Linksammler's "3 of 5" start): each extracts only the
/// archives it downloaded, so a half-downloaded one of the other package neither fails it
/// nor does the other package extract its archives a second time.
#[tokio::test(flavor = "multi_thread")]
async fn package_extracts_only_its_own_archives() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = extract::available_tools()
        .into_iter()
        .map(|t| t.describe())
        .find(|p| p.ends_with("7z") || p.ends_with("7zz") || p.ends_with("7za"))
    else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let folder = e.cfg.done_dir.join("Film");
    let src = dir.path().join("src");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&src).unwrap();
    let seven_a = |args: &[&str]| {
        let ok = std::process::Command::new(&seven)
            .current_dir(&src)
            .arg("a")
            .args(args)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(ok);
    };
    std::fs::write(src.join("film.txt"), "film").unwrap();
    seven_a(&[folder.join("Film.7z").to_str().unwrap(), "film.txt"]);
    // Bonus in two volumes (random data does not compress).
    let noise: Vec<u8> = (0..300_000u32)
        .map(|i| (i.wrapping_mul(2654435761) >> 7) as u8)
        .collect();
    std::fs::write(src.join("bonus.bin"), noise).unwrap();
    seven_a(&[
        "-v150k",
        "-mx0",
        src.join("Bonus.7z").to_str().unwrap(),
        "bonus.bin",
    ]);
    // Two packages with one folder, like the Linksammler's "3 of 5" start.
    let package = |name: &'static str, files: &'static [(&'static str, &'static str)]| {
        let e = e.clone();
        async move {
            let id = sqlx::query(
                "INSERT INTO packages(name, target_dir, collector, created_at) VALUES (?, 'Film', 0, 0)",
            )
            .bind(name)
            .execute(&e.db)
            .await
            .unwrap()
            .last_insert_rowid();
            for (file, st) in files {
                sqlx::query(
                    "INSERT INTO downloads(package_id, url, status, name, created_at) VALUES (?, ?, ?, ?, 0)",
                )
                .bind(id)
                .bind(format!("https://x.test/{file}"))
                .bind(st)
                .bind(file)
                .execute(&e.db)
                .await
                .unwrap();
            }
            id
        }
    };
    let film = package("Film", &[("Film.7z", status::FINISHED)]).await;
    let bonus = package(
        "Film",
        &[
            ("Bonus.7z.001", status::FINISHED),
            ("Bonus.7z.002", status::DOWNLOADING),
        ],
    )
    .await;
    // Only the first bonus volume is done yet.
    std::fs::rename(src.join("Bonus.7z.001"), folder.join("Bonus.7z.001")).unwrap();

    // The film package extracts the film; the half bonus archive is not its business.
    e.extract_package(film).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(folder.join("film.txt")).unwrap(),
        "film"
    );
    assert!(!folder.join("bonus.bin").exists());
    let pkg = db::get_package(&e.db, film).await.unwrap().unwrap();
    assert_eq!(
        (pkg.extract.as_deref(), pkg.extract_error),
        (Some("done"), None)
    );

    // The bonus package, once complete, extracts the bonus and leaves the film alone.
    std::fs::rename(src.join("Bonus.7z.002"), folder.join("Bonus.7z.002")).unwrap();
    sqlx::query("UPDATE downloads SET status = ? WHERE package_id = ?")
        .bind(status::FINISHED)
        .bind(bonus)
        .execute(&e.db)
        .await
        .unwrap();
    std::fs::remove_file(folder.join("film.txt")).unwrap();
    e.extract_package(bonus).await.unwrap();
    assert_eq!(
        std::fs::metadata(folder.join("bonus.bin")).unwrap().len(),
        300_000
    );
    assert!(
        !folder.join("film.txt").exists(),
        "the film was extracted again"
    );

    // Files renamed in Fertig: none of the package's names is there, so the whole folder.
    sqlx::query("UPDATE downloads SET name = 'gone.7z' WHERE package_id = ?")
        .bind(film)
        .execute(&e.db)
        .await
        .unwrap();
    e.extract_package(film).await.unwrap();
    assert!(folder.join("film.txt").exists());
    e.shutdown().await;
}

/// After a successful extraction the archive volumes' downloads leave the list when asked
/// (JD ExtractionConfig `isDeleteArchiveDownloadlinksAfterExtraction`, default off); the
/// package's other files stay, an emptied package goes; the files on disk stay.
#[tokio::test(flavor = "multi_thread")]
async fn extracted_archive_downloads_leave_the_list_when_asked() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = extract::available_tools()
        .into_iter()
        .map(|t| t.describe())
        .find(|p| p.ends_with("7z") || p.ends_with("7zz") || p.ends_with("7za"))
    else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("film.txt"), "film").unwrap();
    let package = |name: &'static str, files: &'static [&'static str]| {
        let e = e.clone();
        let seven = seven.clone();
        let src = src.clone();
        async move {
            let folder = e.cfg.done_dir.join(name);
            std::fs::create_dir_all(&folder).unwrap();
            let ok = std::process::Command::new(&seven)
                .current_dir(&src)
                .arg("a")
                .arg(folder.join(format!("{name}.7z")))
                .arg("film.txt")
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap()
                .success();
            assert!(ok);
            let id = sqlx::query(
                "INSERT INTO packages(name, target_dir, collector, created_at) VALUES (?, ?, 0, 0)",
            )
            .bind(name)
            .bind(name)
            .execute(&e.db)
            .await
            .unwrap()
            .last_insert_rowid();
            for file in files {
                if !file.ends_with(".7z") {
                    std::fs::write(folder.join(file), "info").unwrap();
                }
                sqlx::query(
                    "INSERT INTO downloads(package_id, url, status, name, created_at) VALUES (?, ?, ?, ?, 0)",
                )
                .bind(id)
                .bind(format!("https://x.test/{name}/{file}"))
                .bind(status::FINISHED)
                .bind(file)
                .execute(&e.db)
                .await
                .unwrap();
            }
            id
        }
    };
    let names = |id: i64| {
        let e = e.clone();
        async move {
            db::package_downloads(&e.db, id)
                .await
                .unwrap()
                .into_iter()
                .map(|d| d.name)
                .collect::<Vec<_>>()
        }
    };

    // Off (the default): everything stays.
    let a = package("A", &["A.7z"]).await;
    e.extract_package(a).await.unwrap();
    assert_eq!(names(a).await, ["A.7z"]);

    e.update_settings(Settings {
        remove_archive_downloads: true,
        ..e.settings()
    })
    .await
    .unwrap();
    // On: the archive's entry goes, the .nfo stays, the files on disk too.
    let b = package("B", &["B.7z", "B.nfo"]).await;
    e.extract_package(b).await.unwrap();
    assert_eq!(names(b).await, ["B.nfo"]);
    assert!(e.cfg.done_dir.join("B/film.txt").is_file());
    assert!(e.cfg.done_dir.join("B/B.7z").is_file());
    // Only archives: the package goes with them.
    let c = package("C", &["C.7z"]).await;
    e.extract_package(c).await.unwrap();
    assert!(db::get_package(&e.db, c).await.unwrap().is_none());
    assert!(e.cfg.done_dir.join("C/film.txt").is_file());
    e.shutdown().await;
}

/// An incomplete archive is not extracted (JD ExtractionExtension: "Incomplete Archive"):
/// a part still loading in another package of the folder makes the automatic start wait;
/// a lone first RAR part whose end block says another follows fails with the missing name,
/// without trying passwords or asking for one (2026-09-30: part01 of a larger set).
#[tokio::test(flavor = "multi_thread")]
async fn incomplete_archive_waits_or_names_the_missing_part() {
    let _path = super::extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let plugins = PluginManager::new(vec![], None);
    let captchas = Arc::new(crate::captcha::Captchas::new(Events::new()));
    plugins.set_captchas(captchas.clone());
    let e = engine_with(dir.path(), plugins).await;
    let folder = e.cfg.done_dir.join("Game");
    std::fs::create_dir_all(&folder).unwrap();
    // RAR5 volume with the end of archive flag "not last volume" (rarlab technote).
    let mut part1 = b"Rar!\x1a\x07\x01\x00".to_vec();
    part1.extend([0u8; 40]);
    let body = [0x03, 0x05, 0x00, 0x01];
    part1.extend(crc32fast::hash(&body).to_le_bytes());
    part1.extend(body);
    std::fs::write(folder.join("Game.part01.rar"), &part1).unwrap();
    let package = |files: &'static [(&'static str, &'static str)]| {
        let e = e.clone();
        async move {
            let id = sqlx::query(
                "INSERT INTO packages(name, target_dir, collector, created_at) VALUES ('Game', 'Game', 0, 0)",
            )
            .execute(&e.db)
            .await
            .unwrap()
            .last_insert_rowid();
            for (file, st) in files {
                sqlx::query(
                    "INSERT INTO downloads(package_id, url, status, name, created_at) VALUES (?, ?, ?, ?, 0)",
                )
                .bind(id)
                .bind(format!("https://x.test/{file}"))
                .bind(st)
                .bind(file)
                .execute(&e.db)
                .await
                .unwrap();
            }
            id
        }
    };
    let first = package(&[("Game.part01.rar", status::FINISHED)]).await;
    let rest = package(&[("Game.part02.rar", status::DOWNLOADING)]).await;

    // Part 2 is still loading in the other package: the automatic start waits.
    e.clone().on_download_finished(first).await;
    let pkg = db::get_package(&e.db, first).await.unwrap().unwrap();
    assert_eq!(pkg.extract, None);
    // Started by hand it says so.
    let err = e.extract_package(first).await.unwrap_err().to_string();
    assert!(
        crate::i18n::german(&err).contains("noch nicht heruntergeladen: Game.part02.rar"),
        "{err}"
    );

    // Part 2 gone from the list: the end block of part 1 names it, no password is tried.
    sqlx::query("DELETE FROM downloads WHERE package_id = ?")
        .bind(rest)
        .execute(&e.db)
        .await
        .unwrap();
    e.clone().on_download_finished(first).await;
    let pkg = db::get_package(&e.db, first).await.unwrap().unwrap();
    assert_eq!(pkg.extract.as_deref(), Some("failed"));
    let msg = crate::i18n::german(pkg.extract_error.as_deref().unwrap());
    assert!(
        msg.contains("Archiv unvollständig, es fehlt: Game.part02.rar"),
        "{msg}"
    );
    assert!(captchas.list().is_empty());
    assert!(folder.join("Game.part01.rar").exists());
    e.shutdown().await;
}

pub(super) fn walk(p: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(p)
        .map(|r| {
            r.flatten()
                .flat_map(|e| {
                    let path = e.path();
                    if path.is_dir() {
                        walk(&path)
                    } else {
                        vec![path]
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}
