//! From one Haul to another, and who gets the file.

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt;

use super::*;
use crate::auth::tests::app_from;
use crate::db;

pub const PASSWORD: &str = "old-password";

pub struct Haul {
    pub app: Arc<App>,
    router: Router,
    cookie: String,
}

impl Haul {
    pub async fn start(dir: &std::path::Path, secret: &str, password: &str) -> Self {
        let app = app_from(dir, |cfg| {
            cfg.app_secret = secret.into();
            cfg.initial_user = Some(("admin".into(), password.into()));
        })
        .await;
        let mut haul = Self {
            router: crate::api::router(app.clone()),
            app,
            cookie: String::new(),
        };
        let login = json!({ "user": "admin", "password": password });
        let (_, headers, _) = haul.request("POST", "/auth/login", login).await;
        let cookie = headers[header::SET_COOKIE].to_str().unwrap();
        haul.cookie = cookie.split(';').next().unwrap().to_string();
        haul
    }

    pub async fn request(
        &self,
        method: &str,
        path: &str,
        body: Value,
    ) -> (StatusCode, header::HeaderMap, Value) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::COOKIE, &self.cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()));
        let answer = self.router.clone().oneshot(request.unwrap()).await.unwrap();
        let (status, headers) = (answer.status(), answer.headers().clone());
        let body = axum::body::to_bytes(answer.into_body(), 1 << 20).await;
        let body = serde_json::from_slice(&body.unwrap()).unwrap_or_default();
        (status, headers, body)
    }

    pub async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let (status, _, body) = self.request("POST", path, body).await;
        (status, body)
    }

    pub async fn restore(&self, password: &str, file: &Value) -> (StatusCode, Value) {
        let body = json!({ "password": password, "file": file });
        self.post("/backup/restore", body).await
    }

    pub async fn add_account(&self, plugin: &str, user: &str, secret: &str) {
        sqlx::query("INSERT INTO accounts(plugin_id, user, secret, session, created_at) VALUES(?, ?, ?, 'x', 0)")
            .bind(plugin)
            .bind(user)
            .bind(self.app.engine.secrets.encrypt(secret).unwrap())
            .execute(&self.app.engine.db)
            .await
            .unwrap();
    }

    /// Plugin, user, secret in plain text, session.
    pub async fn accounts(&self) -> Vec<(String, String, String, Option<String>)> {
        let rows: Vec<(String, String, String, Option<String>)> =
            sqlx::query_as("SELECT plugin_id, user, secret, session FROM accounts ORDER BY id")
                .fetch_all(&self.app.engine.db)
                .await
                .unwrap();
        let plain = |s: String| self.app.engine.secrets.decrypt(&s).unwrap();
        rows.into_iter()
            .map(|(p, u, s, x)| (p, u, plain(s), x))
            .collect()
    }

    pub async fn fill(&self) {
        let proxy = json!({ "name": "VPN", "url": "http://gluetun:8888", "username": "u", "password": "PROXYPW" });
        let (_, proxy) = self.post("/proxies", proxy).await;
        let mut settings = self.app.engine.settings();
        settings.max_parallel = 7;
        settings.default_proxy = proxy["id"].as_i64();
        self.app.engine.update_settings(settings).await.unwrap();
        let list = vec!["ARCHIVEPW".to_string()];
        self.app.engine.set_archive_passwords(list).await.unwrap();
        let notify = json!({
            "service": "telegram", "chat": "42", "kinds": ["failed"], "key": "BOTTOKEN", "lang": "de",
        });
        let (status, ..) = self.request("PUT", "/settings/notifications", notify).await;
        assert_eq!(status, StatusCode::OK);
        self.add_account("ddownload", "me", "ACCOUNTPW").await;
        self.add_account("gdrive", "", "COOKIES").await;
        let order = "UPDATE accounts SET priority = 3 - id";
        sqlx::query(order)
            .execute(&self.app.engine.db)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn everything_arrives_on_another_server() {
    let dirs = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let old = Haul::start(dirs.0.path(), "one", PASSWORD).await;
    old.fill().await;
    let (status, saved) = old.post("/backup", json!({ "password": PASSWORD })).await;
    assert_eq!((status, &saved["unreadable"]), (StatusCode::OK, &json!([])));
    let file = &saved["file"];
    let text = file.to_string();
    for secret in [
        "PROXYPW",
        "ARCHIVEPW",
        "BOTTOKEN",
        "ACCOUNTPW",
        "gluetun",
        "ddownload",
    ] {
        assert!(!text.contains(secret), "{secret} readable in {text}");
    }

    let new = Haul::start(dirs.1.path(), "two", "new-password").await;
    // Another id than on the old server, and logins that are there already.
    new.post(
        "/proxies",
        json!({ "name": "Other", "url": "http://other:1" }),
    )
    .await;
    new.add_account("ddownload", "me", "OUTDATED").await;
    new.add_account("gdrive", "", "OTHER COOKIES").await;
    for _ in 0..2 {
        let (status, restored) = new.restore(PASSWORD, file).await;
        assert_eq!(
            (status, restored),
            (StatusCode::OK, json!({ "accounts": 2, "proxies": 1 }))
        );
        let account = |p: &str, u: &str, s: &str, x: Option<&str>| {
            (
                p.to_string(),
                u.to_string(),
                s.to_string(),
                x.map(str::to_string),
            )
        };
        let expected = [
            account("ddownload", "me", "ACCOUNTPW", None),
            account("gdrive", "", "OTHER COOKIES", Some("x")),
            account("gdrive", "", "COOKIES", None),
        ];
        assert_eq!(new.accounts().await, expected);
    }
    let order: Vec<Option<i64>> = sqlx::query_scalar("SELECT priority FROM accounts ORDER BY id")
        .fetch_all(&new.app.engine.db)
        .await
        .unwrap();
    // The account that was not in the backup has no place.
    assert_eq!(order, [Some(2), None, Some(1)]);
    let e = &new.app.engine;
    let settings = e.settings();
    assert_eq!(settings.max_parallel, 7);
    let proxy = e
        .proxy_profile(settings.default_proxy)
        .await
        .unwrap()
        .unwrap();
    let old_proxy = old.app.engine.settings().default_proxy;
    let old_proxy = old
        .app
        .engine
        .proxy_profile(old_proxy)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(proxy.id, old_proxy.id);
    let but_id = |p| format!("{p:?}").split_once(',').unwrap().1.to_string();
    assert_eq!(but_id(proxy), but_id(old_proxy));
    assert_eq!(e.archive_passwords().await, ["ARCHIVEPW"]);
    let row = db::get_setting(&e.db, "notifications")
        .await
        .unwrap()
        .unwrap();
    let row: Value = serde_json::from_str(&row).unwrap();
    assert_eq!(row["chat"], "42");
    assert_eq!(
        e.secrets.decrypt(row["key"].as_str().unwrap()).unwrap(),
        "BOTTOKEN"
    );
}

#[tokio::test]
async fn only_a_person_with_the_password_gets_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut haul = Haul::start(dir.path(), "one", PASSWORD).await;
    let (_, token) = haul.post("/settings/api-token", json!({})).await;
    let token = token["token"].as_str().unwrap().to_string();
    for path in ["/backup", "/backup/restore"] {
        let request = Request::post(path)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "password": PASSWORD, "file": {} }).to_string(),
            ));
        let answer = haul.router.clone().oneshot(request.unwrap()).await.unwrap();
        assert_eq!(answer.status(), StatusCode::FORBIDDEN, "{path}");
    }
    // Wrong ones run into the login's lock, also for the right one.
    let mut status = StatusCode::BAD_REQUEST;
    for _ in 0..30 {
        (status, _) = haul.post("/backup", json!({ "password": "guess" })).await;
        if status != StatusCode::BAD_REQUEST {
            break;
        }
    }
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    let (status, _) = haul.post("/backup", json!({ "password": PASSWORD })).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    haul.cookie.clear();
    let (status, _) = haul.post("/backup", json!({ "password": PASSWORD })).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn what_does_not_open_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let haul = Haul::start(dir.path(), "one", PASSWORD).await;
    haul.fill().await;
    let (_, saved) = haul.post("/backup", json!({ "password": PASSWORD })).await;
    let mut settings = haul.app.engine.settings();
    settings.max_parallel = 2;
    haul.app.engine.update_settings(settings).await.unwrap();
    let file = &saved["file"];
    let with = |key: &str, value: Value| {
        let mut file = file.clone();
        file[key] = value;
        file
    };
    for (password, file, key) in [
        ("new-password", file.clone(), "server_backup_wrongPassword"),
        (PASSWORD, json!({ "some": "json" }), "server_backup_notOne"),
        (PASSWORD, with("salt", json!("?")), "server_backup_notOne"),
        (
            PASSWORD,
            with("salt", json!("AAAA")),
            "server_backup_notOne",
        ),
        (PASSWORD, with("format", json!(2)), "server_backup_newer"),
        (
            PASSWORD,
            with("data", json!("AAAA")),
            "server_backup_wrongPassword",
        ),
    ] {
        let (status, body) = haul.restore(password, &file).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{key}");
        assert!(body["error"].as_str().unwrap().contains(key), "{body}");
    }
    assert_eq!(haul.app.engine.settings().max_parallel, 2);
}

