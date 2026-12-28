//! What a restore must not lose or change without a word.

use axum::http::StatusCode;
use serde_json::{json, Value};

use super::tests::{Haul, PASSWORD};
use crate::db;

/// Nobody can decrypt it.
const UNREADABLE: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

async fn save(haul: &Haul) -> Value {
    let (status, saved) = haul.post("/backup", json!({ "password": PASSWORD })).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    saved
}

async fn restore(haul: &Haul, saved: &Value) {
    let (status, body) = haul.restore(PASSWORD, &saved["file"]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn two_accounts_of_the_same_user_keep_their_passwords() {
    let dir = tempfile::tempdir().unwrap();
    let haul = Haul::start(dir.path(), "one", PASSWORD).await;
    haul.add_account("ddownload", "me", "FIRST").await;
    haul.add_account("ddownload", "me", "SECOND").await;
    let saved = save(&haul).await;
    let secrets = async || -> Vec<String> {
        let accounts = haul.accounts().await;
        accounts.into_iter().map(|account| account.2).collect()
    };
    restore(&haul, &saved).await;
    assert_eq!(secrets().await, ["FIRST", "SECOND"]);
    // The first has a new password by now: the second must not become the first.
    let changed = haul.app.engine.secrets.encrypt("CHANGED").unwrap();
    sqlx::query("UPDATE accounts SET secret = ? WHERE id = (SELECT MIN(id) FROM accounts)")
        .bind(changed)
        .execute(&haul.app.engine.db)
        .await
        .unwrap();
    restore(&haul, &saved).await;
    assert_eq!(secrets().await, ["FIRST", "SECOND"]);
}

#[tokio::test]
async fn a_disabled_account_stays_disabled() {
    let dirs = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let old = Haul::start(dirs.0.path(), "one", PASSWORD).await;
    old.fill().await;
    let disable = "UPDATE accounts SET enabled = 0 WHERE user = 'me'";
    sqlx::query(disable)
        .execute(&old.app.engine.db)
        .await
        .unwrap();
    let saved = save(&old).await;
    let new = Haul::start(dirs.1.path(), "two", PASSWORD).await;
    new.add_account("ddownload", "me", "OUTDATED").await;
    restore(&new, &saved).await;
    let enabled: Vec<(String, bool)> =
        sqlx::query_as("SELECT plugin_id, enabled FROM accounts ORDER BY id")
            .fetch_all(&new.app.engine.db)
            .await
            .unwrap();
    assert_eq!(
        enabled,
        [("ddownload".into(), false), ("gdrive".into(), true)]
    );
}

/// "Through the VPN" must not turn into "directly".
#[tokio::test]
async fn a_default_proxy_that_is_missing_stops_the_restore() {
    let dirs = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let old = Haul::start(dirs.0.path(), "one", PASSWORD).await;
    old.fill().await;
    sqlx::query("UPDATE proxies SET password = ?")
        .bind(UNREADABLE)
        .execute(&old.app.engine.db)
        .await
        .unwrap();
    let saved = save(&old).await;
    assert_eq!(saved["unreadable"], json!(["VPN"]));
    let new = Haul::start(dirs.1.path(), "two", PASSWORD).await;
    let (status, body) = new.restore(PASSWORD, &saved["file"]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("server_backup_proxyMissing"), "{error}");
    assert!(new.accounts().await.is_empty(), "nothing was changed");
    // With a profile of that name it goes through.
    let proxy = json!({ "name": "VPN", "url": "http://gluetun:8888" });
    let (_, proxy) = new.post("/proxies", proxy).await;
    restore(&new, &saved).await;
    let default = new.app.engine.settings().default_proxy;
    assert_eq!(default, proxy["id"].as_i64());
}

/// More than axum's 2 MB, and what Haul found since then stays.
#[tokio::test]
async fn a_long_list_of_archive_passwords_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let haul = Haul::start(dir.path(), "one", PASSWORD).await;
    let long: Vec<String> = (0..1_700).map(|i| format!("{i:01000}")).collect();
    let e = &haul.app.engine;
    e.set_archive_passwords(long.clone()).await.unwrap();
    let (content, _) = super::content::Content::collect(e).await.unwrap();
    let secrets = crate::crypto::SecretBox::from_password(PASSWORD, &[7; 16]).unwrap();
    let data = serde_json::to_string(&content).unwrap();
    let file = json!({
        "haul": "0", "format": 1, "salt": "BwcHBwcHBwcHBwcHBwcHBw==",
        "data": secrets.encrypt(&data).unwrap(),
    });
    let since = vec!["FOUND SINCE".to_string(), long[5].clone()];
    e.set_archive_passwords(since).await.unwrap();
    restore(&haul, &json!({ "file": file })).await;
    let now = e.archive_passwords().await;
    assert_eq!((now.len(), &now[..1_700]), (1_701, &long[..]));
    assert_eq!(now[1_700], "FOUND SINCE");
}

#[tokio::test]
async fn the_services_are_those_of_the_backup() {
    let dir = tempfile::tempdir().unwrap();
    let haul = Haul::start(dir.path(), "one", PASSWORD).await;
    let service = async |provider: &str| {
        let set = json!({ "provider": provider, "kinds": ["recaptcha"], "key": "CAPKEY" });
        let answer = haul.request("PUT", "/settings/captcha-solver", set).await;
        assert_eq!(answer.0, StatusCode::OK);
    };
    let now = async || {
        let answer = haul.request("GET", "/settings/captcha-solver", json!({}));
        let captcha = answer.await.2;
        let answer = haul.request("GET", "/settings/notifications", json!({}));
        let notify = answer.await.2;
        (captcha["provider"].clone(), notify["service"].clone())
    };
    let none = save(&haul).await;
    haul.fill().await;
    service("2captcha").await;
    let both = save(&haul).await;
    restore(&haul, &none).await;
    assert_eq!(now().await, (json!(""), json!("")));
    restore(&haul, &both).await;
    assert_eq!(now().await, (json!("2captcha"), json!("telegram")));

    // Unreadable ones are named, and the ones that are set stay.
    let e = &haul.app.engine;
    for (name, row) in [
        (
            "captcha_solver",
            json!({ "provider": "2captcha", "key": UNREADABLE }),
        ),
        (
            "notifications",
            json!({ "service": "telegram", "chat": "1", "key": UNREADABLE }),
        ),
    ] {
        db::set_setting(&e.db, name, &row.to_string())
            .await
            .unwrap();
    }
    let unreadable = save(&haul).await;
    let names: Vec<_> = unreadable["unreadable"]
        .as_array()
        .unwrap()
        .iter()
        .collect();
    let has = |name: &str| names.iter().any(|n| n.as_str().unwrap().contains(name));
    assert!(has("server_backup_captchaService") && has("server_backup_notifications"));
    restore(&haul, &both).await;
    restore(&haul, &unreadable).await;
    assert_eq!(now().await, (json!("2captcha"), json!("telegram")));
}

/// The error of the last message is about the settings it was sent with, not about restored ones or
/// ones saved while it was still tried.
#[tokio::test]
async fn an_error_does_not_outlive_the_notifications_it_is_about() {
    let dir = tempfile::tempdir().unwrap();
    let haul = Haul::start(dir.path(), "one", PASSWORD).await;
    let none = save(&haul).await;
    let set = async |address: &str| {
        let set = json!({ "service": "ntfy", "address": address, "kinds": ["failed"] });
        haul.request("PUT", "/settings/notifications", set).await.2
    };
    let now = async || {
        let answer = haul.request("GET", "/settings/notifications", json!({}));
        answer.await.2["error"].clone()
    };
    set("http://127.0.0.1:1/t").await;
    haul.post("/settings/notifications/test", json!({})).await;
    assert!(now().await.is_string());
    restore(&haul, &none).await;
    assert_eq!(now().await, Value::Null);

    set("http://127.0.0.1:1/t").await;
    let change = async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        set("https://ntfy.example/new").await
    };
    let test = haul.post("/settings/notifications/test", json!({}));
    futures::join!(test, change);
    assert_eq!(now().await, Value::Null);
}

