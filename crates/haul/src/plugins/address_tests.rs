//! What a failed request tells: the host, never the address, which can hold a password or key.

use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::host::{invoke_with, HttpClients};
use crate::captcha::{Asker, Captchas};

const SECRET: &str = "user=me%40example.org&pw=S3cret-Pass";

fn clients() -> HttpClients {
    HttpClients {
        follow: reqwest::Client::new(),
        no_follow: reqwest::Client::new(),
        jar: None,
        agents: Default::default(),
        proxy: None,
    }
}

/// Answers every connection with `answer` and closes it. Returns the server's `host:port`.
async fn raw_server(answer: String) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            let _ = s.read(&mut [0u8; 4096]).await;
            let _ = s.write_all(answer.as_bytes()).await;
        }
    });
    addr
}

async fn closed_port() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().to_string()
}

/// The error of a plugin call that runs `body` with the link `url`.
async fn error_of(body: &str, url: &str) -> String {
    let code = format!(
        r#"var __plugin = {{ default: {{ id: "a", version: 1, matches: [],
            async resolve(url, ctx) {{ {body} }} }} }};"#
    );
    let asker = Asker {
        captchas: Arc::new(Captchas::new(crate::events::Events::new())),
        plugin_id: "a".into(),
        plugin_name: "A".into(),
        link: None,
        name: None,
        password: None,
        holds: Default::default(),
    };
    invoke_with(
        "a",
        &code,
        "resolve",
        serde_json::json!([url]),
        serde_json::json!({}),
        clients(),
        Some(asker),
    )
    .await
    .unwrap_err()
    .message
}

fn assert_only_host(message: &str, host: &str) {
    assert!(!message.contains("S3cret-Pass"), "{message}");
    assert!(!message.contains("me%40example.org"), "{message}");
    assert!(message.contains(host), "{message}");
}

const GET: &str = "await ctx.http.get(url);";
const IMAGE: &str =
    r#"await ctx.captcha.solve({ kind: "image", imageUrl: url, pageUrl: "http://a.test/" });"#;
const CUT_OFF: &str =
    "HTTP/1.1 200 OK\r\ncontent-type: image/png\r\ncontent-length: 500\r\nconnection: close\r\n\r\nx";

#[tokio::test]
async fn unreachable_server() {
    let host = closed_port().await;
    let url = format!("http://{host}/login?{SECRET}");
    assert_only_host(&error_of(GET, &url).await, &host);
    assert_only_host(&error_of(IMAGE, &url).await, &host);
}

/// The error names the last address of the chain, not the one the plugin asked for.
#[tokio::test]
async fn endless_redirect() {
    let host = raw_server(format!(
        "HTTP/1.1 302 Found\r\nlocation: /dl?{SECRET}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
    ))
    .await;
    assert_only_host(&error_of(GET, &format!("http://{host}/f")).await, &host);
}

#[tokio::test]
async fn answer_that_breaks_off() {
    let host = raw_server(CUT_OFF.into()).await;
    let url = format!("http://{host}/login?{SECRET}");
    let page = r#"await ctx.http.get(url, { page: true });"#;
    // reqwest does not say the address when a page read in pieces breaks off, so no host either.
    assert_only_host(&error_of(page, &url).await, "");
    assert_only_host(&error_of(IMAGE, &url).await, &host);
}

/// The Cloudflare solver's own address, and the page's address in the solver's words.
#[tokio::test]
async fn cloudflare_solver() {
    let host = raw_server(
        "HTTP/1.1 403 Forbidden\r\ncf-mitigated: challenge\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            .into(),
    )
    .await;
    let url = format!("http://{host}/login?{SECRET}");
    let gone = closed_port().await;
    crate::cloudflare::set_test_solver(Some(&format!("http://{gone}/v1?{SECRET}")));
    assert_only_host(&error_of(GET, &url).await, &gone);

    let garbage =
        raw_server("HTTP/1.1 200 OK\r\ncontent-length: 1\r\nconnection: close\r\n\r\n?".into())
            .await;
    crate::cloudflare::set_test_solver(Some(&format!("http://{garbage}/v1?{SECRET}")));
    assert_only_host(&error_of(GET, &url).await, &garbage);
    crate::cloudflare::set_test_solver(None);
}

/// The solver's browser may write the address its own way, or name the one it was sent on to.
#[tokio::test]
async fn cloudflare_solver_names_addresses_itself() {
    let host = raw_server(
        "HTTP/1.1 403 Forbidden\r\ncf-mitigated: challenge\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            .into(),
    )
    .await;
    let url = format!("http://{host}/login?{SECRET}'x y");
    let rewritten = format!("http://{host}/login?{SECRET}%27x%20y");
    for said in [
        format!("navigating to \"{url}\" failed"),
        format!("net::ERR_CONNECTION_RESET at {rewritten}"),
        // Sent on to an address that begins with the page's own.
        format!("another navigation to \"{url}/S3cret-Pass\""),
        format!("Navigation to \"http://{host}/f\" is interrupted by another navigation to \"{rewritten}\""),
    ] {
        let body = serde_json::json!({ "status": "error", "message": said }).to_string();
        let solver = raw_server(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
        crate::cloudflare::set_test_solver(Some(&format!("http://{solver}/v1")));
        let message = error_of(GET, &url).await;
        crate::cloudflare::set_test_solver(None);
        assert_only_host(&message, &host);
        assert!(!message.contains("login"), "{message}");
    }
}

#[test]
fn an_address_below_the_page_keeps_nothing() {
    for (known, said) in [
        ("https://a.test/", "at https://a.test/S3cret-Pass?x=1"),
        ("https://a.test/dl/", "at https://a.test/dl/S3cret-Pass"),
        ("https://a.test/a b/", "at https://a.test/a b/S3cret-Pass"),
    ] {
        assert_eq!(
            crate::cloudflare::only_sites(said, known),
            "at https://a.test"
        );
    }
}
