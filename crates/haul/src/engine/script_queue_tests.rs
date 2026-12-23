//! Scripts and the queue: the start and the end of a package and of the whole queue.

use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;

use super::engine_tests::{engine_with, range_server, wait_for};
use super::script_tests::{appears, choose, data, script, settle};
use super::{AddLinks, Engine};
use crate::db::status;
use crate::plugins::PluginManager;

/// Appends the event, and for the queue's events what the script saw: the files in the done folder.
const LOG: &str = r#"echo "$HAUL_EVENT" >> "$OUT/events"
case "$HAUL_EVENT" in queue.*) cat > "$OUT/$HAUL_EVENT.json"; env | grep '^HAUL_' | sort > "$OUT/$HAUL_EVENT.env"; find . -type f | sort > "$OUT/$HAUL_EVENT.files"; touch "$OUT/$HAUL_EVENT.done";; esac"#;

fn count(out: &Path, event: &str) -> usize {
    std::fs::read_to_string(out.join("events"))
        .unwrap_or_default()
        .lines()
        .filter(|l| *l == event)
        .count()
}

async fn add(e: &Arc<Engine>, base: &str, name: &str, files: &[&str]) -> i64 {
    let links: Vec<String> = files.iter().map(|f| format!("{base}/{f}")).collect();
    let pkg = e
        .add_links(AddLinks {
            links: links.join("\n"),
            package_name: Some(name.into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    for id in e.package_ids(pkg).await.unwrap() {
        wait_for(e, id, status::FINISHED).await;
    }
    pkg
}

#[tokio::test(flavor = "multi_thread")]
async fn the_queue_and_its_packages_tell_when_they_start_and_end() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let base = range_server(data(), Arc::new(AtomicU64::new(0))).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "log.sh", LOG);
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(
        &e,
        "log.sh",
        true,
        "queue.started,package.started,download.started,download.finished,package.finished,queue.finished",
    )
    .await;

    add(&e, &base, "First", &["file.bin"]).await;
    appears(out.join("queue.finished.done")).await;
    settle().await;
    for (event, n) in [
        ("queue.started", 1),
        ("package.started", 1),
        ("download.started", 1),
        ("download.finished", 1),
        ("package.finished", 1),
        ("queue.finished", 1),
    ] {
        assert_eq!(
            count(&out, event),
            n,
            "{event}\n{:?}",
            std::fs::read_to_string(out.join("events"))
        );
    }
    // The queue's events belong to no package, and the files were already there.
    let json: serde_json::Value =
        serde_json::from_str(&appears(out.join("queue.finished.json")).await).unwrap();
    assert_eq!(json["event"], "queue.finished");
    assert!(
        json.get("package").is_none() && json.get("file").is_none(),
        "{json}"
    );
    let env = appears(out.join("queue.finished.env")).await;
    assert!(env.contains("HAUL_EVENT=queue.finished"), "{env}");
    assert!(
        !env.contains("HAUL_PACKAGE") && !env.contains("HAUL_PATH"),
        "{env}"
    );
    assert!(appears(out.join("queue.finished.files"))
        .await
        .contains("First/file.bin"));

    // A second round is a new start and a new end.
    std::fs::remove_file(out.join("queue.finished.done")).unwrap();
    add(&e, &base, "Second", &["file.bin"]).await;
    appears(out.join("queue.finished.done")).await;
    settle().await;
    assert_eq!(count(&out, "queue.started"), 2);
    assert_eq!(count(&out, "package.started"), 2);
    assert_eq!(count(&out, "queue.finished"), 2);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_package_starts_once_for_all_its_files() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let base = range_server(data(), Arc::new(AtomicU64::new(0))).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "log.sh", LOG);
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(
        &e,
        "log.sh",
        true,
        "package.started,download.started,package.finished",
    )
    .await;
    // One file only is served; the same link twice makes two downloads of one package.
    let pkg = e
        .add_links(AddLinks {
            links: format!("{base}/file.bin?a=1\n{base}/file.bin?a=2"),
            package_name: Some("Two".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    for id in e.package_ids(pkg).await.unwrap() {
        wait_for(&e, id, status::FINISHED).await;
    }
    for _ in 0..100 {
        if count(&out, "package.finished") == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    settle().await;
    assert_eq!(count(&out, "download.started"), 2);
    assert_eq!(count(&out, "package.started"), 1);
    assert_eq!(count(&out, "package.finished"), 1);
    e.shutdown().await;
}

/// The events reach the scripts in the order they happened, and one event's scripts are done
/// before the next event's start, even when a script is slow.
#[tokio::test(flavor = "multi_thread")]
async fn events_run_in_the_order_they_happened_one_after_the_other() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let base = range_server(data(), Arc::new(AtomicU64::new(0))).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(
        dir.path(),
        &out,
        "slow.sh",
        r#"echo "start $HAUL_EVENT" >> "$OUT/order"
sleep 0.3
echo "end $HAUL_EVENT" >> "$OUT/order"
case "$HAUL_EVENT" in queue.finished) touch "$OUT/done";; esac"#,
    );
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(
        &e,
        "slow.sh",
        true,
        "queue.started,package.started,download.started,download.finished,package.finished,queue.finished",
    )
    .await;
    let pkg = e
        .add_links(AddLinks {
            links: format!("{base}/file.bin?a=1\n{base}/file.bin?a=2"),
            package_name: Some("Two".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    for id in e.package_ids(pkg).await.unwrap() {
        wait_for(&e, id, status::FINISHED).await;
    }
    appears(out.join("done")).await;
    let order = std::fs::read_to_string(out.join("order")).unwrap();
    let lines: Vec<&str> = order.lines().collect();
    // 8 events with two files: queue, package, 2 x (started, finished), package, queue.
    assert_eq!(lines.len(), 16, "{order}");
    // Never two at once: every start is followed by its own end.
    for pair in lines.chunks(2) {
        assert_eq!(
            pair[0].replace("start ", ""),
            pair[1].replace("end ", ""),
            "{order}"
        );
        assert!(
            pair[0].starts_with("start ") && pair[1].starts_with("end "),
            "{order}"
        );
    }
    let events: Vec<&str> = lines.iter().step_by(2).map(|l| &l[6..]).collect();
    assert_eq!(
        &events[..2],
        ["queue.started", "package.started"],
        "{order}"
    );
    assert_eq!(
        &events[6..],
        ["package.finished", "queue.finished"],
        "{order}"
    );
    for e in &events[2..6] {
        assert!(e.starts_with("download."), "{order}");
    }
    // Each file starts before it finishes.
    let first = |name: &str| events.iter().position(|e| *e == name).unwrap();
    assert!(
        first("download.started") < first("download.finished"),
        "{order}"
    );
    e.shutdown().await;
}

/// The file saved first can be the one told last: the package waits for it all the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_is_finished_only_after_all_its_files_are_told() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let base = range_server(data(), Arc::new(AtomicU64::new(0))).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "log.sh", LOG);
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let events = "download.finished,package.finished,queue.finished";
    choose(&e, "log.sh", true, events).await;
    *e.script_state.stall.lock().unwrap() = Some(Duration::from_secs(1));
    add(&e, &base, "Two", &["file.bin?a=1", "file.bin?a=2"]).await;
    appears(out.join("queue.finished.done")).await;
    settle().await;
    let order = std::fs::read_to_string(out.join("events")).unwrap();
    assert_eq!(
        order.lines().collect::<Vec<_>>(),
        [
            "download.finished",
            "download.finished",
            "package.finished",
            "queue.finished"
        ]
    );
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paused_download_keeps_the_queue_open() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let base = range_server(data(), Arc::new(AtomicU64::new(0))).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "log.sh", LOG);
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(&e, "log.sh", true, "queue.started,queue.finished").await;
    let parked = sqlx::query(
        "INSERT INTO packages(name, target_dir, collector, created_at) VALUES ('Parked', 'Parked', 0, 0)",
    )
    .execute(&e.db)
    .await
    .unwrap()
    .last_insert_rowid();
    let paused = sqlx::query(
        "INSERT INTO downloads(package_id, url, status, name, created_at)
         VALUES (?, 'https://x.test/p', ?, 'p.bin', 0)",
    )
    .bind(parked)
    .bind(status::PAUSED)
    .execute(&e.db)
    .await
    .unwrap()
    .last_insert_rowid();
    add(&e, &base, "Done", &["file.bin"]).await;
    appears(out.join("queue.started.done")).await;
    settle().await;
    assert_eq!(count(&out, "queue.finished"), 0, "paused is not finished");

    // Once it is gone, the end is told.
    sqlx::query("DELETE FROM downloads WHERE id = ?")
        .bind(paused)
        .execute(&e.db)
        .await
        .unwrap();
    e.queue_finished_script_event().await;
    appears(out.join("queue.finished.done")).await;
    e.shutdown().await;
}

/// The extraction belongs to the queue: it ends after the archive is unpacked, not before.
#[tokio::test(flavor = "multi_thread")]
async fn the_queue_ends_after_the_extraction() {
    use axum::routing::get;
    let _path = super::extract::PATH_LOCK.lock().await;
    let Some(seven) = super::extract::available_tools()
        .into_iter()
        .map(|t| t.describe())
        .find(|p| p.ends_with("7z") || p.ends_with("7zz") || p.ends_with("7za"))
    else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("film.txt"), "film").unwrap();
    let archive = dir.path().join("film.7z");
    assert!(std::process::Command::new(seven)
        .current_dir(&src)
        .arg("a")
        .arg(&archive)
        .arg("film.txt")
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap()
        .success());
    let bytes = Arc::new(std::fs::read(&archive).unwrap());
    let app = axum::Router::new().route(
        "/film.7z",
        get(move || {
            let bytes = bytes.clone();
            async move { (*bytes).clone() }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(
        dir.path(),
        &out,
        "log.sh",
        r#"echo "$HAUL_EVENT" >> "$OUT/events"
if [ "$HAUL_EVENT" = queue.finished ]; then
  if [ -f Film/film.txt ]; then echo extracted; else echo packed; fi > "$OUT/seen"
  touch "$OUT/queue.finished.done"
fi"#,
    );
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(
        &e,
        "log.sh",
        true,
        "extract.started,package.finished,queue.finished",
    )
    .await;
    let pkg = e
        .add_links(AddLinks {
            links: format!("{base}/film.7z"),
            package_name: Some("Film".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    wait_for(&e, e.package_ids(pkg).await.unwrap()[0], status::FINISHED).await;
    appears(out.join("queue.finished.done")).await;
    settle().await;
    assert_eq!(appears(out.join("seen")).await, "extracted\n");
    assert_eq!(count(&out, "extract.started"), 1);
    assert_eq!(count(&out, "package.finished"), 1);
    assert_eq!(count(&out, "queue.finished"), 1);
    e.shutdown().await;
}

/// A folder link still being expanded is work ahead: its files are about to be queued, so the
/// queue is not finished while it crawls (a script that shuts the machine down would run).
#[tokio::test(flavor = "multi_thread")]
async fn a_crawling_link_keeps_the_queue_open() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let base = range_server(data(), Arc::new(AtomicU64::new(0))).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "log.sh", LOG);
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(&e, "log.sh", true, "queue.started,queue.finished").await;
    let folder = sqlx::query(
        "INSERT INTO packages(name, target_dir, collector, created_at) VALUES ('Folder', 'Folder', 0, 0)",
    )
    .execute(&e.db)
    .await
    .unwrap()
    .last_insert_rowid();
    sqlx::query(
        "INSERT INTO downloads(package_id, url, status, name, created_at)
         VALUES (?, 'https://x.test/folder', ?, 'folder', 0)",
    )
    .bind(folder)
    .bind(status::CRAWLING)
    .execute(&e.db)
    .await
    .unwrap();
    add(&e, &base, "Done", &["file.bin"]).await;
    appears(out.join("queue.started.done")).await;
    settle().await;
    assert_eq!(
        count(&out, "queue.finished"),
        0,
        "a crawling link is not finished"
    );
    e.shutdown().await;
}
