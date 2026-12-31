//! Folder links: their files, folders and names.

use std::sync::atomic::AtomicU64;

use super::engine_tests::{engine, engine_with, range_server, wait_for};
use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn checked_files_start_the_rest_stays_collected() {
    let base = range_server(Arc::new(b"DATA".to_vec()), Arc::default()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let pkg = e
        .add_links(AddLinks {
            links: format!("{base}/file.bin?a {base}/file.bin?b {base}/file.bin?c"),
            package_name: Some("CNL".into()),
            passwords: Some("pw".into()),
            start: false,
            ..Default::default()
        })
        .await
        .unwrap();
    let ids = e.package_ids(pkg).await.unwrap();
    assert!(e.start_selected(pkg, &[]).await.is_err());
    let started = e.start_selected(pkg, &[ids[1], 999_999]).await.unwrap();
    assert_ne!(started, pkg);
    wait_for(&e, ids[1], status::FINISHED).await;
    let new = db::get_package(&e.db, started).await.unwrap().unwrap();
    let old = db::get_package(&e.db, pkg).await.unwrap().unwrap();
    assert_eq!(
        (
            new.name.as_str(),
            new.target_dir.as_str(),
            new.passwords.as_deref(),
            new.collector
        ),
        ("CNL", old.target_dir.as_str(), Some("pw"), false)
    );
    assert!(old.collector);
    assert_eq!(e.package_ids(pkg).await.unwrap(), [ids[0], ids[2]]);
    for id in [ids[0], ids[2]] {
        let d = db::get_download(&e.db, id).await.unwrap().unwrap();
        assert_eq!(d.status, status::COLLECTED);
    }
    // All checked: the package itself starts.
    assert_eq!(e.start_selected(pkg, &[ids[0], ids[2]]).await.unwrap(), pkg);
    assert!(
        !db::get_package(&e.db, pkg)
            .await
            .unwrap()
            .unwrap()
            .collector
    );
    e.shutdown().await;
}

/// Folder links go through the plugin's `crawl` when added: one download per file, with
/// name and size from the hoster and the folder name as package name.
#[tokio::test(flavor = "multi_thread")]
async fn folder_links_are_crawled() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), folder_plugin(dir.path()).await).await;

    let started = std::time::Instant::now();
    let pkg = e
        .add_links(AddLinks {
            links: "https://folder.test/d/x https://folder.test/gone".into(),
            start: false,
            ..Default::default()
        })
        .await
        .unwrap();
    // The request returns before the (slow) crawl; the links are stored already.
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "{:?}",
        started.elapsed()
    );
    let d = db::package_downloads(&e.db, pkg).await.unwrap();
    assert!(d.iter().all(|d| d.status == status::CRAWLING), "{d:?}");

    wait_crawled(&e, pkg).await;
    // The folder is renamed last, after the links: on a busy machine a while later.
    for _ in 0..100 {
        let p = db::get_package(&e.db, pkg).await.unwrap().unwrap();
        if p.target_dir == "My Folder" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let p = db::get_package(&e.db, pkg).await.unwrap().unwrap();
    assert_eq!(
        (p.name.as_str(), p.target_dir.as_str()),
        ("My Folder", "My Folder")
    );
    let d = db::package_downloads(&e.db, pkg).await.unwrap();
    let got: Vec<_> = d
        .iter()
        .map(|d| {
            (
                d.url.as_str(),
                d.name.as_str(),
                d.size,
                d.online.as_str(),
                d.status.as_str(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (
                "https://folder.test/f#file=1",
                "a.part1.rar",
                Some(100),
                "online",
                "collected"
            ),
            (
                "https://folder.test/f#file=2",
                "a.part2.rar",
                Some(50),
                "online",
                "collected"
            ),
            (
                "https://folder.test/gone",
                "gone",
                None,
                "offline",
                "collected"
            ),
        ]
    );
    assert_eq!(d[2].error.as_deref(), Some("Ordner gelöscht"));
    e.shutdown().await;
}

/// A name typed by the user stays; a link deleted during the crawl stays deleted; a package
/// started from the Linksammler meanwhile gets its files queued.
#[tokio::test(flavor = "multi_thread")]
async fn crawl_respects_changes_made_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), folder_plugin(dir.path()).await).await;

    let named = e
        .add_links(AddLinks {
            links: "https://folder.test/d/x".into(),
            package_name: Some("Mein Name".into()),
            start: false,
            ..Default::default()
        })
        .await
        .unwrap();
    let deleted = e
        .add_links(AddLinks {
            links: "https://folder.test/d/y".into(),
            start: false,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(deleted).await.unwrap()[0];
    e.delete(&[id]).await.unwrap();
    e.start_package(named).await.unwrap();

    wait_crawled(&e, named).await;
    wait_crawled(&e, deleted).await;
    let p = db::get_package(&e.db, named).await.unwrap().unwrap();
    assert_eq!(p.name, "Mein Name");
    let d = db::package_downloads(&e.db, named).await.unwrap();
    assert_eq!(d.len(), 2);
    assert!(
        d.iter()
            .all(|d| d.status != status::CRAWLING && d.status != status::COLLECTED),
        "{d:?}"
    );
    assert!(db::package_downloads(&e.db, deleted)
        .await
        .unwrap()
        .is_empty());
    e.shutdown().await;
}

/// It starts over after the restart; waiting for it, a container would be killed.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_does_not_wait_for_a_folder_link() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), folder_plugin(dir.path()).await).await;
    e.add_links(AddLinks {
        links: "https://folder.test/d/slow".into(),
        start: true,
        ..Default::default()
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let stop = tokio::time::timeout(Duration::from_secs(5), e.shutdown()).await;
    assert!(stop.is_ok(), "the stop waits");
}

/// A plugin whose `crawl` takes a second, like a slow hoster.
async fn folder_plugin(dir: &std::path::Path) -> PluginManager {
    let plugin_dir = dir.join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("folder.js"),
        r#"var __plugin = { default: { id: "folder", version: 1, matches: [/https?:\/\/folder\.test\//],
            async crawl(link, ctx) {
                await ctx.wait(link.endsWith("/slow") ? 30 : 1);
                if (link.endsWith("/gone")) { const e = new Error("Ordner gelöscht"); e.haulKind = "offline"; throw e; }
                return { packageName: "My Folder", files: [
                    { url: "https://folder.test/f#file=1", name: "a.part1.rar", size: 100 },
                    { url: "https://folder.test/f#file=2", name: "a.part2.rar", size: 50 },
                ] };
            },
            async resolve() { throw new Error("not in this test"); },
        }};"#,
    )
    .unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    plugins
}

