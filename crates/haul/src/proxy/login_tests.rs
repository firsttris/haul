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
    move_logins(&e.db, &e.secrets).await.unwrap();
    let Json(shown) = list(State(app.clone())).await.unwrap_or_else(|_| panic!());
    let urls: Vec<_> = shown.iter().map(|p| p.url.as_str()).collect();
    assert_eq!(urls, ["http://vpn:1/", "http://vpn:2/"]);
    for (id, password) in [(1, "secret"), (2, "kept")] {
        let p = load(&e.db, &e.secrets, id).await.unwrap().unwrap();
        let login = (p.username.as_deref(), p.password.as_deref());
        assert_eq!(login, (Some("me"), Some(password)));
    }
}