/// Older versions kept a login in the proxy's address, readable for every program.
#[tokio::test]
async fn a_login_in_an_old_proxy_address_moves_into_the_fields() {
    let dir = tempfile::tempdir().unwrap();
    let haul = Haul::start(dir.path(), "one", PASSWORD).await;
    let e = &haul.app.engine;
    let (content, _) = super::content::Content::collect(e).await.unwrap();
    let mut content = serde_json::to_value(&content).unwrap();
    content["proxies"] = json!([{
        "name": "old", "url": "http://me:SECRET@vpn:1", "username": null, "password": null,
    }]);
    let content: super::content::Content = serde_json::from_value(content).unwrap();
    assert!(content.restore(&haul.app).await.is_ok());
    let id = sqlx::query_scalar("SELECT id FROM proxies WHERE url = 'http://vpn:1/'");
    let id: i64 = id.fetch_one(&e.db).await.unwrap();
    let proxy = e.proxy_profile(Some(id)).await.unwrap().unwrap();
    assert_eq!(proxy.password.as_deref(), Some("SECRET"));
}

async fn order(haul: &Haul, ids: &[i64]) {
    db::set_account_priority(&haul.app.engine.db, ids)
        .await
        .unwrap();
}

async fn asked(haul: &Haul) -> Vec<String> {
    let accounts = db::accounts_by_priority(&haul.app.engine.db).await;
    accounts.unwrap().into_iter().map(|a| a.user).collect()
}

/// `c` joined after the order was set: in the backup it is asked last.
#[tokio::test]
async fn a_restore_brings_back_the_order_of_the_backup() {
    let dir = tempfile::tempdir().unwrap();
    let haul = Haul::start(dir.path(), "one", PASSWORD).await;
    for user in ["a", "b"] {
        haul.add_account("debridlink", user, user).await;
    }
    order(&haul, &[1, 2]).await;
    haul.add_account("debridlink", "c", "c").await;
    assert_eq!(asked(&haul).await, ["a", "b", "c"]);
    let saved = save(&haul).await;

    order(&haul, &[3, 1, 2]).await;
    restore(&haul, &saved).await;

    assert_eq!(asked(&haul).await, ["a", "b", "c"]);
}

#[tokio::test]
async fn a_backup_without_an_order_keeps_the_one_here() {
    let dir = tempfile::tempdir().unwrap();
    let haul = Haul::start(dir.path(), "one", PASSWORD).await;
    for user in ["a", "b"] {
        haul.add_account("debridlink", user, user).await;
    }
    let saved = save(&haul).await;

    order(&haul, &[2, 1]).await;
    restore(&haul, &saved).await;

    assert_eq!(asked(&haul).await, ["b", "a"]);
}
