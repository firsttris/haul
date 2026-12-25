//! Start and stop of the whole server.

use std::time::{Duration, Instant};

use futures::StreamExt;
use sqlx::Connection;
use tokio::net::TcpListener;

use crate::config::{Config, Defaults};
use crate::db::{self, Settings};

/// Haul on its own port with a page open on the live events and one package added, then stopped.
/// Answers how long the stop took.
async fn run_and_stop(dir: &std::path::Path) -> Duration {
    let mut cfg = Config::from_env_with(Defaults {
        config_dir: dir.join("config"),
        tmp_dir: dir.join("tmp"),
        done_dir: dir.join("done"),
        listen: "127.0.0.1:0".parse().unwrap(),
        app_secret: Some("test".into()),
    })
    .unwrap();
    cfg.config_dir = dir.join("config");
    cfg.cnl_listen = None;
    cfg.initial_user = None;
    cfg.ytdlp_release = None;
    std::fs::create_dir_all(&cfg.config_dir).unwrap();
    let db = db::connect(&cfg.db_path()).await.unwrap();
    let quiet = Settings {
        check_version: false,
        ..Settings::default()
    };
    quiet.save(&db).await.unwrap();
    db::set_setting(
        &db,
        "auth.api_token",
        &crate::crypto::sha256_hex("extension"),
    )
    .await
    .unwrap();
    db.close().await;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = format!("http://{}/api", listener.local_addr().unwrap());
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(crate::serve_until(cfg, listener, async {
        let _ = stopped.await;
    }));
    let http = reqwest::Client::new();
    let page = http.get(format!("{api}/events")).bearer_auth("extension");
    let mut events = page.send().await.unwrap().bytes_stream();
    events.next().await.unwrap().unwrap();
    let links = serde_json::json!({ "links": "http://127.0.0.1:1/a.bin" });
    let add = http.post(format!("{api}/links")).bearer_auth("extension");
    let added = add.json(&links).send().await.unwrap();
    assert!(added.status().is_success(), "{added:?}");

    let start = Instant::now();
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    start.elapsed()
}

/// It would use up the 3 seconds for the other requests at every stop, and Docker kills after 10.
#[tokio::test(flavor = "multi_thread")]
async fn an_open_page_does_not_hold_up_the_stop() {
    let dir = tempfile::tempdir().unwrap();
    let took = run_and_stop(dir.path()).await;
    assert!(took < Duration::from_millis(2500), "{took:?}");
}

/// Somebody who copies only `haul.db` gets everything.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_leaves_nothing_in_the_write_ahead_log() {
    let dir = tempfile::tempdir().unwrap();
    run_and_stop(dir.path()).await;
    let copy = dir.path().join("copy.db");
    std::fs::copy(dir.path().join("config/haul.db"), &copy).unwrap();
    let url = format!("sqlite://{}", copy.display());
    let mut db = sqlx::SqliteConnection::connect(&url).await.unwrap();
    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM packages")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(stored, 1);
}
