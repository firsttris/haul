use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode};
use serde_json::Value;
use tower::ServiceExt;

use super::super::tests::app_from;
use super::ForwardAuth;
use crate::api::App;

const PROXY: &str = "10.42.0.7";
const USER: (&str, &str) = ("x-auth-user", "ana");

async fn app(dir: &std::path::Path) -> Arc<App> {
    app_from(dir, |cfg| {
        cfg.initial_user = None;
        cfg.forward_auth = ForwardAuth::parse(Some("X-Auth-User"), Some("10.42.0.0/16")).unwrap();
    })
    .await
}

async fn call(
    app: &Arc<App>,
    peer: &str,
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        req = req.header(*name, *value);
    }
    let mut req = req.body(Body::empty()).unwrap();
    let peer = SocketAddr::new(peer.parse().unwrap(), 4711);
    req.extensions_mut().insert(ConnectInfo(peer));
    let resp = crate::api::router(app.clone()).oneshot(req).await.unwrap();
    let status = resp.status();
    let body = axum::body::to_bytes(resp.into_body(), 1 << 20).await;
    let json = serde_json::from_slice(&body.unwrap()).unwrap_or_default();
    (status, json)
}

#[tokio::test]
async fn the_proxys_user_is_logged_in() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path()).await;
    // Also as an IPv4 peer of a dual-stack socket
    for peer in [PROXY, "::ffff:10.42.0.7"] {
        let (status, _) = call(&app, peer, Method::GET, "/packages", &[USER]).await;
        assert_eq!(status, StatusCode::OK, "{peer}");
        let (_, state) = call(&app, peer, Method::GET, "/auth/state", &[USER]).await;
        assert_eq!(state["loggedIn"], true);
        assert_eq!(state["setupRequired"], false, "no user in Haul is needed");
        assert_eq!(state["proxy"], true);
        assert_eq!(state["user"], "ana");
    }
    app.engine.shutdown().await;
}

#[tokio::test]
async fn nobody_else_gets_in_with_the_header() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path()).await;
    let forwarded = ("x-forwarded-for", PROXY);
    let cases: [(&str, &[(&str, &str)]); 6] = [
        ("192.168.1.5", &[USER]),
        ("192.168.1.5", &[USER, forwarded]),
        (PROXY, &[]),
        (PROXY, &[("x-auth-user", " ")]),
        // The client's own next to the proxy's
        (PROXY, &[("x-auth-user", "eve"), USER]),
        (PROXY, &[("x-remote-user", "ana")]),
    ];
    for (peer, headers) in cases {
        let (status, _) = call(&app, peer, Method::GET, "/packages", headers).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{peer} {headers:?}");
        let (_, state) = call(&app, peer, Method::GET, "/auth/state", headers).await;
        assert_eq!(state["loggedIn"], false, "{peer} {headers:?}");
        assert_eq!(state["proxy"], false);
        assert_eq!(state["setupRequired"], true);
    }
    app.engine.shutdown().await;
}

#[tokio::test]
async fn without_the_setting_the_header_means_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_from(dir.path(), |cfg| cfg.forward_auth = None).await;
    let (status, _) = call(&app, PROXY, Method::GET, "/packages", &[USER]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    app.engine.shutdown().await;
}

/// The proxy adds its header to every request with its cookie, also to those another website
/// makes the browser send.
#[tokio::test]
async fn other_websites_cannot_use_the_proxys_login() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path()).await;
    let host = ("host", "haul.example.com");
    let own = ("origin", "https://haul.example.com");
    let evil = ("origin", "https://evil.example");
    let behind = [("host", "haul:8080"), ("x-forwarded-host", host.1), own];
    let cases: [(&[(&str, &str)], StatusCode); 9] = [
        (&[("sec-fetch-site", "same-origin")], StatusCode::OK),
        (&[("sec-fetch-site", "cross-site")], StatusCode::FORBIDDEN),
        (&[("sec-fetch-site", "same-site")], StatusCode::FORBIDDEN),
        // Plain HTTP: only the Origin
        (&[host, own], StatusCode::OK),
        (&[("host", "haul.example.com:8443"), own], StatusCode::OK),
        (&behind, StatusCode::OK),
        (&[host, evil], StatusCode::FORBIDDEN),
        (&[host, ("origin", "null")], StatusCode::FORBIDDEN),
        // A program
        (&[host], StatusCode::OK),
    ];
    for (headers, want) in cases {
        let headers = [&[USER], headers].concat();
        let (status, _) = call(&app, PROXY, Method::POST, "/plugins/reload", &headers).await;
        assert_eq!(
            status == StatusCode::FORBIDDEN,
            want == StatusCode::FORBIDDEN
        );
        assert_ne!(status, StatusCode::UNAUTHORIZED, "{headers:?}");
    }
    app.engine.shutdown().await;
}

