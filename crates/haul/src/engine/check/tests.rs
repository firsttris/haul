mod batches;
mod started;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::http::StatusCode;

use super::*;
use crate::engine::engine_tests::engine_with;
use crate::engine::AddLinks;
use crate::plugins::PluginManager;

const LINKS: usize = 40;

/// Checks `LINKS` links of a hoster that turns requests away for `limited` after the first
/// one and names a wait of `wait` seconds. Returns how many it turned away and the downloads.
async fn check_limited(limited: Duration, wait: u64) -> (usize, Vec<Download>) {
    let (since, refused) = (
        Arc::new(std::sync::OnceLock::new()),
        Arc::new(AtomicUsize::new(0)),
    );
    let count = refused.clone();
    let app = axum::Router::new().fallback(move || {
        let limit = since.get_or_init(Instant::now).elapsed() < limited;
        count.fetch_add(limit as usize, Ordering::SeqCst);
        async move {
            if limit {
                StatusCode::TOO_MANY_REQUESTS
            } else {
                StatusCode::OK
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hoster = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let code = format!(
        r#"var __plugin = {{ default: {{ id: "busy", version: 1, matches: [/busy\.test/],
            async check(link, ctx) {{
                if ((await ctx.http.get("{hoster}/")).status === 200) return {{ online: true }};
                throw Object.assign(new Error("too many"), {{ haulKind: "temporary", haulWait: {wait}, haulScope: "hoster" }});
            }},
            async resolve() {{ throw new Error("not used"); }},
        }} }};"#
    );
    std::fs::write(plugin_dir.join("busy.js"), code).unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    let e = engine_with(dir.path(), plugins).await;
    let links: Vec<_> = (0..LINKS)
        .map(|n| format!("https://busy.test/{n}"))
        .collect();
    let add = AddLinks {
        links: links.join("\n"),
        source: Some("cnl".into()),
        ..Default::default()
    };
    let pkg = e.add_links(add).await.unwrap();
    // Loaded only once the check that comes with adding is over: it found no plugin to ask.
    tokio::time::sleep(Duration::from_millis(500)).await;
    e.plugins.reload().await;
    e.check_package(pkg).await.unwrap();
    let downloads = db::package_downloads(&e.db, pkg).await.unwrap();
    e.shutdown().await;
    (refused.load(Ordering::SeqCst), downloads)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_check_waits_for_a_limited_hoster() {
    let (refused, downloads) = check_limited(Duration::from_millis(700), 1).await;
    assert!(refused <= PARALLEL, "{refused} requests into the limit");
    for d in downloads {
        assert_eq!((d.online.as_str(), d.error), ("online", None));
    }
}

/// The links stay unknown, without an error for those that were not asked about.
#[tokio::test(flavor = "multi_thread")]
async fn the_check_gives_up_on_a_long_or_endless_limit() {
    for (wait, rounds) in [(86_000, 1), (1, ROUNDS)] {
        let (refused, downloads) = check_limited(Duration::MAX, wait).await;
        assert!(
            refused <= rounds * PARALLEL,
            "{refused} requests into the limit"
        );
        assert!(downloads.iter().all(|d| d.online == "unknown"));
        let named = downloads.iter().filter(|d| d.error.is_some()).count();
        assert!((1..=refused).contains(&named), "{named}");
    }
}

/// Serves 429 for `limited`, then 200; counts the requests that come after the limit.
async fn busy_hoster(limited: Duration, after: Arc<AtomicUsize>) -> String {
    let since = Arc::new(std::sync::OnceLock::new());
    let app = axum::Router::new().fallback(move || {
        let limit = since.get_or_init(Instant::now).elapsed() < limited;
        after.fetch_add(!limit as usize, Ordering::SeqCst);
        async move {
            if limit {
                StatusCode::TOO_MANY_REQUESTS
            } else {
                StatusCode::OK
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    at
}

fn write_plugin(dir: &std::path::Path, id: &str, hoster: &str, wait: u64) {
    let code = format!(
        r#"var __plugin = {{ default: {{ id: "{id}", version: 1, matches: [/{id}\.test/],
            async check(link, ctx) {{
                if ((await ctx.http.get("{hoster}/")).status === 200) return {{ online: true }};
                throw Object.assign(new Error("too many"), {{ haulKind: "temporary", haulWait: {wait}, haulScope: "hoster" }});
            }},
            async resolve() {{ throw new Error("not used"); }},
        }} }};"#
    );
    std::fs::write(dir.join(format!("{id}.js")), code).unwrap();
}

async fn package_of(
    links: &str,
    dir: &std::path::Path,
    plugin_dir: std::path::PathBuf,
) -> (Arc<Engine>, i64) {
    let e = engine_with(dir, PluginManager::new(vec![(plugin_dir, true)], None)).await;
    let add = AddLinks {
        links: links.into(),
        source: Some("cnl".into()),
        ..Default::default()
    };
    let pkg = e.add_links(add).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    e.plugins.reload().await;
    (e, pkg)
}

/// The short wait of one hoster is over after a second, whatever another one names.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_limit_does_not_hold_up_another_hoster() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let short = busy_hoster(Duration::from_millis(700), Arc::default()).await;
    let long = busy_hoster(Duration::MAX, Arc::default()).await;
    write_plugin(&plugin_dir, "short", &short, 1);
    write_plugin(&plugin_dir, "long", &long, 1500);
    let (e, pkg) = package_of(
        "https://short.test/1\nhttps://long.test/1",
        dir.path(),
        plugin_dir,
    )
    .await;
    let run = e.clone();
    tokio::spawn(async move { run.check_package(pkg).await });
    tokio::time::sleep(Duration::from_secs(10)).await;
    let all = db::package_downloads(&e.db, pkg).await.unwrap();
    let d = all.iter().find(|d| d.url.contains("short")).unwrap();
    assert_eq!((d.online.as_str(), d.error.as_deref()), ("online", None));
    e.shutdown().await;
}