#[tokio::test]
async fn unreadable_logins_are_named_and_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let haul = Haul::start(dir.path(), "one", PASSWORD).await;
    haul.fill().await;
    sqlx::query(
        "UPDATE accounts SET secret = 'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA' WHERE user = 'me'",
    )
    .execute(&haul.app.engine.db)
    .await
    .unwrap();
    let (status, saved) = haul.post("/backup", json!({ "password": PASSWORD })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["unreadable"], json!(["ddownload me"]));
}

/// Behind single sign-on Haul has no password to ask for, and one from before does not count.
#[tokio::test]
async fn behind_a_reverse_proxy_the_file_gets_its_own_password() {
    use std::net::SocketAddr;
    let dir = tempfile::tempdir().unwrap();
    let app = app_from(dir.path(), |cfg| {
        cfg.initial_user = Some(("admin".into(), PASSWORD.into()));
        cfg.forward_auth =
            crate::auth::ForwardAuth::parse(Some("Remote-User"), Some("10.0.0.1")).unwrap();
    })
    .await;
    let router = crate::api::router(app);
    let post = async |peer: &str, body: Value| {
        let peer: SocketAddr = peer.parse().unwrap();
        let request = Request::post("/backup")
            .header("Remote-User", "me")
            .header(header::CONTENT_TYPE, "application/json")
            .extension(axum::extract::ConnectInfo(peer))
            .body(Body::from(body.to_string()));
        let answer = router.clone().oneshot(request.unwrap()).await.unwrap();
        answer.status()
    };
    let own = json!({ "password": "one for the file" });
    assert_eq!(post("10.0.0.1:1", own.clone()).await, StatusCode::OK);
    assert_eq!(post("10.0.0.2:1", own).await, StatusCode::UNAUTHORIZED);
    let short = json!({ "password": "short" });
    assert_eq!(post("10.0.0.1:1", short).await, StatusCode::BAD_REQUEST);
}
