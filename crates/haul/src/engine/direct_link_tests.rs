//! Links without a plugin: Haul names itself instead of posing as a browser, and waits for a
//! server that is busy with another of its downloads.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::Path;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use futures::StreamExt;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

use super::engine_tests::{engine_with, wait_for};
use super::{AddLinks, Engine};
use crate::db::{self, status};
use crate::plugins::PluginManager;
use crate::proxy::tests::proxy_server;

const CONTENT: &str = "the file";

/// A file server with hotlink protection: a browser that does not come from one of the site's
/// own pages is refused, any other client is served. Returns the link to its file.
async fn hotlink_protected() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let site = base.clone();
    let serve = move |h: HeaderMap| async move {
        let text = |name| h.get(name).and_then(|v| v.to_str().ok()).unwrap_or("");
        let agent = text(header::USER_AGENT);
        let from_site = text(header::REFERER).starts_with(&site);
        let refused = agent.is_empty() || (agent.starts_with("Mozilla/") && !from_site);
        let (code, body) = if refused {
            (StatusCode::FORBIDDEN, "")
        } else {
            (StatusCode::OK, CONTENT)
        };
        Response::builder()
            .status(code)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .body(Body::from(body))
            .unwrap()
    };
    let app = Router::new().route("/100MB.bin", get(serve));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("{base}/100MB.bin")
}

/// Adds the link, checks it, then downloads it.
async fn check_and_download(e: &Arc<Engine>, link: &str, proxy: Option<i64>) {
    let pkg = e
        .add_links(AddLinks {
            links: link.into(),
            proxy,
            ..Default::default()
        })
        .await
        .unwrap();
    e.check_package(pkg).await.unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    let d = db::get_download(&e.db, id).await.unwrap().unwrap();
    assert_eq!((d.online.as_str(), d.error), ("online", None));

    e.start_package(pkg).await.unwrap();
    let d = wait_for(e, id, status::FINISHED).await;
    assert_eq!(d.size, Some(CONTENT.len() as i64));
}

#[tokio::test(flavor = "multi_thread")]
async fn hotlink_protection_lets_direct_links_through() {
    let link = hotlink_protected().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    check_and_download(&e, &link, None).await;

    let proxy: i64 = sqlx::query_scalar(
        "INSERT INTO proxies(name, url, created_at) VALUES('vpn', ?, 0) RETURNING id",
    )
    .bind(proxy_server(Arc::default()).await)
    .fetch_one(&e.db)
    .await
    .unwrap();
    check_and_download(&e, &link, Some(proxy)).await;
    e.shutdown().await;
}

