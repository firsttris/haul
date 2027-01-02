//! `hoster.limit` script event: waits until nothing of the hoster can load any more, and fires
//! once per limit with `hoster` and the hoster's message.

use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::routing::get;
use futures::StreamExt;
use tokio::sync::{watch, Notify};

use crate::db::{self, status};
use crate::engine::engine_tests::{engine_with, wait_for};
use crate::engine::script_tests::{appears, choose, script, settle, RECORD};
use crate::engine::AddLinks;
use crate::plugins::PluginManager;
use crate::util::now_ms;

fn load_plugin(dir: &std::path::Path, code: &str) -> PluginManager {
    let plugin_dir = dir.join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(plugin_dir.join("limit.js"), code).unwrap();
    PluginManager::new(vec![(plugin_dir, true)], None)
}

async fn gated_server(started: Arc<Notify>, go: watch::Receiver<bool>) -> String {
    let app = axum::Router::new().route(
        "/slow.bin",
        get(move || {
            let started = started.clone();
            let mut go = go.clone();
            async move {
                let first = Bytes::from(vec![b'a'; 1024]);
                let second = Bytes::from(vec![b'b'; 1024]);
                started.notify_one();
                let later = async move {
                    let _ = go.wait_for(|ready| *ready).await;
                    Ok::<_, std::io::Error>(second)
                };
                let body = futures::stream::iter([Ok(first)]).chain(futures::stream::once(later));
                Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_LENGTH, 2048)
                    .body(Body::from_stream(body))
                    .unwrap()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hoster_limit_reaches_the_script_after_the_other_file_finishes() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let started = Arc::new(Notify::new());
    let (go, wait) = watch::channel(false);
    let base = gated_server(started.clone(), wait).await;

    let dir = tempfile::tempdir().unwrap();
    let code = format!(
        r#"var __plugin = {{ default: {{ id: "limit", version: 1, matches: [/https?:\/\/limit\.test\//],
            async resolve(link) {{
                if (link.endsWith("/slow")) {{
                    return {{ url: "{base}/slow.bin", name: "slow.bin", maxConnections: 1 }};
                }}
                const e = new Error("daily limit reached");
                e.haulKind = "temporary";
                e.haulWait = 600;
                e.haulScope = "hoster";
                throw e;
            }},
        }}}};"#
    );
    let plugins = load_plugin(dir.path(), &code);
    plugins.reload().await;
    assert!(plugins.errors().is_empty(), "{:?}", plugins.errors());

    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "record.sh", RECORD);

    let e = engine_with(dir.path(), plugins).await;
    let mut s = e.settings();
    s.max_parallel = 2;
    s.connections_per_file = 1;
    e.update_settings(s).await.unwrap();
    choose(&e, "record.sh", true, "hoster.limit").await;

    let pkg = e
        .add_links(AddLinks {
            links: "https://limit.test/f/slow https://limit.test/f/limited".into(),
            package_name: Some("Limited".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let ids = e.package_ids(pkg).await.unwrap();
    let (slow_id, limited_id) = (ids[0], ids[1]);

    // Wait until the slow file is actively transferring and the limited worker has ended.
    started.notified().await;
    for _ in 0..200 {
        let d = db::get_download(&e.db, limited_id).await.unwrap().unwrap();
        if d.retry_at.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        db::get_download(&e.db, limited_id)
            .await
            .unwrap()
            .unwrap()
            .retry_at
            .is_some(),
        "limited download did not enter wait"
    );

    // The slow file is still loading, so the event must not fire yet.
    settle().await;
    assert!(!out.join("hoster.limit.done").exists());

    // Now let the slow file finish normally; the worker end must emit hoster.limit.
    let _ = go.send(true);
    wait_for(&e, slow_id, status::FINISHED).await;
    appears(out.join("hoster.limit.done")).await;

    let json: serde_json::Value =
        serde_json::from_str(&appears(out.join("hoster.limit.json")).await).unwrap();
    assert_eq!(json["event"], "hoster.limit");
    assert_eq!(json["package"]["name"], "Limited");
    assert_eq!(json["hoster"], "limit");
    assert_eq!(json["error"], "daily limit reached");
    assert!(json.get("file").is_none());
    assert!(json.get("message").is_none());

    let env = appears(out.join("hoster.limit.env")).await;
    for line in [
        "HAUL_EVENT=hoster.limit",
        "HAUL_HOSTER=limit",
        "HAUL_ERROR=daily limit reached",
        "HAUL_PACKAGE_NAME=Limited",
    ] {
        assert!(env.lines().any(|l| l == line), "{line} missing in\n{env}");
    }

    settle().await;
    assert_eq!(e.scripts.runs("record.sh").await.unwrap().len(), 1);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hoster_limit_is_told_once_per_limit() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let code = r#"var __plugin = { default: { id: "limit", version: 1, matches: [/https?:\/\/limit\.test\//],
        async resolve() {
            const e = new Error("daily limit reached");
            e.haulKind = "temporary";
            e.haulWait = 600;
            e.haulScope = "hoster";
            throw e;
        },
    }};"#;
    let plugins = load_plugin(dir.path(), code);
    plugins.reload().await;
    assert!(plugins.errors().is_empty(), "{:?}", plugins.errors());

    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "record.sh", RECORD);

    let e = engine_with(dir.path(), plugins).await;
    let mut s = e.settings();
    s.max_parallel = 2;
    e.update_settings(s).await.unwrap();
    choose(&e, "record.sh", true, "hoster.limit").await;

    e.add_links(AddLinks {
        links: "https://limit.test/f/1 https://limit.test/f/2".into(),
        package_name: Some("Limited".into()),
        start: true,
        ..Default::default()
    })
    .await
    .unwrap();

    appears(out.join("hoster.limit.done")).await;
    settle().await;
    assert_eq!(e.scripts.runs("record.sh").await.unwrap().len(), 1);

    // Once the limit expires, a new limit must notify again.
    e.set_hoster_wait("limit", now_ms() - 1, "");
    sqlx::query("UPDATE downloads SET retry_at = NULL")
        .execute(&e.db)
        .await
        .unwrap();
    e.wake();
    for _ in 0..200 {
        if e.scripts.runs("record.sh").await.unwrap().len() == 2 {
            e.shutdown().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("second hoster limit did not notify the script");
}
