use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::is_down;
use super::*;
use crate::plugins::PluginManager;

/// A small HTTP proxy: plain requests with an absolute URI are forwarded, `CONNECT` becomes a
/// tunnel. `hits` counts the requests that came through.
pub(crate) async fn proxy_server(hits: Arc<AtomicU64>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((client, _)) = listener.accept().await else {
                return;
            };
            let hits = hits.clone();
            tokio::spawn(async move {
                let _ = serve_proxy(client, hits).await;
            });
        }
    });
    format!("http://{addr}")
}

async fn serve_proxy(mut client: TcpStream, hits: Arc<AtomicU64>) -> std::io::Result<()> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if client.read(&mut byte).await? == 0 {
            return Ok(());
        }
        head.push(byte[0]);
    }
    let text = String::from_utf8_lossy(&head).into_owned();
    let line = text.lines().next().unwrap_or_default();
    let mut parts = line.split_whitespace();
    let (method, target) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    hits.fetch_add(1, Ordering::SeqCst);
    if method == "CONNECT" {
        let mut upstream = TcpStream::connect(target).await?;
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
        return Ok(());
    }
    let url = url::Url::parse(target).map_err(std::io::Error::other)?;
    let host = url.host_str().unwrap_or_default();
    let mut upstream = TcpStream::connect((host, url.port().unwrap_or(80))).await?;
    let path = &target[url.origin().ascii_serialization().len()..];
    let rewritten = text.replacen(target, if path.is_empty() { "/" } else { path }, 1);
    upstream.write_all(rewritten.as_bytes()).await?;
    tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
    Ok(())
}

#[test]
fn only_proxy_addresses_are_accepted() {
    assert!(ProxyProfile::new(1, "a", "http://gluetun:8888", None, None).is_ok());
    assert!(ProxyProfile::new(1, "a", " https://p.example:3128 ", Some("u"), Some("p")).is_ok());
    assert!(ProxyProfile::new(1, "a", "socks5://gluetun:1080", None, None).is_ok());
    assert!(ProxyProfile::new(1, "a", "socks5h://gluetun:1080", None, None).is_ok());
    for bad in [
        "",
        "gluetun:8888",
        "ftp://x:1",
        "socks4://x:1",
        "http://",
        "socks5://",
        "socks5://a%20b:1",
    ] {
        assert!(ProxyProfile::new(1, "a", bad, None, None).is_err(), "{bad}");
    }
}

#[test]
fn login_changes_the_fingerprint() {
    let a = ProxyProfile::new(1, "a", "http://p:1", None, None).unwrap();
    let b = ProxyProfile::new(1, "a", "http://p:1", Some("u"), Some("x")).unwrap();
    let c = ProxyProfile::new(1, "renamed", "http://p:1", None, None).unwrap();
    assert_ne!(a.fingerprint(), b.fingerprint());
    assert_eq!(a.fingerprint(), c.fingerprint());
}

/// Cookies of a login are kept per proxy profile: one account through two exit addresses
/// has two sessions, and editing a profile keeps its cookies while the clients are rebuilt.
#[test]
fn sessions_are_kept_per_profile() {
    let plugins = PluginManager::new(vec![], None);
    let fr = ProxyProfile::new(1, "fr", "http://fr:8888", None, None).unwrap();
    let it = ProxyProfile::new(2, "it", "http://it:8888", None, None).unwrap();
    let jar = |p: Option<&ProxyProfile>| plugins.clients_for("h", Some(7), p).jar.unwrap();
    let (direct, via_fr, via_it) = (jar(None), jar(Some(&fr)), jar(Some(&it)));
    assert!(!Arc::ptr_eq(&direct, &via_fr) && !Arc::ptr_eq(&via_fr, &via_it));
    assert!(Arc::ptr_eq(&via_fr, &jar(Some(&fr))));
    assert!(plugins.has_session("h", 7, Some(&fr)) && !plugins.has_session("h", 8, Some(&fr)));

    let moved = ProxyProfile::new(1, "fr", "http://fr2:8888", None, None).unwrap();
    assert!(
        Arc::ptr_eq(&via_fr, &jar(Some(&moved))),
        "cookies survive an edit"
    );
    plugins.forget_account("h", 7);
    assert!(!plugins.has_session("h", 7, Some(&fr)) && !plugins.has_session("h", 7, None));
}

