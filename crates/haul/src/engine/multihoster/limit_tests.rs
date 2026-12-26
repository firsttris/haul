//! A multihoster's limit: the free download says why, or the link waits for the multihoster.

use std::sync::{Arc, Mutex};

use crate::db::status;
use crate::engine::engine_tests::wait_for;
use crate::engine::multihoster_tests::{add_account, download, file_server, setup, until_error};
use crate::engine::Engine;

const LIMIT: &str =
    r#"const e = new Error("maxDataHost"); e.haulKind = "temporary"; e.haulWait = 3600; throw e;"#;

/// Switches the setting *Disable free downloads* on (or off).
async fn switch_free_downloads(e: &Engine, on: bool) {
    let mut settings = e.settings();
    settings.disable_free_downloads = on;
    e.update_settings(settings).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_free_download_says_why_the_multihoster_did_not_take_it() {
    let base = file_server(Arc::default()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = setup(dir.path(), &base, "", LIMIT).await;

    // Nothing to explain without a multihoster.
    let d = download(&e, "https://h.test/f/1", status::FINISHED).await;
    assert_eq!(d.free_reason, None);
    let acc = add_account(&e, "mh", "me").await;
    // The first link hears it from the multihoster, the next one from the pause.
    let first = download(&e, "https://h.test/f/2", status::FINISHED).await;
    assert_eq!(first.free_reason.as_deref(), Some("maxDataHost"));
    let next = download(&e, "https://h.test/f/3", status::FINISHED).await;
    assert_eq!(next.free_reason.as_deref(), Some("maxDataHost"));

    // Loaded again without the multihoster's account: the old reason is gone.
    sqlx::query("UPDATE accounts SET enabled = 0 WHERE id = ?")
        .bind(acc)
        .execute(&e.db)
        .await
        .unwrap();
    sqlx::query("UPDATE downloads SET status = 'queued', bytes_done = 0 WHERE id = ?")
        .bind(first.id)
        .execute(&e.db)
        .await
        .unwrap();
    e.wake.notify_one();
    let again = wait_for(&e, first.id, status::FINISHED).await;
    assert_eq!(again.free_reason, None);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_limited_multihoster_waits_instead_of_loading_free() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = setup(dir.path(), &base, "", LIMIT).await;
    add_account(&e, "mh", "me").await;
    switch_free_downloads(&e, true).await;

    // The first link meets the limit, the second finds the multihoster paused for the hoster.
    for link in ["https://h.test/f/1", "https://h.test/f/2"] {
        let d = download(&e, link, status::QUEUED).await;
        let d = until_error(&e, d.id).await;
        assert_eq!(d.status, status::QUEUED);
        assert_eq!(d.error.as_deref(), Some("maxDataHost"));
        assert_eq!((d.attempts, d.free_reason), (0, None));
        let soon = crate::util::now_ms() + 60_000;
        assert!(d.retry_at.is_some_and(|t| t > soon));
    }
    assert!(seen.lock().unwrap().is_empty(), "nothing was loaded free");
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_without_a_wait_does_not_load_free_either() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = setup(
        dir.path(),
        &base,
        "",
        r#"throw new Error("not this file");"#,
    )
    .await;
    add_account(&e, "mh", "me").await;
    switch_free_downloads(&e, true).await;

    let d = download(&e, "https://h.test/f/1", status::FAILED).await;
    assert!(d.error.is_some_and(|r| r.contains("not this file")));
    assert_eq!(d.free_reason, None);
    assert!(seen.lock().unwrap().is_empty(), "nothing was loaded free");
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_nobody_covers_still_loads_free() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = setup(dir.path(), &base, "", LIMIT).await;
    // A hoster neither the multihoster lists nor a hoster account exists for.
    let plugin_dir = dir.path().join("plugins");
    std::fs::write(
        plugin_dir.join("x.js"),
        format!(
            r#"var __plugin = {{ default: {{ id: "x", version: 1, matches: [/https?:\/\/x\.test\//],
                async resolve() {{ return {{ url: "{base}/file.bin?via=x-free" }}; }} }} }};"#
        ),
    )
    .unwrap();
    e.plugins.reload().await;
    add_account(&e, "mh", "me").await;
    switch_free_downloads(&e, true).await;

    // Covered by the multihoster: waits.
    let d = download(&e, "https://h.test/f/1", status::QUEUED).await;
    let d = until_error(&e, d.id).await;
    assert_eq!(d.status, status::QUEUED);
    assert_eq!(d.free_reason, None);
    // Not covered and no account: free, as before.
    let x = download(&e, "https://x.test/f/2", status::FINISHED).await;
    assert_eq!(x.free_reason, None);
    assert_eq!(*seen.lock().unwrap(), ["x-free"]);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_premium_account_that_would_fall_back_to_a_guest_download_waits() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    // A premium account that is at its limit falls back to a guest download unless that is off.
    let hoster = r#"if (ctx.account.get() && !ctx.freeFallback) {
        const e = new Error("account limit"); e.haulKind = "temporary"; e.haulWait = 900; throw e;
    }"#;
    let e = setup(dir.path(), &base, hoster, "").await;
    add_account(&e, "h", "premium").await;
    switch_free_downloads(&e, true).await;

    let d = download(&e, "https://h.test/f/1", status::QUEUED).await;
    let d = until_error(&e, d.id).await;
    assert_eq!(d.status, status::QUEUED);
    assert_eq!(d.error.as_deref(), Some("account limit"));
    assert_eq!((d.attempts, d.free_reason), (0, None));
    let soon = crate::util::now_ms() + 60_000;
    assert!(d.retry_at.is_some_and(|t| t > soon));
    assert!(seen.lock().unwrap().is_empty(), "nothing was loaded free");

    // With the setting off, the same account may fall back to the guest download.
    switch_free_downloads(&e, false).await;
    sqlx::query("UPDATE downloads SET retry_at = 0 WHERE id = ?")
        .bind(d.id)
        .execute(&e.db)
        .await
        .unwrap();
    e.wake.notify_one();
    let d = wait_for(&e, d.id, status::FINISHED).await;
    assert_eq!(*seen.lock().unwrap(), ["h-account"]);
    assert_eq!(d.free_reason, None);
    e.shutdown().await;
}

