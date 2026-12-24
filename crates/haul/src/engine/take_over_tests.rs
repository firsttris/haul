//! A connection that is done takes over half of what the slowest one still has to load.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use futures::StreamExt;

use super::engine_tests::{engine, wait_for};
use super::{AddLinks, Engine};
use crate::db::{self, status, Download};

const MIB: usize = 1024 * 1024;
const SIZE: usize = 32 * MIB;

/// Every range that starts at 0 is slow, the others come at once.
#[derive(Clone)]
struct Server {
    data: Arc<Vec<u8>>,
    /// The ranges asked for, in MiB; the first is the look at the file.
    asked: Arc<Mutex<Vec<(usize, usize)>>>,
    /// Answers only so many requests.
    limit: usize,
}

async fn serve(State(s): State<Server>, headers: HeaderMap) -> Response {
    let range = headers[header::RANGE].to_str().unwrap();
    let (start, end) = range["bytes=".len()..].split_once('-').unwrap();
    let start: usize = start.parse().unwrap();
    let end = end.parse().map_or(SIZE, |end: usize| end + 1);
    let count = {
        let mut asked = s.asked.lock().unwrap();
        asked.push((start / MIB, end.div_ceil(MIB)));
        asked.len()
    };
    if count > s.limit {
        let refused = Response::builder().status(StatusCode::FORBIDDEN);
        return refused.body(Body::empty()).unwrap();
    }
    let pause = Duration::from_millis(if start == 0 { 15 } else { 0 });
    let chunks = (start..end).step_by(64 * 1024);
    let stream = futures::stream::iter(chunks).then(move |at| {
        let chunk = s.data[at..(at + 64 * 1024).min(end)].to_vec();
        async move {
            tokio::time::sleep(pause).await;
            Ok::<_, std::io::Error>(chunk)
        }
    });
    Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{SIZE}", end - 1),
        )
        .header(header::CONTENT_LENGTH, end - start)
        .body(Body::from_stream(stream))
        .unwrap()
}

impl Server {
    async fn start(limit: usize) -> (Self, String) {
        // Every position is different, so a byte in the wrong place is noticed.
        let data = (0..SIZE / 4).flat_map(|i| (i as u32).to_le_bytes());
        let server = Self {
            data: Arc::new(data.collect()),
            asked: Arc::default(),
            limit,
        };
        let app = axum::Router::new()
            .fallback(serve)
            .with_state(server.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/file.bin", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (server, url)
    }

    fn asked(&self) -> Vec<(usize, usize)> {
        self.asked.lock().unwrap().clone()
    }

    fn assert_complete(&self, dir: &Path) {
        let file = std::fs::read(dir.join("done/P/file.bin")).unwrap();
        assert!(file == *self.data, "the file differs");
    }
}

/// Over two connections.
async fn download(e: &Arc<Engine>, url: String) -> Download {
    let mut settings = e.settings();
    settings.connections_per_file = 2;
    e.update_settings(settings).await.unwrap();
    let links = AddLinks {
        links: url,
        package_name: Some("P".into()),
        start: true,
        ..Default::default()
    };
    let package = e.add_links(links).await.unwrap();
    db::package_downloads(&e.db, package)
        .await
        .unwrap()
        .remove(0)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_free_connection_takes_half_of_the_slow_rest() {
    let dir = tempfile::tempdir().unwrap();
    let (server, url) = Server::start(usize::MAX).await;
    let e = engine(dir.path()).await;
    let d = download(&e, url).await;
    let d = wait_for(&e, d.id, status::FINISHED).await;
    server.assert_complete(dir.path());
    assert_eq!((d.bytes_done, d.attempts), (SIZE as i64, 0));
    let asked = server.asked();
    assert_eq!(asked.len(), 4, "{asked:?}");
    // The look, the two halves (in any order), then the second half of the slow one.
    assert_eq!(asked[0], (0, 32));
    assert!(asked.contains(&(0, 16)) && asked.contains(&(16, 32)));
    assert!(
        (8..11).contains(&asked[3].0) && asked[3].1 == 16,
        "{asked:?}"
    );
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_does_not_harm_the_running_download() {
    let dir = tempfile::tempdir().unwrap();
    let (server, url) = Server::start(3).await;
    let e = engine(dir.path()).await;
    let d = download(&e, url).await;
    let d = wait_for(&e, d.id, status::FINISHED).await;
    server.assert_complete(dir.path());
    assert_eq!(d.attempts, 0);
    assert_eq!(server.asked().len(), 4, "asked once and not again");
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_restart_it_goes_on_with_the_new_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let (server, url) = Server::start(usize::MAX).await;
    let e = engine(dir.path()).await;
    let d = download(&e, url).await;
    let ranges = async |e: &Engine| -> Vec<(i64, i64, i64)> {
        sqlx::query_as("SELECT start, \"end\", done FROM segments ORDER BY start")
            .fetch_all(&e.db)
            .await
            .unwrap()
    };
    for _ in 0..500 {
        if ranges(&e).await.len() == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    e.shutdown().await;
    let saved = ranges(&e).await;
    assert_eq!(saved.len(), 3);
    assert_eq!((saved[0].0, saved[2].1), (0, SIZE as i64));
    for pair in saved.windows(2) {
        assert_eq!(pair[0].1, pair[1].0, "no gap and no overlap: {saved:?}");
    }
    assert!(saved.iter().all(|(start, end, done)| start + done <= *end));
    assert!(
        saved[0].0 + saved[0].2 < saved[0].1,
        "the slow one is not done"
    );
    drop(e);

    let e = engine(dir.path()).await;
    let d = wait_for(&e, d.id, status::FINISHED).await;
    server.assert_complete(dir.path());
    assert_eq!(d.bytes_done, SIZE as i64);
    e.shutdown().await;
}
