//! Downloads end to end against a local server, and the helpers for the tests of the engine.

use std::sync::atomic::Ordering;

use crate::db::Download;

use axum::body::Body;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use futures::StreamExt;

use super::*;

/// Serves `data` at `/file.bin` with Range support, slowly enough to pause mid-way.
/// `requests` counts the requests to `/file.bin`.
pub(super) async fn range_server(data: Arc<Vec<u8>>, requests: Arc<AtomicU64>) -> String {
    let app = axum::Router::new()
        .route(
            "/file.bin",
            get(move |headers: HeaderMap| {
                let data = data.clone();
                requests.fetch_add(1, Ordering::SeqCst);
                async move {
                    let len = data.len();
                    let (start, end) = headers
                        .get(header::RANGE)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.strip_prefix("bytes="))
                        .and_then(|v| v.split_once('-'))
                        .map(|(a, b)| (a.parse().unwrap_or(0), b.parse().unwrap_or(len - 1)))
                        .unwrap_or((0, len - 1));
                    let slice = data[start..=end].to_vec();
                    let stream = futures::stream::iter(
                        slice
                            .chunks(64 * 1024)
                            .map(|c| c.to_vec())
                            .collect::<Vec<_>>(),
                    )
                    .then(|c| async move {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                        Ok::<_, std::io::Error>(c)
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
            }),
        )
        .route("/missing.bin", get(|| async { StatusCode::NOT_FOUND }))
        // Like a hoster link from a crypter: only the file id, redirecting to a CDN URL
        // that carries the name but no Content-Disposition.
        .route(
            "/ry772kx58yfh",
            get(|| async { axum::response::Redirect::to("/d/HASH/Movie.2026.part1.rar") }),
        )
        .route(
            "/d/HASH/Movie.2026.part1.rar",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "application/octet-stream")],
                    "Rar!\u{1a}\u{7}\u{1}\u{0}",
                )
            }),
        )
        // A web page that never ends: only its start may be read.
        .route(
            "/endless.html",
            get(|| async {
                let chunk = axum::body::Bytes::from_static(b"<p>Link expired</p>\n");
                let stream = futures::stream::repeat(chunk).map(Ok::<_, std::io::Error>);
                (
                    [(header::CONTENT_TYPE, "text/html")],
                    Body::from_stream(stream),
                )
            }),
        )
        .route(
            "/page.bin",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    "<html><body><h1>Oops!</h1><p>Link expired</p></body></html>",
                )
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

pub(super) async fn engine(dir: &std::path::Path) -> Arc<Engine> {
    engine_with(dir, PluginManager::new(vec![], None)).await
}

pub(crate) async fn engine_with(dir: &std::path::Path, plugins: PluginManager) -> Arc<Engine> {
    let cfg = Config {
        cookie_secure: false,
        forward_auth: None,
        listen: "127.0.0.1:0".parse().unwrap(),
        cnl_listen: None,
        config_dir: dir.join("config"),
        tmp_dir: dir.join("tmp"),
        done_dir: dir.join("done"),
        builtin_plugins: None,
        app_secret: "test".into(),
        initial_user: None,
        user_agent: None,
        cf_solver: None,
        captcha_solver: Default::default(),
        ytdlp: None,
        ytdlp_bundled: None,
        ytdlp_release: None,
        desktop_token: None,
    };
    std::fs::create_dir_all(&cfg.config_dir).unwrap();
    let db = db::connect(&cfg.db_path()).await.unwrap();
    let plugins = Arc::new(plugins);
    let e = Engine::new(db, cfg, plugins, Events::new()).await.unwrap();
    tokio::spawn(e.clone().run());
    e
}

