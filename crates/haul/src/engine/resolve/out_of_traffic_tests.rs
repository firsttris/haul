//! Hoster accounts that are out of traffic or checked in the background.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::captcha::Captchas;
use crate::db::{self, status};
use crate::engine::engine_tests::engine_with;
use crate::engine::multihoster_tests::{add_account, download, file_server, until_error};
use crate::engine::{AddLinks, Engine};
use crate::events::Events;
use crate::plugins::PluginManager;
use crate::util::now_ms;

const DAY: i64 = 24 * 3600 * 1000;

/// Hoster `h` (its `resolve` and `checkAccount` bodies below) and a multihoster `mh` for it.
async fn setup(
    dir: &std::path::Path,
    base: &str,
    resolve: &str,
    check: &str,
) -> (Arc<Engine>, Arc<Captchas>) {
    let plugin_dir = dir.join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("h.js"),
        format!(
            r#"var __plugin = {{ default: {{ id: "h", version: 1, matches: [/https?:\/\/h\.test\//], domains: ["h.test"],
                async resolve(link, ctx) {{ const acc = ctx.account.get(); {resolve}
                    return {{ url: "{base}/file.bin?via=h-" + (acc ? acc.user : "guest") }}; }},
                async checkAccount(ctx) {{ const user = ctx.account.get().user; {check} }},
            }} }};"#
        ),
    )
    .unwrap();
    std::fs::write(
        plugin_dir.join("mh.js"),
        format!(
            r#"var __plugin = {{ default: {{ id: "mh", version: 1, matches: [], multihoster: true, accountRequired: true,
                async resolve() {{ return {{ url: "{base}/file.bin?via=mh" }}; }},
                async checkAccount() {{ return {{ valid: true, premium: true, hosts: ["h.test"] }}; }},
            }} }};"#
        ),
    )
    .unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let captchas = Arc::new(Captchas::new(Events::new()));
    plugins.set_captchas(captchas.clone());
    (engine_with(dir, plugins).await, captchas)
}

/// What an earlier check, `ago` ms back, said about the account.
async fn checked(e: &Engine, id: i64, premium: bool, traffic: Option<i64>, ago: i64) {
    sqlx::query("UPDATE accounts SET status = 'valid', premium = ?, traffic_left = ?, checked_at = ? WHERE id = ?")
        .bind(premium)
        .bind(traffic)
        .bind(now_ms() - ago)
        .bind(id)
        .execute(&e.db)
        .await
        .unwrap();
}

async fn add(e: &Arc<Engine>, link: &str) -> i64 {
    let links = AddLinks {
        links: link.into(),
        start: true,
        ..Default::default()
    };
    let pkg = e.add_links(links).await.unwrap();
    e.package_ids(pkg).await.unwrap()[0]
}

/// "Disable free downloads": a file a premium account covers waits for it, it does not go free
/// because a second, free account of the hoster exists.
#[tokio::test(flavor = "multi_thread")]
async fn exhausted_premium_with_a_free_account_does_not_load_free() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = setup(
        dir.path(),
        &base,
        r#"if (acc && acc.user === "premium") { const e = new Error("no traffic"); e.haulKind = "account"; throw e; }"#,
        r#"return user === "premium" ? { valid: true, premium: true, trafficLeft: 0 } : { valid: true, premium: false };"#,
    )
    .await;
    let mut s = e.settings();
    s.disable_free_downloads = true;
    e.update_settings(s).await.unwrap();
    let premium = add_account(&e, "h", "premium").await;
    let free = add_account(&e, "h", "free").await;
    checked(&e, premium, true, Some(0), 0).await;
    checked(&e, free, false, None, 0).await;

    let id = add(&e, "https://h.test/f/1").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let d = db::get_download(&e.db, id).await.unwrap().unwrap();
    e.shutdown().await;
    assert_eq!(*seen.lock().unwrap(), Vec::<String>::new());
    assert_ne!(d.status, status::FINISHED);
}

/// The quota came back overnight: the premium account loads, not the free one next to it.
#[tokio::test(flavor = "multi_thread")]
async fn premium_exhausted_yesterday_goes_before_a_free_account() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = setup(
        dir.path(),
        &base,
        "",
        r#"return user === "premium" ? { valid: true, premium: true, trafficLeft: 1000000 } : { valid: true, premium: false };"#,
    )
    .await;
    let premium = add_account(&e, "h", "premium").await;
    let free = add_account(&e, "h", "free").await;
    checked(&e, premium, true, Some(0), DAY).await;
    checked(&e, free, false, None, 0).await;
    download(&e, "https://h.test/f/1", status::FINISHED).await;
    e.shutdown().await;
    assert_eq!(*seen.lock().unwrap(), ["h-premium"]);
}

