use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use super::install::{asset, checksum_of};
use super::*;
use crate::engine::extract::PATH_LOCK;

/// A fake yt-dlp: logs its arguments to `<dir>/calls`, answers `--version` with `version`,
/// and runs `on_update` for `-U`.
fn fake(dir: &Path, version: &str, on_update: &str) -> PathBuf {
    let log = dir.join("calls");
    let script = format!(
        "#!/bin/sh\necho \"$@\" >> '{}'\ncase \"$1\" in\n  -U) {on_update} ;;\n  --version) echo {version} ;;\nesac\n",
        log.display()
    );
    let path = dir.join("fake-yt-dlp");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn calls(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("calls"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn ytdlp(
    dir: &Path,
    fixed: Option<PathBuf>,
    bundled: Option<PathBuf>,
    release: Option<String>,
) -> Ytdlp {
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
        ytdlp: fixed,
        ytdlp_bundled: bundled,
        ytdlp_release: release,
        desktop_token: None,
    };
    Ytdlp::new(&cfg, reqwest::Client::new())
}

#[tokio::test]
async fn image_copy_is_installed_and_updated() {
    let dir = tempfile::tempdir().unwrap();
    let bundled = fake(dir.path(), "2026.12.01", "echo 'yt-dlp is up to date'");
    let y = ytdlp(dir.path(), None, Some(bundled), None);
    let s = y.refresh().await;
    let own = dir.path().join("config/bin/yt-dlp");
    assert!(own.is_file());
    assert_eq!(s.path.as_deref(), Some(own.to_str().unwrap()));
    assert_eq!(s.version.as_deref(), Some("2026.12.01"));
    assert!(s.managed && s.checked_at.is_some() && s.error.is_none() && !s.busy);
    assert_eq!(
        calls(dir.path()),
        ["-U --no-config", "--version --no-config"]
    );
    // The next start finds the copy and does not install it again.
    y.refresh().await;
    assert_eq!(calls(dir.path()).len(), 4);
}

#[tokio::test]
async fn a_fixed_program_is_never_updated() {
    let dir = tempfile::tempdir().unwrap();
    let fixed = fake(dir.path(), "2025.01.01", "exit 1");
    let s = ytdlp(dir.path(), Some(fixed), None, None).refresh().await;
    assert_eq!(s.version.as_deref(), Some("2025.01.01"));
    assert!(!s.managed && s.checked_at.is_none() && s.error.is_none());
    assert_eq!(calls(dir.path()), ["--version --no-config"]);
    assert!(!dir.path().join("config/bin/yt-dlp").exists());
}

#[tokio::test]
async fn a_failed_update_keeps_the_program_and_names_the_error() {
    let dir = tempfile::tempdir().unwrap();
    let bundled = fake(
        dir.path(),
        "2026.01.01",
        "echo 'ERROR: Unable to download latest version from https://v.test/x?token=S3cret' >&2; exit 1",
    );
    let s = ytdlp(dir.path(), None, Some(bundled), None).refresh().await;
    assert_eq!(s.version.as_deref(), Some("2026.01.01"));
    assert!(s.checked_at.is_none());
    let error = crate::i18n::plain(s.error.as_deref().unwrap());
    assert!(
        error.contains("Unable to download latest version") && !error.contains("S3cret"),
        "{error}"
    );
}

#[tokio::test]
async fn concurrent_refreshes_update_once() {
    let dir = tempfile::tempdir().unwrap();
    let bundled = fake(dir.path(), "2026.12.01", "sleep 0.3");
    let y = Arc::new(ytdlp(dir.path(), None, Some(bundled), None));
    let (a, b) = tokio::join!(y.refresh(), y.refresh());
    assert_eq!(a.version, b.version);
    let updates = calls(dir.path())
        .iter()
        .filter(|c| c.starts_with("-U"))
        .count();
    assert_eq!(updates, 1);
}

/// Serves `program` and its listing the way a GitHub release does.
async fn release(program: Vec<u8>, sums: String) -> String {
    use axum::routing::get;
    let name = asset().unwrap();
    let app = axum::Router::new()
        .route(
            &format!("/{name}"),
            get(move || async move { program.clone() }),
        )
        .route("/SHA2-256SUMS", get(move || async move { sums.clone() }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn without_the_image_the_release_is_downloaded_and_checked() {
    let dir = tempfile::tempdir().unwrap();
    let program = std::fs::read(fake(dir.path(), "2026.12.02", "true")).unwrap();
    let sum = hex::encode(Sha256::digest(&program));
    let name = asset().unwrap();
    let base = release(program, format!("0000  yt-dlp.tar.gz\n{sum}  {name}\n")).await;
    let s = ytdlp(dir.path(), None, None, Some(base)).refresh().await;
    assert_eq!(s.version.as_deref(), Some("2026.12.02"), "{:?}", s.error);
    assert!(s.managed);
}

#[tokio::test]
async fn a_download_with_the_wrong_checksum_is_not_installed() {
    let _path = PATH_LOCK.lock().await;
    let saved = std::env::var_os("PATH");
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("PATH", dir.path().join("empty"));
    let program = std::fs::read(fake(dir.path(), "1", "true")).unwrap();
    let name = asset().unwrap();
    let base = release(program, format!("{}  {name}\n", "ab".repeat(32))).await;
    let s = ytdlp(dir.path(), None, None, Some(base)).refresh().await;
    std::env::set_var("PATH", saved.unwrap_or_default());
    assert!(s.path.is_none() && s.version.is_none());
    assert!(s.error.unwrap().contains("server_ytdlp_checksum"));
    assert!(!dir.path().join("config/bin/yt-dlp").exists());
}

#[tokio::test]
async fn missing_yt_dlp_is_reported() {
    let _path = PATH_LOCK.lock().await;
    let saved = std::env::var_os("PATH");
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("PATH", dir.path().join("empty"));
    let s = ytdlp(dir.path(), None, None, None).refresh().await;
    std::env::set_var("PATH", saved.unwrap_or_default());
    assert!(s.path.is_none());
    assert!(s.error.unwrap().contains("server_ytdlp_missing"));
}

#[test]
fn checksum_listing() {
    let sums = "AB12  yt-dlp\nCD34 *yt-dlp_linux\n";
    assert_eq!(checksum_of(sums, "yt-dlp_linux").as_deref(), Some("cd34"));
    assert_eq!(checksum_of(sums, "yt-dlp").as_deref(), Some("ab12"));
    assert_eq!(checksum_of(sums, "yt-dlp_macos"), None);
}

#[tokio::test]
async fn a_cancelled_refresh_does_not_stay_busy() {
    // `POST /api/ytdlp/update` runs `refresh` in the request: a closed tab drops it mid-update.
    // Holds the lock so no other test empties `PATH` while the fake runs `sleep`.
    let _path = PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let bundled = fake(dir.path(), "2026.12.01", "sleep 5");
    let y = ytdlp(dir.path(), None, Some(bundled), None);
    let cut = tokio::time::timeout(std::time::Duration::from_millis(500), y.refresh()).await;
    assert!(
        cut.is_err(),
        "the update should still run when cut off: {cut:?}"
    );
    assert!(
        !y.state().busy,
        "state stays busy after a cancelled refresh"
    );
}

/// A release server that answers with headers and then sends nothing more.
async fn stalled_release() -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let head = "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n";
                sock.write_all(head.as_bytes()).await.unwrap();
                std::future::pending::<()>().await;
                drop(sock);
            });
        }
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn a_stalled_download_does_not_hang_the_refresh() {
    let _path = PATH_LOCK.lock().await;
    let saved = std::env::var_os("PATH");
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("PATH", dir.path().join("empty"));
    let base = stalled_release().await;
    let y = ytdlp(dir.path(), None, None, Some(base));
    let done = tokio::time::timeout(std::time::Duration::from_secs(10), y.refresh()).await;
    std::env::set_var("PATH", saved.unwrap_or_default());
    let s = done.expect("refresh still waits for the stalled download");
    assert!(s.error.is_some() && !s.busy);
}

/// Haul runs for weeks: its yt-dlp is updated all the same, but not under a video that loads.
#[tokio::test]
async fn a_running_haul_updates_yt_dlp_between_videos() {
    let dir = tempfile::tempdir().unwrap();
    let bundled = fake(dir.path(), "2026.12.01", "true");
    let y = Arc::new(ytdlp(dir.path(), None, Some(bundled), None));
    let updates = || {
        let calls = calls(dir.path());
        calls.iter().filter(|c| c.starts_with("-U")).count()
    };
    y.refresh().await;
    let loading = y.program().await.unwrap();
    let ms = Duration::from_millis;
    let this = y.clone();
    let keeper = tokio::spawn(async move { this.keep_current_every(ms(50), ms(20)).await });
    tokio::time::sleep(ms(600)).await;
    // The one on start; then the video is in the way.
    assert_eq!(updates(), 2);
    drop(loading);
    for _ in 0..200 {
        if updates() >= 4 {
            break;
        }
        tokio::time::sleep(ms(25)).await;
    }
    assert!(updates() >= 4, "{}", updates());
    keeper.abort();
}