/// What goes through a profile's client reaches the proxy; what does not, does not. A proxy
/// that is down is an error of the request, never a direct connection.
#[tokio::test]
async fn clients_go_through_the_proxy_and_never_around_it() {
    let origin_hits = Arc::new(AtomicU64::new(0));
    let counted = origin_hits.clone();
    let app = axum::Router::new().route(
        "/",
        axum::routing::get(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            async { "origin" }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let plugins = PluginManager::new(vec![], None);
    let seen = Arc::new(AtomicU64::new(0));
    let up = ProxyProfile::new(1, "up", &proxy_server(seen.clone()).await, None, None).unwrap();
    let body = plugins
        .direct_clients(Some(&up))
        .follow
        .get(&origin)
        .send()
        .await
        .unwrap();
    assert_eq!(body.text().await.unwrap(), "origin");
    assert_eq!(
        seen.load(Ordering::SeqCst),
        1,
        "the request did not use the proxy"
    );

    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let down = ProxyProfile::new(
        2,
        "down",
        &format!("http://{}", closed.local_addr().unwrap()),
        None,
        None,
    )
    .unwrap();
    drop(closed);
    let err = plugins
        .direct_clients(Some(&down))
        .follow
        .get(&origin)
        .send()
        .await
        .unwrap_err();
    assert!(err.is_connect(), "{err:?}");
    assert_eq!(
        origin_hits.load(Ordering::SeqCst),
        1,
        "went around the dead proxy"
    );
}

/// A proxy that answers but cannot reach the target (Gluetun's tunnel to a blocked site) is not
/// a proxy that is down: the download takes the usual network error and retries with backoff.
#[tokio::test]
async fn refused_tunnel_is_not_a_dead_proxy() {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            tokio::spawn(async move {
                let mut b = [0u8; 1024];
                let _ = s.read(&mut b).await;
                let _ = s
                    .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
                    .await;
            });
        }
    });
    let plugins = PluginManager::new(vec![], None);
    let answering = ProxyProfile::new(1, "x", &format!("http://{addr}"), None, None).unwrap();
    let err = plugins
        .direct_clients(Some(&answering))
        .follow
        .get("https://example.invalid/")
        .send()
        .await
        .unwrap_err();
    assert!(err.is_connect() && !is_down(&err), "{err:?}");

    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gone = ProxyProfile::new(
        2,
        "y",
        &format!("http://{}", closed.local_addr().unwrap()),
        None,
        None,
    )
    .unwrap();
    drop(closed);
    let err = plugins
        .direct_clients(Some(&gone))
        .follow
        .get("https://example.invalid/")
        .send()
        .await
        .unwrap_err();
    let mut chain = vec![];
    let mut src = std::error::Error::source(&err);
    while let Some(x) = src {
        chain.push(x.to_string());
        src = x.source();
    }
    assert!(is_down(&err), "{chain:?}");

    // A proxy whose name does not resolve any more (its container is gone).
    let unnamed =
        ProxyProfile::new(3, "z", "http://no-such-proxy.invalid:8888", None, None).unwrap();
    let err = plugins
        .direct_clients(Some(&unnamed))
        .follow
        .get("https://example.invalid/")
        .send()
        .await
        .unwrap_err();
    assert!(is_down(&err), "{err:?}");
}

