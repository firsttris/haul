//! What a waiting link holds up, and what not: passwords, proxies, sessions (from the review of
//! the slots).

use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;

use super::engine_tests::{engine_with, range_server};
use super::multihoster_tests as mh;
use super::{AddLinks, Engine};
use crate::captcha::Captchas;
use crate::db::{self, status, Settings};
use crate::events::Events;
use crate::plugins::PluginManager;

/// `pw.test`: only `/locked` links ask for a password. `turn.test`: one at a time per session.
const PW: &str = r#"var __plugin = { default: { id: "pw", version: 1, matches: [/https?:\/\/pw\.test\//],
    async resolve(link, ctx) {
        if (link.includes("/locked")) await ctx.password.get();
        return { url: link.split("?to=")[1] };
    } } };"#;
const TURN: &str = r#"var __plugin = { default: { id: "turn", version: 1, serial: true, matches: [/https?:\/\/turn\.test\//],
    async resolve(link, ctx) {
        if (link.includes("/slow")) await ctx.wait(60);
        return { url: link.split("?to=")[1] };
    } } };"#;
const MULTI: &str = r#"var __plugin = { default: { id: "mh", version: 1, matches: [], multihoster: true, accountRequired: true,
    async resolve(link, ctx) {
        if (link.includes("/locked")) await ctx.password.get();
        return { url: link.split("?to=")[1] };
    },
    async checkAccount(ctx) { return { valid: true, premium: true, hosts: ["a.test", "b.test"] }; } } };"#;

async fn setup(dir: &Path, max_parallel: u32) -> (Arc<Engine>, Arc<Captchas>, String) {
    let p = dir.join("plugins");
    std::fs::create_dir_all(&p).unwrap();
    for (n, c) in [("pw", PW), ("turn", TURN), ("mh", MULTI)] {
        std::fs::write(p.join(format!("{n}.js")), c).unwrap();
    }
    let plugins = PluginManager::new(vec![(p, true)], None);
    plugins.reload().await;
    let captchas = Arc::new(Captchas::new(Events::new()));
    plugins.set_captchas(captchas.clone());
    let e = engine_with(dir, plugins).await;
    let s = Settings {
        max_parallel,
        ..e.settings()
    };
    e.update_settings(s).await.unwrap();
    let file = range_server(Arc::new(vec![7; 1000]), Arc::default()).await;
    (e, captchas, format!("{file}/file.bin"))
}

async fn add(e: &Arc<Engine>, links: &[String], proxy: Option<i64>) -> Vec<i64> {
    let pkg = e
        .add_links(AddLinks {
            links: links.join("\n"),
            start: true,
            proxy,
            ..Default::default()
        })
        .await
        .unwrap();
    let ids = e.package_ids(pkg).await.unwrap();
    assert_eq!(ids.len(), links.len());
    ids
}

async fn status_of(e: &Engine, id: i64) -> String {
    db::get_download(&e.db, id).await.unwrap().unwrap().status
}

async fn becomes(e: &Engine, id: i64, want: &str, what: &str) {
    for _ in 0..400 {
        if status_of(e, id).await == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{what}: download {id} is {}", status_of(e, id).await);
}

async fn asked(c: &Captchas) {
    for _ in 0..400 {
        if !c.list().is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("nobody was asked");
}

/// The password belongs to one file: the hoster's other links need none.
#[tokio::test(flavor = "multi_thread")]
async fn a_password_question_does_not_hold_the_hosters_other_links() {
    let dir = tempfile::tempdir().unwrap();
    let (e, c, file) = setup(dir.path(), 2).await;
    add(&e, &[format!("https://pw.test/locked?to={file}")], None).await;
    asked(&c).await;
    let ids = add(&e, &[format!("https://pw.test/open?to={file}")], None).await;
    becomes(&e, ids[0], status::FINISHED, "needs no password").await;
    e.shutdown().await;
}

/// Each proxy is a session (and guest) of its own at the hoster.
#[tokio::test(flavor = "multi_thread")]
async fn a_serial_hoster_serves_one_link_per_proxy() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _, file) = setup(dir.path(), 3).await;
    let url = crate::proxy::tests::proxy_server(Arc::new(AtomicU64::new(0))).await;
    let proxy: i64 = sqlx::query_scalar(
        "INSERT INTO proxies(name, url, created_at) VALUES('p', ?, 0) RETURNING id",
    )
    .bind(url)
    .fetch_one(&e.db)
    .await
    .unwrap();
    let slow = add(&e, &["https://turn.test/slow".into()], None).await;
    becomes(&e, slow[0], status::RESOLVING, "first").await;
    let ids = add(&e, &[format!("https://turn.test/x?to={file}")], Some(proxy)).await;
    becomes(&e, ids[0], status::FINISHED, "through the proxy").await;
    e.shutdown().await;
}

