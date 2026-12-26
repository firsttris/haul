//! Mirrors: links of one file grouped after the check, and tried when a link is limited.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::Query;
use axum::http::header;
use axum::routing::get;

use super::*;
use crate::engine::engine_tests::{engine_with, wait_for};
use crate::engine::AddLinks;
use crate::plugins::PluginManager;
use crate::util::now_ms;

pub(super) const NAME: &str = "Movie.2026.part1.rar";
pub(super) const SIZE: i64 = 1000;

/// A plugin `id` for `id.test` links: its `check` names every link [`NAME`] and [`SIZE`].
pub(super) fn script(id: &str, check: &str, resolve: &str) -> String {
    format!(
        r#"var __plugin = {{ default: {{ id: "{id}", version: 1, matches: [/{id}\.test/],
            async check(link, ctx) {{ {check} }},
            async resolve(link, ctx) {{ {resolve} }},
            async checkAccount(ctx) {{ return {{ valid: true, premium: true }}; }},
        }} }};"#
    )
}

/// Serves [`NAME`] and notes the `via` of each request: which link loaded the file.
pub(super) async fn file_server(seen: Arc<Mutex<Vec<String>>>) -> String {
    let app = axum::Router::new().route(
        "/file.bin",
        get(move |Query(q): Query<HashMap<String, String>>| {
            seen.lock()
                .unwrap()
                .push(q.get("via").cloned().unwrap_or_default());
            async {
                (
                    [(
                        header::CONTENT_DISPOSITION,
                        "attachment; filename=\"Movie.2026.part1.rar\"",
                    )],
                    vec![7u8; 1000],
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

/// An engine with `a` (`a.test`) and `b` (`b.test`) plugins. Both checks answer the same file.
pub(super) async fn engine(
    dir: &std::path::Path,
    resolve_a: &str,
    resolve_b: &str,
) -> (Arc<Engine>, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let check = format!(r#"return {{ online: true, name: "{NAME}", size: {SIZE} }};"#);
    let plugin_dir = dir.join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let fill = |code: &str| code.replace("BASE", &base);
    std::fs::write(
        plugin_dir.join("a.js"),
        script("a", &check, &fill(resolve_a)),
    )
    .unwrap();
    std::fs::write(
        plugin_dir.join("b.js"),
        script("b", &check, &fill(resolve_b)),
    )
    .unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    (engine_with(dir, plugins).await, seen)
}

pub(super) async fn add(e: &Arc<Engine>, links: &str, start: bool) -> i64 {
    e.add_links(AddLinks {
        links: links.into(),
        package_name: Some("Pack".into()),
        start,
        ..Default::default()
    })
    .await
    .unwrap()
}

/// Waits until the package has `want` downloads: the check has grouped the mirrors.
pub(super) async fn downloads_of(e: &Arc<Engine>, pkg: i64, want: usize) -> Vec<Download> {
    for _ in 0..200 {
        let downloads = db::package_downloads(&e.db, pkg).await.unwrap();
        if downloads.len() == want {
            return downloads;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("package {pkg} never had {want} downloads");
}

pub(super) async fn add_account(e: &Engine, plugin: &str) -> i64 {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO accounts(plugin_id, user, secret, created_at) VALUES(?, 'me', ?, 0) RETURNING id",
    )
    .bind(plugin)
    .bind(e.secrets.encrypt("pw").unwrap())
    .fetch_one(&e.db)
    .await
    .unwrap();
    e.check_account(id).await.unwrap();
    id
}

pub(super) async fn until_error(e: &Arc<Engine>, id: i64) -> Download {
    for _ in 0..200 {
        let d = db::get_download(&e.db, id).await.unwrap().unwrap();
        if d.error.is_some() {
            return d;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no error recorded for download {id}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_check_groups_a_file_s_main_link_and_its_mirrors() {
    let dir = tempfile::tempdir().unwrap();
    let (e, seen) = engine(
        dir.path(),
        r#"throw Object.assign(new Error("a limit"), { haulKind: "temporary", haulWait: 3600 });"#,
        r#"return { url: "BASE/file.bin?via=b" };"#,
    )
    .await;
    let pkg = add(&e, "https://a.test/f/1 https://b.test/f/1", false).await;
    let downloads = downloads_of(&e, pkg, 1).await;
    let d = &downloads[0];
    assert_eq!(
        (d.url.as_str(), d.plugin_id.as_deref()),
        ("https://a.test/f/1", Some("a"))
    );
    let mirrors = of(&e, d.id).await.unwrap();
    assert_eq!(mirrors.len(), 1);
    assert_eq!(
        (mirrors[0].url.as_str(), mirrors[0].plugin_id.as_deref()),
        ("https://b.test/f/1", Some("b"))
    );
    // The main link is limited: the mirror loads the file and becomes the download's link.
    e.start_package(pkg).await.unwrap();
    let finished = wait_for(&e, d.id, status::FINISHED).await;
    assert_eq!(
        (finished.url.as_str(), finished.plugin_id.as_deref()),
        ("https://b.test/f/1", Some("b"))
    );
    assert_eq!(*seen.lock().unwrap(), ["b"]);
    let mirrors = of(&e, d.id).await.unwrap();
    assert_eq!(mirrors.len(), 1);
    assert_eq!(mirrors[0].url, "https://a.test/f/1");
    assert!(dir.path().join("done/Pack").join(NAME).is_file());
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paid_mirror_beats_the_free_download_of_the_main_link() {
    let dir = tempfile::tempdir().unwrap();
    let (e, seen) = engine(
        dir.path(),
        r#"return { url: "BASE/file.bin?via=a-free" };"#,
        r#"return { url: "BASE/file.bin?via=b-" + (ctx.account.get() ? "account" : "free") };"#,
    )
    .await;
    add_account(&e, "b").await;
    let pkg = add(&e, "https://a.test/f/1 https://b.test/f/1", false).await;
    let d = downloads_of(&e, pkg, 1).await.remove(0);
    e.start_package(pkg).await.unwrap();
    wait_for(&e, d.id, status::FINISHED).await;
    assert_eq!(*seen.lock().unwrap(), ["b-account"]);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mirrors_added_to_a_started_package_wake_its_waiting_link() {
    let dir = tempfile::tempdir().unwrap();
    let (e, seen) = engine(
        dir.path(),
        r#"throw Object.assign(new Error("a limit"), { haulKind: "temporary", haulWait: 3600 });"#,
        r#"return { url: "BASE/file.bin?via=b" };"#,
    )
    .await;
    let pkg = add(&e, "https://a.test/f/1", true).await;
    let id = e.package_ids(pkg).await.unwrap()[0];
    let waiting = until_error(&e, id).await;
    assert_eq!(waiting.status, status::QUEUED);
    assert!(waiting.retry_at.is_some_and(|at| at > now_ms() + 60_000));

    // The mirror is added to the package that is already in the queue.
    e.add_links(AddLinks {
        links: "https://b.test/f/1".into(),
        package_id: Some(pkg),
        ..Default::default()
    })
    .await
    .unwrap();
    let finished = wait_for(&e, id, status::FINISHED).await;
    assert_eq!(finished.url, "https://b.test/f/1");
    assert_eq!(*seen.lock().unwrap(), ["b"]);
    assert_eq!(of(&e, id).await.unwrap().len(), 1);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn links_of_one_hoster_are_no_mirrors_of_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = engine(
        dir.path(),
        r#"return { url: "BASE/file.bin?via=a" };"#,
        r#"return { url: "BASE/file.bin?via=b" };"#,
    )
    .await;
    let pkg = add(&e, "https://a.test/f/1 https://a.test/f/2", false).await;
    e.check_package(pkg).await.unwrap();
    let downloads = db::package_downloads(&e.db, pkg).await.unwrap();
    assert_eq!(downloads.len(), 2);
    for d in downloads {
        assert!(of(&e, d.id).await.unwrap().is_empty());
    }
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_soonest_wait_is_kept_when_no_link_resolves() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = engine(
        dir.path(),
        r#"throw Object.assign(new Error("a slow limit"), { haulKind: "temporary", haulWait: 3600 });"#,
        r#"throw Object.assign(new Error("b quick limit"), { haulKind: "temporary", haulWait: 120 });"#,
    )
    .await;
    let pkg = add(&e, "https://a.test/f/1 https://b.test/f/1", false).await;
    let d = downloads_of(&e, pkg, 1).await.remove(0);
    e.start_package(pkg).await.unwrap();
    let waiting = until_error(&e, d.id).await;
    assert_eq!(waiting.status, status::QUEUED);
    assert_eq!(waiting.error.as_deref(), Some("b quick limit"));
    let left = waiting.retry_at.unwrap() - now_ms();
    assert!((90_000..=130_000).contains(&left), "{left} ms left");
    e.shutdown().await;
}

const HOSTER_LIMIT: &str = r#"throw Object.assign(new Error("a limit"), { haulKind: "temporary", haulWait: 3600, haulScope: "hoster" });"#;

/// Another file of `a` has met the limit of the hoster: this one has a mirror and need not wait.
#[tokio::test(flavor = "multi_thread")]
async fn a_limit_of_the_main_links_hoster_does_not_hold_a_file_with_a_mirror() {
    let dir = tempfile::tempdir().unwrap();
    let (e, seen) = engine(
        dir.path(),
        HOSTER_LIMIT,
        r#"return { url: "BASE/file.bin?via=b" };"#,
    )
    .await;
    let pkg = add(&e, "https://a.test/f/1 https://b.test/f/1", false).await;
    let d = downloads_of(&e, pkg, 1).await.remove(0);
    e.set_hoster_wait("a", now_ms() + 3_600_000, "a limit");
    e.start_package(pkg).await.unwrap();
    wait_for(&e, d.id, status::FINISHED).await;
    assert_eq!(*seen.lock().unwrap(), ["b"]);
    e.shutdown().await;
}

/// The limit of a mirror's hoster holds for that hoster, not for the main link's.
#[tokio::test(flavor = "multi_thread")]
async fn a_limit_of_the_mirrors_hoster_is_not_the_main_links() {
    let dir = tempfile::tempdir().unwrap();
    let (e, seen) = engine(
        dir.path(),
        r#"if (link.endsWith("/1")) throw new Error("not this file"); return { url: "BASE/file.bin?via=a" };"#,
        HOSTER_LIMIT,
    )
    .await;
    let pkg = add(&e, "https://a.test/f/1 https://b.test/f/1", false).await;
    let d = downloads_of(&e, pkg, 1).await.remove(0);
    e.start_package(pkg).await.unwrap();
    until_error(&e, d.id).await;
    let other = add(&e, "https://a.test/f/2", true).await;
    let id = e.package_ids(other).await.unwrap()[0];
    wait_for(&e, id, status::FINISHED).await;
    assert_eq!(*seen.lock().unwrap(), ["a"]);
    e.shutdown().await;
}

/// The link resolves, but its server no longer has the file.
#[tokio::test(flavor = "multi_thread")]
async fn a_mirror_loads_the_file_when_the_main_links_server_does_not_have_it() {
    let dir = tempfile::tempdir().unwrap();
    let (e, seen) = engine(
        dir.path(),
        r#"return { url: "BASE/gone.bin" };"#,
        r#"return { url: "BASE/file.bin?via=b" };"#,
    )
    .await;
    let pkg = add(&e, "https://a.test/f/1 https://b.test/f/1", false).await;
    let d = downloads_of(&e, pkg, 1).await.remove(0);
    e.start_package(pkg).await.unwrap();
    wait_for(&e, d.id, status::FINISHED).await;
    assert_eq!(*seen.lock().unwrap(), ["b"]);
    e.shutdown().await;
}

/// Added once more, a link of the package is neither loaded nor listed twice.
#[tokio::test(flavor = "multi_thread")]
async fn a_link_the_package_has_is_not_added_again() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = engine(
        dir.path(),
        r#"return { url: "BASE/file.bin?via=a" };"#,
        r#"return { url: "BASE/file.bin?via=b" };"#,
    )
    .await;
    let pkg = add(&e, "https://a.test/f/1 https://b.test/f/1", false).await;
    let d = downloads_of(&e, pkg, 1).await.remove(0);
    e.add_links(AddLinks {
        links: "https://a.test/f/1 https://b.test/f/1".into(),
        package_id: Some(pkg),
        ..Default::default()
    })
    .await
    .unwrap();
    e.check_package(pkg).await.unwrap();
    assert_eq!(db::package_downloads(&e.db, pkg).await.unwrap().len(), 1);
    assert_eq!(of(&e, d.id).await.unwrap().len(), 1);
    e.shutdown().await;
}

/// *Disable free downloads*: an account covers the file through one link, so no other link loads
/// it for free while that account is at its limit.
#[tokio::test(flavor = "multi_thread")]
async fn a_free_mirror_does_not_step_in_when_free_downloads_are_off() {
    let dir = tempfile::tempdir().unwrap();
    let (e, seen) = engine(
        dir.path(),
        HOSTER_LIMIT,
        r#"return { url: "BASE/file.bin?via=b-free" };"#,
    )
    .await;
    add_account(&e, "a").await;
    let mut settings = e.settings();
    settings.disable_free_downloads = true;
    e.update_settings(settings).await.unwrap();
    let pkg = add(&e, "https://a.test/f/1 https://b.test/f/1", false).await;
    let d = downloads_of(&e, pkg, 1).await.remove(0);
    e.start_package(pkg).await.unwrap();
    let waiting = until_error(&e, d.id).await;
    assert_eq!(waiting.status, status::QUEUED);
    assert_eq!(waiting.error.as_deref(), Some("a limit"));
    assert!(seen.lock().unwrap().is_empty(), "nothing was loaded free");
    e.shutdown().await;
}
