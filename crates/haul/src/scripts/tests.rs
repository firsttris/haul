use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use tower::ServiceExt;

use super::*;
use crate::api::App;
use crate::engine::Engine;
use crate::plugins::PluginManager;

const LONG: Duration = Duration::from_secs(60);

pub(super) struct Setup {
    pub(super) scripts: Scripts,
    pub(super) out: std::path::PathBuf,
    pub(super) dir: tempfile::TempDir,
}

pub(super) async fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    let db = crate::db::connect(&dir.path().join("haul.db"))
        .await
        .unwrap();
    let scripts = Scripts::new(db, Events::new(), dir.path().join("scripts"));
    Setup { scripts, out, dir }
}

impl Setup {
    /// A script with the shell `body`; `$OUT` is the folder the test reads from.
    fn script(&self, name: &str, body: &str) -> Found {
        let file = self.scripts.dir().join(name);
        let text = format!("#!/bin/sh\nOUT='{}'\n{body}\n", self.out.display());
        std::fs::write(&file, text).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        self.scripts.find(name).unwrap()
    }

    fn done(&self) -> std::path::PathBuf {
        self.dir.path().to_path_buf()
    }

    /// Runs the script for a sample event and waits for it to end.
    pub(super) async fn run(&self, script: Found, timeout: Duration) -> RunView {
        let name = script.name.clone();
        let payload = Payload::sample(Event::PackageFinished, &self.done());
        self.scripts.clone().run(script, payload, timeout).await;
        self.scripts.runs(&name).await.unwrap().remove(0)
    }
}

fn gone(pid: i32) -> bool {
    // A process that was killed but not yet collected is a zombie, and gone enough.
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat
            .rsplit(')')
            .next()
            .is_some_and(|s| s.trim_start().starts_with('Z')),
        Err(_) => true,
    }
}

#[tokio::test]
async fn a_script_that_runs_too_long_is_killed_with_everything_it_started() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let s = setup().await;
    let script = s.script("slow.sh", "sleep 300 &\necho $! > \"$OUT/pid\"\nwait");
    let started = std::time::Instant::now();
    let run = s.run(script, Duration::from_secs(1)).await;
    assert_eq!(run.outcome, "timeout");
    assert_eq!(run.exit_code, None);
    assert!(started.elapsed() < Duration::from_secs(10));
    let pid: i32 = std::fs::read_to_string(s.out.join("pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    for _ in 0..100 {
        if gone(pid) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the child of the script (pid {pid}) is still running");
}

#[tokio::test]
async fn a_non_zero_exit_and_its_output_are_recorded() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let s = setup().await;
    let script = s.script("fails.sh", "echo out; echo err >&2; exit 4");
    let run = s.run(script, LONG).await;
    assert_eq!(run.outcome, "failed");
    assert_eq!(run.exit_code, Some(4));
    assert_eq!(run.event, "package.finished");
    assert!(run.test);
    assert!(
        run.output.contains("out") && run.output.contains("err"),
        "{}",
        run.output
    );
    let ok = s.script("works.sh", "exit 0");
    let run = s.run(ok, LONG).await;
    assert_eq!((run.outcome.as_str(), run.exit_code), ("ok", Some(0)));
}

#[tokio::test]
async fn only_the_last_lines_of_the_output_are_kept() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let s = setup().await;
    let script = s.script(
        "chatty.sh",
        "i=0; while [ $i -lt 500 ]; do i=$((i+1)); echo \"line $i\"; done",
    );
    let run = s.run(script, LONG).await;
    let lines: Vec<&str> = run.output.lines().collect();
    assert_eq!(lines.len(), 200);
    assert_eq!(lines.first(), Some(&"line 301"));
    assert_eq!(lines.last(), Some(&"line 500"));
}

#[tokio::test]
async fn a_script_that_cannot_start_is_an_error() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let s = setup().await;
    let script = s.script("broken.sh", "");
    std::fs::write(&script.path, "#!/no/such/interpreter\n").unwrap();
    let run = s.run(script, LONG).await;
    assert_eq!(run.outcome, "error");
    assert_eq!(run.exit_code, None);
    assert!(!run.output.is_empty());
}

