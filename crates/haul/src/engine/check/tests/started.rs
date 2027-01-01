//! Links that are added and started at once.

use super::*;

/// Knows a file's size from its check alone, one link at a time; no download ever ends.
const ONE_BY_ONE: &str = r#"var __plugin = { default: { id: "single", version: 1, matches: [/single\.test/],
    async check(link) { return { online: true, name: link.split("/").pop() + ".bin", size: 5 }; },
    async resolve() { await new Promise(() => {}); },
} };"#;

/// The time left of the queue needs the size of every file that waits.
#[tokio::test(flavor = "multi_thread")]
async fn waiting_files_get_their_size_from_a_hoster_without_batches() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(plugin_dir.join("single.js"), ONE_BY_ONE).unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let e = engine_with(dir.path(), plugins).await;
    let links: Vec<_> = (0..8).map(|n| format!("https://single.test/{n}")).collect();
    let add = AddLinks {
        links: links.join("\n"),
        start: true,
        ..Default::default()
    };
    let pkg = e.add_links(add).await.unwrap();
    let mut waiting = Vec::new();
    for _ in 0..100 {
        waiting = db::package_downloads(&e.db, pkg).await.unwrap();
        waiting.retain(|d| d.status == status::QUEUED);
        if !waiting.is_empty() && waiting.iter().all(|d| d.size == Some(5)) {
            e.shutdown().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let sizes: Vec<_> = waiting.iter().map(|d| (&d.name, d.size)).collect();
    panic!("still without a size: {sizes:?}");
}
