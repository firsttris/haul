//! Post-processing scripts started by the engine: the events come from where the state is
//! saved, a script never changes a download, and `package.finished` waits for the extraction.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;

use super::engine_tests::{engine_with, range_server, wait_for};
use super::{AddLinks, Engine};
use crate::db::status;
use crate::plugins::PluginManager;

/// A script that runs the shell `body`; `$OUT` is the folder the tests read from.
pub(super) fn script(dir: &Path, out: &Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let file = dir.join("config/scripts").join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        format!("#!/bin/sh\nOUT='{}'\n{body}\n", out.display()),
    )
    .unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub(super) async fn choose(e: &Engine, name: &str, enabled: bool, events: &str) {
    sqlx::query("INSERT INTO scripts(name, enabled, events) VALUES(?, ?, ?)")
        .bind(name)
        .bind(enabled)
        .bind(events)
        .execute(&e.db)
        .await
        .unwrap();
}

/// The file once it exists (scripts write `<name>.done` last).
pub(super) async fn appears(path: PathBuf) -> String {
    for _ in 0..200 {
        if let Ok(text) = std::fs::read_to_string(&path) {
            return text;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{} never appeared", path.display());
}

/// Gives a script that must not run the time it would have needed.
pub(super) async fn settle() {
    tokio::time::sleep(Duration::from_millis(700)).await;
}

async fn runs(e: &Engine, name: &str) -> Vec<crate::scripts::RunView> {
    for _ in 0..200 {
        let runs = e.scripts.runs(name).await.unwrap();
        if !runs.is_empty() {
            return runs;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{name} never ran");
}

pub(super) fn data() -> Arc<Vec<u8>> {
    Arc::new((0..2 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect())
}

/// Writes what a script was told into `$OUT/<event>.*`, the `.done` file last.
pub(super) const RECORD: &str = r#"cat > "$OUT/$HAUL_EVENT.json"
pwd > "$OUT/$HAUL_EVENT.cwd"
env | grep '^HAUL_' | sort > "$OUT/$HAUL_EVENT.env"
echo "$APP_SECRET" > "$OUT/$HAUL_EVENT.secret"
touch "$OUT/$HAUL_EVENT.done""#;

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_file_reaches_the_script_as_json_and_variables() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let base = range_server(data(), Arc::new(AtomicU64::new(0))).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "record.sh", RECORD);
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(&e, "record.sh", true, "download.finished").await;

    let pkg = e
        .add_links(AddLinks {
            links: format!("{base}/file.bin"),
            package_name: Some("Movies".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    wait_for(&e, id, status::FINISHED).await;
    appears(out.join("download.finished.done")).await;

    let json: serde_json::Value =
        serde_json::from_str(&appears(out.join("download.finished.json")).await).unwrap();
    let folder = dir.path().join("done/Movies");
    assert_eq!(json["version"], 1);
    assert_eq!(json["event"], "download.finished");
    assert!(json["time"].as_str().unwrap().ends_with('Z'));
    assert_eq!(json["package"]["id"], pkg);
    assert_eq!(json["package"]["name"], "Movies");
    assert_eq!(json["package"]["folder"], folder.to_str().unwrap());
    assert_eq!(json["file"]["id"], id);
    assert_eq!(json["file"]["name"], "file.bin");
    assert_eq!(
        json["file"]["path"],
        folder.join("file.bin").to_str().unwrap()
    );
    assert_eq!(json["file"]["size"], 2 * 1024 * 1024);
    assert_eq!(json["file"]["url"], format!("{base}/file.bin"));
    assert!(json["file"]["hoster"].is_null());
    // No passwords, no account data.
    let text = json.to_string();
    assert!(
        !text.contains("password") && !text.contains("secret"),
        "{text}"
    );

    let env = appears(out.join("download.finished.env")).await;
    for line in [
        "HAUL_EVENT=download.finished".to_string(),
        format!("HAUL_PACKAGE_ID={pkg}"),
        "HAUL_PACKAGE_NAME=Movies".to_string(),
        format!("HAUL_PACKAGE_FOLDER={}", folder.display()),
        format!("HAUL_PATH={}", folder.join("file.bin").display()),
        "HAUL_FILE_NAME=file.bin".to_string(),
        format!("HAUL_FILE_SIZE={}", 2 * 1024 * 1024),
        format!("HAUL_URL={base}/file.bin"),
        "HAUL_VERSION=1".to_string(),
    ] {
        assert!(env.lines().any(|l| l == line), "{line} missing in\n{env}");
    }
    // Runs in the done folder, and Haul's own environment stays behind.
    let cwd = appears(out.join("download.finished.cwd")).await;
    assert_eq!(
        PathBuf::from(cwd.trim()).canonicalize().unwrap(),
        dir.path().join("done").canonicalize().unwrap()
    );
    assert_eq!(
        appears(out.join("download.finished.secret")).await.trim(),
        ""
    );
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_script_is_recorded_and_changes_nothing() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let base = range_server(data(), Arc::new(AtomicU64::new(0))).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    script(
        dir.path(),
        &out,
        "bad.sh",
        "echo to-stdout; echo to-stderr >&2; exit 3",
    );
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(&e, "bad.sh", true, "download.finished").await;
    let pkg = e
        .add_links(AddLinks {
            links: format!("{base}/file.bin"),
            package_name: Some("Bad".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    let d = wait_for(&e, id, status::FINISHED).await;
    assert_eq!(d.error, None);
    assert!(dir.path().join("done/Bad/file.bin").exists());

    let run = &runs(&e, "bad.sh").await[0];
    assert_eq!(run.outcome, "failed");
    assert_eq!(run.exit_code, Some(3));
    assert_eq!(run.event, "download.finished");
    assert!(!run.test);
    assert!(run.output.contains("to-stdout") && run.output.contains("to-stderr"));
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_enabled_scripts_that_listen_to_the_event_run() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let base = range_server(data(), Arc::new(AtomicU64::new(0))).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    for name in ["on", "off", "other"] {
        script(
            dir.path(),
            &out,
            name,
            "touch \"$OUT/$(basename \"$0\").ran\"",
        );
    }
    // A script nobody chose, and one without the execute bit.
    script(dir.path(), &out, "unknown", "touch \"$OUT/unknown.ran\"");
    script(dir.path(), &out, "plain", "touch \"$OUT/plain.ran\"");
    {
        use std::os::unix::fs::PermissionsExt;
        let plain = dir.path().join("config/scripts/plain");
        std::fs::set_permissions(plain, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(&e, "on", true, "download.finished,package.finished").await;
    choose(&e, "off", false, "download.finished").await;
    choose(&e, "other", true, "download.failed").await;
    choose(&e, "plain", true, "download.finished").await;
    let pkg = e
        .add_links(AddLinks {
            links: format!("{base}/file.bin"),
            package_name: Some("Some".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    wait_for(&e, e.package_ids(pkg).await.unwrap()[0], status::FINISHED).await;
    runs(&e, "on").await;
    settle().await;
    let ran: Vec<String> = std::fs::read_dir(&out)
        .unwrap()
        .map(|f| f.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(ran, vec!["on.ran"], "{ran:?}");
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_that_failed_for_good_is_an_event_a_retry_is_not() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let base = range_server(data(), Arc::new(AtomicU64::new(0))).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "record.sh", RECORD);
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(&e, "record.sh", true, "download.failed").await;
    let pkg = e
        .add_links(AddLinks {
            links: format!("{base}/missing.bin"),
            package_name: Some("Gone".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    wait_for(&e, id, status::FAILED).await;
    appears(out.join("download.failed.done")).await;
    let json: serde_json::Value =
        serde_json::from_str(&appears(out.join("download.failed.json")).await).unwrap();
    assert_eq!(json["event"], "download.failed");
    assert_eq!(json["package"]["name"], "Gone");
    assert_eq!(json["file"]["id"], id);
    assert!(
        json["error"].as_str().is_some_and(|e| !e.is_empty()),
        "{json}"
    );
    e.shutdown().await;
}

/// Renamed before it is there: every event has the name the file will have, not only the last.
#[tokio::test]
async fn a_renamed_file_has_its_new_name_in_all_events() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let base = range_server(data(), Arc::new(AtomicU64::new(0))).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "record.sh", RECORD);
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let events = "download.started,download.finished,download.failed";
    choose(&e, "record.sh", true, events).await;
    for (link, last) in [("file.bin", "finished"), ("missing.bin", "failed")] {
        let grabbed = AddLinks {
            links: format!("{base}/{link}"),
            package_name: Some("Movies".into()),
            ..Default::default()
        };
        let pkg = e.add_links(grabbed).await.unwrap();
        let id = e.package_ids(pkg).await.unwrap()[0];
        // Under Downloads, but not started.
        sqlx::raw_sql(
            "UPDATE downloads SET status = 'paused' WHERE status = 'collected';
             UPDATE packages SET collector = 0",
        )
        .execute(&e.db)
        .await
        .unwrap();
        e.rename_download(id, Some("Holiday")).await.unwrap();
        e.resume(&[id]).await.unwrap();
        for event in ["started", last] {
            appears(out.join(format!("download.{event}.done"))).await;
            let json = appears(out.join(format!("download.{event}.json"))).await;
            let json: serde_json::Value = serde_json::from_str(&json).unwrap();
            assert_eq!(json["file"]["name"], "Holiday.bin", "{event}");
            let path = dir.path().join("done/Movies/Holiday.bin");
            assert_eq!(json["file"]["path"], path.to_str().unwrap());
        }
        for file in std::fs::read_dir(&out).unwrap().flatten() {
            std::fs::remove_file(file.path()).unwrap();
        }
        // The next one gets the same name.
        let _ = std::fs::remove_file(dir.path().join("done/Movies/Holiday.bin"));
    }
    e.shutdown().await;
}

/// `captcha.waiting` names the file as the other events do.
#[tokio::test]
async fn a_captcha_for_a_renamed_file_has_its_new_name() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "record.sh", RECORD);
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    choose(&e, "record.sh", true, "captcha.waiting").await;
    let link = "http://127.0.0.1:1/a8f3.bin".to_string();
    let grabbed = AddLinks {
        links: link.clone(),
        package_name: Some("Movies".into()),
        ..Default::default()
    };
    let pkg = e.add_links(grabbed).await.unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    sqlx::raw_sql("UPDATE downloads SET status = 'paused'; UPDATE packages SET collector = 0")
        .execute(&e.db)
        .await
        .unwrap();
    e.rename_download(id, Some("Holiday")).await.unwrap();
    e.captcha_script_event(crate::captcha::Waiting {
        kind: "image".into(),
        host: "127.0.0.1".into(),
        plugin_id: "test".into(),
        link: Some(link),
        expires_at: 0,
    })
    .await;
    appears(out.join("captcha.waiting.done")).await;
    let json = appears(out.join("captcha.waiting.json")).await;
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(json["file"]["name"], "Holiday.bin");
    e.shutdown().await;
}