/// The browser extension and other programs come through the proxy with their token, which
/// counts on its own, wherever they send it from.
#[tokio::test]
async fn api_tokens_keep_working() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path()).await;
    let hash = crate::crypto::sha256_hex("t");
    crate::db::set_setting(&app.engine.db, "auth.api_token", &hash)
        .await
        .unwrap();
    let token = ("authorization", "Bearer t");
    let cross = ("sec-fetch-site", "cross-site");
    for headers in [vec![token, cross], vec![token, cross, USER]] {
        let (status, _) = call(&app, PROXY, Method::POST, "/plugins/reload", &headers).await;
        assert!(status.is_success(), "{headers:?}: {status}");
    }
    // A bearer token that is the proxy's own does not get in the way of its header
    let foreign = [("authorization", "Bearer oidc"), USER];
    let (status, _) = call(&app, PROXY, Method::GET, "/packages", &foreign).await;
    assert_eq!(status, StatusCode::OK);
    app.engine.shutdown().await;
}

#[test]
fn the_header_needs_trusted_proxies() {
    let parse = |header, trusted| ForwardAuth::parse(Some(header), trusted);
    assert!(ForwardAuth::parse(None, None).unwrap().is_none());
    assert!(ForwardAuth::parse(None, Some("10.0.0.1"))
        .unwrap()
        .is_none());
    for trusted in [None, Some(""), Some(" , ")] {
        let error = parse("X-Auth-User", trusted).unwrap_err().to_string();
        assert!(error.contains("HAUL_AUTH_TRUSTED_PROXIES"), "{error}");
    }
    assert!(parse("X-Auth-User", Some("10.0.0.0/33")).is_err());
    assert!(parse("X-Auth-User", Some("traefik")).is_err());
    assert!(parse("X Auth User", Some("10.0.0.1")).is_err());

    let auth = parse("X-Auth-User", Some("10.42.0.0/16, 172.18.0.2,fd00::/8"));
    let auth = auth.unwrap().unwrap();
    for (peer, trusted) in [
        ("10.42.255.1", true),
        ("10.43.0.1", false),
        ("172.18.0.2", true),
        ("172.18.0.3", false),
        ("fd00::1", true),
        ("::1", false),
    ] {
        assert_eq!(auth.trusts(peer.parse().unwrap()), trusted, "{peer}");
    }
}

/// Two proxies in a row, each adding the host it was asked for (as Apache does): the browser's is
/// the first, like the scheme in `X-Forwarded-Proto`.
#[tokio::test]
async fn the_original_host_is_the_first_of_several() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path()).await;
    let inner = ("host", "haul:8080");
    let forwarded = ("x-forwarded-host", "haul.example.com, inner.lan");
    for (origin, allowed) in [
        ("http://haul.example.com", true),
        ("http://evil.example", false),
    ] {
        let headers = [USER, inner, forwarded, ("origin", origin)];
        let (status, _) = call(&app, PROXY, Method::POST, "/plugins/reload", &headers).await;
        assert_eq!(status != StatusCode::FORBIDDEN, allowed, "{origin}");
    }
    app.engine.shutdown().await;
}

/// On a dual-stack socket Haul sees an IPv4 proxy as `::ffff:a.b.c.d`; written that way in the
/// list, it is the same address.
#[test]
fn a_trusted_proxy_may_be_written_as_a_mapped_address() {
    for (trusted, stranger) in [
        ("::ffff:10.42.0.7", "::ffff:10.42.0.8"),
        ("::ffff:10.42.0.0/112", "::ffff:10.43.0.7"),
    ] {
        let auth = ForwardAuth::parse(Some("X-Auth-User"), Some(trusted));
        let auth = auth.unwrap().unwrap();
        for peer in ["::ffff:10.42.0.7", "10.42.0.7"] {
            assert!(auth.trusts(peer.parse().unwrap()), "{trusted}: {peer}");
        }
        assert!(!auth.trusts(stranger.parse().unwrap()), "{trusted}");
    }
}