/// New credentials of an account: the sessions it saved through proxy profiles belong to the
/// old login, just like the direct one, and must not come back on the next download.
#[tokio::test]
async fn new_credentials_drop_the_sessions_of_every_profile() {
    use axum::body::Body;
    use axum::http::{header, Method, Request};
    use tower::ServiceExt;

    let dir = tempfile::tempdir().unwrap();
    let defaults = crate::config::Defaults {
        config_dir: dir.path().join("config"),
        tmp_dir: dir.path().join("tmp"),
        done_dir: dir.path().join("done"),
        listen: "127.0.0.1:0".parse().unwrap(),
        app_secret: Some("test".into()),
    };
    let mut cfg = crate::config::Config::from_env_with(defaults).unwrap();
    cfg.config_dir = dir.path().join("config");
    cfg.cnl_listen = None;
    cfg.initial_user = None;
    cfg.desktop_token = Some("t".into());
    std::fs::create_dir_all(&cfg.config_dir).unwrap();
    let db = crate::db::connect(&cfg.db_path()).await.unwrap();
    let events = crate::events::Events::new();
    let captchas = Arc::new(crate::captcha::Captchas::new(events.clone()));
    let plugins = Arc::new(PluginManager::new(vec![], None));
    let engine = Engine::new(db, cfg, plugins, events).await.unwrap();
    let app = Arc::new(App {
        engine: engine.clone(),
        captchas,
        login_limiter: Default::default(),
        setup_code: Default::default(),
    });
    let r = axum::Router::new().nest("/api", crate::api::router(app));
    let send = |method: Method, uri: &str, body: &str, cookie: Option<&str>| {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(c) = cookie {
            req = req.header(header::COOKIE, c);
        }
        r.clone()
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
    };
    let login = send(Method::POST, "/api/auth/desktop", r#"{"token":"t"}"#, None)
        .await
        .unwrap();
    let cookie = login.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    let db = &engine.db;
    let account: i64 = sqlx::query_scalar(
        "INSERT INTO accounts(plugin_id, user, secret, session, created_at)
         VALUES('h', 'me', ?, 'old-direct', 0) RETURNING id",
    )
    .bind(engine.secrets.encrypt("old").unwrap())
    .fetch_one(db)
    .await
    .unwrap();
    let proxy: i64 = sqlx::query_scalar(
        "INSERT INTO proxies(name, url, created_at) VALUES('fr', 'http://fr:8888', 0) RETURNING id",
    )
    .fetch_one(db)
    .await
    .unwrap();
    store_session(db, account, proxy, "old-via-fr")
        .await
        .unwrap();

    let resp = send(
        Method::PATCH,
        &format!("/api/accounts/{account}"),
        r#"{"secret":"new"}"#,
        Some(&cookie),
    )
    .await
    .unwrap();
    assert!(resp.status().is_success(), "{}", resp.status());
    let direct: Option<String> = sqlx::query_scalar("SELECT session FROM accounts WHERE id = ?")
        .bind(account)
        .fetch_one(db)
        .await
        .unwrap();
    assert_eq!(direct, None);
    assert_eq!(
        stored_session(db, account, proxy).await.unwrap(),
        None,
        "the old login's session through the profile is still stored"
    );
    engine.shutdown().await;
}

/// The saved password stays with its server; without a user name it is not used at all.
#[tokio::test]
async fn a_new_address_does_not_get_the_saved_password() {
    let dir = tempfile::tempdir().unwrap();
    let app = crate::auth::tests::app_from(dir.path(), |_| {}).await;
    let input = |url: &str, username: &str, password: Option<&str>| {
        Json(Input {
            name: "vpn".into(),
            url: url.into(),
            username: Some(username.into()),
            password: password.map(String::from),
        })
    };
    let first = input("http://vpn:8888", "me", Some("secret"));
    let _ = create(State(app.clone()), Person::Password, first)
        .await
        .unwrap();
    let change = |i| update(State(app.clone()), Person::Password, Path(1), i);
    let saved = || async {
        let e = &app.engine;
        let p = load(&e.db, &e.secrets, 1).await.unwrap().unwrap();
        (p.url, p.password)
    };
    for url in ["http://evil:8888", "http://vpn:1", "https://vpn:8888"] {
        assert!(change(input(url, "me", None)).await.is_err(), "{url}");
    }
    change(input("http://vpn:8888/", "you", None))
        .await
        .unwrap();
    assert_eq!(saved().await.1.as_deref(), Some("secret"));
    change(input("http://other:1", "", None)).await.unwrap();
    assert_eq!(saved().await, ("http://other:1".into(), None));
    change(input("http://third:1", "me", Some("new")))
        .await
        .unwrap();
    assert_eq!(saved().await.1.as_deref(), Some("new"));
}