/// The first multihoster refuses without a time, the second names one: the link waits for that.
#[tokio::test(flavor = "multi_thread")]
async fn a_later_multihosters_limit_is_waited_for_too() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = setup(
        dir.path(),
        &base,
        "",
        r#"throw new Error("not this file");"#,
    )
    .await;
    std::fs::write(
        dir.path().join("plugins/mh2.js"),
        format!(
            r#"var __plugin = {{ default: {{ id: "mh2", version: 1, matches: [], multihoster: true, accountRequired: true,
                async resolve() {{ {LIMIT} }},
                async checkAccount() {{ return {{ valid: true, premium: true, hosts: ["h.test"] }}; }} }} }};"#
        ),
    )
    .unwrap();
    e.plugins.reload().await;
    add_account(&e, "mh", "me").await;
    add_account(&e, "mh2", "me").await;
    switch_free_downloads(&e, true).await;

    let d = download(&e, "https://h.test/f/1", status::QUEUED).await;
    let d = until_error(&e, d.id).await;
    assert_eq!(
        (d.status.as_str(), d.error.as_deref()),
        (status::QUEUED, Some("maxDataHost"))
    );
    assert!(seen.lock().unwrap().is_empty(), "nothing was loaded free");
    e.shutdown().await;
}

/// Only multihosters serve this site: with free downloads off the later one's limit counts too.
#[tokio::test(flavor = "multi_thread")]
async fn a_later_multihosters_limit_is_waited_for_without_a_hoster_plugin() {
    let base = file_server(Arc::default()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = setup(
        dir.path(),
        &base,
        "",
        r#"throw new Error("not this file");"#,
    )
    .await;
    std::fs::write(
        dir.path().join("plugins/mh2.js"),
        format!(
            r#"var __plugin = {{ default: {{ id: "mh2", version: 1, matches: [], multihoster: true, accountRequired: true,
                async resolve() {{ {LIMIT} }},
                async checkAccount() {{ return {{ valid: true, premium: true, hosts: ["other.test"] }}; }} }} }};"#
        ),
    )
    .unwrap();
    e.plugins.reload().await;
    add_account(&e, "mh", "me").await;
    add_account(&e, "mh2", "me").await;
    switch_free_downloads(&e, true).await;
    let d = download(&e, "https://other.test/f/1", status::QUEUED).await;
    let d = until_error(&e, d.id).await;
    assert_eq!(
        (d.status.as_str(), d.error.as_deref()),
        (status::QUEUED, Some("maxDataHost"))
    );
    e.shutdown().await;
}