/// The account runs one call at a time: links behind its open question wait in the slots.
#[tokio::test(flavor = "multi_thread")]
async fn links_behind_a_multihosters_question_leave_the_slots() {
    let dir = tempfile::tempdir().unwrap();
    let (e, c, file) = setup(dir.path(), 2).await;
    mh::add_account(&e, "mh", "me").await;
    add(&e, &[format!("https://a.test/locked?to={file}")], None).await;
    asked(&c).await;
    let ids = add(
        &e,
        &[
            format!("https://b.test/1?to={file}"),
            format!("https://b.test/2?to={file}"),
            file.clone(),
        ],
        None,
    )
    .await;
    becomes(&e, ids[2], status::FINISHED, "plain link").await;
    e.shutdown().await;
}

/// Hosters only a multihoster knows have no plugin; their links wait one per hoster too.
#[tokio::test(flavor = "multi_thread")]
async fn not_every_link_starts_behind_a_multihosters_question() {
    let dir = tempfile::tempdir().unwrap();
    let (e, c, file) = setup(dir.path(), 2).await;
    mh::add_account(&e, "mh", "me").await;
    add(&e, &[format!("https://a.test/locked?to={file}")], None).await;
    asked(&c).await;
    let mut links: Vec<String> = (0..30)
        .map(|i| format!("https://b.test/{i}?to={file}"))
        .collect();
    links.push(file.clone());
    let ids = add(&e, &links, None).await;
    becomes(&e, ids[30], status::FINISHED, "plain link").await;
    let started = e.active_count();
    assert!(started <= 4, "{started} started");
    e.shutdown().await;
}

/// A password question gives the only slot away (green; guards captcha.rs `ask_password`).
#[tokio::test(flavor = "multi_thread")]
async fn a_password_question_does_not_hold_the_only_slot() {
    let dir = tempfile::tempdir().unwrap();
    let (e, c, file) = setup(dir.path(), 1).await;
    add(&e, &[format!("https://pw.test/locked?to={file}")], None).await;
    asked(&c).await;
    let ids = add(&e, std::slice::from_ref(&file), None).await;
    becomes(&e, ids[0], status::FINISHED, "plain link").await;
    e.shutdown().await;
}

/// Pausing the link with the open question lets the hoster's next one go (green).
#[tokio::test(flavor = "multi_thread")]
async fn pausing_the_question_passes_the_hoster_on() {
    let dir = tempfile::tempdir().unwrap();
    let (e, c, file) = setup(dir.path(), 1).await;
    let q = add(&e, &[format!("https://pw.test/locked?to={file}")], None).await;
    asked(&c).await;
    let ids = add(&e, &[format!("https://pw.test/open?to={file}")], None).await;
    e.pause(&q).await.unwrap();
    becomes(&e, ids[0], status::FINISHED, "next").await;
    assert!(c.list().is_empty());
    assert_eq!(status_of(&e, q[0]).await, status::PAUSED);
    e.shutdown().await;
}