/// The files of a crawled folder keep their subfolders (Google Drive): each lands in its
/// folder inside the package folder, so equal names in different folders do not collide,
/// and a path cannot leave the package folder.
#[tokio::test(flavor = "multi_thread")]
async fn crawled_subfolders_are_kept() {
    let data: Arc<Vec<u8>> = Arc::new((0..4096u32).map(|i| i as u8).collect());
    let base = range_server(data.clone(), Arc::new(AtomicU64::new(0))).await;
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("tree.js"),
        r#"var __plugin = { default: { id: "tree", version: 1, matches: [/https?:\/\/tree\.test\//],
            async crawl() {
                const u = "BASE/file.bin?";
                return { packageName: "Tree", files: [
                    { url: u + 1, name: "top.nfo", size: 4096 },
                    { url: u + 2, name: "x.nfo", size: 4096, path: "Extras" },
                    { url: u + 3, name: "x.nfo", size: 4096, path: "Extras/CD 1" },
                    { url: u + 4, name: "y.nfo", size: 4096, path: "../../escape" },
                ] };
            },
        }};"#
            .replace("BASE", &base),
    )
    .unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let e = engine_with(dir.path(), plugins).await;
    let pkg = e
        .add_links(AddLinks {
            links: "https://tree.test/folder".into(),
            start: false,
            ..Default::default()
        })
        .await
        .unwrap();
    wait_crawled(&e, pkg).await;
    let downloads = db::package_downloads(&e.db, pkg).await.unwrap();
    let subdirs: Vec<Option<&str>> = downloads.iter().map(|d| d.subdir.as_deref()).collect();
    assert_eq!(
        subdirs,
        [None, Some("Extras"), Some("Extras/CD 1"), Some("escape")]
    );
    e.start_package(pkg).await.unwrap();
    for d in &downloads {
        wait_for(&e, d.id, status::FINISHED).await;
    }
    let folder = e.cfg.done_dir.join("Tree");
    // The server names every file `file.bin`: one per folder, none renamed to `file (1).bin`.
    for sub in ["", "Extras", "Extras/CD 1", "escape"] {
        let file = folder.join(sub).join("file.bin");
        assert_eq!(std::fs::read(&file).unwrap(), *data, "{}", file.display());
    }
    assert!(!folder.join("file (1).bin").exists());
    e.shutdown().await;
}

