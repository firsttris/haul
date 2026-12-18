//! The cost brake and the circuit breaker against a mock service.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::tests::{asker, calls, captchas, image, person_answers, service, turnstile};
use super::{tries_key, MAX_TRIES};

/// No money: the solver pauses and says why; captchas go straight to the person, without
/// asking the service, until the settings change.
#[tokio::test]
async fn zero_balance_pauses_the_solver() {
    let (base, seen) = service(Arc::new(|_, _, _| {
        json!({ "errorId": 10, "errorCode": "ERROR_ZERO_BALANCE", "errorDescription": "You don't have funds on your account" })
    }))
    .await;
    let c = captchas("anticaptcha", &base, &["turnstile"]);
    for _ in 0..2 {
        let wait = tokio::spawn({
            let c = c.clone();
            async move {
                c.request(
                    &asker(&c, "https://depositfiles.com/files/abc"),
                    turnstile(),
                )
                .await
            }
        });
        person_answers(&c, "BY HAND").await;
        assert_eq!(wait.await.unwrap(), Ok("BY HAND".into()));
    }
    assert_eq!(calls(&seen, "/createTask").len(), 1);
    let state = c.solver.state();
    assert_eq!(state.status, "paused");
    assert!(state.reason.unwrap().starts_with("ERROR_ZERO_BALANCE"));
    assert!(state.paused_until.is_some());
    c.solver.configure(c.solver.config());
    assert_eq!(c.solver.state().status, "ready");
}

/// A service that does not answer pauses the solver too.
#[tokio::test]
async fn unreachable_service_pauses_the_solver() {
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    let c = captchas("custom", &format!("http://{closed}"), &["turnstile"]);
    let wait = tokio::spawn({
        let c = c.clone();
        async move {
            c.request(
                &asker(&c, "https://depositfiles.com/files/abc"),
                turnstile(),
            )
            .await
        }
    });
    person_answers(&c, "BY HAND").await;
    assert_eq!(wait.await.unwrap(), Ok("BY HAND".into()));
    let state = c.solver.state();
    assert_eq!(state.status, "paused");
    assert!(state.reason.unwrap().contains("not reachable"));
    c.solver.resume();
    assert_eq!(c.solver.state().status, "ready");
}

/// One unsolvable captcha, or one that takes too long, goes to the person without pausing.
#[tokio::test]
async fn unsolvable_and_too_slow_fall_back_to_the_person() {
    let (base, _) = service(Arc::new(|path, _, n| match (path, n) {
        ("/createTask", 1) => json!({ "errorId": 12, "errorCode": "ERROR_CAPTCHA_UNSOLVABLE" }),
        ("/createTask", _) => json!({ "errorId": 0, "taskId": 7 }),
        _ => json!({ "errorId": 0, "status": "processing" }),
    }))
    .await;
    let c = captchas("2captcha", &base, &["turnstile"]);
    for link in ["https://a/1", "https://a/2"] {
        let wait = tokio::spawn({
            let c = c.clone();
            async move { c.request(&asker(&c, link), turnstile()).await }
        });
        person_answers(&c, "BY HAND").await;
        assert_eq!(wait.await.unwrap(), Ok("BY HAND".into()));
    }
    let state = c.solver.state();
    assert_eq!((state.status, state.failed), ("ready", 2));
    assert!(state.last_error.unwrap().starts_with("no answer within"));
}

/// Cost brake: after two answers for the same link the person is asked; a successful call
/// starts again. A second image captcha for a link reports the first answer as wrong.
#[tokio::test]
async fn cost_brake_after_two_answers() {
    let (base, seen) = service(Arc::new(|path, _, n| match path {
        "/createTask" => json!({ "errorId": 0, "taskId": 100 + n }),
        "/reportIncorrect" => json!({ "errorId": 0, "status": "success" }),
        _ => json!({ "errorId": 0, "status": "ready", "solution": { "text": "wrong" } }),
    }))
    .await;
    let c = captchas("2captcha", &base, &["image"]);
    let link = "https://k2s.cc/file/abc";
    for _ in 0..MAX_TRIES {
        assert_eq!(
            c.request(&asker(&c, link), image()).await,
            Ok("wrong".into())
        );
    }
    let wait = tokio::spawn({
        let c = c.clone();
        async move { c.request(&asker(&c, link), image()).await }
    });
    person_answers(&c, "right").await;
    assert_eq!(wait.await.unwrap(), Ok("right".into()));
    assert_eq!(calls(&seen, "/createTask").len(), 2);
    // Another link has its own count.
    assert_eq!(
        c.request(&asker(&c, "https://k2s.cc/file/other"), image())
            .await,
        Ok("wrong".into())
    );
    c.solver.succeeded(&tries_key("dfiles", Some(link)));
    assert_eq!(
        c.request(&asker(&c, link), image()).await,
        Ok("wrong".into())
    );
    while calls(&seen, "/reportIncorrect").is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        calls(&seen, "/reportIncorrect")[0],
        json!({ "clientKey": "KEY", "taskId": 101 })
    );
}

/// The cost brake hands the third image to the person: the second answer was wrong as well,
/// so it is reported too, not only the first.
#[tokio::test]
async fn every_wrong_image_answer_is_reported() {
    let (base, seen) = service(Arc::new(|path, _, n| match path {
        "/createTask" => json!({ "errorId": 0, "taskId": 100 + n }),
        "/reportIncorrect" => json!({ "errorId": 0, "status": "success" }),
        _ => json!({ "errorId": 0, "status": "ready", "solution": { "text": "wrong" } }),
    }))
    .await;
    let c = captchas("2captcha", &base, &["image"]);
    let link = "https://k2s.cc/file/abc";
    for _ in 0..MAX_TRIES {
        assert_eq!(
            c.request(&asker(&c, link), image()).await,
            Ok("wrong".into())
        );
    }
    let wait = tokio::spawn({
        let c = c.clone();
        async move { c.request(&asker(&c, link), image()).await }
    });
    person_answers(&c, "right").await;
    assert_eq!(wait.await.unwrap(), Ok("right".into()));
    for _ in 0..100 {
        if calls(&seen, "/reportIncorrect").len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        calls(&seen, "/reportIncorrect"),
        [
            json!({ "clientKey": "KEY", "taskId": 101 }),
            json!({ "clientKey": "KEY", "taskId": 102 })
        ]
    );
}
