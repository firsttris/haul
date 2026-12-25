//! A login inside a proxy's address.

use super::*;

/// The address is stored readable and shown; what stands in the fields wins.
#[test]
fn a_login_in_the_address_moves_into_the_fields() {
    let of = |url: &str, user: Option<&str>, password: Option<&str>| {
        let p = ProxyProfile::new(1, "a", url, user, password).unwrap();
        (p.url, p.username, p.password)
    };
    let to = |user: &str, password: Option<&str>| {
        let url = "http://vpn:8888/".to_string();
        (url, Some(user.to_string()), password.map(String::from))
    };
    let both = of("http://me:p%40ss@vpn:8888", None, None);
    assert_eq!(both, to("me", Some("p@ss")));
    assert_eq!(of("http://me@vpn:8888", None, None), to("me", None));
    let only = of("http://:pw@vpn:8888", None, None);
    assert_eq!(only, ("http://vpn:8888/".into(), None, Some("pw".into())));
    let fields = of("http://me:old@vpn:8888", Some("you"), Some("new"));
    assert_eq!(fields, to("you", Some("new")));
}

/// Saved by an older version.
#[tokio::test]
async fn stored_addresses_lose_their_login_at_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let app = crate::auth::tests::app_from(dir.path(), |_| {}).await;
    let e = &app.engine;
    let kept = e.secrets.encrypt("kept").unwrap();
    sqlx::query(
        "INSERT INTO proxies(name, url, username, password, created_at) VALUES
         ('a', 'http://me:secret@vpn:1', NULL, NULL, 0), ('b', 'http://x:y@vpn:2', 'me', ?, 0)",
    )
    .bind(kept)
    .execute(&e.db)
    .await
    .unwrap();
    e.shutdown().await;
    drop(app);
    let app = crate::auth::tests::app_from(dir.path(), |_| {}).await;
    let e = &app.engine;
    let Json(shown) = list(State(app.clone())).await.unwrap_or_else(|_| panic!());
    let urls: Vec<_> = shown.iter().map(|p| p.url.as_str()).collect();
    assert_eq!(urls, ["http://vpn:1/", "http://vpn:2/"]);
    for (id, password) in [(1, "secret"), (2, "kept")] {
        let p = load(&e.db, &e.secrets, id).await.unwrap().unwrap();
        let login = (p.username.as_deref(), p.password.as_deref());
        assert_eq!(login, (Some("me"), Some(password)));
    }
}

/// Whatever stands in a password arrives as it is, also from an address.
#[tokio::test]
async fn the_proxy_gets_the_login_as_entered() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let ask = async |url: String, user: Option<&str>, password: Option<&str>| {
        let profile = ProxyProfile::new(1, "a", &url, user, password).unwrap();
        let client = reqwest::Client::builder().proxy(profile.to_reqwest());
        let sent = client.build().unwrap().get("http://hoster.example/").send();
        let sent = tokio::spawn(sent);
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut head = [0; 4096];
        let n = stream.read(&mut head).await.unwrap();
        let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
        stream.write_all(answer).await.unwrap();
        sent.await.unwrap().unwrap();
        String::from_utf8_lossy(&head[..n]).to_ascii_lowercase()
    };
    let basic = |login: &str| {
        use base64::Engine as _;
        let login = base64::engine::general_purpose::STANDARD.encode(login);
        format!("proxy-authorization: basic {login}\r\n").to_ascii_lowercase()
    };
    let plain = format!("http://{at}");
    let odd = "a%40b @:/ü";
    let head = ask(plain.clone(), Some("me"), Some(odd)).await;
    assert!(head.contains(&basic(&format!("me:{odd}"))), "{head}");
    let head = ask(format!("http://me:a%2540@{at}"), None, None).await;
    assert!(head.contains(&basic("me:a%40")), "{head}");
    let head = ask(format!("http://:pw@{at}"), None, None).await;
    assert!(head.contains(&basic(":pw")), "{head}");
    assert!(!ask(plain, None, None).await.contains("proxy-authorization"));
}

/// Left over from another address, it would go to the present one.
#[tokio::test]
async fn a_password_that_was_never_sent_goes_with_the_update() {
    let dir = tempfile::tempdir().unwrap();
    let app = crate::auth::tests::app_from(dir.path(), |_| {}).await;
    let e = &app.engine;
    sqlx::query(
        "INSERT INTO proxies(name, url, username, password, created_at) VALUES
         ('a', 'http://vpn:1', NULL, 'old', 0), ('b', 'http://me@vpn:2', '', 'old', 0),
         ('c', 'http://vpn:3', 'me', 'used', 0)",
    )
    .execute(&e.db)
    .await
    .unwrap();
    let migration = include_str!("../../migrations/0017_unused_proxy_passwords.sql");
    sqlx::raw_sql(migration).execute(&e.db).await.unwrap();
    let left: Vec<Option<String>> = sqlx::query_scalar("SELECT password FROM proxies ORDER BY id")
        .fetch_all(&e.db)
        .await
        .unwrap();
    assert_eq!(left, [None, None, Some("used".to_string())]);
}
