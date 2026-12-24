//! The solver against a mock service, in the shapes of each service's documented answers.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use super::*;
use crate::captcha::{Asker, CaptchaRequest, Captchas};

pub(super) type Reply = Arc<dyn Fn(&str, &Value, usize) -> Value + Send + Sync>;

/// A service that answers with `reply(path, body, n-th call to that path)`; returns its base
/// and the requests it got.
pub(super) async fn service(reply: Reply) -> (String, Arc<Mutex<Vec<(String, Value)>>>) {
    let seen: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let log = seen.clone();
    let app = axum::Router::new().fallback(axum::routing::post(
        move |uri: axum::http::Uri, axum::Json(body): axum::Json<Value>| {
            let (log, reply) = (log.clone(), reply.clone());
            async move {
                let path = uri.path().to_string();
                let n = {
                    let mut log = log.lock().unwrap();
                    log.push((path.clone(), body.clone()));
                    log.iter().filter(|(p, _)| *p == path).count()
                };
                axum::Json(reply(&path, &body, n))
            }
        },
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, seen)
}

pub(super) fn calls(seen: &Arc<Mutex<Vec<(String, Value)>>>, path: &str) -> Vec<Value> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|(p, _)| p == path)
        .map(|(_, b)| b.clone())
        .collect()
}

pub(super) fn captchas(provider: &str, base: &str, kinds: &[&str]) -> Arc<Captchas> {
    let events = crate::events::Events::new();
    let solver = Solver::with_timing(
        events.clone(),
        Duration::from_millis(20),
        Duration::from_millis(500),
    );
    solver.configure(Some(Config {
        preset: presets::preset(provider).unwrap(),
        base: base.to_string(),
        key: "KEY".into(),
        kinds: kinds.iter().map(|k| k.to_string()).collect(),
    }));
    Arc::new(Captchas::with_solver(events, Arc::new(solver)))
}

pub(super) fn asker(c: &Arc<Captchas>, link: &str) -> Asker {
    Asker {
        captchas: c.clone(),
        plugin_id: "dfiles".into(),
        plugin_name: "DepositFiles".into(),
        link: Some(link.into()),
        name: None,
        password: None,
        holds: Default::default(),
    }
}

pub(super) fn turnstile() -> CaptchaRequest {
    serde_json::from_value(json!({
        "kind": "turnstile", "siteKey": "0x4AAA", "pageUrl": "https://depositfiles.com/files/abc",
    }))
    .unwrap()
}

pub(super) fn image() -> CaptchaRequest {
    let mut r: CaptchaRequest = serde_json::from_value(json!({
        "kind": "image", "pageUrl": "https://k2s.cc/file/abc",
    }))
    .unwrap();
    r.image = Some("data:image/png;base64,iVBORw0KGgo=".into());
    r
}

