//! A request that gets no answer: the plugin's call is tried again later. A plugin's own mistake
//! is not.

use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::host::{invoke_with, ErrorKind, HttpClients, PluginError};
use crate::captcha::{Asker, Captchas};

fn clients() -> HttpClients {
    HttpClients {
        follow: reqwest::Client::new(),
        no_follow: reqwest::Client::new(),
        jar: None,
        agents: Default::default(),
        proxy: None,
    }
}

/// Answers every connection with `answer` and closes it. Returns the server's address.
async fn server(answer: &'static str) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            let _ = s.read(&mut [0u8; 4096]).await;
            let _ = s.write_all(answer.as_bytes()).await;
        }
    });
    base
}

async fn closed_port() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    format!("http://{}", listener.local_addr().unwrap())
}

/// The error of a plugin whose `resolve` is `body`, called with `url`.
async fn error_of(body: &str, url: &str) -> PluginError {
    let code = format!(
        r#"var __plugin = {{ default: {{ id: "n", version: 1, matches: [],
            async resolve(url, ctx) {{ {body} }} }} }};"#
    );
    let asker = Asker {
        captchas: Arc::new(Captchas::new(crate::events::Events::new())),
        plugin_id: "n".into(),
        plugin_name: "N".into(),
        link: None,
        name: None,
        password: None,
        holds: Default::default(),
    };
    let (args, env) = (serde_json::json!([url]), serde_json::json!({}));
    invoke_with("n", &code, "resolve", args, env, clients(), Some(asker))
        .await
        .unwrap_err()
}

const GET: &str = "await ctx.http.get(url);";

#[tokio::test]
async fn no_connection_is_temporary() {
    let e = error_of(GET, &closed_port().await).await;
    assert_eq!(e.kind, ErrorKind::Temporary, "{e}");
    // An attempt, no wait the hoster asked for.
    assert_eq!(e.wait_secs, None);
}

#[tokio::test]
async fn a_page_that_breaks_off_is_temporary() {
    let base = server("HTTP/1.1 200 OK\r\ncontent-length: 500\r\nconnection: close\r\n\r\nx").await;
    let e = error_of(GET, &base).await;
    assert_eq!(e.kind, ErrorKind::Temporary, "{e}");
}

/// The Cloudflare solver is not reachable, or gives up on the page.
#[tokio::test]
async fn a_failed_cloudflare_solver_is_temporary() {
    let page = server("HTTP/1.1 403 Forbidden\r\ncf-mitigated: challenge\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await;
    let gives_up = server(
        "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n{\"status\":\"error\",\"message\":\"timeout\"}",
    )
    .await;
    for solver in [closed_port().await, gives_up] {
        crate::cloudflare::set_test_solver(Some(&format!("{solver}/v1")));
        let e = error_of(GET, &page).await;
        assert_eq!(e.kind, ErrorKind::Temporary, "{e}");
    }
    crate::cloudflare::set_test_solver(None);
}

#[tokio::test]
async fn a_mistake_of_the_plugin_stays_fatal() {
    for (body, url) in [
        (GET, "no address"),
        ("null.x;", ""),
        ("throw new Error('direct link not found');", ""),
    ] {
        let e = error_of(body, url).await;
        assert_eq!(e.kind, ErrorKind::Fatal, "{e}");
    }
}
