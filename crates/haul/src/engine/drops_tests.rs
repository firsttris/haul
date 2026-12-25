//! Connections that break off: what was loaded before counts.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, MethodRouter};
use futures::StreamExt;

use super::super::engine_tests::engine;
use super::super::{AddLinks, Engine};
use crate::db::{self, status, Download};

const MIB: usize = 1 << 20;
const SIZE: usize = 12 * MIB;

fn content(from: usize, to: usize) -> Vec<u8> {
    (from..to).map(|i| (i % 251) as u8).collect()
}

/// Each answer breaks off after `bytes`; with `expires`, an attempt gets a piece of the file and is
/// then refused.
#[derive(Clone, Copy)]
struct Server {
    bytes: usize,
    ranges: bool,
    expires: bool,
}

async fn load(server: Server, retries: u32) -> (Arc<Engine>, tempfile::TempDir, i64) {
    let asked = Arc::new(AtomicUsize::new(0));
    let file = get(move |headers: HeaderMap| async move {
        if asked.fetch_add(1, Ordering::SeqCst) % 2 == 1 && server.expires {
            let refused = Response::builder().status(StatusCode::FORBIDDEN);
            return refused.body(Body::empty()).unwrap();
        }
        let range = headers[header::RANGE].to_str().unwrap();
        let (start, _) = range["bytes=".len()..].split_once('-').unwrap();
        let start = if server.ranges {
            start.parse().unwrap()
        } else {
            0
        };
        let sent = content(start, SIZE.min(start + server.bytes));
        let parts = [Ok(sent), Err(std::io::Error::other("broken"))];
        let slow = futures::stream::iter(parts).then(|part| async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            part
        });
        let answer = Response::builder().header(header::CONTENT_LENGTH, SIZE - start);
        let answer = match server.ranges {
            true => answer.status(StatusCode::PARTIAL_CONTENT).header(
                header::CONTENT_RANGE,
                format!("bytes {start}-{}/{SIZE}", SIZE - 1),
            ),
            false => answer,
        };
        answer.body(Body::from_stream(slow)).unwrap()
    });
    start(file, retries).await
}

/// The same with a server that answers its `n`th request with `answer`.
async fn load_from(
    answer: fn(usize, &HeaderMap) -> Response,
    retries: u32,
) -> (Arc<Engine>, tempfile::TempDir, i64) {
    let asked = Arc::new(AtomicUsize::new(0));
    let file = get(move |headers: HeaderMap| async move {
        answer(asked.fetch_add(1, Ordering::SeqCst), &headers)
    });
    start(file, retries).await
}

async fn start(file: MethodRouter, retries: u32) -> (Arc<Engine>, tempfile::TempDir, i64) {
    let app = axum::Router::new().route("/file.bin", file);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let link = format!("http://{}/file.bin", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let mut settings = e.settings();
    (settings.max_retries, settings.connections_per_file) = (retries, 1);
    e.update_settings(settings).await.unwrap();
    let links = AddLinks {
        links: link,
        package_name: Some("P".into()),
        start: true,
        ..Default::default()
    };
    let pkg = e.add_links(links).await.unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    (e, dir, id)
}

/// Waits for the end, without the pauses between the attempts.
async fn end(e: &Engine, id: i64) -> Download {
    for _ in 0..1200 {
        let d = db::get_download(&e.db, id).await.unwrap().unwrap();
        if [status::FINISHED, status::FAILED].contains(&d.status.as_str()) {
            return d;
        }
        if d.retry_at.is_some_and(|at| at > 0) {
            sqlx::query("UPDATE downloads SET retry_at = 0 WHERE id = ? AND status = 'queued'")
                .bind(id)
                .execute(&e.db)
                .await
                .unwrap();
            e.wake();
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{:?}", db::get_download(&e.db, id).await.unwrap());
}

/// More drops than a segment has retries, each with a good piece of the file.
#[tokio::test(flavor = "multi_thread")]
async fn a_segment_that_gets_on_is_asked_for_again() {
    let server = Server {
        bytes: 2 * MIB,
        ranges: true,
        expires: false,
    };
    let (e, dir, id) = load(server, 0).await;
    let d = end(&e, id).await;
    assert_eq!(d.status, status::FINISHED, "{:?}", d.error);
    let file = std::fs::read(dir.path().join("done/P/file.bin")).unwrap();
    assert!(file == content(0, SIZE));
    e.shutdown().await;
}

/// The same for the attempts of the download: each loads a piece before its link expires.
#[tokio::test(flavor = "multi_thread")]
async fn attempts_that_get_on_do_not_use_themselves_up() {
    let server = Server {
        bytes: 3 * MIB,
        ranges: true,
        expires: true,
    };
    let (e, dir, id) = load(server, 1).await;
    let d = end(&e, id).await;
    assert_eq!(d.status, status::FINISHED, "{:?}", d.error);
    let file = std::fs::read(dir.path().join("done/P/file.bin")).unwrap();
    assert!(file == content(0, SIZE));
    e.shutdown().await;
}

/// What starts over each time gets nowhere, and neither do drops after a few bytes.
#[tokio::test(flavor = "multi_thread")]
async fn drops_that_get_nowhere_still_end_it() {
    for (bytes, ranges) in [(6 * MIB, false), (1000, true)] {
        let server = Server {
            bytes,
            ranges,
            expires: false,
        };
        let (e, _dir, id) = load(server, 1).await;
        let d = end(&e, id).await;
        assert_eq!((d.status.as_str(), d.attempts), (status::FAILED, 2));
        e.shutdown().await;
    }
}

/// Of `size` bytes from where the request starts, `ranges` or not, 3 MiB; then it breaks off.
fn piece(headers: &HeaderMap, size: usize, ranges: bool) -> Response {
    let range = headers[header::RANGE].to_str().unwrap();
    let (start, _) = range["bytes=".len()..].split_once('-').unwrap();
    let start = if ranges { start.parse().unwrap() } else { 0 };
    let parts = [
        Ok(content(start, size.min(start + 3 * MIB))),
        Err(std::io::Error::other("broken")),
    ];
    let slow = futures::stream::iter(parts).then(|part| async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        part
    });
    let answer = Response::builder().header(header::CONTENT_LENGTH, size - start);
    let answer = match ranges {
        true => answer.status(StatusCode::PARTIAL_CONTENT).header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{size}", size - 1),
        ),
        false => answer,
    };
    answer.body(Body::from_stream(slow)).unwrap()
}

fn refused() -> Response {
    let refused = Response::builder().status(StatusCode::FORBIDDEN);
    refused.body(Body::empty()).unwrap()
}

/// What one attempt loads, the next throws away.
#[tokio::test(flavor = "multi_thread")]
async fn two_servers_in_turn_one_without_ranges_end_it() {
    let answer = |n, headers: &HeaderMap| match n % 3 {
        1 => refused(),
        2 => piece(headers, SIZE, false),
        _ => piece(headers, SIZE, true),
    };
    let (e, _dir, id) = load_from(answer, 3).await;
    let d = end(&e, id).await;
    assert_eq!(d.status, status::FAILED);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn another_size_each_time_ends_it() {
    // It asks from where it stopped, then from the start, and is refused the next piece.
    let answer = |n, headers: &HeaderMap| match n % 3 {
        1 => refused(),
        _ => piece(headers, SIZE + n, true),
    };
    let (e, _dir, id) = load_from(answer, 2).await;
    let d = end(&e, id).await;
    assert_eq!(d.status, status::FAILED);
    e.shutdown().await;
}
