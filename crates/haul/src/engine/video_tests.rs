//! Video downloads end to end, with a fake yt-dlp that answers like the real one.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::engine_tests::{range_server, wait_for};
use super::*;
use crate::ytdlp::args::{Quality, SponsorBlock};

/// Answers `-J` by the link: `video`, `slow` and `busy` are videos, `private` is gone,
/// `playlist` a playlist, anything else no video site; on `broken` it cannot start at all.
/// Downloads write `My Clip [abc].mp4`;
/// `slow` waits for `<dir>/go` first, `busy` fails with HTTP 429. Logs its arguments.
const FAKE: &str = r#"#!/bin/sh
echo "$@" >> "$HAUL_TEST_DIR/calls"
dir=""; url=""; prev=""; probe=""
for a in "$@"; do
  [ "$prev" = "-P" ] && dir="$a"
  [ "$a" = "-J" ] && probe=1
  prev="$a"; url="$a"
done
case "$1" in --version) echo 2026.12.01; exit 0 ;; esac
case "$url" in
  *broken*) echo "/usr/bin/env: 'python3': No such file or directory" >&2; exit 127 ;;
esac
if [ -n "$probe" ]; then
  case "$*" in
    *" -i "*)
      while [ "$1" != "--" ]; do shift; done; shift
      for url in "$@"; do
        case "$url" in
          *private*|*playlist*|*video*|*slow*|*busy*) echo "ERROR: [site] abc: Unable to connect to proxy" >&2 ;;
          *) echo "ERROR: No suitable extractor found for URL $url" >&2 ;;
        esac
      done
      exit 1 ;;
  esac
  case "$url" in
    *private*) echo "ERROR: [site] abc: Private video. Sign in if you've been granted access" >&2; exit 1 ;;
    *playlist*) echo '{"_type": "playlist", "title": "List"}' ;;
    *video*|*slow*|*busy*) echo '{"title": "My Clip", "filesize_approx": 3000}' ;;
    *) echo "ERROR: No suitable extractor found for URL $url" >&2; exit 1 ;;
  esac
  exit 0
fi
case "$url" in
  *busy*) echo "ERROR: [site] abc: HTTP Error 429: Too Many Requests" >&2; exit 1 ;;
esac
echo "[site] abc: Downloading webpage"
echo "HAUL-PROGRESS 1000 3000 NA"
case "$url" in
  *slow*)
    echo $$ > "$HAUL_TEST_DIR/pid"
    while [ ! -e "$HAUL_TEST_DIR/go" ]; do sleep 0.05; done ;;
esac
head -c 3000 /dev/zero > "$dir/My Clip [abc].mp4"
echo "HAUL-PROGRESS 3000 3000 NA"
echo "HAUL-FILE $dir/My Clip [abc].mp4"
"#;

pub(super) struct Setup {
    /// The fake needs `head` and `sleep` from `PATH`, which other tests empty meanwhile.
    _path: tokio::sync::MutexGuard<'static, ()>,
    _dir: tempfile::TempDir,
    pub(super) root: PathBuf,
    pub(super) e: Arc<Engine>,
}

pub(super) async fn setup() -> Setup {
    let path = super::extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let script = FAKE.replace("$HAUL_TEST_DIR", &root.display().to_string());
    let fake = root.join("yt-dlp");
    std::fs::write(&fake, script).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cfg = Config {
        cookie_secure: false,
        forward_auth: None,
        listen: "127.0.0.1:0".parse().unwrap(),
        cnl_listen: None,
        config_dir: root.join("config"),
        tmp_dir: root.join("tmp"),
        done_dir: root.join("done"),
        builtin_plugins: None,
        app_secret: "test".into(),
        initial_user: None,
        user_agent: None,
        cf_solver: None,
        captcha_solver: Default::default(),
        ytdlp: Some(fake),
        ytdlp_bundled: None,
        ytdlp_release: None,
        desktop_token: None,
    };
    std::fs::create_dir_all(&cfg.config_dir).unwrap();
    let db = db::connect(&cfg.db_path()).await.unwrap();
    let plugins = Arc::new(PluginManager::new(vec![], None));
    let e = Engine::new(db, cfg, plugins, Events::new()).await.unwrap();
    tokio::spawn(e.clone().run());
    Setup {
        _path: path,
        _dir: dir,
        root,
        e,
    }
}

pub(super) async fn add(e: &Arc<Engine>, link: &str, start: bool) -> (i64, i64) {
    let pkg = e
        .add_links(AddLinks {
            links: link.into(),
            start,
            ..Default::default()
        })
        .await
        .unwrap();
    (pkg, e.package_ids(pkg).await.unwrap()[0])
}

fn calls(root: &Path) -> String {
    std::fs::read_to_string(root.join("calls")).unwrap_or_default()
}