/// Archives of a crawled folder are extracted in their own subfolder; equal archive names
/// in two subfolders are two archives, not one set.
#[tokio::test(flavor = "multi_thread")]
async fn archives_are_extracted_in_their_subfolder() {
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
    let pkg = sqlx::query(
        "INSERT INTO packages(name, target_dir, collector, created_at) VALUES ('P', 'P', 0, 0)",
    )
    .execute(&e.db)
    .await
    .unwrap()
    .last_insert_rowid();
    // Another package's archive in the main folder stays packed.
    let folder = e.cfg.done_dir.join("P");
    std::fs::create_dir_all(&folder).unwrap();
    let other = dir.path().join("src/other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("other.txt"), "other").unwrap();
    assert!(std::process::Command::new(&seven)
        .current_dir(&other)
        .args(["a", folder.join("other.7z").to_str().unwrap(), "other.txt"])
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap()
        .success());
    for sub in ["CD1", "CD2"] {
        let src = dir.path().join("src").join(sub);
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("film.txt"), sub).unwrap();
        let folder = e.cfg.done_dir.join("P").join(sub);
        std::fs::create_dir_all(&folder).unwrap();
        let ok = std::process::Command::new(&seven)
            .current_dir(&src)
            .arg("a")
            .arg(folder.join("film.7z"))
            .arg("film.txt")
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(ok);
        sqlx::query(
            "INSERT INTO downloads(package_id, url, status, name, subdir, created_at) VALUES (?, ?, ?, 'film.7z', ?, 0)",
        )
        .bind(pkg)
        .bind(format!("https://x.test/{sub}"))
        .bind(status::FINISHED)
        .bind(sub)
        .execute(&e.db)
        .await
        .unwrap();
    }
    e.extract_package(pkg).await.unwrap();
    for sub in ["CD1", "CD2"] {
        let text = std::fs::read_to_string(e.cfg.done_dir.join("P").join(sub).join("film.txt"));
        assert_eq!(text.unwrap(), sub);
    }
    assert!(!e.cfg.done_dir.join("P/film.txt").exists());
    assert!(!e.cfg.done_dir.join("P/other.txt").exists());
    let p = db::get_package(&e.db, pkg).await.unwrap().unwrap();
    assert_eq!(p.extract.as_deref(), Some("done"), "{:?}", p.extract_error);
    e.shutdown().await;
}

pub(super) async fn wait_crawled(e: &Engine, pkg: i64) {
    for _ in 0..200 {
        let d = db::package_downloads(&e.db, pkg).await.unwrap();
        if d.iter().all(|d| d.status != status::CRAWLING) {
            // Let the rename after the last link land too.
            tokio::time::sleep(Duration::from_millis(100)).await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("crawl of package {pkg} did not finish");
}
