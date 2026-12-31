//! Renaming a file while it loads, against a server that holds the rest of it back.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use futures::StreamExt;
use tokio::sync::watch;

use super::engine_tests::{engine, wait_for};
use super::{AddLinks, Engine};
use crate::db::{self, status, Download};

const SIZE: usize = 200_000;
const FIRST: usize = 50_000;

#[derive(Clone)]
struct Server {
    go: watch::Receiver<bool>,
    /// Where each request started.
    asked: Arc<Mutex<Vec<usize>>>,
}

fn data() -> Vec<u8> {
    (0..SIZE).map(|i| (i % 251) as u8).collect()
}

async fn serve(State(mut s): State<Server>, headers: HeaderMap) -> Response {
    let range = headers.get(header::RANGE).and_then(|r| r.to_str().ok());
    let start = range.and_then(|r| r.strip_prefix("bytes=")?.split('-').next()?.parse().ok());
    let start: usize = start.unwrap_or(0);
    s.asked.lock().unwrap().push(start);
    let rest = data().split_off(start);
    let held = rest.len().min(FIRST);
    let (now, later) = (rest[..held].to_vec(), rest[held..].to_vec());
    let later = async move {
        let _ = s.go.wait_for(|go| *go).await;
        Ok::<_, std::io::Error>(Bytes::from(later))
    };
    let body = futures::stream::iter([Ok(Bytes::from(now))]).chain(futures::stream::once(later));
    Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{SIZE}", SIZE - 1),
        )
        .header(header::CONTENT_LENGTH, SIZE - start)
        .body(Body::from_stream(body))
        .unwrap()
}

struct Setup {
    e: Arc<Engine>,
    dir: tempfile::TempDir,
    go: watch::Sender<bool>,
    asked: Arc<Mutex<Vec<usize>>>,
    url: String,
}

