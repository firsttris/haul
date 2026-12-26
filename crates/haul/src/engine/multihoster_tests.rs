//! The order in which a link finds its way: own premium account, multihoster, free.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::Query;
use axum::http::header;
use axum::routing::get;

use super::engine_tests::{engine_with, wait_for};
use super::{AddLinks, Engine};
use crate::db::{self, status};
use crate::plugins::PluginManager;

/// A hoster plugin `h` for `h.test` links and a multihoster `mh` that lists `h.test` and
/// `other.test`. Each `resolve` says through `?via=` who resolved the link, and fails when its
/// body below says so.
pub(super) async fn setup(
    dir: &std::path::Path,
    base: &str,
    hoster: &str,
    multi: &str,
) -> Arc<Engine> {
    let plugin_dir = dir.join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("h.js"),
        format!(
            r#"var __plugin = {{ default: {{ id: "h", version: 1, matches: [/https?:\/\/(?:h|h-alias)\.test\//],
                domains: ["h.test", "h-alias.test"],
                async resolve(link, ctx) {{ {hoster}
                    return {{ url: "{base}/file.bin?via=h-" + (ctx.account.get() ? "account" : "free") }}; }},
                async checkAccount(ctx) {{ return {{ valid: true, premium: ctx.account.get().user === "premium" }}; }},
            }}}};"#
        ),
    )
    .unwrap();
    std::fs::write(
        plugin_dir.join("mh.js"),
        format!(
            r#"var __plugin = {{ default: {{ id: "mh", version: 1, matches: [], multihoster: true, accountRequired: true,
                async resolve(link, ctx) {{ {multi}
                    return {{ url: "{base}/file.bin?via=mh&link=" + encodeURIComponent(link) }}; }},
                async checkAccount(ctx) {{ return {{ valid: true, premium: true, hosts: ["WWW.H.test", "other.test", "nonsense"] }}; }},
            }}}};"#
        ),
    )
    .unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    engine_with(dir, plugins).await
}

pub(super) async fn add_account(e: &Engine, plugin: &str, user: &str) -> i64 {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO accounts(plugin_id, user, secret, created_at) VALUES(?, ?, ?, 0) RETURNING id",
    )
    .bind(plugin)
    .bind(user)
    .bind(e.secrets.encrypt("pw").unwrap())
    .fetch_one(&e.db)
    .await
    .unwrap();
    e.check_account(id).await.unwrap();
    id
}

