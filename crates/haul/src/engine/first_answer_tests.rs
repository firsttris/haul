//! The answer to the look at a file is its first connection too: a link may stand only so many.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;

use super::super::engine_tests::{engine, wait_for};
use super::super::AddLinks;
use super::complete_tests::{again, refuse_new_plans, waiting};
use crate::db::status;

const MIB: usize = 1 << 20;
const OLD: usize = 16 * MIB;

fn content(size: usize) -> Vec<u8> {
    (0..size / 4)
        .flat_map(|i| (i as u32).to_le_bytes())
        .collect()
}

/// How the server answers a request that starts later than 0.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Later {
    Range,
    /// With the whole file.
    Whole,
    /// The same, but only once, and the database refuses the plan to start over.
    WholeOnce,
    /// With other bytes, and says so, but only once.
    Elsewhere,
    /// Without saying how large the file is.
    NoSize,
}

/// A server for a file of `size` bytes, and the starts it was asked for.
async fn serve(size: usize, later: Later) -> (String, Arc<Mutex<Vec<usize>>>) {
    let asked: Arc<Mutex<Vec<usize>>> = Arc::default();
    let starts = asked.clone();
    let file = get(move |headers: HeaderMap| async move {
        let range = headers[header::RANGE].to_str().unwrap();
        let (start, end) = range["bytes=".len()..].split_once('-').unwrap();
        let mut start: usize = start.parse().unwrap();
        let end = end.parse().map_or(size, |end: usize| end + 1).min(size);
        let first = {
            let mut starts = starts.lock().unwrap();
            starts.push(start);
            starts.len() == 1
        };
        let answer = Response::builder();
        if start >= size {
            let refused = answer.status(StatusCode::RANGE_NOT_SATISFIABLE);
            return refused.body(Body::empty()).unwrap();
        }
        let whole = later == Later::Whole || (later == Later::WholeOnce && first);
        if start > 0 && whole {
            return answer.body(Body::from(content(size))).unwrap();
        }
        let mut total = size.to_string();
        if start > 0 && later == Later::Elsewhere && first {
            start -= 1000;
        }
        if start > 0 && later == Later::NoSize {
            total = "*".into();
        }
        let range = format!("bytes {start}-{}/{total}", end - 1);
        let answer = answer.status(StatusCode::PARTIAL_CONTENT);
        let answer = answer.header(header::CONTENT_RANGE, range);
        let sent = content(size)[start..end].to_vec();
        answer.body(Body::from(sent)).unwrap()
    });
    let app = axum::Router::new().route("/file.bin", file);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/file.bin", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, asked)
}

/// Loads a file whose old version (`OLD` bytes in two ranges) is there up to `done` in each, and
/// returns the starts the server was asked for.
async fn resume(size: usize, later: Later, done: [usize; 2]) -> Vec<usize> {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let mut settings = e.settings();
    settings.connections_per_file = 2;
    e.update_settings(settings).await.unwrap();
    let (url, asked) = serve(size, later).await;
    let links = AddLinks {
        links: url,
        package_name: Some("P".into()),
        ..Default::default()
    };
    let pkg = e.add_links(links).await.unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    // The bytes that count as missing are wrong.
    let mut part = vec![0xff; OLD];
    for (idx, done) in done.into_iter().enumerate() {
        let start = idx * OLD / 2;
        part[start..start + done].copy_from_slice(&content(OLD)[start..start + done]);
        let insert =
            "INSERT INTO segments(download_id, idx, start, \"end\", done) VALUES (?, ?, ?, ?, ?)";
        sqlx::query(insert)
            .bind(id)
            .bind(idx as i64)
            .bind(start as i64)
            .bind((start + OLD / 2) as i64)
            .bind(done as i64)
            .execute(&e.db)
            .await
            .unwrap();
    }
    std::fs::create_dir_all(e.tmp_path(id).parent().unwrap()).unwrap();
    std::fs::write(e.tmp_path(id), part).unwrap();
    sqlx::query("UPDATE downloads SET size = ?")
        .bind(OLD as i64)
        .execute(&e.db)
        .await
        .unwrap();
    // What the check of the link asked for does not count.
    asked.lock().unwrap().clear();
    let refused = later == Later::WholeOnce;
    if refused {
        refuse_new_plans(&e).await;
    }
    e.start_package(pkg).await.unwrap();
    if refused {
        waiting(&e, id, 1).await;
        sqlx::raw_sql("DROP TRIGGER no")
            .execute(&e.db)
            .await
            .unwrap();
        again(&e).await;
    }
    let d = wait_for(&e, id, status::FINISHED).await;
    assert_eq!(d.attempts, i64::from(refused), "{later:?}");
    let file = std::fs::read(dir.path().join("done/P/file.bin")).unwrap();
    assert!(file == content(size), "the file differs: {later:?} {size}");
    e.shutdown().await;
    let asked = asked.lock().unwrap().clone();
    asked
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resume_goes_on_with_the_first_answer() {
    let half = OLD / 2;
    let asked = resume(OLD, Later::Range, [half, 3 * MIB]).await;
    assert_eq!(asked, [half + 3 * MIB]);
    let asked = resume(OLD, Later::Range, [MIB, 3 * MIB]).await;
    assert_eq!((asked[0], asked.len()), (MIB, 2), "{asked:?}");
    assert!(asked.contains(&(half + 3 * MIB)));
}

/// Without ranges, the answer is the whole file.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_no_longer_resumes_is_asked_once() {
    let asked = resume(OLD, Later::Whole, [MIB, 0]).await;
    assert_eq!(asked, [MIB]);
}

/// Stopped while it starts over: what was loaded before is still in the file, or no longer counts.
#[tokio::test(flavor = "multi_thread")]
async fn starting_over_leaves_no_old_ranges_for_the_new_file() {
    resume(OLD, Later::WholeOnce, [3 * MIB, 3 * MIB]).await;
}

/// Then the first answer does not fit what is there, and the file is asked for from its start.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_does_not_fit_harms_nothing() {
    let half = OLD / 2;
    for size in [OLD + 8 * MIB, half] {
        let asked = resume(size, Later::Range, [half, 3 * MIB]).await;
        assert_eq!(asked[..2], [half + 3 * MIB, 0], "{size}: {asked:?}");
    }
    for later in [Later::NoSize, Later::Elsewhere] {
        let asked = resume(OLD, later, [half, 3 * MIB]).await;
        assert_eq!(asked, [half + 3 * MIB, 0, half + 3 * MIB], "{later:?}");
    }
}