/// A package given a proxy while the check waits: nothing goes around the proxy any more.
#[tokio::test(flavor = "multi_thread")]
async fn the_check_takes_the_proxy_the_package_has_now() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let direct = Arc::new(AtomicUsize::new(0));
    let hoster = busy_hoster(Duration::from_millis(700), direct.clone()).await;
    write_plugin(&plugin_dir, "busy", &hoster, 3);
    let (e, pkg) = package_of("https://busy.test/1", dir.path(), plugin_dir).await;
    let run = e.clone();
    let check = tokio::spawn(async move { run.check_package(pkg).await });
    tokio::time::sleep(Duration::from_millis(1500)).await;
    // A port nobody listens on: whatever arrives at the hoster went around it.
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO proxies(name, url, created_at) VALUES('vpn', ?, 0) RETURNING id",
    )
    .bind(dead)
    .fetch_one(&e.db)
    .await
    .unwrap();
    sqlx::query("UPDATE packages SET proxy_id = ? WHERE id = ?")
        .bind(id)
        .bind(pkg)
        .execute(&e.db)
        .await
        .unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(15), check).await;
    assert_eq!(
        direct.load(Ordering::SeqCst),
        0,
        "requests around the proxy"
    );
    e.shutdown().await;
}

/// Two links wait at the limit; one is deleted meanwhile and one started and finished.
#[tokio::test(flavor = "multi_thread")]
async fn a_link_gone_during_the_wait_is_not_asked_about() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let after = Arc::new(AtomicUsize::new(0));
    let hoster = busy_hoster(Duration::from_millis(700), after.clone()).await;
    write_plugin(&plugin_dir, "busy", &hoster, 3);
    let (e, pkg) = package_of(
        "https://busy.test/1\nhttps://busy.test/2",
        dir.path(),
        plugin_dir,
    )
    .await;
    let run = e.clone();
    let check = tokio::spawn(async move { run.check_package(pkg).await });
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let ids = e.package_ids(pkg).await.unwrap();
    sqlx::query("DELETE FROM downloads WHERE id = ?")
        .bind(ids[0])
        .execute(&e.db)
        .await
        .unwrap();
    sqlx::query("UPDATE downloads SET status = 'finished' WHERE id = ?")
        .bind(ids[1])
        .execute(&e.db)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), check)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(after.load(Ordering::SeqCst), 0);
    e.shutdown().await;
}