/// Answers the question the person gets with `answer`, once it is there.
pub(super) async fn person_answers(c: &Arc<Captchas>, answer: &str) {
    loop {
        if let Some(v) = c.list().into_iter().find(|v| !v.solver) {
            assert!(c.solve(&v.id, &v.secret, answer));
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// 2Captcha: a numeric taskId, "processing" first, the token and the User-Agent to use.
#[tokio::test]
async fn turnstile_with_a_numeric_task_id() {
    let (base, seen) = service(Arc::new(|path, _, n| match (path, n) {
        ("/createTask", _) => json!({ "errorId": 0, "taskId": 74455221488u64 }),
        ("/getTaskResult", 1) => json!({ "errorId": 0, "status": "processing" }),
        _ => json!({ "errorId": 0, "status": "ready",
            "solution": { "token": "0.TOKEN", "userAgent": "Mozilla/5.0 Solver" } }),
    }))
    .await;
    let c = captchas("2captcha", &base, &["turnstile"]);
    let watch = tokio::spawn({
        let c = c.clone();
        async move {
            // While the service works, the UI sees it, without a secret to answer with.
            loop {
                if let Some(v) = c.list().pop() {
                    return (v.solver, v.secret);
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }
    });
    let answer = c
        .request_answer(
            &asker(&c, "https://depositfiles.com/files/abc"),
            turnstile(),
        )
        .await;
    assert_eq!(
        answer,
        Ok(crate::captcha::Answer {
            token: "0.TOKEN".into(),
            user_agent: Some("Mozilla/5.0 Solver".into()),
        })
    );
    assert_eq!(watch.await.unwrap(), (true, String::new()));
    assert!(c.list().is_empty());
    let created = calls(&seen, "/createTask");
    assert_eq!(
        created[0],
        json!({ "clientKey": "KEY", "task": { "type": "TurnstileTaskProxyless",
            "websiteURL": "https://depositfiles.com/files/abc", "websiteKey": "0x4AAA" } })
    );
    let polled = calls(&seen, "/getTaskResult");
    assert_eq!(polled.len(), 2);
    assert_eq!(
        polled[0],
        json!({ "clientKey": "KEY", "taskId": 74455221488u64 })
    );
    assert_eq!(c.solver.state().solved, 1);
}

/// CapSolver answers an image task right in createTask, with a UUID taskId.
#[tokio::test]
async fn capsolver_answers_images_at_once() {
    let (base, seen) = service(Arc::new(|_, _, _| {
        json!({ "errorId": 0, "errorCode": "", "errorDescription": "", "status": "ready",
            "solution": { "text": "44795sds" }, "taskId": "2376919c-1863-11ec-a012-94e6f7355a0b" })
    }))
    .await;
    let c = captchas("capsolver", &base, &["image"]);
    let token = c
        .request(&asker(&c, "https://k2s.cc/file/abc"), image())
        .await;
    assert_eq!(token, Ok("44795sds".into()));
    assert!(calls(&seen, "/getTaskResult").is_empty());
    let task = &calls(&seen, "/createTask")[0]["task"];
    assert_eq!(
        (task["type"].as_str(), task["body"].as_str()),
        (Some("ImageToTextTask"), Some("iVBORw0KGgo="))
    );
}

/// Another service: a UUID taskId to poll with, the hCaptcha answer in gRecaptchaResponse.
#[tokio::test]
async fn hcaptcha_with_a_string_task_id() {
    let (base, seen) = service(Arc::new(|path, _, _| match path {
        "/createTask" => json!({ "errorId": 0, "taskId": "uuid-1" }),
        _ => json!({ "errorId": 0, "status": "ready", "solution": { "gRecaptchaResponse": "P1_TOKEN" } }),
    }))
    .await;
    let c = captchas("custom", &base, &["hcaptcha"]);
    let req = CaptchaRequest {
        kind: "hcaptcha".into(),
        ..turnstile()
    };
    assert_eq!(
        c.request(&asker(&c, "https://x.y/z"), req).await,
        Ok("P1_TOKEN".into())
    );
    assert_eq!(calls(&seen, "/getTaskResult")[0]["taskId"], "uuid-1");
}

/// Kinds not chosen, and grids, never reach the service.
#[tokio::test]
async fn only_the_chosen_kinds_go_to_the_service() {
    let (base, seen) = service(Arc::new(|_, _, _| json!({ "errorId": 0, "taskId": 1 }))).await;
    let c = captchas("2captcha", &base, &["image"]);
    let wait = tokio::spawn({
        let c = c.clone();
        async move { c.request(&asker(&c, "https://a/1"), turnstile()).await }
    });
    person_answers(&c, "BY HAND").await;
    assert_eq!(wait.await.unwrap(), Ok("BY HAND".into()));
    assert!(seen.lock().unwrap().is_empty());
}

/// The scripts hear of a captcha only when it is the person's turn.
#[tokio::test]
async fn a_captcha_the_service_answers_does_not_wait_for_the_person() {
    let (base, _) = service(Arc::new(|_, body, _| {
        if body["task"]["websiteKey"] == "HARD" {
            return json!({ "errorId": 1, "errorCode": "ERROR_CAPTCHA_UNSOLVABLE" });
        }
        json!({ "errorId": 0, "status": "ready", "taskId": 1, "solution": { "token": "AUTO" } })
    }))
    .await;
    let c = captchas("2captcha", &base, &["turnstile"]);
    let told = Arc::new(Mutex::new(Vec::new()));
    c.on_waiting({
        let told = told.clone();
        move |w| told.lock().unwrap().push(w.kind)
    });
    assert_eq!(
        c.request(&asker(&c, "https://a/1"), turnstile()).await,
        Ok("AUTO".into())
    );
    assert!(told.lock().unwrap().is_empty());

    let wait = tokio::spawn({
        let c = c.clone();
        let hard = CaptchaRequest {
            site_key: "HARD".into(),
            ..turnstile()
        };
        async move { c.request(&asker(&c, "https://a/2"), hard).await }
    });
    person_answers(&c, "BY HAND").await;
    assert_eq!(wait.await.unwrap(), Ok("BY HAND".into()));
    assert_eq!(*told.lock().unwrap(), ["turnstile"]);
}

/// The balance, and a wrong key reported by getBalance.
#[tokio::test]
async fn balance_and_a_wrong_key() {
    let (base, _) = service(Arc::new(|_, body, _| {
        if body["clientKey"] == "KEY" {
            json!({ "errorId": 0, "balance": 0.93958 })
        } else {
            json!({ "errorId": 1, "errorCode": "ERROR_KEY_DOES_NOT_EXIST" })
        }
    }))
    .await;
    let c = captchas("2captcha", &base, &["image"]);
    assert_eq!(c.solver.balance().await, Ok(Some(0.93958)));
    let mut config = c.solver.config().unwrap();
    config.key = "OTHER".into();
    c.solver.configure(Some(config));
    assert_eq!(
        c.solver.balance().await,
        Err("ERROR_KEY_DOES_NOT_EXIST".into())
    );
    c.solver.configure(None);
    assert_eq!(c.solver.state().status, "off");
}

/// In a plugin call: the token goes to the plugin, and the session's later requests to that
/// site carry the User-Agent the service solved with.
#[tokio::test]
async fn plugin_requests_take_the_solvers_user_agent() {
    use axum::http::{header, HeaderMap};
    let (base, _) = service(Arc::new(|path, _, _| match path {
        "/createTask" => json!({ "errorId": 0, "taskId": 1 }),
        _ => json!({ "errorId": 0, "status": "ready",
            "solution": { "token": "T", "userAgent": "Mozilla/5.0 Solver" } }),
    }))
    .await;
    let site = axum::Router::new().route(
        "/go",
        axum::routing::get(|h: HeaderMap| async move {
            h.get(header::USER_AGENT)
                .map(|v| v.to_str().unwrap().to_string())
                .unwrap_or_default()
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site_base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, site).await.unwrap() });
    let c = captchas("2captcha", &base, &["turnstile"]);
    let clients = crate::plugins::host::HttpClients {
        follow: reqwest::Client::new(),
        no_follow: reqwest::Client::new(),
        jar: None,
        agents: Default::default(),
        proxy: None,
    };
    let code = r#"
        var __plugin = { default: { id: "d", version: 1, matches: [],
            async resolve(base, ctx) {
                const before = await ctx.http.get(base + "/go", { headers: { "User-Agent": "PluginUA" } });
                const token = await ctx.captcha.solve({ kind: "turnstile", siteKey: "0x4", pageUrl: base + "/file" });
                const after = await ctx.http.get(base + "/go", { headers: { "User-Agent": "PluginUA" } });
                return { url: [before.body, token, after.body].join("|") };
            },
        }};
    "#;
    let v = crate::plugins::host::invoke_with(
        "d",
        code,
        "resolve",
        json!([site_base]),
        json!({}),
        clients.clone(),
        Some(asker(&c, &site_base)),
    )
    .await
    .unwrap();
    assert_eq!(v["url"], "PluginUA|T|Mozilla/5.0 Solver");
    assert_eq!(
        clients.agents.for_url(&format!("{site_base}/x")).as_deref(),
        Some("Mozilla/5.0 Solver")
    );
}
