//! What reaches the services, from the engine's events to the request.

use std::path::Path;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Router;
use serde_json::{json, Value};

use super::settings::{self, Input};
use super::*;
use crate::db;

/// Path, `Authorization` and body of a request.
type Sent = (String, Option<String>, Value);

/// Remembers each request. The path `/broken...` answers 403, `/moved...` leads elsewhere.
#[derive(Clone, Default)]
struct Service(Arc<Mutex<Vec<Sent>>>);

async fn receive(State(service): State<Service>, req: Request) -> Response {
    let path = req.uri().path().to_string();
    let token = req.headers().get("authorization");
    let token = token.map(|v| v.to_str().unwrap().to_string());
    let body = axum::body::to_bytes(req.into_body(), 1 << 20)
        .await
        .unwrap();
    let body = serde_json::from_slice(&body).unwrap_or_default();
    let broken = path.contains("broken");
    let moved = path.starts_with("/moved");
    service.0.lock().unwrap().push((path, token, body));
    match broken {
        true => {
            let reason = json!({ "description": "chat not found" }).to_string();
            (StatusCode::FORBIDDEN, reason).into_response()
        }
        false if moved => (StatusCode::FOUND, [("location", "/login")]).into_response(),
        false => StatusCode::OK.into_response(),
    }
}

impl Service {
    async fn start() -> (Self, String) {
        let service = Self::default();
        let router = Router::new().fallback(receive).with_state(service.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (service, base)
    }

    fn take(&self) -> Vec<Sent> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }

    async fn wait(&self) -> Vec<Sent> {
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if !self.0.lock().unwrap().is_empty() {
                // Whatever else comes at the same time.
                tokio::time::sleep(Duration::from_millis(200)).await;
                return self.take();
            }
        }
        panic!("no message came");
    }
}

async fn notifier(dir: &Path, telegram: &str) -> Notifier {
    let db = db::connect(&dir.join("haul.db")).await.unwrap();
    let client = Client::builder().no_proxy().build().unwrap();
    Notifier::with_telegram(db, SecretBox::new("s3cret"), client, telegram.into())
}

fn input(service: &str, address: String) -> Input {
    Input {
        service: service.into(),
        address,
        kinds: vec!["finished".into(), "failed".into(), "captcha".into()],
        link: "https://haul.example".into(),
        lang: "de".into(),
        ..Input::default()
    }
}

async fn save(n: &Notifier, input: Input) -> Result<(), String> {
    let saved = settings::save(&n.0.db, &n.0.secrets, input).await;
    saved.map_err(|e| i18n::plain(&e.to_string()))
}

fn payload(event: Event, name: &str) -> Payload {
    let mut p = Payload::sample(event, Path::new("/done"));
    if let Some(package) = &mut p.package {
        package.name = name.into();
    }
    if let Some(file) = &mut p.file {
        file.name = name.into();
    }
    p
}

#[tokio::test]
async fn what_happens_together_is_one_message() {
    let dir = tempfile::tempdir().unwrap();
    let (service, base) = Service::start().await;
    let n = notifier(dir.path(), "").await;
    let mut set = input("ntfy", format!("{base}/sub/my-topic"));
    set.key = Some(" tk_1 ".into());
    save(&n, set).await.unwrap();

    n.event(&payload(Event::PackageFinished, "Müller {x}"));
    let sent = service.wait().await;
    let body = json!({
        "topic": "my-topic", "title": "Haul: Paket fertig", "message": "Müller {x}",
        "click": "https://haul.example",
    });
    assert_eq!(sent, [("/sub/".into(), Some("Bearer tk_1".into()), body)]);

    for i in 1..=7 {
        let mut p = payload(Event::DownloadFailed, &format!("{i}.bin"));
        p.message = Some(crate::msg!("server_download_busy", status = 503));
        n.event(&p);
        n.event(&payload(Event::DownloadStarted, "x"));
    }
    let sent = service.wait().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let body = &sent[0].2;
    assert_eq!(body["title"], "Haul: 7 fehlgeschlagen");
    let lines: Vec<&str> = body["message"].as_str().unwrap().lines().collect();
    assert_eq!(lines.len(), 6);
    assert!(lines[0].starts_with("1.bin: ") && lines[0].contains("503"));
    assert_eq!(lines[5], "und 2 weitere");
}

#[tokio::test]
async fn a_captcha_is_told_at_once_but_not_every_one() {
    let dir = tempfile::tempdir().unwrap();
    let (service, base) = Service::start().await;
    let n = notifier(dir.path(), "").await;
    save(&n, input("ntfy", format!("{base}/t"))).await.unwrap();
    n.event(&payload(Event::PackageFinished, "Paket"));
    for name in ["a.bin", "b.bin"] {
        n.event(&payload(Event::CaptchaWaiting, name));
    }
    let sent = service.wait().await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].2["message"], "a.bin: example.com");
    let sent = service.wait().await;
    assert_eq!((sent.len(), &sent[0].2["message"]), (1, &json!("Paket")));
}

