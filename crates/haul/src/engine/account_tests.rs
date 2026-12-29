//! Which account a link gets, and when it is checked again.

use std::time::Duration;

use super::engine_tests::engine_with;
use crate::plugins::PluginManager;

/// A hoster account's traffic left is read again once its last check is old.
#[tokio::test(flavor = "multi_thread")]
async fn a_stale_hoster_account_is_checked_again_when_used() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("acc.js"),
        r#"var __plugin = { default: { id: "acc", version: 1, accountRequired: true,
            matches: [/https?:\/\/acc\.test\//], async resolve(url) { return { url }; },
            async checkAccount() { return { valid: true, premium: true, trafficLeft: 0 }; },
        }};"#,
    )
    .unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let e = engine_with(dir.path(), plugins).await;
    sqlx::query(
        "INSERT INTO accounts(plugin_id, user, secret, status, traffic_left, checked_at, created_at)
         VALUES('acc', 'u', ?, 'valid', 647, ?, 0)",
    )
    .bind(e.secrets.encrypt("pw").unwrap())
    .bind(crate::util::now_ms())
    .execute(&e.db)
    .await
    .unwrap();
    let traffic = || async {
        sqlx::query_scalar::<_, i64>("SELECT traffic_left FROM accounts")
            .fetch_one(&e.db)
            .await
            .unwrap()
    };
    // Just checked: left alone.
    e.pick_account("acc", None).await.unwrap().unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(traffic().await, 647);
    sqlx::query("UPDATE accounts SET checked_at = checked_at - 2 * 3600 * 1000")
        .execute(&e.db)
        .await
        .unwrap();
    e.pick_account("acc", None).await.unwrap().unwrap();
    for _ in 0..100 {
        if traffic().await == 0 {
            e.shutdown().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the stale account was not checked again");
}
