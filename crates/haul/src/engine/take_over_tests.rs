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
    odd: Odd,
}

/// What the server does with the request for the rest, its fourth. All others are answered.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Odd {
    Nothing,
    /// Refuses it.
    Refuses,
    /// Never answers it.
    Hangs,
    /// Breaks off before the first byte and refuses all that follow.
    BreaksOff,
    /// Breaks off after a while and refuses the next.
    BreaksOffLater,
    /// Breaks off after a while and refuses all that follow.
    BreaksOffForGood,
    /// Sends other bytes, and says so.
    OtherRange,
    /// The same for the look at the file.
    OtherStart,
    /// Refuses the second connection at first; the one that loads is even slower.
    OnlyOne,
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
    let refuse = |status: StatusCode| {
        let refused = Response::builder().status(status);
        refused.body(Body::empty()).unwrap()
    };
    match (s.odd, count) {
        (Odd::Refuses, 4)
        | (Odd::BreaksOff, 5..)
        | (Odd::BreaksOffForGood, 6..)
        | (Odd::BreaksOffLater, 5) => return refuse(StatusCode::FORBIDDEN),
        (Odd::OnlyOne, 2 | 3) if start > 0 => return refuse(StatusCode::TOO_MANY_REQUESTS),
        (Odd::Hangs, 4) => std::future::pending().await,
        _ => {}
    }
    let breaks_at = match (s.odd, count) {
        (Odd::BreaksOff, 4) => start,
        (Odd::BreaksOffLater, 4) | (Odd::BreaksOffForGood, 5) => start + MIB,
        _ => usize::MAX,
    };
    let start = match (s.odd, count) {
        (Odd::OtherRange, 4) | (Odd::OtherStart, 1) => start + MIB,
        _ => start,
    };
    let pause = Duration::from_millis(match start {
        0 if s.odd == Odd::OnlyOne => 40,
        0 => 15,
        _ => 0,
    });
    let chunks = (start..end).step_by(64 * 1024);
    let stream = futures::stream::iter(chunks).then(move |at| {
        let chunk = s.data[at..(at + 64 * 1024).min(end)].to_vec();
        async move {
            tokio::time::sleep(pause).await;
            match at >= breaks_at {
                true => Err(std::io::Error::other("broken")),
                false => Ok(chunk),
            }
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
    async fn start(odd: Odd) -> (Self, String) {
        // Every position is different, so a byte in the wrong place is noticed.
        let data = (0..SIZE / 4).flat_map(|i| (i as u32).to_le_bytes());
        let server = Self {
            data: Arc::new(data.collect()),
            asked: Arc::default(),
            odd,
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

async fn download(e: &Arc<Engine>, url: String) -> Download {
    download_over(e, url, 2).await
}

async fn download_over(e: &Arc<Engine>, url: String, connections: u32) -> Download {
    let mut settings = e.settings();
    settings.connections_per_file = connections;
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
    let (server, url) = Server::start(Odd::Nothing).await;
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

/// Whatever the server makes of the additional request, the download goes on as without it.
#[tokio::test(flavor = "multi_thread")]
async fn an_odd_answer_does_not_harm_the_running_download() {
    // At the same time: each mostly waits for its slow server
    futures::future::join_all(
        [
            (Odd::Refuses, 4),
            (Odd::Hangs, 4),
            (Odd::BreaksOff, 4),
            (Odd::OtherRange, 4),
            (Odd::BreaksOffLater, 6),
            (Odd::OnlyOne, 4),
        ]
        .map(|(odd, requests)| finishes_with(odd, requests)),
    )
    .await;
}

async fn finishes_with(odd: Odd, requests: usize) {
    let dir = tempfile::tempdir().unwrap();
    let (server, url) = Server::start(odd).await;
    let e = engine(dir.path()).await;
    let d = download(&e, url).await;
    let started = std::time::Instant::now();
    let d = wait_for(&e, d.id, status::FINISHED).await;
    server.assert_complete(dir.path());
    assert_eq!(d.attempts, 0, "{odd:?}");
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "{odd:?}: it waited"
    );
    assert_eq!(
        server.asked().len(),
        requests,
        "{odd:?}: asked once and not again"
    );
    e.shutdown().await;
}

/// The half that broke off goes to the next free connection. If the server refuses that one too, the
/// slow one still loads its own to the end.
#[tokio::test(flavor = "multi_thread")]
async fn a_half_handed_back_does_not_stop_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let (_, url) = Server::start(Odd::BreaksOffForGood).await;
    let e = engine(dir.path()).await;
    let mut settings = e.settings();
    settings.max_retries = 0;
    e.update_settings(settings).await.unwrap();
    let d = download_over(&e, url, 3).await;
    wait_for(&e, d.id, status::FAILED).await;
    let slow: (i64, i64) = sqlx::query_as("SELECT \"end\", done FROM segments WHERE start = 0")
        .fetch_one(&e.db)
        .await
        .unwrap();
    assert_eq!(slow.0, slow.1, "it was cancelled");
    e.shutdown().await;
}

/// An odd server; the bytes would make a broken file of the right size.
#[tokio::test(flavor = "multi_thread")]
async fn the_first_answer_is_the_start_of_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let (server, url) = Server::start(Odd::OtherStart).await;
    let e = engine(dir.path()).await;
    let d = download_over(&e, url, 1).await;
    wait_for(&e, d.id, status::FINISHED).await;
    server.assert_complete(dir.path());
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_restart_it_goes_on_with_the_new_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let (server, url) = Server::start(Odd::Nothing).await;
    let e = engine(dir.path()).await;
    let d = download(&e, url).await;
    let ranges = async |e: &Engine| -> Vec<(i64, i64, i64)> {
        sqlx::query_as("SELECT start, \"end\", done FROM segments ORDER BY start")
            .fetch_all(&e.db)
            .await
            .unwrap()
    };
    let mut split = Vec::new();
    for _ in 0..500 {
        split = ranges(&e).await;
        if split.len() == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Otherwise a crash right now would bring it back as one connection more.
    let half = SIZE as i64 / 2;
    assert_eq!(split[2], (half, SIZE as i64, half), "the finished one");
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