#[tokio::test]
async fn a_script_that_never_reads_its_input_is_fine() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let s = setup().await;
    let script = s.script("deaf.sh", "exit 0");
    let run = s.run(script, LONG).await;
    assert_eq!(run.outcome, "ok");
}

#[tokio::test]
async fn a_child_that_keeps_the_pipes_does_not_hold_the_run_up() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let s = setup().await;
    let script = s.script("daemon.sh", "sleep 20 &\necho started");
    let started = std::time::Instant::now();
    let run = s.run(script, LONG).await;
    assert_eq!(run.outcome, "ok");
    assert!(run.output.contains("started"));
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn the_last_ten_runs_are_kept() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let s = setup().await;
    let script = s.script("often.sh", "echo \"$HAUL_EVENT\"");
    for _ in 0..12 {
        s.run(script.clone(), LONG).await;
    }
    let runs = s.scripts.runs("often.sh").await.unwrap();
    assert_eq!(runs.len(), 10);
    assert!(runs[0].id > runs[9].id, "newest first");
}

#[tokio::test]
async fn a_name_only_picks_from_the_folder() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let s = setup().await;
    s.script("ok.sh", "exit 0");
    std::fs::write(s.scripts.dir().join("plain.txt"), "no").unwrap();
    std::fs::write(s.scripts.dir().join(".hidden"), "no").unwrap();
    std::fs::create_dir(s.scripts.dir().join("folder")).unwrap();
    std::fs::write(s.dir.path().join("outside.sh"), "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(
        s.dir.path().join("outside.sh"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let names: Vec<(String, bool)> = s
        .scripts
        .discover()
        .into_iter()
        .map(|f| (f.name, f.executable))
        .collect();
    assert_eq!(
        names,
        vec![("ok.sh".into(), true), ("plain.txt".into(), false)]
    );
    for bad in [
        "../outside.sh",
        "../scripts/ok.sh",
        "/etc/passwd",
        "folder",
        ".hidden",
        "",
    ] {
        assert!(s.scripts.find(bad).is_none(), "{bad}");
    }
    assert!(s.scripts.find("ok.sh").is_some());
}

#[test]
fn the_time_is_utc_iso_8601() {
    assert_eq!(payload::iso_time(0), "1970-01-01T00:00:00Z");
    assert_eq!(payload::iso_time(1_700_000_000_999), "2023-11-14T22:13:20Z");
}

#[test]
fn a_sample_is_flagged_and_has_what_its_event_has() {
    let done = Path::new("/downloads/done");
    let file: serde_json::Value =
        serde_json::from_str(&Payload::sample(Event::DownloadFailed, done).json()).unwrap();
    assert_eq!(file["version"], 1);
    assert_eq!(file["test"], true);
    assert_eq!(file["file"]["name"], "sample.bin");
    assert!(file["error"].is_string());
    let package: serde_json::Value =
        serde_json::from_str(&Payload::sample(Event::PackageFinished, done).json()).unwrap();
    assert!(package.get("file").is_none() && package.get("error").is_none());
    assert_eq!(
        package["package"]["folder"],
        "/downloads/done/Sample package"
    );
    let sample = Payload::sample(Event::HosterLimit, done);
    assert!(sample.message.is_none());
    let limit: serde_json::Value = serde_json::from_str(&sample.json()).unwrap();
    assert_eq!(limit["event"], "hoster.limit");
    assert_eq!(limit["hoster"], "example");
    assert!(limit["error"].is_string());
    assert!(limit.get("file").is_none() && limit.get("message").is_none());
    assert!(sample
        .env()
        .contains(&("HAUL_HOSTER", "example".to_string())));
}

/// The settings page: choose, test, and never reach outside the folder.
#[tokio::test]
async fn the_api_enables_and_tests_only_scripts_that_exist() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let defaults = crate::config::Defaults {
        config_dir: dir.path().join("config"),
        tmp_dir: dir.path().join("tmp"),
        done_dir: dir.path().join("done"),
        listen: "127.0.0.1:0".parse().unwrap(),
        app_secret: Some("test".into()),
    };
    let mut cfg = crate::config::Config::from_env_with(defaults).unwrap();
    cfg.config_dir = dir.path().join("config");
    cfg.cnl_listen = None;
    cfg.initial_user = None;
    cfg.desktop_token = Some("t".into());
    std::fs::create_dir_all(&cfg.config_dir).unwrap();
    let db = crate::db::connect(&cfg.db_path()).await.unwrap();
    let events = Events::new();
    let captchas = Arc::new(crate::captcha::Captchas::new(events.clone()));
    let engine = Engine::new(db, cfg, Arc::new(PluginManager::new(vec![], None)), events)
        .await
        .unwrap();
    let out = dir.path().join("test-ran");
    let script = engine.cfg.scripts_dir().join("mine.sh");
    std::fs::write(&script, format!("#!/bin/sh\ncat > '{}'\n", out.display())).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let plain = engine.cfg.scripts_dir().join("plain.sh");
    std::fs::write(&plain, "#!/bin/sh\n").unwrap();

    let r = axum::Router::new().nest(
        "/api",
        crate::api::router(Arc::new(App {
            engine: engine.clone(),
            captchas,
            login_limiter: Default::default(),
            setup_code: Default::default(),
        })),
    );
    let send = |method: Method, uri: &str, body: &str, cookie: Option<&str>| {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(c) = cookie {
            req = req.header(header::COOKIE, c);
        }
        r.clone()
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
    };
    let login = send(Method::POST, "/api/auth/desktop", r#"{"token":"t"}"#, None)
        .await
        .unwrap();
    let cookie = login.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let call = |method: Method, uri: &str, body: &str| send(method, uri, body, Some(&cookie));

    // Not logged in: nothing.
    let anon = send(Method::GET, "/api/scripts", "", None).await.unwrap();
    assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);

    let listed = call(Method::GET, "/api/scripts", "").await.unwrap();
    let body = axum::body::to_bytes(listed.into_body(), usize::MAX)
        .await
        .unwrap();
    let list: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let names: Vec<&str> = list["scripts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["mine.sh", "plain.sh"]);
    assert_eq!(list["scripts"][0]["enabled"], false);
    assert_eq!(list["scripts"][1]["executable"], false);
    assert_eq!(list["events"].as_array().unwrap().len(), 11);

    let choose = |name: &str, body: &str| call(Method::PUT, &format!("/api/scripts/{name}"), body);
    let on = r#"{"enabled": true, "events": ["package.finished", "extract.failed"]}"#;
    assert_eq!(
        choose("mine.sh", on).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        choose("plain.sh", on).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        choose("gone.sh", on).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        choose("..%2Fconfig%2Fhaul.db", on).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    let bad = r#"{"enabled": true, "events": ["rm -rf"]}"#;
    assert_eq!(
        choose("mine.sh", bad).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    let stored: (bool, String) =
        sqlx::query_as("SELECT enabled, events FROM scripts WHERE name = 'mine.sh'")
            .fetch_one(&engine.db)
            .await
            .unwrap();
    assert_eq!(
        stored,
        (true, "package.finished,extract.failed".to_string())
    );

    // Test: the first event the script listens to, sent as a sample.
    let started = call(Method::POST, "/api/scripts/mine.sh/test", "")
        .await
        .unwrap();
    assert_eq!(started.status(), StatusCode::ACCEPTED);
    for _ in 0..100 {
        if out.exists() && !engine.scripts.runs("mine.sh").await.unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let sent: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(
        (sent["event"].as_str(), sent["test"].as_bool()),
        (Some("package.finished"), Some(true))
    );
    let run = &engine.scripts.runs("mine.sh").await.unwrap()[0];
    assert!(run.test && run.outcome == "ok");
    let refused = call(Method::POST, "/api/scripts/plain.sh/test", "")
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    engine.shutdown().await;
}