/// Serves a small file at `/file.bin` and notes the `via` of each request: who resolved the link.
pub(super) async fn file_server(seen: Arc<Mutex<Vec<String>>>) -> String {
    let app = axum::Router::new().route(
        "/file.bin",
        get(move |Query(q): Query<HashMap<String, String>>| {
            let via = q.get("via").cloned().unwrap_or_default();
            let link = q.get("link").map(|l| format!(" {l}")).unwrap_or_default();
            seen.lock().unwrap().push(format!("{via}{link}"));
            async {
                (
                    [(
                        header::CONTENT_DISPOSITION,
                        "attachment; filename=\"file.bin\"",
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

/// Adds `link`, waits for the download to end in `want` and returns it.
pub(super) async fn download(e: &Arc<Engine>, link: &str, want: &str) -> db::Download {
    let pkg = e
        .add_links(AddLinks {
            links: link.into(),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    wait_for(e, id, want).await
}

#[tokio::test(flavor = "multi_thread")]
async fn check_stores_the_multihosters_hosts() {
    let base = file_server(Arc::default()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = setup(dir.path(), &base, "", "").await;
    let id = add_account(&e, "mh", "me").await;
    let acc = db::get_account(&e.db, id).await.unwrap().unwrap();
    assert_eq!(acc.status, "valid");
    assert_eq!(acc.host_list(), ["h.test", "other.test"]);
    // A hoster account keeps no list.
    let own = add_account(&e, "h", "premium").await;
    let own = db::get_account(&e.db, own).await.unwrap().unwrap();
    assert!(own.hosts.is_none());
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn order_own_premium_then_multihoster_then_free() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = setup(dir.path(), &base, "", "").await;

    // Without accounts: the hoster plugin, free.
    download(&e, "https://h.test/f/1", status::FINISHED).await;
    // A multihoster that lists the hoster comes before free downloads, also for the hoster's
    // other domains and for links no plugin knows.
    add_account(&e, "mh", "me").await;
    download(&e, "https://h.test/f/2", status::FINISHED).await;
    download(&e, "https://h-alias.test/f/3", status::FINISHED).await;
    download(&e, "https://dl.other.test/x/4", status::FINISHED).await;
    // A free account of the hoster does not beat the multihoster, a premium one does.
    let free = add_account(&e, "h", "free").await;
    download(&e, "https://h.test/f/5", status::FINISHED).await;
    sqlx::query("UPDATE accounts SET enabled = 0 WHERE id = ?")
        .bind(free)
        .execute(&e.db)
        .await
        .unwrap();
    add_account(&e, "h", "premium").await;
    download(&e, "https://h.test/f/6", status::FINISHED).await;
    // Links of hosters the multihoster does not list stay direct links.
    download(&e, &format!("{base}/file.bin?via=direct"), status::FINISHED).await;

    assert_eq!(
        *seen.lock().unwrap(),
        [
            "h-free",
            "mh https://h.test/f/2",
            "mh https://h-alias.test/f/3",
            "mh https://dl.other.test/x/4",
            "mh https://h.test/f/5",
            "h-account",
            "direct",
        ]
    );
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_multihoster_hands_the_link_on() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let multi = r#"const e = new Error("maxLinkHost"); e.haulKind = "temporary"; e.haulWait = 3600; throw e;"#;
    let e = setup(dir.path(), &base, "", multi).await;
    let acc = add_account(&e, "mh", "me").await;

    // The hoster plugin takes over, and the multihoster is left out for this hoster a while.
    download(&e, "https://h.test/f/1", status::FINISHED).await;
    assert_eq!(*seen.lock().unwrap(), ["h-free"]);
    let skips = e.multihoster_skips.lock().unwrap().clone();
    assert!(
        skips.contains_key(&(acc, "h.test".to_string())),
        "{skips:?}"
    );

    // Without a plugin of its own the link fails with the multihoster's message; its wait is
    // the download's, not a limit for every download of the hoster.
    let d = download(&e, "https://other.test/x/2", status::QUEUED).await;
    for _ in 0..100 {
        let d = db::get_download(&e.db, d.id).await.unwrap().unwrap();
        if d.error.is_some() {
            assert_eq!(d.error.as_deref(), Some("maxLinkHost"));
            assert_eq!(d.attempts, 0);
            assert!(e.hoster_waits.lock().unwrap().is_empty());
            e.shutdown().await;
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the multihoster's error was not recorded");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hoster_that_needs_an_account_goes_through_the_multihoster() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = setup(dir.path(), &base, "", "").await;
    let plugin_dir = dir.path().join("plugins");
    let code = std::fs::read_to_string(plugin_dir.join("h.js"))
        .unwrap()
        .replace("version: 1,", "version: 1, accountRequired: true,");
    std::fs::write(plugin_dir.join("h.js"), code).unwrap();
    e.plugins.reload().await;
    assert!(e.plugins.get("h").unwrap().account_required);

    add_account(&e, "mh", "me").await;
    download(&e, "https://h.test/f/1", status::FINISHED).await;
    assert_eq!(*seen.lock().unwrap(), ["mh https://h.test/f/1"]);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_multihoster_steps_in_when_the_own_account_fails() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let hoster = r#"if (ctx.account.get()) { const e = new Error("traffic used up"); e.haulKind = "temporary"; throw e; }"#;
    let e = setup(dir.path(), &base, hoster, "").await;
    add_account(&e, "h", "premium").await;
    add_account(&e, "mh", "me").await;
    download(&e, "https://h.test/f/1", status::FINISHED).await;
    assert_eq!(*seen.lock().unwrap(), ["mh https://h.test/f/1"]);
    e.shutdown().await;
}

/// Polls the download until it records an error and returns it.
pub(super) async fn until_error(e: &Engine, id: i64) -> db::Download {
    for _ in 0..200 {
        let d = db::get_download(&e.db, id).await.unwrap().unwrap();
        if d.error.is_some() {
            return d;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no error recorded for download {id}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paused_multihoster_lets_links_of_account_hosters_wait() {
    let base = file_server(Arc::default()).await;
    let dir = tempfile::tempdir().unwrap();
    let multi = r#"const e = new Error("maxLinkHost"); e.haulKind = "temporary"; e.haulWait = 3600; throw e;"#;
    let e = setup(dir.path(), &base, "", multi).await;
    let plugin_dir = dir.path().join("plugins");
    let code = std::fs::read_to_string(plugin_dir.join("h.js"))
        .unwrap()
        .replace("version: 1,", "version: 1, accountRequired: true,");
    std::fs::write(plugin_dir.join("h.js"), code).unwrap();
    e.plugins.reload().await;
    add_account(&e, "mh", "me").await;

    // The first link meets the multihoster's limit and waits for it.
    let first = download(&e, "https://h.test/f/1", status::QUEUED).await;
    let first = until_error(&e, first.id).await;
    assert_eq!(first.status, status::QUEUED);
    // The next link of the hoster finds the multihoster paused for it: it waits as well,
    // instead of failing for good with "no account".
    let next = download(&e, "https://h.test/f/2", status::QUEUED).await;
    let next = until_error(&e, next.id).await;
    assert_eq!(next.status, status::QUEUED, "{:?}", next.error);
    assert!(next
        .retry_at
        .is_some_and(|t| t > crate::util::now_ms() + 60_000));
    e.shutdown().await;
}

/// Makes the account's list of hosters `hosts` (SQL value) and its last check a day old.
async fn age_account(e: &Engine, id: i64, hosts: Option<&str>) {
    sqlx::query("UPDATE accounts SET hosts = ?, checked_at = ? WHERE id = ?")
        .bind(hosts)
        .bind(crate::util::now_ms() - 24 * 3600 * 1000)
        .bind(id)
        .execute(&e.db)
        .await
        .unwrap();
}

/// Waits until the account has been checked again in the background and returns its hosters.
async fn refreshed_hosts(e: &Engine, id: i64) -> Vec<String> {
    for _ in 0..100 {
        let a = db::get_account(&e.db, id).await.unwrap().unwrap();
        if a.checked_at
            .is_some_and(|t| t > crate::util::now_ms() - 3600 * 1000)
        {
            return a.host_list();
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the stale account was not checked again");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stale_list_is_refreshed_for_a_hoster_it_lacks() {
    let dir = tempfile::tempdir().unwrap();
    let e = setup(dir.path(), "http://127.0.0.1:9", "", "").await;
    let acc = add_account(&e, "mh", "me").await;
    // The service has added `other.test` since the last check, a day ago.
    age_account(&e, acc, Some(r#"["h.test"]"#)).await;
    e.multihoster_accounts("https://other.test/x/1", None, None)
        .await
        .unwrap();
    assert_eq!(refreshed_hosts(&e, acc).await, ["h.test", "other.test"]);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_without_a_list_is_checked_again() {
    let dir = tempfile::tempdir().unwrap();
    let e = setup(dir.path(), "http://127.0.0.1:9", "", "").await;
    let acc = add_account(&e, "mh", "me").await;
    // The first check failed (service down): no list, and no retry from the user.
    age_account(&e, acc, None).await;
    e.multihoster_accounts("https://h.test/f/1", None, None)
        .await
        .unwrap();
    assert_eq!(refreshed_hosts(&e, acc).await, ["h.test", "other.test"]);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_starting_together_check_a_stale_account_once() {
    let dir = tempfile::tempdir().unwrap();
    let e = setup(dir.path(), "http://127.0.0.1:9", "", "").await;
    let acc = add_account(&e, "mh", "me").await;
    age_account(&e, acc, Some(r#"["h.test"]"#)).await;
    let mut events = e.events.subscribe();
    // Several downloads of the hoster start at once (fill_slots).
    let link = "https://h.test/f/1";
    let (a, b, c) = tokio::join!(
        e.multihoster_accounts(link, None, None),
        e.multihoster_accounts(link, None, None),
        e.multihoster_accounts(link, None, None),
    );
    assert!(a.is_ok() && b.is_ok() && c.is_ok());
    refreshed_hosts(&e, acc).await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let mut checks = 0;
    while let Ok(ev) = events.try_recv() {
        // A check announces itself twice: `checking`, then the result.
        if format!("{ev:?}").contains("Accounts") {
            checks += 1;
        }
    }
    assert_eq!(checks / 2, 1, "{checks} account events");
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paused_multihoster_lets_links_without_a_plugin_wait() {
    let base = file_server(Arc::default()).await;
    let dir = tempfile::tempdir().unwrap();
    let multi = r#"const e = new Error("maxLinkHost"); e.haulKind = "temporary"; e.haulWait = 3600; throw e;"#;
    let e = setup(dir.path(), &base, "", multi).await;
    add_account(&e, "mh", "me").await;

    // A link no plugin knows (a video site only the multihoster serves) meets its limit.
    let first = download(&e, "https://other.test/x/1", status::QUEUED).await;
    until_error(&e, first.id).await;
    // The next link of that site waits for the multihoster as well, instead of being
    // downloaded as it is (the site's HTML page instead of the file).
    let next = download(&e, "https://other.test/x/2", status::QUEUED).await;
    let next = until_error(&e, next.id).await;
    assert_eq!(next.error.as_deref(), Some("maxLinkHost"));
    assert!(next
        .retry_at
        .is_some_and(|t| t > crate::util::now_ms() + 60_000));
    e.shutdown().await;
}
