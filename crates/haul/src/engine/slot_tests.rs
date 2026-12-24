//! Links that wait, for their hoster's turn or for a person, do not keep the others from loading.

use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;

use super::engine_tests::{engine_with, range_server};
use super::{AddLinks, Engine};
use crate::captcha::{CaptchaView, Captchas};
use crate::db::{self, status, Settings};
use crate::events::Events;
use crate::plugins::PluginManager;

/// `turn.test`: one link at a time, `/slow` never gets its file. `ask.test`: a captcha per link.
const TURN: &str = r#"var __plugin = { default: { id: "turn", version: 1, serial: true,
    matches: [/https?:\/\/turn\.test\//],
    async resolve(link, ctx) {
        if (link.includes("/slow")) await ctx.wait(60);
        return { url: link.split("?to=")[1] };
    },
} };"#;
const ASK: &str = r#"var __plugin = { default: { id: "ask", version: 1,
    matches: [/https?:\/\/ask\.test\//],
    async resolve(link, ctx) {
        await ctx.captcha.solve({ kind: "turnstile", siteKey: "KEY", pageUrl: link });
        return { url: link.split("?to=")[1] };
    },
} };"#;

async fn setup(dir: &Path, max_parallel: u32) -> (Arc<Engine>, Arc<Captchas>, String) {
    let plugin_dir = dir.join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(plugin_dir.join("turn.js"), TURN).unwrap();
    std::fs::write(plugin_dir.join("ask.js"), ASK).unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let captchas = Arc::new(Captchas::new(Events::new()));
    plugins.set_captchas(captchas.clone());
    let e = engine_with(dir, plugins).await;
    let settings = Settings {
        max_parallel,
        ..e.settings()
    };
    e.update_settings(settings).await.unwrap();
    let file = range_server(Arc::new(vec![7; 1000]), Arc::new(AtomicU64::new(0))).await;
    (e, captchas, format!("{file}/file.bin"))
}

async fn add(e: &Arc<Engine>, links: &[String]) -> Vec<i64> {
    let pkg = e
        .add_links(AddLinks {
            links: links.join("\n"),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let downloads = db::package_downloads(&e.db, pkg).await.unwrap();
    assert_eq!(downloads.len(), links.len());
    downloads.iter().map(|d| d.id).collect()
}

async fn status_of(e: &Engine, id: i64) -> String {
    db::get_download(&e.db, id).await.unwrap().unwrap().status
}

async fn finishes(e: &Engine, id: i64) {
    for _ in 0..400 {
        if status_of(e, id).await == status::FINISHED {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("download {id} is {}", status_of(e, id).await);
}

async fn questions(c: &Captchas, count: usize) -> Vec<CaptchaView> {
    for _ in 0..400 {
        let list = c.list();
        if list.len() == count {
            return list;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{} questions, not {count}", c.list().len());
}

#[tokio::test(flavor = "multi_thread")]
async fn links_waiting_for_their_hosters_turn_leave_the_slots_to_others() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _, file) = setup(dir.path(), 2).await;
    // More than the scheduler reads at once.
    let mut links: Vec<String> = (0..30)
        .map(|i| format!("https://turn.test/slow/{i}"))
        .collect();
    links.push(file);
    let ids = add(&e, &links).await;
    finishes(&e, ids[30]).await;
    assert_eq!(status_of(&e, ids[0]).await, status::RESOLVING);
    assert_eq!(status_of(&e, ids[1]).await, status::QUEUED);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_turn_goes_on_to_the_next_link() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _, file) = setup(dir.path(), 3).await;
    let links: Vec<String> = (0..4)
        .map(|i| format!("https://turn.test/{i}?to={file}"))
        .collect();
    for id in add(&e, &links).await {
        finishes(&e, id).await;
    }
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_captcha_nobody_answers_does_not_hold_the_only_slot() {
    let dir = tempfile::tempdir().unwrap();
    let (e, captchas, file) = setup(dir.path(), 1).await;
    let ids = add(
        &e,
        &[
            format!("https://ask.test/1?to={file}"),
            format!("https://ask.test/2?to={file}"),
            file.clone(),
        ],
    )
    .await;
    finishes(&e, ids[2]).await;
    // The hoster's next link does not ask as well.
    let first = questions(&captchas, 1).await.remove(0);
    assert_eq!(status_of(&e, ids[1]).await, status::QUEUED);
    // The finished download gives its slot back a moment after its status.
    let free = async {
        while e.busy_slots() > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(5), free).await;
    assert!(waited.is_ok(), "the question takes a slot");

    assert!(captchas.solve(&first.id, &first.secret, "TOKEN"));
    finishes(&e, ids[0]).await;
    let second = questions(&captchas, 1).await.remove(0);
    assert!(captchas.solve(&second.id, &second.secret, "TOKEN"));
    finishes(&e, ids[1]).await;
    e.shutdown().await;
}