pub(super) async fn until_checked(e: &Engine, id: i64) -> db::Download {
    for _ in 0..200 {
        let d = db::get_download(&e.db, id).await.unwrap().unwrap();
        if d.kind.is_some() && d.online != "unknown" {
            return d;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("download {id} was never checked");
}

#[tokio::test]
async fn a_video_link_is_found_named_and_downloaded() {
    let s = setup().await;
    let (pkg, id) = add(&s.e, "https://videos.example/watch?v=video1", false).await;
    let d = until_checked(&s.e, id).await;
    assert_eq!(d.kind.as_deref(), Some(db::KIND_VIDEO));
    assert_eq!(
        (d.name.as_str(), d.size, d.online.as_str()),
        ("My Clip", Some(3000), "online")
    );
    let p = db::get_package(&s.e.db, pkg).await.unwrap().unwrap();
    assert_eq!(
        (p.name.as_str(), p.target_dir.as_str()),
        ("My Clip", "My Clip")
    );

    s.e.start_package(pkg).await.unwrap();
    let d = wait_for(&s.e, id, status::FINISHED).await;
    assert_eq!((d.name.as_str(), d.size), ("My Clip [abc].mp4", Some(3000)));
    assert!(s.root.join("done/My Clip/My Clip [abc].mp4").is_file());
    assert!(!s.root.join(format!("tmp/{id}.video")).exists());
    s.e.shutdown().await;
}

/// The kinds of a package's downloads once all are finished.
async fn kinds_when_finished(e: &Engine, pkg: i64) -> Vec<Option<String>> {
    for id in e.package_ids(pkg).await.unwrap() {
        wait_for(e, id, status::FINISHED).await;
    }
    let downloads = db::package_downloads(&e.db, pkg).await.unwrap();
    downloads.into_iter().map(|d| d.kind).collect()
}

/// yt-dlp needs over a second for its start alone: a package of files asks it once, a video
/// among them is still found.
#[tokio::test]
async fn files_of_a_package_are_shown_to_yt_dlp_together() {
    let s = setup().await;
    let base = range_server(Arc::new(vec![7; 1000]), Default::default()).await;
    let files: Vec<String> = (0..12).map(|i| format!("{base}/file.bin?n={i}")).collect();
    let links = format!("{}\nhttps://videos.example/video9", files.join("\n"));
    let (pkg, _) = add(&s.e, &links, true).await;
    let kinds = kinds_when_finished(&s.e, pkg).await;
    let count = |kind| kinds.iter().filter(|k| k.as_deref() == Some(kind)).count();
    assert_eq!((count(db::KIND_FILE), count(db::KIND_VIDEO)), (12, 1));
    let calls = calls(&s.root);
    let probes = calls.lines().filter(|c| c.contains("-J")).count();
    assert_eq!(probes, 2, "{calls}");

    // The online check in the link grabber as well.
    let (other, _) = add(&s.e, &files.join("\n"), false).await;
    s.e.check_package(other).await.unwrap();
    let calls = self::calls(&s.root);
    let probes = calls.lines().filter(|c| c.contains("-J")).count();
    assert_eq!(probes, 3, "{calls}");
    s.e.shutdown().await;
}

#[tokio::test]
async fn settings_choose_quality_and_sponsorblock() {
    let s = setup().await;
    let mut settings = s.e.settings();
    settings.video_quality = Quality::Audio;
    settings.video_sponsorblock = SponsorBlock::Remove;
    settings.speed_limit_kib = 500;
    s.e.update_settings(settings).await.unwrap();
    let (_, id) = add(&s.e, "https://videos.example/video2", true).await;
    wait_for(&s.e, id, status::FINISHED).await;
    let download = calls(&s.root)
        .lines()
        .find(|l| l.contains("--progress-template"))
        .unwrap()
        .to_string();
    assert!(download.contains("--limit-rate 500K"), "{download}");
    assert!(download.contains("--no-playlist"), "{download}");
    if crate::ytdlp::ffmpeg().is_some() {
        assert!(download.contains("-x --audio-format m4a"), "{download}");
        assert!(
            download.contains("--sponsorblock-remove sponsor,selfpromo,interaction"),
            "{download}"
        );
    } else {
        assert!(download.contains("-f ba[ext=m4a]/ba/b"), "{download}");
    }
    s.e.shutdown().await;
}

#[tokio::test]
async fn other_links_go_the_usual_way() {
    let base = range_server(Arc::new(vec![7u8; 64]), Arc::default()).await;
    let s = setup().await;
    let (_, id) = add(&s.e, &format!("{base}/file.bin"), true).await;
    let d = wait_for(&s.e, id, status::FINISHED).await;
    assert_eq!(d.kind.as_deref(), Some(db::KIND_FILE));
    assert!(s.root.join("done/file/file.bin").is_file());
    // Looked at once by yt-dlp, never downloaded by it.
    assert_eq!(calls(&s.root).matches("-J").count(), 1);
    assert!(!calls(&s.root).contains("--progress-template"));
    s.e.shutdown().await;
}

#[tokio::test]
async fn a_private_video_is_offline_and_a_playlist_not_supported() {
    let s = setup().await;
    let (_, gone) = add(&s.e, "https://videos.example/private", true).await;
    let (_, list) = add(&s.e, "https://videos.example/playlist?list=1", true).await;
    let d = wait_for(&s.e, gone, status::FAILED).await;
    assert_eq!(d.online, "offline");
    assert!(crate::i18n::plain(d.error.as_deref().unwrap()).contains("Private video"));
    let d = wait_for(&s.e, list, status::FAILED).await;
    assert!(d.error.unwrap().contains("server_video_playlist"));
    s.e.shutdown().await;
}

#[tokio::test]
async fn too_many_requests_waits() {
    let s = setup().await;
    let (_, id) = add(&s.e, "https://videos.example/busy", true).await;
    let d = wait_for(&s.e, id, status::QUEUED).await;
    for _ in 0..100 {
        let d = db::get_download(&s.e.db, id).await.unwrap().unwrap();
        if let Some(at) = d.retry_at {
            let wait = at - crate::util::now_ms();
            assert!(wait > 10 * 60 * 1000, "{wait}");
            assert_eq!(d.attempts, 0);
            assert!(crate::i18n::plain(d.error.as_deref().unwrap()).contains("429"));
            s.e.shutdown().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never waited: {d:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_stops_yt_dlp_and_resume_finishes() {
    let s = setup().await;
    let (_, id) = add(&s.e, "https://videos.example/slow", true).await;
    wait_for(&s.e, id, status::DOWNLOADING).await;
    let pid_file = s.root.join("pid");
    for _ in 0..200 {
        if pid_file.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    s.e.pause(&[id]).await.unwrap();
    wait_for(&s.e, id, status::PAUSED).await;
    // SAFETY: signal 0 only asks whether the process is there.
    let alive = |pid| unsafe { libc::kill(pid, 0) } == 0;
    for _ in 0..200 {
        if !alive(pid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!alive(pid), "yt-dlp still runs after pause");
    let d = db::get_download(&s.e.db, id).await.unwrap().unwrap();
    assert_eq!(d.bytes_done, 1000);

    std::fs::write(s.root.join("go"), "").unwrap();
    s.e.resume(&[id]).await.unwrap();
    wait_for(&s.e, id, status::FINISHED).await;
    s.e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_video_removes_its_pieces() {
    let s = setup().await;
    let (_, id) = add(&s.e, "https://videos.example/slow", true).await;
    wait_for(&s.e, id, status::DOWNLOADING).await;
    let work = s.root.join(format!("tmp/{id}.video"));
    assert!(work.is_dir());
    s.e.delete(&[id]).await.unwrap();
    assert!(!work.exists());
    s.e.shutdown().await;
}

#[tokio::test]
async fn a_video_started_at_once_lands_in_the_renamed_package_folder() {
    let s = setup().await;
    let (pkg, id) = add(&s.e, "https://videos.example/video3", true).await;
    wait_for(&s.e, id, status::FINISHED).await;
    let p = db::get_package(&s.e.db, pkg).await.unwrap().unwrap();
    assert_eq!(p.target_dir, "My Clip");
    assert!(
        s.root.join("done/My Clip/My Clip [abc].mp4").is_file(),
        "not in the package's folder: {:?}",
        std::fs::read_dir(s.root.join("done"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect::<Vec<_>>()
    );
    s.e.shutdown().await;
}

#[tokio::test]
async fn a_yt_dlp_that_cannot_run_does_not_turn_files_into_videos() {
    let base = range_server(Arc::new(vec![7u8; 64]), Arc::default()).await;
    let s = setup().await;
    let (_, id) = add(&s.e, &format!("{base}/file.bin?broken"), true).await;
    let mut d = db::get_download(&s.e.db, id).await.unwrap().unwrap();
    for _ in 0..400 {
        if d.status == status::FINISHED || d.error.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
        d = db::get_download(&s.e.db, id).await.unwrap().unwrap();
    }
    assert_ne!(d.kind.as_deref(), Some(db::KIND_VIDEO), "{d:?}");
    assert_eq!(d.status, status::FINISHED, "{d:?}");
    assert!(s.root.join("done/file/file.bin").is_file());
    s.e.shutdown().await;
}

#[tokio::test]
async fn a_video_started_slowly_gets_the_slow_limit() {
    let s = setup().await;
    let mut settings = s.e.settings();
    (settings.speed_limit_kib, settings.slow_limit_kib) = (500, 200);
    s.e.update_settings(settings).await.unwrap();
    s.e.switch_speed(true).await.unwrap();
    let (_, id) = add(&s.e, "https://videos.example/video2", true).await;
    wait_for(&s.e, id, status::FINISHED).await;
    let calls = calls(&s.root);
    assert!(calls.contains("--limit-rate 200K"), "{calls}");
    s.e.shutdown().await;
}
