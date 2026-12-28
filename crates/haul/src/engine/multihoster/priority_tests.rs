//! Several multihosters for one hoster: the user's order decides who is asked first.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::Request;
use serde_json::Value;
use tower::ServiceExt;

use crate::api::App;
use crate::captcha::Captchas;
use crate::db::{self, status};
use crate::engine::multihoster_tests::{add_account, download, file_server, setup};
use crate::engine::Engine;

/// Each `resolve` names the account in `?via=`; the account `broken` fails.
async fn engine(dir: &std::path::Path, base: &str) -> Arc<Engine> {
    let multi = format!(
        r#"const user = ctx.account.get().user;
        if (user === "broken") throw new Error("no quota");
        return {{ url: "{base}/file.bin?via=" + user }};"#
    );
    setup(dir, base, "", &multi).await
}

async fn traffic(e: &Engine, id: i64, bytes: i64) {
    sqlx::query("UPDATE accounts SET traffic_left = ? WHERE id = ?")
        .bind(bytes)
        .bind(id)
        .execute(&e.db)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_users_order_beats_the_traffic_left() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let base = file_server(seen.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), &base).await;
    let small = add_account(&e, "mh", "small").await;
    let big = add_account(&e, "mh", "big").await;
    traffic(&e, small, 1).await;
    traffic(&e, big, 100).await;

    // Not ordered yet: the most traffic first.
    download(&e, "https://other.test/1", status::FINISHED).await;
    db::set_account_priority(&e.db, &[small, big])
        .await
        .unwrap();
    download(&e, "https://other.test/2", status::FINISHED).await;
    // An account added later has no place: it comes after the ordered ones.
    let new = add_account(&e, "mh", "new").await;
    traffic(&e, new, 1000).await;
    download(&e, "https://other.test/3", status::FINISHED).await;
    // The first one fails: the next one in the order takes the link.
    let broken = add_account(&e, "mh", "broken").await;
    db::set_account_priority(&e.db, &[broken, big, small, new])
        .await
        .unwrap();
    download(&e, "https://other.test/4", status::FINISHED).await;

    assert_eq!(*seen.lock().unwrap(), ["big", "small", "small", "big"]);
    e.shutdown().await;
}

/// One request to the API by somebody who is logged in.
async fn call(app: &Arc<App>, method: &str, uri: &str, body: &str) -> (u16, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("cookie", "haul_session=person")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let router = crate::api::router(app.clone());
    let answer = router.oneshot(request).await.unwrap();
    let status = answer.status().as_u16();
    let bytes = axum::body::to_bytes(answer.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

/// The list keeps its order; the rank says who is asked first.
#[tokio::test(flavor = "multi_thread")]
async fn the_api_saves_the_order_and_ranks_the_multihosters() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), "http://127.0.0.1:1").await;
    let first = add_account(&e, "mh", "first").await;
    add_account(&e, "h", "premium").await;
    let second = add_account(&e, "mh", "second").await;
    sqlx::query("INSERT INTO sessions(token_hash, expires_at) VALUES(?, ?)")
        .bind(crate::crypto::sha256_hex("person"))
        .bind(crate::util::now_ms() + 86_400_000)
        .execute(&e.db)
        .await
        .unwrap();
    let app = Arc::new(App {
        engine: e.clone(),
        captchas: Arc::new(Captchas::new(e.events.clone())),
        login_limiter: Default::default(),
        setup_code: Default::default(),
        pairing: Default::default(),
    });

    let order = format!(r#"{{"ids":[{second},{first}]}}"#);
    let (status, _) = call(&app, "PUT", "/accounts/order", &order).await;
    assert_eq!(status, 204);
    let (status, list) = call(&app, "GET", "/accounts", "").await;
    assert_eq!(status, 200);
    let ranks: Vec<_> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["user"].as_str().unwrap(), a["multihosterRank"].as_u64()))
        .collect();
    assert_eq!(
        ranks,
        [("premium", None), ("first", Some(1)), ("second", Some(0))]
    );
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_left_out_of_a_new_order_loses_its_place() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), "http://127.0.0.1:1").await;
    let first = add_account(&e, "mh", "first").await;
    let second = add_account(&e, "mh", "second").await;
    db::set_account_priority(&e.db, &[first, second])
        .await
        .unwrap();
    db::set_account_priority(&e.db, &[second]).await.unwrap();
    let places: Vec<Option<i64>> = sqlx::query_scalar("SELECT priority FROM accounts ORDER BY id")
        .fetch_all(&e.db)
        .await
        .unwrap();
    assert_eq!(places, [None, Some(1)]);
    e.shutdown().await;
}
