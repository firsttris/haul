//! Extractions take turns and can be stopped (`queue.rs`). 7-Zip is a script that says when it
//! runs, waits in a child of its own and ends when it may.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::db::{self, status};
use crate::engine::early_tests::download;
use crate::engine::engine_tests::engine_with;
use crate::engine::{extract, Engine};
use crate::plugins::PluginManager;

/// `<archive> <pid>` in `running` for each start, `ended` for each end; waits for `go`.
fn waiting_7z(dir: &Path) {
    let log = dir.display();
    let script = format!(
        "#!/bin/sh\n[ $1 = l ] && exit\nfor last; do :; done\necho \"$(basename \"$last\") $$\" >> '{log}/running'\n\
         while [ ! -f '{log}/go' ]; do sleep 0.05 & wait; done\necho \"$(basename \"$last\")\" >> '{log}/ended'\n"
    );
    std::fs::write(dir.join("7z"), script).unwrap();
    let mode = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(dir.join("7z"), mode).unwrap();
    std::env::set_var("HAUL_7Z", dir.join("7z"));
}

struct Setup {
    e: Arc<Engine>,
    dir: tempfile::TempDir,
    _path: tokio::sync::MutexGuard<'static, ()>,
}

impl Drop for Setup {
    fn drop(&mut self) {
        std::env::remove_var("HAUL_7Z");
    }
}

impl Setup {
    async fn new() -> Self {
        let _path = extract::PATH_LOCK.lock().await;
        let dir = tempfile::tempdir().unwrap();
        waiting_7z(dir.path());
        let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
        Self { e, dir, _path }
    }

    /// A finished package in `folder` with `<name>.zip`.
    async fn package(&self, folder: &str, name: &str) -> i64 {
        let id = sqlx::query(
            "INSERT INTO packages(name, target_dir, collector, created_at) VALUES (?1, ?1, 0, 0)",
        )
        .bind(folder)
        .execute(&self.e.db)
        .await
        .unwrap()
        .last_insert_rowid();
        let path = self.e.cfg.done_dir.join(folder);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join(format!("{name}.zip")), "zip").unwrap();
        download(&self.e, id, &format!("{name}.zip"), status::FINISHED).await;
        id
    }

    fn finish(&self, package: i64) {
        tokio::spawn(self.e.clone().on_download_finished(package));
    }

    fn lines(&self, file: &str) -> Vec<String> {
        let text = std::fs::read_to_string(self.dir.path().join(file)).unwrap_or_default();
        text.lines().map(str::to_string).collect()
    }

    /// Waits until the extractor started `count` times.
    async fn started(&self, count: usize) {
        for _ in 0..400 {
            if self.lines("running").len() >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("started: {:?}", self.lines("running"));
    }

    fn go(&self) {
        std::fs::write(self.dir.path().join("go"), "").unwrap();
    }

    async fn state(&self, package: i64) -> Option<String> {
        let package = db::get_package(&self.e.db, package).await.unwrap();
        package.unwrap().extract
    }

    async fn done(&self, package: i64) {
        for _ in 0..400 {
            if self.state(package).await.as_deref() == Some("done") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{:?}", self.state(package).await);
    }

    /// Whether an extractor, or something it started, still runs.
    fn alive(&self) -> bool {
        let lines = self.lines("running");
        let groups: Vec<_> = lines.iter().map(|l| l.rsplit(' ').next()).collect();
        let processes = std::fs::read_dir("/proc").unwrap().flatten();
        processes.into_iter().any(|p| {
            // `1234 (sleep) S <parent> <group> …`; Z has ended.
            let stat = std::fs::read_to_string(p.path().join("stat")).unwrap_or_default();
            let after_name = stat.rsplit(") ").next().unwrap_or_default();
            let mut fields = after_name.split(' ');
            fields.next() != Some("Z") && groups.contains(&fields.nth(1))
        })
    }

    fn staging(&self, folder: &str, name: &str) -> PathBuf {
        let folder = self.e.cfg.done_dir.join(folder);
        folder.join(format!(".haul-extract-{name}.zip"))
    }
}

/// Long enough for another extractor to start if one may.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(500)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_are_extracted_at_once_and_the_others_wait() {
    let s = Setup::new().await;
    let mut packages = Vec::new();
    for name in ["a", "b", "c", "d"] {
        packages.push(s.package(name, name).await);
    }
    for &p in &packages {
        s.finish(p);
    }
    s.started(2).await;
    settle().await;
    assert_eq!(s.lines("running").len(), 2);
    s.go();
    for p in packages {
        s.done(p).await;
    }
    s.e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_folder_has_one_extraction() {
    let s = Setup::new().await;
    let (a, b) = (s.package("Film", "a").await, s.package("Film", "b").await);
    s.finish(a);
    s.finish(b);
    s.started(1).await;
    settle().await;
    assert_eq!(s.lines("running").len(), 1);
    s.go();
    s.done(a).await;
    s.done(b).await;
    s.e.shutdown().await;
}

/// An archive that waits behind another selected one is not selected a second time.
#[tokio::test(flavor = "multi_thread")]
async fn a_selected_archive_that_waits_is_already_being_extracted() {
    let s = Setup::new().await;
    for name in ["a", "b"] {
        let folder = s.e.cfg.done_dir.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(format!("{name}.zip")), "zip").unwrap();
    }
    s.e.extract_paths(&["a/a.zip".into(), "b/b.zip".into()])
        .unwrap();
    s.started(1).await;
    assert!(s.e.extract_paths(&["b/b.zip".into()]).is_err());
    s.go();
    for _ in 0..400 {
        if !s.e.extraction_running() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!s.e.extraction_running());
    assert_eq!(s.lines("ended"), ["a.zip", "b.zip"]);
    s.e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_package_ends_its_extractor() {
    let s = Setup::new().await;
    let (a, b) = (s.package("a", "a").await, s.package("b", "b").await);
    s.finish(a);
    s.started(1).await;
    assert!(s.alive());
    assert!(s.staging("a", "a").exists());
    s.e.delete(&s.e.package_ids(a).await.unwrap())
        .await
        .unwrap();
    for _ in 0..200 {
        if !s.e.extraction_running() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!s.e.extraction_running() && !s.alive());
    assert!(!s.staging("a", "a").exists());
    assert!(s.e.cfg.done_dir.join("a/a.zip").exists());
    // The others go on.
    s.go();
    s.finish(b);
    s.done(b).await;
    s.e.shutdown().await;
}

/// Haul stops with one extraction running and others waiting: all of them go on after the start.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_ends_the_extractors_and_the_start_goes_on_with_them() {
    let s = Setup::new().await;
    let mut packages = Vec::new();
    for name in ["a", "b", "c"] {
        packages.push(s.package(name, name).await);
    }
    for &p in &packages {
        s.finish(p);
    }
    s.started(2).await;
    settle().await;
    s.e.shutdown().await;
    assert!(!s.alive());
    assert!(!s.staging("a", "a").exists());
    assert!(s.lines("ended").is_empty());

    s.go();
    let again = Engine::new(
        s.e.db.clone(),
        s.e.cfg.clone(),
        s.e.plugins.clone(),
        crate::events::Events::new(),
    )
    .await
    .unwrap();
    for &p in &packages {
        assert_eq!(s.state(p).await.as_deref(), Some("pending"));
    }
    again.clone().resume_pending_extractions().await;
    for p in packages {
        s.done(p).await;
    }
    again.shutdown().await;
}