pub(super) async fn wait_for(e: &Engine, id: i64, want: &str) -> Download {
    for _ in 0..600 {
        let d = db::get_download(&e.db, id).await.unwrap().unwrap();
        if d.status == want {
            return d;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("download {id} never reached {want}");
}

#[tokio::test]
async fn extraction_guard_covers_parents_and_children() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    e.extractions
        .progress
        .lock()
        .unwrap()
        .insert("Pkg/Sub".into(), (None, 10));
    for busy in ["Pkg/Sub", "Pkg", "Pkg/Sub/file.rar", ""] {
        assert!(e.extracting_near(busy), "{busy}");
    }
    for free in ["Other", "Pkg/Subway", "Pk"] {
        assert!(!e.extracting_near(free), "{free}");
    }
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn segmented_download_with_pause_and_resume() {
    let data: Arc<Vec<u8>> = Arc::new(
        (0..24 * 1024 * 1024u32)
            .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
            .collect(),
    );
    let base = range_server(data.clone(), Arc::default()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let unlimited = e.settings();
    // About five seconds for the file, so that it is not done when the pause comes late
    let mut limited = unlimited.clone();
    limited.speed_limit_kib = 4096;
    e.update_settings(limited).await.unwrap();

    let pkg = e
        .add_links(AddLinks {
            links: format!("{base}/file.bin\n{base}/missing.bin"),
            package_name: Some("Pkg".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let ids = e.package_ids(pkg).await.unwrap();
    let (file, missing) = (ids[0], ids[1]);

    wait_for(&e, file, status::DOWNLOADING).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    e.pause(&[file]).await.unwrap();
    let paused = db::get_download(&e.db, file).await.unwrap().unwrap();
    assert_eq!(paused.status, status::PAUSED);
    let segments: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM segments WHERE download_id = ?")
        .bind(file)
        .fetch_one(&e.db)
        .await
        .unwrap();
    assert_eq!(segments, 4, "24 MiB with 4 connections → 4 segments");
    assert!(
        paused.bytes_done > 0 && paused.bytes_done < data.len() as i64,
        "{}",
        paused.bytes_done
    );

    e.update_settings(unlimited).await.unwrap();
    e.resume(&[file]).await.unwrap();
    let done = wait_for(&e, file, status::FINISHED).await;
    assert_eq!(done.size, Some(data.len() as i64));
    let written = std::fs::read(dir.path().join("done/Pkg/file.bin")).unwrap();
    assert!(written == *data, "file content differs");
    assert!(!e.tmp_path(file).exists());

    let m = wait_for(&e, missing, status::FAILED).await;
    assert_eq!(m.online, "offline");
    e.shutdown().await;
}

/// Hosters like ddownload allow one connection per file: then the probe request itself
/// must carry the whole download, without a second request.
#[tokio::test(flavor = "multi_thread")]
async fn single_connection_uses_one_request() {
    let data: Arc<Vec<u8>> = Arc::new((0..6 * 1024 * 1024u32).map(|i| i as u8).collect());
    let requests = Arc::new(AtomicU64::new(0));
    let base = range_server(data.clone(), requests.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let mut s = e.settings();
    s.connections_per_file = 1;
    e.update_settings(s).await.unwrap();

    let pkg = e
        .add_links(AddLinks {
            links: format!("{base}/file.bin\n{base}/page.bin\n{base}/endless.html"),
            package_name: Some("One".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let ids = e.package_ids(pkg).await.unwrap();
    wait_for(&e, ids[0], status::FINISHED).await;
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert!(std::fs::read(dir.path().join("done/One/file.bin")).unwrap() == *data);

    // A web page instead of the file is an error, not a finished download.
    let mut reported = 0;
    for _ in 0..100 {
        reported = 0;
        for &id in &ids[1..] {
            let d = db::get_download(&e.db, id).await.unwrap().unwrap();
            if let Some(err) = d.error {
                let err = crate::i18n::german(&err);
                assert!(err.contains("Webseite statt der Datei"), "{err}");
                assert!(err.contains("Link expired"), "{err}");
                assert_ne!(d.status, status::FINISHED);
                reported += 1;
            }
        }
        if reported == 2 {
            e.shutdown().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("HTML responses were not reported ({reported} of 2)");
}

/// RapidGator's free links refuse any Range request (HTTP 400, `X-Error: Unexpected range
/// request`, JD's RapidGatorNet): with `ranges: false` from the plugin the download goes
/// without one.
#[tokio::test(flavor = "multi_thread")]
async fn a_link_without_ranges_is_loaded_without_a_range_header() {
    let ranged = Arc::new(AtomicU64::new(0));
    let app = axum::Router::new().route(
        "/free.bin",
        get({
            let ranged = ranged.clone();
            move |headers: HeaderMap| {
                let ranged = ranged.clone();
                async move {
                    if headers.contains_key(header::RANGE) {
                        ranged.fetch_add(1, Ordering::SeqCst);
                        return Response::builder()
                            .status(StatusCode::BAD_REQUEST)
                            .header("X-Error", "Unexpected range request")
                            .body(Body::empty())
                            .unwrap();
                    }
                    Response::builder()
                        .header(header::CONTENT_LENGTH, 4)
                        .header(
                            header::CONTENT_DISPOSITION,
                            "attachment; filename=\"free.bin\"",
                        )
                        .body(Body::from("DATA"))
                        .unwrap()
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hoster = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let code = format!(
        r#"var __plugin = {{ default: {{ id: "nr", version: 1, matches: [/https?:\/\/nr\.test\//],
            async resolve() {{ return {{ url: "{hoster}/free.bin", maxConnections: 1, ranges: false }}; }},
        }}}};"#
    );
    std::fs::write(plugin_dir.join("nr.js"), code).unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let e = engine_with(dir.path(), plugins).await;
    let pkg = e
        .add_links(AddLinks {
            links: "https://nr.test/f/1".into(),
            package_name: Some("Free".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    let d = wait_for(&e, id, status::FINISHED).await;
    assert_eq!(d.attempts, 0, "{:?}", d.error);
    assert_eq!(ranged.load(Ordering::SeqCst), 0);
    assert_eq!(
        std::fs::read(dir.path().join("done/Free/free.bin")).unwrap(),
        b"DATA"
    );
    e.shutdown().await;
}

/// Click'n'Load links come from any web page: direct links are not probed from the server
/// until the user checks the package.
#[tokio::test(flavor = "multi_thread")]
async fn click_n_load_links_are_not_probed_on_their_own() {
    let requests = Arc::new(AtomicU64::new(0));
    let base = range_server(Arc::new(vec![0u8; 16]), requests.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let pkg = e
        .add_links(AddLinks {
            links: format!("{base}/file.bin"),
            source: Some("cnl".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(requests.load(Ordering::SeqCst), 0);
    e.check_package(pkg).await.unwrap();
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    let d = db::get_download(&e.db, id).await.unwrap().unwrap();
    assert_eq!(d.online, "online");
    e.shutdown().await;
}

/// The file id from a crypter link is only a placeholder: even when the online check
/// marked the link online, the real name from the download wins (here: the CDN URL).
#[tokio::test(flavor = "multi_thread")]
async fn placeholder_name_is_replaced() {
    let base = range_server(Arc::new(vec![0u8; 16]), Arc::default()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let pkg = e
        .add_links(AddLinks {
            links: format!("{base}/ry772kx58yfh"),
            package_name: Some("Crypt".into()),
            start: false,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    // Let the automatic online check finish, then put the download into the state from the
    // log: online, but named after the file id.
    for _ in 0..100 {
        if db::get_download(&e.db, id).await.unwrap().unwrap().online != "unknown" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    sqlx::query("UPDATE downloads SET online = 'online', name = 'ry772kx58yfh' WHERE id = ?")
        .bind(id)
        .execute(&e.db)
        .await
        .unwrap();
    e.start_package(pkg).await.unwrap();
    let d = wait_for(&e, id, status::FINISHED).await;
    assert_eq!(d.name, "Movie.2026.part1.rar");
    assert!(dir.path().join("done/Crypt/Movie.2026.part1.rar").exists());
    e.shutdown().await;
}
