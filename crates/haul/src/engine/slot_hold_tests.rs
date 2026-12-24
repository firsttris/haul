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
    async checkAccount(ctx) { return { valid: true, premium: true, hosts: ["a.test", "b.test", ...Array.from({ length: 12 }, (_, i) => `h${i}.test`)] }; } } };"#;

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

/// Sends the start of a file, then nothing.
async fn stalling_server() -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            tokio::spawn(async move {
                let mut b = [0u8; 2048];
                let _ = s.read(&mut b).await;
                let _ = s
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nabc")
                    .await;
                tokio::time::sleep(Duration::from_secs(60)).await;
            });
        }
    });
    format!("http://{a}/f.bin")
}

async fn waiting_behind(e: &Engine, n: usize) {
    for _ in 0..400 {
        if e.active_count() >= n && e.busy_slots() == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{} active, {} busy", e.active_count(), e.busy_slots());
}

/// Nothing of the links behind the question can expire: they were not resolved yet.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_does_not_start_all_that_waited_behind_it() {
    let dir = tempfile::tempdir().unwrap();
    let (e, c, _) = setup(dir.path(), 2).await;
    let file = stalling_server().await;
    mh::add_account(&e, "mh", "me").await;
    add(&e, &[format!("https://a.test/locked?to={file}")], None).await;
    asked(&c).await;
    let links: Vec<String> = (0..12)
        .map(|i| format!("https://h{i}.test/x?to={file}"))
        .collect();
    add(&e, &links, None).await;
    waiting_behind(&e, 13).await;
    let q = c.list().remove(0);
    assert!(c.solve(&q.id, &q.secret, "pw"));
    tokio::time::sleep(Duration::from_secs(4)).await;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM downloads WHERE status = 'downloading'")
        .fetch_one(&e.db)
        .await
        .unwrap();
    e.shutdown().await;
    // The answered one may come on top of the two slots.
    assert!(n <= 3, "{n} downloads load at once, the setting is 2");
}

/// Whoever goes, the next links and questions of the account work as before.
#[tokio::test(flavor = "multi_thread")]
async fn pausing_asker_or_waiter_leaks_nothing() {
    for delete in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (e, c, file) = setup(dir.path(), 1).await;
        mh::add_account(&e, "mh", "me").await;
        let q = add(&e, &[format!("https://a.test/locked?to={file}")], None).await;
        asked(&c).await;
        let w = add(&e, &[format!("https://b.test/1?to={file}")], None).await;
        waiting_behind(&e, 2).await;
        // The waiter goes: its hoster's next link takes its place.
        e.pause(&w).await.unwrap();
        let w2 = add(&e, &[format!("https://b.test/2?to={file}")], None).await;
        waiting_behind(&e, 2).await;
        // The one that asks goes: the flag with it.
        if delete {
            e.delete(&q).await.unwrap();
        } else {
            e.pause(&q).await.unwrap();
        }
        becomes(&e, w2[0], status::FINISHED, "waiter").await;
        // The flag works again for the next question, and is not stuck after it.
        let q2 = add(&e, &[format!("https://a.test/locked2?to={file}")], None).await;
        asked(&c).await;
        let w3 = add(
            &e,
            &[format!("https://b.test/3?to={file}"), file.clone()],
            None,
        )
        .await;
        becomes(&e, w3[1], status::FINISHED, "plain").await;
        let v = c.list().remove(0);
        assert!(c.solve(&v.id, &v.secret, "pw"));
        becomes(&e, q2[0], status::FINISHED, "answered").await;
        becomes(&e, w3[0], status::FINISHED, "behind").await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!((e.active_count(), e.held_hosters().len()), (0, 0));
        e.shutdown().await;
    }
}