impl Setup {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path()).await;
        let mut settings = e.settings();
        settings.connections_per_file = 1;
        settings.auto_extract = false;
        e.update_settings(settings).await.unwrap();
        let (go, wait) = watch::channel(false);
        let asked = Arc::new(Mutex::default());
        let server = Server {
            go: wait,
            asked: asked.clone(),
        };
        let app = axum::Router::new().fallback(serve).with_state(server);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            e,
            dir,
            go,
            asked,
            url,
        }
    }

    /// The files, in one package `P`.
    async fn add(&self, names: &[&str], start: bool) -> Vec<i64> {
        let links: Vec<_> = names.iter().map(|n| format!("{}/{n}", self.url)).collect();
        let req = AddLinks {
            links: links.join("\n"),
            package_name: Some("P".into()),
            start,
            ..Default::default()
        };
        let package = self.e.add_links(req).await.unwrap();
        self.e.package_ids(package).await.unwrap()
    }

    /// One file, of which the first part has arrived.
    async fn loading(&self, name: &str) -> i64 {
        let id = self.add(&[name], true).await[0];
        self.has(id, FIRST).await;
        id
    }

    async fn has(&self, id: i64, bytes: usize) {
        for _ in 0..400 {
            if self.e.live_bytes().get(&id) == Some(&(bytes as u64)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{id} does not load: {:?}", self.get(id).await);
    }

    async fn get(&self, id: i64) -> Download {
        db::get_download(&self.e.db, id).await.unwrap().unwrap()
    }

    async fn rename(&self, id: i64, name: &str) -> Result<bool, String> {
        let renamed = self.e.rename_download(id, Some(name)).await;
        renamed.map_err(|e| crate::i18n::key(&e.to_string()).unwrap())
    }

    fn done(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join("done/P").join(name)
    }
}

fn files(dir: &Path) -> Vec<String> {
    crate::files::file_names(dir)
}

#[tokio::test]
async fn a_file_gets_its_new_name_without_a_stop() {
    let s = Setup::new().await;
    let id = s.loading("a8f3.mkv").await;
    assert_eq!(s.rename(id, "Holiday").await, Ok(true));
    let d = s.get(id).await;
    assert_eq!(
        (d.name.as_str(), d.status.as_str()),
        ("a8f3.mkv", "downloading")
    );
    assert_eq!(d.renamed_to().as_deref(), Some("Holiday.mkv"));
    s.go.send(true).unwrap();
    let d = wait_for(&s.e, id, status::FINISHED).await;
    assert_eq!(d.name, "Holiday.mkv");
    assert_eq!(d.original_name.as_deref(), Some("a8f3.mkv"));
    assert_eq!(d.renamed_to(), None);
    assert!(d.url.ends_with("/a8f3.mkv"));
    assert_eq!(files(&s.done("")), ["Holiday.mkv"]);
    assert_eq!(std::fs::read(s.done("Holiday.mkv")).unwrap(), data());
    assert_eq!(*s.asked.lock().unwrap(), [0], "one request, never stopped");
    s.e.shutdown().await;
}

/// The name outlives a pause, a restart of the download and the check that sets the hoster's name.
#[tokio::test]
async fn a_renamed_file_goes_on_where_it_was() {
    let s = Setup::new().await;
    let id = s.loading("a8f3.mkv").await;
    s.rename(id, "Holiday").await.unwrap();
    s.e.pause(&[id]).await.unwrap();
    assert_eq!(s.get(id).await.renamed_to().as_deref(), Some("Holiday.mkv"));
    s.e.resume(&[id]).await.unwrap();
    s.has(id, 2 * FIRST).await;
    assert_eq!(s.get(id).await.renamed_to().as_deref(), Some("Holiday.mkv"));
    s.go.send(true).unwrap();
    wait_for(&s.e, id, status::FINISHED).await;
    assert_eq!(std::fs::read(s.done("Holiday.mkv")).unwrap(), data());
    assert_eq!(*s.asked.lock().unwrap(), [0, FIRST]);
    s.e.shutdown().await;
}

#[tokio::test]
async fn the_hosters_name_comes_back() {
    let s = Setup::new().await;
    let id = s.loading("a8f3.mkv").await;
    s.rename(id, "Holiday").await.unwrap();
    assert!(s.e.rename_download(id, None).await.unwrap());
    assert_eq!(s.get(id).await.custom_name, None);
    s.rename(id, "Holiday").await.unwrap();
    // Typed again, with its ending.
    s.rename(id, "a8f3.mkv").await.unwrap();
    assert_eq!(s.get(id).await.custom_name, None);
    s.go.send(true).unwrap();
    let d = wait_for(&s.e, id, status::FINISHED).await;
    assert_eq!((d.name.as_str(), d.original_name), ("a8f3.mkv", None));
    assert!(!s.e.rename_download(id + 100, None).await.unwrap());
    s.e.shutdown().await;
}

#[tokio::test]
async fn a_name_cannot_leave_the_folder() {
    let s = Setup::new().await;
    let id = s.loading("a8f3.mkv").await;
    let cut = format!("{}a", ". ".repeat(200));
    for empty in ["", "  ", ".", "..", " .. .", &cut] {
        let refused = s.rename(id, empty).await;
        assert_eq!(refused.unwrap_err(), "server_rename_empty", "{empty:?}");
    }
    for (name, safe) in [
        ("../../etc/passwd", "_.._etc_passwd.mkv"),
        ("a/b\\c", "a_b_c.mkv"),
        ("a:b*?\"<>|\u{0}\n", "a_b________.mkv"),
    ] {
        s.rename(id, name).await.unwrap();
        assert_eq!(s.get(id).await.renamed_to().as_deref(), Some(safe));
    }
    s.rename(id, "../../out").await.unwrap();
    s.go.send(true).unwrap();
    wait_for(&s.e, id, status::FINISHED).await;
    assert_eq!(files(&s.done("")), ["_.._out.mkv"]);
    s.e.shutdown().await;
}

/// The file system takes 255 bytes, whatever the letters are.
#[tokio::test]
async fn a_name_that_is_too_long_is_cut() {
    let s = Setup::new().await;
    let id = s.loading("a8f3.mkv").await;
    s.rename(id, &"ü".repeat(1000)).await.unwrap();
    s.go.send(true).unwrap();
    let d = wait_for(&s.e, id, status::FINISHED).await;
    assert!(d.name.ends_with("ü.mkv") && s.done(&d.name).exists());
    s.e.shutdown().await;
}

#[tokio::test]
async fn archives_keep_their_names() {
    let s = Setup::new().await;
    let id = s.loading("Film.part1.rar").await;
    let refused = s.rename(id, "Holiday").await;
    assert_eq!(refused.unwrap_err(), "server_rename_archive");
    s.e.shutdown().await;
}

#[tokio::test]
async fn nothing_is_renamed_to_an_archive() {
    let s = Setup::new().await;
    let id = s.loading("README").await;
    let refused = s.rename(id, "Holiday.zip").await;
    assert_eq!(refused.unwrap_err(), "server_rename_toArchive");
    s.e.shutdown().await;
}

/// The link does not tell the name: the server does, after the user gave one.
#[tokio::test]
async fn an_archive_that_shows_later_keeps_its_name() {
    let s = Setup::new().await;
    let id = s.loading("a8f3").await;
    s.rename(id, "Holiday").await.unwrap();
    sqlx::query("UPDATE downloads SET name = 'Film.part1.rar' WHERE id = ?")
        .bind(id)
        .execute(&s.e.db)
        .await
        .unwrap();
    let d = s.get(id).await;
    assert_eq!(
        (d.target_name().as_str(), d.renamed_to()),
        ("Film.part1.rar", None)
    );
    s.e.shutdown().await;
}

#[tokio::test]
async fn a_taken_name_is_refused() {
    let s = Setup::new().await;
    let ids = s.add(&["one.mkv", "two.mkv", "three.mkv"], true).await;
    std::fs::create_dir_all(s.done("")).unwrap();
    std::fs::write(s.done("There.mkv"), "mine").unwrap();
    for taken in ["two", "There"] {
        let refused = s.rename(ids[0], taken).await;
        assert_eq!(refused.unwrap_err(), "server_rename_taken", "{taken}");
    }
    s.rename(ids[1], "Holiday").await.unwrap();
    assert_eq!(
        s.rename(ids[0], "Holiday").await.unwrap_err(),
        "server_rename_taken"
    );
    // Its own name again, and one that is free now.
    s.rename(ids[1], "Holiday").await.unwrap();
    s.rename(ids[0], "two").await.unwrap();
    // Taken only after the name was given: nothing is overwritten.
    std::fs::write(s.done("Holiday.mkv"), "mine").unwrap();
    s.go.send(true).unwrap();
    let d = wait_for(&s.e, ids[1], status::FINISHED).await;
    assert_eq!(d.name, "Holiday (1).mkv");
    assert_eq!(std::fs::read(s.done("Holiday.mkv")).unwrap(), b"mine");
    s.e.shutdown().await;
}

#[tokio::test]
async fn only_what_is_under_downloads_and_not_finished_is_renamed() {
    let s = Setup::new().await;
    let grabbed = s.add(&["grabbed.mkv"], false).await[0];
    let refused = s.rename(grabbed, "Holiday").await;
    assert_eq!(refused.unwrap_err(), "server_rename_notStarted");
    s.go.send(true).unwrap();
    let id = s.add(&["a8f3.mkv"], true).await[0];
    wait_for(&s.e, id, status::FINISHED).await;
    let refused = s.rename(id, "Holiday").await;
    assert_eq!(refused.unwrap_err(), "server_rename_finished");
    s.e.shutdown().await;
}

/// On its way to its folder, which can take long to another disk.
#[tokio::test]
async fn a_file_on_its_way_to_its_folder_is_not_renamed() {
    let s = Setup::new().await;
    let id = s.loading("a8f3.mkv").await;
    let (_, finishing) = s.e.begin_finishing(id).await.unwrap().unwrap();
    let refused = s.rename(id, "Holiday").await;
    assert_eq!(refused.unwrap_err(), "server_rename_finished");
    assert_eq!(s.get(id).await.custom_name, None);
    // It did not get there: the next try takes the name.
    drop(finishing);
    s.rename(id, "Holiday").await.unwrap();
    s.e.shutdown().await;
}

/// Whenever the new name comes: it is the file's, or the user is told.
#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_was_taken_counts() {
    let s = Setup::new().await;
    s.go.send(true).unwrap();
    let mut both = [0, 0];
    for n in 0..60u64 {
        let id = s.add(&[&format!("file{n}.mkv")], true).await[0];
        let mut last = Ok(true);
        let mut kept = None;
        let mut tries = 0;
        while last.is_ok() {
            tries += 1;
            let name = format!("new{n}-{tries}");
            last = s.rename(id, &name).await;
            if last.is_ok() {
                kept = Some(name);
            }
            tokio::time::sleep(Duration::from_micros(n * 50)).await;
        }
        assert_eq!(last.unwrap_err(), "server_rename_finished");
        let d = wait_for(&s.e, id, status::FINISHED).await;
        both[usize::from(kept.is_some())] += 1;
        let want = kept.unwrap_or_else(|| format!("file{n}"));
        assert_eq!(d.name, format!("{want}.mkv"));
        assert!(s.done(&d.name).exists());
    }
    assert!(both[1] > 0, "{both:?}");
    s.e.shutdown().await;
}