/// The page saved for debugging says which server sent it, not the address with its token.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_in_place_of_the_file_is_saved_without_the_address() {
    // Global, so the engine's threads see it too (other tests only log more).
    let _ = tracing::subscriber::set_global_default(
        tracing_subscriber::fmt()
            .with_env_filter("haul=debug")
            .with_test_writer()
            .finish(),
    );
    let page = || async { axum::response::Html("<p>please log in</p>") };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route("/dl/S3cret/a.rar", get(page));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("tmp")).unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let pkg = e
        .add_links(AddLinks {
            links: format!("{base}/dl/S3cret/a.rar?key=S3cret"),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    let saved = dir.path().join(format!("tmp/{id}.page.html"));
    for _ in 0..200 {
        if saved.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    e.shutdown().await;
    let text = std::fs::read_to_string(saved).unwrap();
    assert_eq!(text, format!("<!-- {base} -->\n<p>please log in</p>"));
}

/// A server that does not answer says nothing about the file, whatever its address contains.
#[tokio::test]
async fn an_unreachable_server_is_not_taken_for_a_missing_file() {
    let client = reqwest::Client::new();
    let url = "http://127.0.0.1:1/404.rar?key=S3cret";
    let e = super::worker::probe_direct(&client, url)
        .await
        .err()
        .unwrap();
    let text = format!("{e:#}");
    assert!(!text.contains("404") && !text.contains("S3cret"), "{text}");
}

/// A file server that serves one client connection at a time and refuses the others with 429.
/// `big.bin` hangs after its first half until `rest` gets a permit. Returns its address.
async fn one_connection_only(rest: Arc<Semaphore>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let slot = Arc::new(Semaphore::new(1));
    let serve = move |Path(file): Path<String>| async move {
        let answer = Response::builder().header(header::CONTENT_TYPE, "application/octet-stream");
        let Ok(connection) = slot.try_acquire_owned() else {
            let refused = answer.status(StatusCode::TOO_MANY_REQUESTS);
            return refused.body(Body::empty()).unwrap();
        };
        let (first, second) = CONTENT.split_at(4);
        let body = futures::stream::once(async move { Ok::<_, std::io::Error>(first) }).chain(
            futures::stream::once(async move {
                if file == "big.bin" {
                    rest.acquire().await.unwrap().forget();
                }
                drop(connection);
                Ok(second)
            }),
        );
        answer.body(Body::from_stream(body)).unwrap()
    };
    let app = Router::new().route("/{file}", get(serve));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

/// Queues the link; `source` of Click'n'Load: without the online check, which would connect too.
async fn queue(e: &Arc<Engine>, link: String) -> i64 {
    let add = AddLinks {
        links: link,
        start: true,
        source: Some("cnl".into()),
        ..Default::default()
    };
    let pkg = e.add_links(add).await.unwrap();
    e.package_ids(pkg).await.unwrap()[0]
}

/// Waits until the download was refused and is out of the worker's hands.
async fn refused(e: &Engine, id: i64) -> db::Download {
    for _ in 0..200 {
        let d = db::get_download(&e.db, id).await.unwrap().unwrap();
        if d.error.is_some() {
            return d;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("download {id} was never refused");
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_link_waits_while_another_loads_from_the_server() {
    let rest = Arc::new(Semaphore::new(0));
    let base = one_connection_only(rest.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let big = load_big(&e, format!("{base}/big.bin")).await;

    // Its turn comes once the other one is done, however long that takes: no attempt is used up.
    let small = queue(&e, format!("{base}/small.bin")).await;
    let d = refused(&e, small).await;
    assert_eq!((d.status.as_str(), d.attempts), (status::QUEUED, 0));
    assert!(d.retry_at.is_some());

    rest.add_permits(1);
    wait_for(&e, big, status::FINISHED).await;
    sqlx::query("UPDATE downloads SET retry_at = NULL WHERE id = ?")
        .bind(small)
        .execute(&e.db)
        .await
        .unwrap();
    e.wake();
    wait_for(&e, small, status::FINISHED).await;
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_link_uses_up_attempts_while_none_loads() {
    let base = one_connection_only(Arc::new(Semaphore::new(0))).await;
    // Somebody else has the server's only connection.
    let other = reqwest::get(format!("{base}/big.bin")).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let small = queue(&e, format!("{base}/small.bin")).await;
    let d = refused(&e, small).await;
    assert_eq!((d.status.as_str(), d.attempts), (status::QUEUED, 1));
    drop(other);
    e.shutdown().await;
}

/// Starts `big.bin` and waits until it loads.
async fn load_big(e: &Arc<Engine>, link: String) -> i64 {
    let big = queue(e, link).await;
    let loads = || {
        let active = e.active.lock().unwrap();
        active.get(&big).is_some_and(|a| a.progress.loads())
    };
    while !loads() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    big
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_from_another_server_does_not_save_attempts() {
    let busy = one_connection_only(Arc::new(Semaphore::new(0))).await;
    // Somebody else has the busy server's only connection.
    let other = reqwest::get(format!("{busy}/big.bin")).await.unwrap();
    let elsewhere = one_connection_only(Arc::new(Semaphore::new(0))).await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let elsewhere = elsewhere.replace("127.0.0.1", "localhost");
    load_big(&e, format!("{elsewhere}/big.bin")).await;

    let small = queue(&e, format!("{busy}/small.bin")).await;
    let d = refused(&e, small).await;
    assert_eq!((d.status.as_str(), d.attempts), (status::QUEUED, 1));
    drop(other);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_link_with_a_plugin_uses_up_attempts() {
    let base = one_connection_only(Arc::new(Semaphore::new(0))).await;
    let dir = tempfile::tempdir().unwrap();
    let plugins = dir.path().join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    let plugin = r#"var __plugin = { default: { id: "t", name: "T", version: 1,
        matches: [/small\.bin/], async resolve(link) { return { url: link }; } } };"#;
    std::fs::write(plugins.join("t.js"), plugin).unwrap();
    let pm = PluginManager::new(vec![(plugins, false)], None);
    pm.reload().await;
    let e = engine_with(dir.path(), pm).await;
    load_big(&e, format!("{base}/big.bin")).await;

    let small = queue(&e, format!("{base}/small.bin")).await;
    let d = refused(&e, small).await;
    assert_eq!((d.status.as_str(), d.attempts), (status::QUEUED, 1));
    e.shutdown().await;
}
