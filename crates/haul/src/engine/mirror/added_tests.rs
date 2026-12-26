//! Mirrors that come late: while a check, the main link or the package's end is under way.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::tests::*;
use super::*;
use crate::engine::engine_tests::{engine_with, wait_for};
use crate::engine::AddLinks;
use crate::plugins::PluginManager;
use crate::util::now_ms;

/// `a` and `b` with their own `check` bodies; `BASE` is the file server.
async fn engine_checks(
    dir: &std::path::Path,
    a: (&str, &str),
    b: (&str, &str),
) -> (Arc<Engine>, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let plugin_dir = dir.join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    for (id, (check, resolve)) in [("a", a), ("b", b)] {
        let code = script(id, check, resolve).replace("BASE", &base);
        std::fs::write(plugin_dir.join(format!("{id}.js")), code).unwrap();
    }
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    (engine_with(dir, plugins).await, seen)
}

const SAME: &str = r#"return { online: true, name: "Movie.2026.part1.rar", size: 1000 };"#;

async fn add_to(e: &Arc<Engine>, pkg: i64, links: &str) {
    e.add_links(AddLinks {
        links: links.into(),
        package_id: Some(pkg),
        ..Default::default()
    })
    .await
    .unwrap();
}

async fn disable_free(e: &Engine) {
    let mut settings = e.settings();
    settings.disable_free_downloads = true;
    e.update_settings(settings).await.unwrap();
}

/// Free downloads are off, but no account covers the file: it loads free. The hoster at its limit
/// is still not asked.
#[tokio::test(flavor = "multi_thread")]
async fn a_limited_hoster_is_not_asked_free_with_free_downloads_off() {
    let dir = tempfile::tempdir().unwrap();
    let (e, seen) = engine(
        dir.path(),
        r#"return { url: "BASE/file.bin?via=a" };"#,
        r#"return { url: "BASE/file.bin?via=b" };"#,
    )
    .await;
    disable_free(&e).await;
    let pkg = add(&e, "https://a.test/f/1 https://b.test/f/1", false).await;
    let d = downloads_of(&e, pkg, 1).await.remove(0);
    e.set_hoster_wait("a", now_ms() + 3_600_000, "a limit");
    e.start_package(pkg).await.unwrap();
    wait_for(&e, d.id, status::FINISHED).await;
    assert_eq!(*seen.lock().unwrap(), ["b"]);
    e.shutdown().await;
}

/// The account's link resolves, but its server fails: the mirror must not load free.
#[tokio::test(flavor = "multi_thread")]
async fn no_free_mirror_after_the_accounts_server_failed() {
    let dir = tempfile::tempdir().unwrap();
    let (e, seen) = engine(
        dir.path(),
        r#"return { url: "BASE/gone.bin" };"#,
        r#"return { url: "BASE/file.bin?via=b-free" };"#,
    )
    .await;
    add_account(&e, "a").await;
    disable_free(&e).await;
    let pkg = add(&e, "https://a.test/f/1 https://b.test/f/1", false).await;
    downloads_of(&e, pkg, 1).await;
    e.start_package(pkg).await.unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(
        seen.lock().unwrap().is_empty(),
        "loaded free: {:?}",
        seen.lock().unwrap()
    );
    e.shutdown().await;
}

/// Another hoster's check is limited for 20 minutes: a link without any mirror still loads.
#[tokio::test(flavor = "multi_thread")]
async fn a_limited_check_does_not_hold_other_new_links() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = engine_checks(
        dir.path(),
        (
            r#"throw Object.assign(new Error("check limit"), { haulKind: "temporary", haulWait: 1200, haulScope: "hoster" });"#,
            r#"return { url: "BASE/file.bin?via=a" };"#,
        ),
        (SAME, r#"return { url: "BASE/file.bin?via=b" };"#),
    )
    .await;
    let pkg = add(&e, "https://b.test/f/1", true).await;
    let first = e.package_ids(pkg).await.unwrap()[0];
    wait_for(&e, first, status::FINISHED).await;
    add_to(&e, pkg, "https://a.test/f/2 https://b.test/f/3").await;
    let ids = e.package_ids(pkg).await.unwrap();
    tokio::time::sleep(Duration::from_secs(8)).await;
    let mut left = Vec::new();
    for id in &ids[1..] {
        let d = db::get_download(&e.db, *id).await.unwrap().unwrap();
        if d.status != status::FINISHED {
            left.push((d.url, d.status, d.hold, d.error));
        }
    }
    assert!(left.is_empty(), "{left:?}");
    e.shutdown().await;
}