/// The same file on another hoster, added later, is told by the hoster's name.
#[tokio::test]
async fn a_mirror_still_finds_a_renamed_file() {
    let s = Setup::new().await;
    for finished in [false, true] {
        let main = s.add(&["held.mkv"], false).await[0];
        let package = s.get(main).await.package_id;
        let mirror: i64 = sqlx::query_scalar(
            "INSERT INTO downloads(package_id, url, status, name, size, created_at)
             VALUES(?, 'http://other.test/held.mkv', 'collected', 'held.mkv', 5, 9) RETURNING id",
        )
        .bind(package)
        .fetch_one(&s.e.db)
        .await
        .unwrap();
        let (now, name, custom, original) = match finished {
            true => ("finished", "Holiday.mkv", None, Some("held.mkv")),
            false => ("paused", "held.mkv", Some("Holiday"), None),
        };
        sqlx::query(
            "UPDATE downloads SET status = ?, name = ?, custom_name = ?, original_name = ?, size = 5 WHERE id = ?",
        )
        .bind(now)
        .bind(name)
        .bind(custom)
        .bind(original)
        .bind(main)
        .execute(&s.e.db)
        .await
        .unwrap();
        super::mirror::settle_after_check(&s.e, package, &[mirror])
            .await
            .unwrap();
        assert_eq!(s.e.package_ids(package).await.unwrap(), [main], "{now}");
    }
    s.e.shutdown().await;
}
