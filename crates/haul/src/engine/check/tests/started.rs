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

/// Notes every call at the hoster, which serves guests one at a time; a check takes its time.
const SERIAL: &str = r#"var __plugin = { default: { id: "single", version: 1, serial: true, matches: [/single\.test/],
    async check(link, ctx) { await ctx.http.get("HOSTER/check"); await ctx.wait(1); return { online: true, size: 4 }; },
    async resolve(link, ctx) { await ctx.http.get("HOSTER/resolve"); return { url: "HOSTER/file" }; },
} };"#;

/// At most one check is in line before a download, not as many as are checked at once.
#[tokio::test(flavor = "multi_thread")]
async fn downloads_of_a_serial_hoster_do_not_queue_behind_the_checks() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let app = axum::Router::new().fallback(move |uri: axum::http::Uri| {
        log.lock().unwrap().push(uri.path().to_string());
        async { "file" }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hoster = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("single.js"),
        SERIAL.replace("HOSTER", &hoster),
    )
    .unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let e = engine_with(dir.path(), plugins).await;
    let links: Vec<_> = (0..8).map(|n| format!("https://single.test/{n}")).collect();
    let add = AddLinks {
        links: links.join("\n"),
        start: true,
        ..Default::default()
    };
    e.add_links(add).await.unwrap();
    let second_download = |calls: &[String]| {
        let mut resolved = calls.iter().enumerate().filter(|(_, c)| *c == "/resolve");
        resolved.nth(1).map(|(at, _)| at)
    };
    for _ in 0..300 {
        let calls = seen.lock().unwrap().clone();
        if let Some(at) = second_download(&calls) {
            e.shutdown().await;
            let checks = calls[..at].iter().filter(|c| *c == "/check").count();
            assert!(checks <= 2, "{calls:?}");
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no second download: {:?}", seen.lock().unwrap());
}

/// Without `checkMany` the links of a serial hoster are asked about one by one.
#[tokio::test(flavor = "multi_thread")]
async fn files_of_a_serial_hoster_get_their_size() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let code = ONE_BY_ONE.replace("version: 1,", "version: 1, serial: true,");
    std::fs::write(plugin_dir.join("single.js"), code).unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let e = engine_with(dir.path(), plugins).await;
    let links: Vec<_> = (0..8).map(|n| format!("https://single.test/{n}")).collect();
    let add = AddLinks {
        links: links.join("\n"),
        ..Default::default()
    };
    let pkg = e.add_links(add).await.unwrap();
    let mut sizes = Vec::new();
    for _ in 0..100 {
        let all = db::package_downloads(&e.db, pkg).await.unwrap();
        sizes = all.iter().map(|d| d.size).collect();
        if sizes == [Some(5); 8] {
            e.shutdown().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("without a size: {sizes:?}");
}
