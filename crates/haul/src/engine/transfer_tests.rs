//! Connections a server refuses, and checksums.

use std::sync::atomic::{AtomicU64, Ordering};

use axum::body::Body;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use futures::StreamExt;

use super::engine_tests::{engine, engine_with, range_server, wait_for};
use super::segments::Seg;
use super::transfer::{run_segment, Transfer};
use super::worker::{Failure, Source};
use super::*;

/// A free download server that allows one connection at a time and answers every other one
/// with 503 (fileq.net, 2026-09): the download plans 4 segments, but the refused ones wait
/// for a free slot instead of failing the download (whose link may have cost a captcha).
#[tokio::test(flavor = "multi_thread")]
async fn refused_connections_wait_for_a_free_one() {
    struct Slot(Arc<std::sync::atomic::AtomicUsize>);
    impl Drop for Slot {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }
    let data: Arc<Vec<u8>> = Arc::new((0..21 * 1024 * 1024u32).map(|i| (i % 253) as u8).collect());
    let active = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let refused = Arc::new(AtomicU64::new(0));
    let app = axum::Router::new().route(
        "/file.bin",
        get({
            let (data, active, refused) = (data.clone(), active.clone(), refused.clone());
            move |headers: HeaderMap| {
                let (data, active, refused) = (data.clone(), active.clone(), refused.clone());
                async move {
                    if active.fetch_add(1, Ordering::SeqCst) > 0 {
                        active.fetch_sub(1, Ordering::SeqCst);
                        refused.fetch_add(1, Ordering::SeqCst);
                        return Response::builder().status(503).body(Body::empty()).unwrap();
                    }
                    let slot = Slot(active.clone());
                    // The served connection's answer comes later than the refusals, as from
                    // a busy hoster: the refused segments must still wait for it.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    let len = data.len();
                    let (start, end) = headers
                        .get(header::RANGE)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.strip_prefix("bytes="))
                        .and_then(|v| v.split_once('-'))
                        .map(|(a, b)| (a.parse().unwrap_or(0), b.parse().unwrap_or(len - 1)))
                        .unwrap_or((0, len - 1));
                    let chunks: Vec<Vec<u8>> = data[start..=end]
                        .chunks(64 * 1024)
                        .map(|c| c.to_vec())
                        .collect();
                    // The slot is free again when the body ends or the client goes away.
                    let stream = futures::stream::iter(chunks).then(move |c| {
                        let _hold = &slot;
                        async move {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                            Ok::<_, std::io::Error>(c)
                        }
                    });
                    Response::builder()
                        .status(StatusCode::PARTIAL_CONTENT)
                        .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"))
                        .header(header::CONTENT_LENGTH, end - start + 1)
                        .header(
                            header::CONTENT_DISPOSITION,
                            "attachment; filename=\"file.bin\"",
                        )
                        .body(Body::from_stream(stream))
                        .unwrap()
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    // One segment more than the retries a segment has: each refusal counted as one failed the
    // download, as on a slow CI runner with 4.
    let mut s = e.settings();
    s.connections_per_file = 5;
    e.update_settings(s).await.unwrap();
    let pkg = e
        .add_links(AddLinks {
            links: format!("{base}/file.bin"),
            package_name: Some("Busy".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    let d = wait_for(&e, id, status::FINISHED).await;
    assert_eq!(
        d.attempts, 0,
        "the download itself was retried: {:?}",
        d.error
    );
    assert!(
        refused.load(Ordering::SeqCst) > 0,
        "the server never refused a connection"
    );
    assert!(std::fs::read(dir.path().join("done/Busy/file.bin")).unwrap() == *data);
    e.shutdown().await;
}

/// The hoster's checksum is verified after the download; a wrong one loads the file once
/// more, then fails.
#[tokio::test(flavor = "multi_thread")]
async fn checksum_verified_after_download() {
    use sha2::Digest;
    let data: Arc<Vec<u8>> = Arc::new((0..3 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect());
    let right = hex::encode(sha2::Sha256::digest(data.as_slice()));
    let requests: Arc<AtomicU64> = Arc::default();
    let base = range_server(data.clone(), requests.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let code = format!(
        r#"var __plugin = {{ default: {{ id: "sum", version: 1, matches: [/https?:\/\/sum\.test\//],
            async resolve(link) {{
                const value = link.endsWith("/good") ? "{right}" : "{wrong}";
                return {{ url: "{base}/file.bin", name: link.split("/").pop() + ".bin", hash: {{ type: "sha256", value }} }};
            }},
        }}}};"#,
        wrong = "0".repeat(64)
    );
    std::fs::write(plugin_dir.join("sum.js"), code).unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let e = engine_with(dir.path(), plugins).await;
    let pkg = e
        .add_links(AddLinks {
            links: "https://sum.test/f/good https://sum.test/f/bad".into(),
            package_name: Some("Sum".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let ids = e.package_ids(pkg).await.unwrap();
    let good = wait_for(&e, ids[0], status::FINISHED).await;
    assert_eq!(good.hash_ok, Some(true));
    assert_eq!(
        good.hash.as_deref(),
        Some(format!("sha256:{right}").as_str())
    );
    let json = serde_json::to_value(&good).unwrap();
    assert_eq!(json["hashType"], "sha256");
    assert_eq!(json["hashOk"], true);

    // Wrong: back to the queue with the file deleted, then (without the 10 s backoff)
    // a second complete download, which fails for good.
    let bad = ids[1];
    for _ in 0..200 {
        let d = db::get_download(&e.db, bad).await.unwrap().unwrap();
        if d.status == status::QUEUED && d.hash_ok == Some(false) {
            assert!(
                d.error.as_deref().unwrap_or("").contains("SHA256"),
                "{:?}",
                d.error
            );
            assert!(!e.tmp_path(bad).exists());
            sqlx::query("UPDATE downloads SET retry_at = NULL WHERE id = ?")
                .bind(bad)
                .execute(&e.db)
                .await
                .unwrap();
            e.wake();
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let failed = wait_for(&e, bad, status::FAILED).await;
    assert!(
        failed.error.as_deref().unwrap_or("").contains("SHA256"),
        "{:?}",
        failed.error
    );
    assert!(!dir.path().join("done/Sum/bad.bin").exists());

    // Checking off (JD HashCheckEnabled): the same wrong checksum is not verified.
    e.update_settings(Settings {
        verify_checksums: false,
        ..e.settings()
    })
    .await
    .unwrap();
    let pkg = e
        .add_links(AddLinks {
            links: "https://sum.test/f/unchecked".into(),
            package_name: Some("Off".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    let d = wait_for(&e, id, status::FINISHED).await;
    assert_eq!(d.hash_ok, None);
    assert!(dir.path().join("done/Off/file.bin").is_file());

    // Another check holds the one slot: the finished download waits ("hashWait"), then
    // verifies once the slot is free.
    e.update_settings(Settings {
        verify_checksums: true,
        ..e.settings()
    })
    .await
    .unwrap();
    let slot = e.hash_checks.acquire().await.unwrap();
    let pkg = e
        .add_links(AddLinks {
            links: "https://sum.test/f/good".into(),
            package_name: Some("Turn".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    let phase = || {
        e.active
            .lock()
            .unwrap()
            .get(&id)
            .map(|a| a.progress.phase.load(Ordering::Relaxed))
    };
    let mut waited = false;
    for _ in 0..400 {
        if phase() == Some(PHASE_HASH_WAIT) {
            waited = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(waited, "never waited for the check slot");
    assert_eq!(phase_name(PHASE_HASH_WAIT), Some("hashWait"));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(phase(), Some(PHASE_HASH_WAIT));
    drop(slot);
    let d = wait_for(&e, id, status::FINISHED).await;
    assert_eq!(d.hash_ok, Some(true));
    e.shutdown().await;
}

/// A download of one segment of `size` bytes, written to `path`.
fn transfer(engine: &Arc<Engine>, id: i64, url: String, path: PathBuf, size: u64) -> Transfer {
    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    Transfer {
        id,
        engine: engine.clone(),
        source: Arc::new(Source {
            client: reqwest::Client::new(),
            proxy: None,
            url,
            headers: Default::default(),
            no_ranges: false,
        }),
        path,
        segs: Mutex::new(vec![Arc::new(Seg::new(0, 0, Some(size), 0))]),
        conns: 1,
        taken_over: Default::default(),
        queue: Default::default(),
        taking: Default::default(),
        fixed: true.into(),
        progress: Arc::default(),
        cancel: CancellationToken::new(),
        ranges: true,
        file: Arc::new(file),
        sync_failed: Default::default(),
        faked_sync_error: None,
        decrypt: None,
    }
}

/// The write that fails is told by the next one or by the flush: its bytes are not there.
#[tokio::test]
async fn bytes_a_full_disk_refused_are_not_counted() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(dir.path()).await;
    let app = axum::Router::new().route("/f", get(|| async { vec![7u8; 1_000_000] }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/f", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let first = client.get(&url).send().await.unwrap();
    let ctx = transfer(&engine, 1, url, "/dev/full".into(), 1_000_000);
    let seg = ctx.segs().remove(0);
    let failure = run_segment(&ctx, &seg, Some(first.into()))
        .await
        .unwrap_err();
    assert!(matches!(failure, Failure::Wait(..)), "{failure:?}");
    assert_eq!(seg.safe.load(Ordering::Relaxed), 0);
    assert_eq!(seg.done.load(Ordering::Relaxed), 0);
    assert_eq!(ctx.progress.done.load(Ordering::Relaxed), 0);
}

/// What was written may be gone after a power cut, although a later sync succeeds.
#[tokio::test(flavor = "multi_thread")]
async fn progress_the_disk_did_not_take_is_not_saved() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let base = range_server(Arc::new(vec![7; 1000]), Arc::default()).await;
    let insert = "INSERT INTO packages(id, name, target_dir, created_at) VALUES (1, 'P', 'P', 0);
         INSERT INTO downloads(id, package_id, url, status, name, created_at)
         VALUES (1, 1, 'http://x.test/f', 'paused', 'f', 0);
         INSERT INTO segments(download_id, idx, start, \"end\", done) VALUES (1, 0, 0, 1000, 0)";
    sqlx::raw_sql(insert).execute(&e.db).await.unwrap();
    let path = dir.path().join("f.part");
    std::fs::write(&path, "").unwrap();
    let saved = async || -> (i64, i64) {
        sqlx::query_as("SELECT s.done, d.bytes_done FROM segments s, downloads d")
            .fetch_one(&e.db)
            .await
            .unwrap()
    };
    for (error, fails, done) in [
        (Some(std::io::ErrorKind::Other), true, 0),
        // The file system cannot: as before.
        (Some(std::io::ErrorKind::InvalidInput), false, 1000),
        (None, false, 1000),
    ] {
        sqlx::raw_sql("UPDATE segments SET done = 0; UPDATE downloads SET bytes_done = 0")
            .execute(&e.db)
            .await
            .unwrap();
        let mut ctx = transfer(&e, 1, format!("{base}/file.bin"), path.clone(), 1000);
        ctx.faked_sync_error = error;
        let ended = Arc::new(ctx).run(None).await;
        assert_eq!(!matches!(ended, Ok(None)), fails, "{ended:?}");
        assert_eq!(saved().await, (done, done), "{error:?}");
    }
    e.shutdown().await;
}