/// RapidGator answers 423 "Exceeded traffic" and its plugin then loads as a guest, unless free
/// downloads are switched off (`ctx.freeFallback`).
#[tokio::test(flavor = "multi_thread")]
async fn exhausted_account_still_falls_back_to_a_guest_download() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = setup(
        dir.path(),
        &base,
        &format!(
            r#"if (acc) {{
                if (!ctx.freeFallback) {{ const e = new Error("Exceeded traffic"); e.haulKind = "temporary"; e.haulWait = 3600; throw e; }}
                return {{ url: "{base}/file.bin?via=h-guest" }};
            }}"#
        ),
        "return { valid: true, premium: true, trafficLeft: 0 };",
    )
    .await;
    add_account(&e, "h", "premium").await;
    let id = add(&e, "https://h.test/f/1").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let d = db::get_download(&e.db, id).await.unwrap().unwrap();
    e.shutdown().await;
    assert_eq!((d.status.as_str(), d.error), (status::FINISHED, None));
    assert_eq!(*seen.lock().unwrap(), ["h-guest"]);
}

/// A background check that meets an outage must not turn a known free account into "unknown",
/// which counts as premium and goes before the multihoster.
#[tokio::test(flavor = "multi_thread")]
async fn failed_background_check_keeps_a_free_account_free() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = setup(
        dir.path(),
        &base,
        "",
        r#"const e = new Error("HTTP 503"); e.haulKind = "temporary"; throw e;"#,
    )
    .await;
    let free = add_account(&e, "h", "free").await;
    add_account(&e, "mh", "multi").await;
    checked(&e, free, false, None, DAY).await;

    download(&e, "https://h.test/f/1", status::FINISHED).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    download(&e, "https://h.test/f/2", status::FINISHED).await;
    e.shutdown().await;
    assert_eq!(*seen.lock().unwrap(), ["mh", "mh"]);
}

/// The download runs through the logged-in account: nobody is asked for the login captcha of
/// another account that the link does not need.
#[tokio::test(flavor = "multi_thread")]
async fn background_check_asks_for_no_login_captcha() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let (e, captchas) = setup(
        dir.path(),
        &base,
        "",
        r#"if (user === "expired") await ctx.captcha.solve({ kind: "turnstile", siteKey: "KEY", pageUrl: "https://h.test/login.html" });
           return { valid: true, premium: true };"#,
    )
    .await;
    let mut ids = Vec::new();
    for user in ["main", "expired"] {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO accounts(plugin_id, user, secret, created_at) VALUES('h', ?, ?, 0) RETURNING id",
        )
        .bind(user)
        .bind(e.secrets.encrypt("pw").unwrap())
        .fetch_one(&e.db)
        .await
        .unwrap();
        ids.push(id);
    }
    checked(&e, ids[0], true, None, 0).await;
    checked(&e, ids[1], true, None, DAY).await;

    download(&e, "https://h.test/f/1", status::FINISHED).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let asked: Vec<_> = captchas.list().iter().map(|q| q.page_url.clone()).collect();
    assert_eq!(*seen.lock().unwrap(), ["h-main"]);
    assert_eq!(asked, Vec::<String>::new());
}

/// "or it waits": a quota that comes back after a day needs 48 waits of 30 minutes. A wait costs
/// no attempt, so the download is still queued after the default five retries' worth of them.
#[tokio::test(flavor = "multi_thread")]
async fn waiting_for_traffic_uses_up_no_attempts() {
    let base = file_server(Arc::default()).await;
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = setup(
        dir.path(),
        &base,
        r#"const e = new Error("daily limit"); e.haulKind = "account"; throw e;"#,
        "return { valid: true, premium: true, trafficLeft: 0 };",
    )
    .await;
    let acc = add_account(&e, "h", "premium").await;
    let id = add(&e, "https://h.test/f/1").await;
    until_error(&e, id).await;
    let mut log = Vec::new();
    for _ in 0..7 {
        // Half an hour later.
        checked(&e, acc, true, Some(0), 31 * 60 * 1000).await;
        for _ in 0..2 {
            sqlx::query("UPDATE downloads SET retry_at = 0 WHERE id = ? AND status = 'queued'")
                .bind(id)
                .execute(&e.db)
                .await
                .unwrap();
            e.wake.notify_one();
            tokio::time::sleep(Duration::from_millis(700)).await;
        }
        let d = db::get_download(&e.db, id).await.unwrap().unwrap();
        log.push((d.status, d.attempts, d.error));
    }
    e.shutdown().await;
    assert_eq!(log.last().unwrap().0, status::QUEUED, "{log:#?}");
}

const OUT: &str = r#"const e = new Error("daily limit"); e.haulKind = "account"; throw e;"#;

