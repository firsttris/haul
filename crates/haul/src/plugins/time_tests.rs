//! What counts against the time a plugin's call has, and what ends with it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::host::{invoke_timed, ErrorKind, HttpClients, PluginError};
use crate::captcha::{Asker, Captchas};

const LIMIT: Duration = Duration::from_millis(800);

/// Calls a plugin whose `resolve` is `body` with `url`; the call has [`LIMIT`].
async fn call(
    body: &str,
    url: &str,
    captchas: &Arc<Captchas>,
) -> Result<serde_json::Value, PluginError> {
    let code = format!(
        r#"var __plugin = {{ default: {{ id: "t", version: 1, matches: [],
            async resolve(url, ctx) {{ {body} }} }} }};"#
    );
    let clients = HttpClients {
        follow: reqwest::Client::new(),
        no_follow: reqwest::Client::new(),
        jar: None,
        agents: Default::default(),
        proxy: None,
    };
    let asker = Asker {
        captchas: captchas.clone(),
        plugin_id: "t".into(),
        plugin_name: "T".into(),
        link: None,
        name: None,
        password: None,
        holds: Default::default(),
    };
    let (args, env) = (serde_json::json!([url]), serde_json::json!({}));
    invoke_timed(
        "t",
        &code,
        "resolve",
        args,
        env,
        clients,
        Some(asker),
        LIMIT,
    )
    .await
}

fn captchas() -> Arc<Captchas> {
    Arc::new(Captchas::new(crate::events::Events::new()))
}

/// A hoster's countdown is no slow plugin.
#[tokio::test]
async fn a_countdown_does_not_use_up_the_time() {
    let body = "await ctx.wait(1.5); return 'done';";
    assert_eq!(call(body, "", &captchas()).await.unwrap(), "done");
}

/// Once the captcha is solved, the call has the time it had before it, not the user's.
#[tokio::test]
async fn an_answered_captcha_gives_its_time_back() {
    let captchas = captchas();
    let answers = captchas.clone();
    tokio::spawn(async move {
        loop {
            if let Some(v) = answers.list().pop() {
                assert!(answers.solve(&v.id, &v.secret, "TOKEN"));
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    let body = r#"await ctx.captcha.solve({ kind: "turnstile", siteKey: "k", pageUrl: "http://t.test/" });
        await new Promise(() => {});"#;
    let ended = tokio::time::timeout(Duration::from_secs(5), call(body, "", &captchas)).await;
    let e = ended.expect("still running").unwrap_err();
    assert_eq!(e.kind, ErrorKind::Temporary, "{e}");
}

/// The search for a MEGA hashcash, here one that takes hours, ends with the call.
#[test]
fn a_hashcash_ends_with_its_call() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let challenge = "A".repeat(64);
    let body = format!(
        "await ctx.crypto.run('megaHashcash', {{ challenge: '{challenge}', easiness: 0 }});"
    );
    let e = rt.block_on(call(&body, "", &captchas())).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Temporary, "{e}");
    let started = Instant::now();
    // Waits for the threads that still work.
    rt.shutdown_timeout(Duration::from_secs(20));
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "still searching"
    );
}

/// A captcha picture that does not end is given up, not collected in memory.
#[tokio::test]
async fn an_endless_captcha_picture_is_refused() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/c.png", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let _ = s.read(&mut [0u8; 4096]).await;
        let head = b"HTTP/1.1 200 OK\r\ncontent-type: image/png\r\nconnection: close\r\n\r\n";
        s.write_all(head).await.unwrap();
        // A little more than allowed, then nothing: the connection stays open.
        s.write_all(&vec![0u8; 1024 * 1024 + 1]).await.unwrap();
        std::future::pending::<()>().await;
    });
    let body =
        r#"await ctx.captcha.solve({ kind: "image", imageUrl: url, pageUrl: "http://t.test/" });"#;
    let e = call(body, &url, &captchas()).await.unwrap_err();
    assert!(e.message.contains("too big"), "{e}");
}
