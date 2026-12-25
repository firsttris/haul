//! Links checked with one request (`checkMany`).

use super::*;

/// Answers `checkMany` with the links it was asked about in one request; those ending in 7 it knows
/// nothing about. Every other call is noted with its method.
const BATCHING: &str = r#"var __plugin = { default: { id: "many", version: 1, matches: [/many\.test/],
    folders: [/many\.test\/folder/],
    async checkMany(links, ctx) {
        const r = await ctx.http.post("HOSTER/many", String(links.length));
        if (r.status === 429) throw Object.assign(new Error("too many"), { haulKind: "temporary", haulWait: 1, haulScope: "hoster" });
        return links.map((l) => l.endsWith("7") ? null : { online: !l.endsWith("3"), name: l.split("/").pop() + ".bin", size: 5 });
    },
    async check(link, ctx) { await ctx.http.post("HOSTER/check", link); return { online: true, name: "single.bin" }; },
    async crawl(link, ctx) { await ctx.http.post("HOSTER/crawl", link); return { files: [{ url: "https://many.test/inside1" }, { url: "https://many.test/inside2" }] }; },
    async resolve() { await new Promise(() => {}); },
} };"#;

/// An engine with [`BATCHING`] and the requests its hoster gets; it refuses the first `refuse`.
async fn batching(dir: &std::path::Path, refuse: usize) -> (Arc<Engine>, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let app = axum::Router::new().fallback(move |uri: axum::http::Uri, body: String| {
        let mut log = log.lock().unwrap();
        log.push(format!("{} {body}", uri.path()));
        let refused = log.len() <= refuse;
        async move {
            if refused {
                StatusCode::TOO_MANY_REQUESTS
            } else {
                StatusCode::OK
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hoster = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let plugin_dir = dir.join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("many.js"),
        BATCHING.replace("HOSTER", &hoster),
    )
    .unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let e = engine_with(dir, plugins).await;
    // The start looks for crawls that were cut short, and would take one added right now for one.
    tokio::time::sleep(Duration::from_millis(300)).await;
    (e, seen)
}

/// Adds links and waits until every one of them was asked about.
async fn add_and_wait(e: &Arc<Engine>, links: Vec<String>, start: bool) -> Vec<Download> {
    let add = AddLinks {
        links: links.join("\n"),
        start,
        ..Default::default()
    };
    let pkg = e.add_links(add).await.unwrap();
    for _ in 0..200 {
        let downloads = db::package_downloads(&e.db, pkg).await.unwrap();
        let open = |d: &Download| d.online == "unknown" && !d.url.ends_with('7');
        if !downloads.iter().any(open) {
            return downloads;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("not all links were checked");
}

fn numbered(count: usize) -> Vec<String> {
    (0..count)
        .map(|n| format!("https://many.test/{n}"))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn links_are_checked_a_hundred_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let (e, seen) = batching(dir.path(), 0).await;
    let downloads = add_and_wait(&e, numbered(250), false).await;
    assert_eq!(
        *seen.lock().unwrap(),
        ["/many 100", "/many 100", "/many 50"]
    );
    for (n, d) in downloads.iter().enumerate() {
        let (online, name) = match n % 10 {
            7 => ("unknown", n.to_string()),
            3 => ("offline", format!("{n}.bin")),
            _ => ("online", format!("{n}.bin")),
        };
        assert_eq!((d.online.as_str(), &d.name), (online, &name));
        assert_eq!(d.error, None);
    }
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_limit_stops_the_batches_too() {
    let dir = tempfile::tempdir().unwrap();
    let (e, seen) = batching(dir.path(), 1).await;
    let downloads = add_and_wait(&e, numbered(150), false).await;
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen, ["/many 100", "/many 100", "/many 50"]);
    assert!(downloads.iter().all(|d| d.error.is_none()));
    e.shutdown().await;
}

/// Files are not expanded one by one before they can start, and still get their names.
#[tokio::test(flavor = "multi_thread")]
async fn only_folders_are_crawled() {
    let dir = tempfile::tempdir().unwrap();
    let (e, seen) = batching(dir.path(), 0).await;
    let mut links = numbered(5);
    links.push("https://many.test/folder".into());
    let downloads = add_and_wait(&e, links, true).await;
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen, ["/crawl https://many.test/folder", "/many 7"]);
    assert_eq!(downloads.len(), 7);
    assert!(downloads.iter().all(|d| d.name.ends_with(".bin")));
    e.shutdown().await;
}

/// The file has its name by then, maybe not the hoster's.
#[tokio::test(flavor = "multi_thread")]
async fn a_check_does_not_rename_a_loaded_file() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = batching(dir.path(), 0).await;
    let downloads = add_and_wait(&e, numbered(2), false).await;
    let pkg = downloads[0].package_id;
    sqlx::query("UPDATE downloads SET name = 'mine.bin', size = 9, status = ?")
        .bind(status::FINISHED)
        .execute(&e.db)
        .await
        .unwrap();
    e.check_package(pkg).await.unwrap();
    for d in db::package_downloads(&e.db, pkg).await.unwrap() {
        assert_eq!((d.name.as_str(), d.size), ("mine.bin", Some(9)));
    }
    e.shutdown().await;
}

/// The hoster's limit is found by the download while the check of the started links is out.
#[tokio::test(flavor = "multi_thread")]
async fn a_check_keeps_why_a_started_link_waits() {
    // With two links the check itself fails.
    for links in [3, 2] {
        started_link_keeps_its_reason(links).await;
    }
}

async fn started_link_keeps_its_reason(links: usize) {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let code = r#"var __plugin = { default: { id: "many", version: 1, matches: [/many\.test/],
        async checkMany(links, ctx) {
            await ctx.wait(2);
            if (links.length === 2) throw new Error("no answer");
            return links.map(() => ({ online: true, name: "a.bin", size: 5 }));
        },
        async check(link, ctx) { return { online: true }; },
        async resolve() { throw Object.assign(new Error("daily limit"), { haulKind: "temporary", haulWait: 3600, haulScope: "hoster" }); },
    } };"#;
    std::fs::write(plugin_dir.join("many.js"), code).unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let e = engine_with(dir.path(), plugins).await;
    let add = AddLinks {
        links: numbered(links).join("\n"),
        start: true,
        ..Default::default()
    };
    let pkg = e.add_links(add).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let before = db::package_downloads(&e.db, pkg).await.unwrap();
    assert!(before
        .iter()
        .any(|d| d.error.as_deref() == Some("daily limit")));
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let after = db::package_downloads(&e.db, pkg).await.unwrap();
    let why = |all: &[Download]| {
        all.iter()
            .map(|d| (d.retry_at.is_some(), d.error.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(why(&after), why(&before));
    e.shutdown().await;
}

/// A rounded size from a check makes the next attempt start from zero (worker: `reuse`).
#[tokio::test(flavor = "multi_thread")]
async fn a_check_keeps_the_size_of_a_partly_loaded_file() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = batching(dir.path(), 0).await;
    let downloads = add_and_wait(&e, numbered(2), false).await;
    let pkg = downloads[0].package_id;
    sqlx::query("UPDATE downloads SET name = 'mine.bin', size = 9, bytes_done = 4, status = ?")
        .bind(status::FAILED)
        .execute(&e.db)
        .await
        .unwrap();
    for d in &downloads {
        sqlx::query(
            "INSERT INTO segments (download_id, idx, start, \"end\", done) VALUES (?, 0, 0, 8, 4)",
        )
        .bind(d.id)
        .execute(&e.db)
        .await
        .unwrap();
    }
    e.check_package(pkg).await.unwrap();
    for d in db::package_downloads(&e.db, pkg).await.unwrap() {
        assert_eq!((d.name.as_str(), d.size), ("mine.bin", Some(9)));
    }
    e.shutdown().await;
}
