//! Click'n'Load links wait in the Linksammler; checking or starting the package expands them.

use std::sync::Arc;
use std::time::Duration;

use super::engine_tests::engine_with;
use super::{AddLinks, Engine};
use crate::db::{self, status};
use crate::plugins::PluginManager;

/// A folder hoster whose folder takes a moment to read. Every crawl returns another file name,
/// so a second crawl of the same link shows in `crawls`.
async fn slow_folder(dir: &std::path::Path) -> (PluginManager, Arc<std::sync::atomic::AtomicU64>) {
    let crawls = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let counter = crawls.clone();
    let server = axum::Router::new().fallback(move || {
        let counter = counter.clone();
        async move {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(500)).await;
            "ok"
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, server).await });
    let plugin_dir = dir.join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("slow.js"),
        r#"var __plugin = { default: { id: "slow", version: 1, matches: [/https?:\/\/slow\.test\//],
            async crawl(link, ctx) {
                await ctx.http.get("BASE/folder");
                return { packageName: "My Folder", files: [{ url: "https://slow.test/f#1", name: "a.bin", size: 1 }] };
            },
            async resolve() { throw new Error("not in this test"); },
        }};"#
            .replace("BASE", &base),
    )
    .unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    (plugins, crawls)
}

async fn add(e: &Arc<Engine>, name: Option<&str>) -> i64 {
    e.add_links(AddLinks {
        links: "https://slow.test/d/x".into(),
        source: Some("cnl".into()),
        package_name: name.map(str::to_string),
        ..Default::default()
    })
    .await
    .unwrap()
}

/// Check pressed twice, or Start during the check: the folder is read once.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_is_read_only_once_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let (plugins, crawls) = slow_folder(dir.path()).await;
    let e = engine_with(dir.path(), plugins).await;
    let pkg = add(&e, None).await;
    let (a, b) = tokio::join!(e.check_package(pkg), e.check_package(pkg));
    a.unwrap();
    b.unwrap();
    assert_eq!(crawls.load(std::sync::atomic::Ordering::SeqCst), 1);
    let d = db::package_downloads(&e.db, pkg).await.unwrap();
    assert!(d.iter().all(|d| d.status != status::CRAWLING), "{d:?}");
    e.shutdown().await;
}

/// As before the links waited for the user: a package the site named keeps its name, its folder
/// is the one behind the link; without a name both come from the folder.
#[tokio::test(flavor = "multi_thread")]
async fn the_target_folder_comes_from_the_crawled_folder() {
    let dir = tempfile::tempdir().unwrap();
    let (plugins, _) = slow_folder(dir.path()).await;
    let e = engine_with(dir.path(), plugins).await;
    for (given, name) in [
        (Some("Click'n'Load site.test"), "Click'n'Load site.test"),
        (None, "My Folder"),
    ] {
        let id = add(&e, given).await;
        e.check_package(id).await.unwrap();
        let pkg = db::get_package(&e.db, id).await.unwrap().unwrap();
        assert_eq!(pkg.name, name);
        assert_eq!(pkg.target_dir, "My Folder");
    }
    e.shutdown().await;
}

/// A folder the user chose since stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_the_user_chose_stays() {
    let dir = tempfile::tempdir().unwrap();
    let (plugins, _) = slow_folder(dir.path()).await;
    let e = engine_with(dir.path(), plugins).await;
    let id = add(&e, Some("Site")).await;
    sqlx::query("UPDATE packages SET target_dir = 'Mine' WHERE id = ?")
        .bind(id)
        .execute(&e.db)
        .await
        .unwrap();
    e.check_package(id).await.unwrap();
    let pkg = db::get_package(&e.db, id).await.unwrap().unwrap();
    assert_eq!(pkg.target_dir, "Mine");
    e.shutdown().await;
}