/// The first account runs dry during a download: the second one with traffic takes the link.
#[tokio::test(flavor = "multi_thread")]
async fn another_account_with_traffic_takes_over() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = setup(
        dir.path(),
        &base,
        &format!(r#"if (acc && acc.user === "dry") {{ {OUT} }}"#),
        r#"return { valid: true, premium: true, trafficLeft: user === "dry" ? 0 : 500 };"#,
    )
    .await;
    let dry = add_account(&e, "h", "dry").await;
    let full = add_account(&e, "h", "full").await;
    checked(&e, dry, true, Some(1000), 0).await;
    checked(&e, full, true, Some(500), 0).await;
    let id = add(&e, "https://h.test/f/1").await;
    // A retry comes after ten seconds.
    tokio::time::sleep(Duration::from_secs(14)).await;
    let d = db::get_download(&e.db, id).await.unwrap().unwrap();
    e.shutdown().await;
    let wait = d.retry_at.map(|t| (t - now_ms()) / 60_000);
    assert_eq!(
        d.status,
        status::FINISHED,
        "waits {wait:?} min: {:?}",
        d.error
    );
    assert_eq!(*seen.lock().unwrap(), ["h-full"]);
}

/// The same when the dry account's 0 is over 30 minutes old and the second one has no limit.
#[tokio::test(flavor = "multi_thread")]
async fn an_unlimited_account_is_reached_past_an_exhausted_one() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = setup(
        dir.path(),
        &base,
        &format!(r#"if (acc && acc.user === "dry") {{ {OUT} }}"#),
        r#"return { valid: true, premium: true, trafficLeft: user === "dry" ? 0 : undefined };"#,
    )
    .await;
    let dry = add_account(&e, "h", "dry").await;
    let full = add_account(&e, "h", "unlimited").await;
    checked(&e, full, true, None, 0).await;
    checked(&e, dry, true, Some(0), 31 * 60 * 1000).await;
    let id = add(&e, "https://h.test/f/1").await;
    // A retry comes after ten seconds.
    tokio::time::sleep(Duration::from_secs(14)).await;
    let d = db::get_download(&e.db, id).await.unwrap().unwrap();
    e.shutdown().await;
    let wait = d.retry_at.map(|t| (t - now_ms()) / 60_000);
    assert_eq!(
        d.status,
        status::FINISHED,
        "waits {wait:?} min: {:?}",
        d.error
    );
    assert_eq!(*seen.lock().unwrap(), ["h-unlimited"]);
}

/// Yesterday's 0 is not made fresh by a check that could not tell.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_check_does_not_renew_an_old_zero() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = setup(
        dir.path(),
        &base,
        "",
        r#"await ctx.captcha.solve({ kind: "turnstile", siteKey: "KEY", pageUrl: "https://h.test/login.html" });"#,
    )
    .await;
    let mut s = e.settings();
    s.disable_free_downloads = true;
    e.update_settings(s).await.unwrap();
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO accounts(plugin_id, user, secret, created_at) VALUES('h', 'me', ?, 0) RETURNING id",
    )
    .bind(e.secrets.encrypt("pw").unwrap())
    .fetch_one(&e.db)
    .await
    .unwrap();
    checked(&e, id, true, Some(0), DAY).await;
    download(&e, "https://h.test/f/1", status::FINISHED).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let next = add(&e, "https://h.test/f/2").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let d = db::get_download(&e.db, next).await.unwrap().unwrap();
    e.shutdown().await;
    assert_eq!((d.status.as_str(), d.error), (status::FINISHED, None));
}

/// The guest try of an exhausted account fails for good ("premium only"): the account still
/// covers the file and has traffic again tomorrow.
#[tokio::test(flavor = "multi_thread")]
async fn a_premium_only_file_waits_for_the_traffic() {
    let base = file_server(Arc::default()).await;
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = setup(
        dir.path(),
        &base,
        r#"const e = new Error("premium only"); e.haulKind = "fatal"; throw e;"#,
        "return { valid: true, premium: true, trafficLeft: 0 };",
    )
    .await;
    add_account(&e, "h", "premium").await;
    let id = add(&e, "https://h.test/f/1").await;
    let d = until_error(&e, id).await;
    e.shutdown().await;
    assert_eq!(d.status, status::QUEUED, "{:?}", d.error);
}

/// The premium time ended: a free account's 0 is no traffic to wait for, the retry comes soon.
#[tokio::test(flavor = "multi_thread")]
async fn an_expired_premium_account_does_not_wait_for_traffic() {
    let dir = tempfile::tempdir().unwrap();
    let check = "return { valid: true, premium: false, trafficLeft: 0 };";
    let (e, _) = setup(dir.path(), "http://127.0.0.1:9", OUT, check).await;
    let acc = add_account(&e, "h", "me").await;
    checked(&e, acc, true, Some(500), 0).await;
    let id = add(&e, "https://h.test/f/1").await;
    let d = until_error(&e, id).await;
    e.shutdown().await;
    let wait = d.retry_at.map(|t| t - now_ms());
    assert!(wait.is_some_and(|w| w < 60_000), "{wait:?} {:?}", d.error);
}