#[tokio::test]
async fn only_what_was_chosen_and_nothing_when_off() {
    let dir = tempfile::tempdir().unwrap();
    let (service, base) = Service::start().await;
    let n = notifier(dir.path(), "").await;
    n.event(&payload(Event::DownloadFailed, "off.bin"));
    n.event(&payload(Event::CaptchaWaiting, "off.bin"));
    tokio::time::sleep(WINDOW + Duration::from_millis(300)).await;
    let mut set = input("ntfy", format!("{base}/t"));
    set.kinds = vec!["finished".into(), "nonsense".into()];
    save(&n, set).await.unwrap();
    n.event(&payload(Event::DownloadFailed, "a.bin"));
    n.event(&payload(Event::PackageFinished, "Paket"));
    let sent = service.wait().await;
    assert_eq!((sent.len(), &sent[0].2["message"]), (1, &json!("Paket")));
}

#[tokio::test]
async fn telegram_and_its_token() {
    let dir = tempfile::tempdir().unwrap();
    let (service, base) = Service::start().await;
    let n = notifier(dir.path(), &base).await;
    let mut set = input("telegram", String::new());
    set.chat = "42".into();
    save(&n, set.clone()).await.expect_err("no token");
    set.key = Some("1:SECRET".into());
    save(&n, set.clone()).await.unwrap();
    n.event(&payload(Event::PackageFinished, "Paket"));
    let sent = service.wait().await;
    assert_eq!(sent[0].0, "/bot1:SECRET/sendMessage");
    let text = "Haul: Paket fertig\nPaket\nhttps://haul.example";
    assert_eq!(sent[0].2, json!({ "chat_id": "42", "text": text }));

    // Stored encrypted, never shown.
    let row = db::get_setting(&n.0.db, "notifications")
        .await
        .unwrap()
        .unwrap();
    let view = settings::view(&n.0.db).await.unwrap();
    let view = serde_json::to_string(&view).unwrap();
    assert!(!row.contains("SECRET") && !view.contains("SECRET"));
    assert!(view.contains(r#""keySet":true"#));

    // Telegram's reason is shown, and the token is in no error.
    set.key = Some("broken:SECRET".into());
    save(&n, set).await.unwrap();
    n.event(&payload(Event::CaptchaWaiting, "a.bin"));
    assert!(!service.wait().await.is_empty());
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let error = n.0.error.lock().unwrap().clone().unwrap().1;
    assert!(error.contains("chat not found"), "{error}");
    let config = settings::load(&n.0.db, &n.0.secrets)
        .await
        .unwrap()
        .unwrap();
    let message = Message {
        title: "t".into(),
        text: "m".into(),
    };
    let error = send::send(&n.0.client, "http://127.0.0.1:1", &config, &message).await;
    let error = error.unwrap_err();
    assert!(
        !error.contains("SECRET") && !error.contains("bot"),
        "{error}"
    );
}

#[tokio::test]
async fn a_saved_token_stays_with_its_server() {
    let dir = tempfile::tempdir().unwrap();
    let n = notifier(dir.path(), "").await;
    let key_after = async |set: Input| {
        save(&n, set).await.unwrap();
        settings::load(&n.0.db, &n.0.secrets)
            .await
            .unwrap()
            .unwrap()
            .key
    };
    let mut first = input("ntfy", "https://ntfy.example/one".into());
    first.key = Some("TOKEN".into());
    assert_eq!(key_after(first).await, "TOKEN");
    let other_topic = input("ntfy", "https://ntfy.example/two".into());
    assert_eq!(key_after(other_topic).await, "TOKEN");
    let other_server = input("ntfy", "https://evil.example/two".into());
    assert_eq!(key_after(other_server.clone()).await, "");
    // A bot's token is not for ntfy, even with the same address.
    let mut bot = input("telegram", other_server.address.clone());
    (bot.chat, bot.key) = ("42".into(), Some("1:SECRET".into()));
    assert_eq!(key_after(bot).await, "1:SECRET");
    assert_eq!(key_after(other_server).await, "");
}

#[tokio::test]
async fn wrong_settings_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let n = notifier(dir.path(), "").await;
    for address in [
        "",
        "ntfy.sh/topic",
        "https://ntfy.sh/",
        "file:///etc/passwd",
        "https://user:password@ntfy.sh/topic",
    ] {
        let error = save(&n, input("ntfy", address.into())).await.unwrap_err();
        assert_eq!(error, "server_notify_address", "{address}");
    }
    let mut link = input("ntfy", "https://ntfy.sh/t".into());
    link.link = "javascript:alert(1)".into();
    assert_eq!(save(&n, link).await.unwrap_err(), "server_notify_link");
    let mut none = input("ntfy", "https://ntfy.sh/t".into());
    none.kinds.clear();
    assert_eq!(save(&n, none).await.unwrap_err(), "server_notify_kinds");
    save(&n, input("carrier-pigeon", String::new()))
        .await
        .unwrap_err();
    save(&n, input("", String::new())).await.expect("off");
}

#[tokio::test]
async fn the_engine_tells_its_events() {
    let dir = tempfile::tempdir().unwrap();
    let (service, base) = Service::start().await;
    let plugins = crate::plugins::PluginManager::new(vec![], None);
    let e = crate::engine::engine_tests::engine_with(dir.path(), plugins).await;
    let set = input("ntfy", format!("{base}/t"));
    save(&e.notifier, set).await.unwrap();
    e.script_event(payload(Event::ExtractFailed, "Paket"));
    let sent = service.wait().await;
    assert_eq!(sent[0].2["title"], "Haul: Fehlgeschlagen");
    e.shutdown().await;
}

#[tokio::test]
async fn a_message_led_elsewhere_is_not_sent() {
    let dir = tempfile::tempdir().unwrap();
    let (service, base) = Service::start().await;
    let db = db::connect(&dir.path().join("haul.db")).await.unwrap();
    let n = Notifier::new(db, SecretBox::new("s3cret"));
    save(&n, input("ntfy", format!("{base}/moved/t")))
        .await
        .unwrap();
    n.event(&payload(Event::CaptchaWaiting, "a.bin"));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let error = n.0.error.lock().unwrap().clone().unwrap().1;
    assert!(error.contains("HTTP 302"), "{error}");
    let paths: Vec<_> = service.take().into_iter().map(|sent| sent.0).collect();
    assert_eq!(paths, ["/moved/", "/moved/"], "tried twice, not followed");

    // It was not told, so the next one does not wait long.
    tokio::time::sleep(CAPTCHA_RETRY).await;
    save(&n, input("ntfy", format!("{base}/t"))).await.unwrap();
    n.event(&payload(Event::CaptchaWaiting, "b.bin"));
    assert_eq!(service.wait().await.len(), 1);
}

#[tokio::test]
async fn a_stop_sends_what_waits() {
    let dir = tempfile::tempdir().unwrap();
    let (service, base) = Service::start().await;
    let plugins = crate::plugins::PluginManager::new(vec![], None);
    let e = crate::engine::engine_tests::engine_with(dir.path(), plugins).await;
    let set = input("ntfy", format!("{base}/t"));
    save(&e.notifier, set).await.unwrap();
    e.script_event(payload(Event::PackageFinished, "Paket"));
    e.shutdown().await;
    assert_eq!(service.take().len(), 1);
}

#[test]
fn a_line_is_short_and_has_no_link() {
    let error =
        "a.bin: Network error (https://u:pw@cdn.example:8443/f?token=PRIVATE): refused\nmore";
    assert_eq!(
        short(error),
        "a.bin: Network error (https://cdn.example:8443/… refused"
    );
    assert_eq!(short("http://h.example?t=1 x"), "http://h.example/… x");
    assert_eq!(short("a  b://"), "a  b://");
    assert_eq!(
        short("https://h.example/my file?token=1 h.example/f?t=1 why? a?b"),
        "https://h.example/… file?… h.example/f?… why? a?b"
    );
    let lines = ["验".repeat(5000), "ü".repeat(200)];
    assert_eq!(short(&lines[0]).chars().count(), LINE_LENGTH + 1);
    assert_eq!(short(&lines[1]), lines[1]);
    let many = vec![lines[0].as_str(); 9];
    assert!(Message::new(Kind::Failed, &many, "de").text.len() < 4096);
}

/// Each of them would be tried twice before the package is told.
#[tokio::test]
async fn captchas_that_cannot_be_told_do_not_hold_up_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let (service, base) = Service::start().await;
    let n = notifier(dir.path(), "").await;
    let set = input("ntfy", format!("{base}/broken/t"));
    save(&n, set).await.unwrap();
    for i in 0..8 {
        n.event(&payload(Event::CaptchaWaiting, &format!("{i}.bin")));
    }
    n.event(&payload(Event::PackageFinished, "Paket"));
    n.flush().await;
    let told = |sent: &Sent| sent.2["message"] == "Paket";
    assert!(service.take().iter().any(told));
}