/// The mirror was added with its own download password.
#[tokio::test(flavor = "multi_thread")]
async fn a_mirror_keeps_its_download_password() {
    let dir = tempfile::tempdir().unwrap();
    let (e, seen) = engine(
        dir.path(),
        r#"throw Object.assign(new Error("a limit"), { haulKind: "temporary", haulWait: 3600 });"#,
        r#"if ((await ctx.password.get()) !== "pw") throw new Error("password missing");
           return { url: "BASE/file.bin?via=b" };"#,
    )
    .await;
    // The plugins get saved passwords through it.
    let captchas = crate::captcha::Captchas::new(crate::events::Events::new());
    e.plugins.set_captchas(Arc::new(captchas));
    let pkg = add(&e, "https://a.test/f/1", true).await;
    let id = e.package_ids(pkg).await.unwrap()[0];
    until_error(&e, id).await;
    e.add_links(AddLinks {
        links: "https://b.test/f/1".into(),
        package_id: Some(pkg),
        download_password: Some("pw".into()),
        ..Default::default()
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(
        *seen.lock().unwrap(),
        ["b"],
        "the link with the password did not load"
    );
    e.shutdown().await;
}

/// The mirror comes while the main link is being resolved (a countdown), which then is limited.
#[tokio::test(flavor = "multi_thread")]
async fn a_mirror_added_while_the_main_link_resolves_is_tried() {
    let dir = tempfile::tempdir().unwrap();
    let (e, seen) = engine(
        dir.path(),
        r#"await ctx.wait(4); throw Object.assign(new Error("a limit"), { haulKind: "temporary", haulWait: 3600 });"#,
        r#"return { url: "BASE/file.bin?via=b" };"#,
    )
    .await;
    let pkg = add(&e, "https://a.test/f/1", true).await;
    let id = e.package_ids(pkg).await.unwrap()[0];
    wait_for(&e, id, status::RESOLVING).await;
    sqlx::query("UPDATE downloads SET name = ?, size = ? WHERE id = ?")
        .bind(NAME)
        .bind(SIZE)
        .bind(id)
        .execute(&e.db)
        .await
        .unwrap();
    add_to(&e, pkg, "https://b.test/f/1").await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    let d = db::get_download(&e.db, id).await.unwrap().unwrap();
    assert_eq!(of(&e, id).await.unwrap().len(), 1, "grouped");
    assert_eq!(
        d.status,
        status::FINISHED,
        "{:?}, retry in {:?} s; loaded: {:?}",
        d.error,
        d.retry_at.map(|t| (t - now_ms()) / 1000),
        seen.lock().unwrap()
    );
    e.shutdown().await;
}

/// The main link finishes while the check of its new mirror runs: the package is still extracted.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_is_extracted_although_its_last_link_became_a_mirror() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let slow = format!("await ctx.wait(4); {SAME}");
    let (e, _) = engine_checks(
        dir.path(),
        (
            SAME,
            r#"await ctx.wait(1); return { url: "BASE/file.bin?via=a" };"#,
        ),
        (&slow, r#"return { url: "BASE/file.bin?via=b" };"#),
    )
    .await;
    let extract_of = async |pkg| db::get_package(&e.db, pkg).await.unwrap().unwrap().extract;
    // Without a mirror: extracted at the end (and failed, the bytes are no archive).
    let plain = e
        .add_links(AddLinks {
            links: "https://a.test/f/9".into(),
            package_name: Some("Plain".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(plain).await.unwrap()[0];
    wait_for(&e, id, status::FINISHED).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(extract_of(plain).await.as_deref(), Some("failed"));

    let pkg = add(&e, "https://a.test/f/1", true).await;
    let id = e.package_ids(pkg).await.unwrap()[0];
    // The first links' own check is over.
    tokio::time::sleep(Duration::from_millis(500)).await;
    add_to(&e, pkg, "https://b.test/f/1").await;
    wait_for(&e, id, status::FINISHED).await;
    tokio::time::sleep(Duration::from_secs(7)).await;
    downloads_of(&e, pkg, 1).await;
    assert_eq!(
        extract_of(pkg).await.as_deref(),
        Some("failed"),
        "never extracted"
    );
    e.shutdown().await;
}

/// The package is started between reading its links and grouping them.
#[tokio::test(flavor = "multi_thread")]
async fn a_link_started_meanwhile_is_not_taken_off_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = engine(
        dir.path(),
        r#"return { url: "BASE/file.bin?via=a" };"#,
        r#"await ctx.wait(20); return { url: "BASE/file.bin?via=b" };"#,
    )
    .await;
    let pkg: i64 = sqlx::query_scalar("INSERT INTO packages(name, target_dir, source, collector, created_at) VALUES('Pack', 'Pack', 'manual', 1, 0) RETURNING id")
        .fetch_one(&e.db).await.unwrap();
    for (u, p) in [("https://a.test/f/1", "a"), ("https://b.test/f/1", "b")] {
        sqlx::query("INSERT INTO downloads(package_id, url, plugin_id, status, name, size, online, created_at) VALUES(?, ?, ?, 'collected', ?, ?, 'online', 0)")
            .bind(pkg).bind(u).bind(p).bind(NAME).bind(SIZE).execute(&e.db).await.unwrap();
    }
    // A writer is busy: the grouping has read the links and waits for its turn.
    let mut busy = e.db.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let settle = {
        let e = e.clone();
        tokio::spawn(async move { settle_after_check(&e, pkg, &[]).await })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    // What `start_package` and the worker write.
    sqlx::query("UPDATE packages SET collector = 0 WHERE id = ?")
        .bind(pkg)
        .execute(&mut *busy)
        .await
        .unwrap();
    sqlx::query("UPDATE downloads SET status = 'downloading' WHERE package_id = ?")
        .bind(pkg)
        .execute(&mut *busy)
        .await
        .unwrap();
    busy.commit().await.unwrap();
    settle.await.unwrap().unwrap();
    assert_eq!(
        db::package_downloads(&e.db, pkg).await.unwrap().len(),
        2,
        "a running download was deleted"
    );
    e.shutdown().await;
}

/// Two additions right after each other: the check of the first must not let the links of the
/// second one go, whose check still runs.
#[tokio::test(flavor = "multi_thread")]
async fn the_check_of_one_addition_does_not_release_the_next() {
    let dir = tempfile::tempdir().unwrap();
    let (e, seen) = engine_checks(
        dir.path(),
        (r#"await ctx.wait(2); return { online: true, name: link.endsWith("/1") ? "Movie.2026.part1.rar" : "other.rar", size: 1000 };"#,
         r#"return { url: "BASE/file.bin?via=a" };"#),
        (&format!("await ctx.wait(6); {SAME}"), r#"return { url: "BASE/file.bin?via=b" };"#),
    )
    .await;
    let pkg = add(&e, "https://a.test/f/1", true).await;
    let id = e.package_ids(pkg).await.unwrap()[0];
    wait_for(&e, id, status::FINISHED).await;
    add_to(&e, pkg, "https://a.test/f/2").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    add_to(&e, pkg, "https://b.test/f/1").await;
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(
        *seen.lock().unwrap(),
        ["a", "a"],
        "the mirror was loaded too"
    );
    e.shutdown().await;
}