/// Shutdown during the wait ends the check.
#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_ends_the_wait() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let hoster = busy_hoster(Duration::MAX, Arc::default()).await;
    write_plugin(&plugin_dir, "busy", &hoster, 1500);
    let (e, pkg) = package_of("https://busy.test/1", dir.path(), plugin_dir).await;
    let run = e.clone();
    let check = tokio::spawn(async move { run.check_package(pkg).await });
    tokio::time::sleep(Duration::from_millis(1500)).await;
    e.shutdown().await;
    tokio::time::timeout(Duration::from_secs(5), check)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

/// The waiting link moves into a package with a proxy: nothing goes around it.
#[tokio::test(flavor = "multi_thread")]
async fn a_link_moved_during_the_wait_takes_the_proxy_of_its_package() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let direct = Arc::new(AtomicUsize::new(0));
    let hoster = busy_hoster(Duration::from_millis(700), direct.clone()).await;
    write_plugin(&plugin_dir, "busy", &hoster, 3);
    let file = plugin_dir.join("busy.js");
    let code = std::fs::read_to_string(&file).unwrap().replace(
        r#"throw new Error("not used");"#,
        r#"throw Object.assign(new Error("limit"), { haulKind: "temporary", haulWait: 600, haulScope: "hoster" });"#,
    );
    std::fs::write(&file, code).unwrap();
    let (e, pkg) = package_of(
        "https://busy.test/1\nhttps://busy.test/2",
        dir.path(),
        plugin_dir,
    )
    .await;
    let run = e.clone();
    let check = tokio::spawn(async move { run.check_package(pkg).await });
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO proxies(name, url, created_at) VALUES('vpn', ?, 0) RETURNING id",
    )
    .bind(dead)
    .fetch_one(&e.db)
    .await
    .unwrap();
    let moved = e.package_ids(pkg).await.unwrap()[0];
    // "Start selected" puts it into a package of its own, which then gets the proxy.
    let other = e.start_selected(pkg, &[moved]).await.unwrap();
    assert_ne!(other, pkg);
    sqlx::query("UPDATE packages SET proxy_id = ? WHERE id = ?")
        .bind(id)
        .bind(other)
        .execute(&e.db)
        .await
        .unwrap();
    // The one that stays behind may be asked about directly; it is not the point here.
    sqlx::query("DELETE FROM downloads WHERE package_id = ?")
        .bind(pkg)
        .execute(&e.db)
        .await
        .unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(15), check).await;
    assert_eq!(
        direct.load(Ordering::SeqCst),
        0,
        "requests around the proxy"
    );
    e.shutdown().await;
}

/// A hoster that answers one link a round and is limited again: every link gets its turn.
#[tokio::test(flavor = "multi_thread")]
async fn a_limit_that_comes_again_and_again_ends_with_every_link_checked() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let last = Arc::new(Mutex::new(None::<Instant>));
    let app = axum::Router::new().fallback(move || {
        let mut last = last.lock().unwrap();
        let ok = last.is_none_or(|t| t.elapsed() > Duration::from_millis(900));
        if ok {
            *last = Some(Instant::now());
        }
        async move {
            if ok {
                StatusCode::OK
            } else {
                StatusCode::TOO_MANY_REQUESTS
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hoster = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    write_plugin(&plugin_dir, "drip", &hoster, 1);
    let never = busy_hoster(Duration::MAX, Arc::default()).await;
    write_plugin(&plugin_dir, "never", &never, 1);
    let mut links: Vec<_> = (0..7).map(|n| format!("https://drip.test/{n}")).collect();
    links.extend((0..7).map(|n| format!("https://never.test/{n}")));
    let (e, pkg) = package_of(&links.join("\n"), dir.path(), plugin_dir).await;
    tokio::time::timeout(Duration::from_secs(40), e.check_package(pkg))
        .await
        .expect("does not end")
        .unwrap();
    for d in db::package_downloads(&e.db, pkg).await.unwrap() {
        let expected = if d.url.contains("drip") {
            "online"
        } else {
            "unknown"
        };
        assert_eq!(d.online, expected, "{}", d.url);
    }
    e.shutdown().await;
}
