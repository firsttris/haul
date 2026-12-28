//! What a program says about its package: `source`, `category` and `externalId`.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

use super::engine_tests::engine_with;
use crate::db;
use crate::plugins::PluginManager;

#[tokio::test]
async fn a_program_labels_its_packages() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    db::set_setting(&e.db, "auth.api_token", &crate::crypto::sha256_hex("t"))
        .await
        .unwrap();
    let router = crate::api::router(Arc::new(crate::api::App {
        engine: e.clone(),
        captchas: Arc::new(crate::captcha::Captchas::new(e.events.clone())),
        login_limiter: Default::default(),
        setup_code: Default::default(),
        pairing: Default::default(),
    }));
    let call = |method: &'static str, path: &'static str, body: Value| {
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::AUTHORIZATION, "Bearer t")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let router = router.clone();
        async move {
            let res = router.oneshot(req).await.unwrap();
            let status = res.status();
            let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap();
            (status, serde_json::from_slice::<Value>(&bytes).unwrap())
        }
    };
    let link = "http://127.0.0.1:9/a.bin";

    for body in [
        json!({ "links": link, "source": "quasarr", "category": " movies ", "externalId": "Quasarr_movies_1" }),
        // The same id again: a program's id is its own business.
        json!({ "links": link, "source": "quasarr", "category": "", "externalId": "Quasarr_movies_1" }),
        json!({ "links": link }),
    ] {
        assert_eq!(call("POST", "/links", body).await.0, StatusCode::OK);
    }
    for (field, value) in [
        ("category", "x".repeat(65)),
        ("externalId", "x".repeat(201)),
        ("category", "a\nb".into()),
    ] {
        let mut body = json!({ "links": link });
        body[field] = json!(value);
        assert_eq!(
            call("POST", "/links", body).await.0,
            StatusCode::BAD_REQUEST
        );
    }

    let (_, list) = call("GET", "/packages?view=collector", Value::Null).await;
    let labels: Vec<Value> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|p| json!([p["source"], p["category"], p["externalId"]]))
        .collect();
    assert_eq!(
        labels,
        [
            json!(["quasarr", "movies", "Quasarr_movies_1"]),
            json!(["quasarr", null, "Quasarr_movies_1"]),
            json!(["manual", null, null]),
        ]
    );
    e.shutdown().await;
}
