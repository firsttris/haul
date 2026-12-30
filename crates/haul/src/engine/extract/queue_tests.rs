//! Extractions take turns and can be stopped (`queue.rs`). 7-Zip is a script that says when it
//! runs, waits in a child of its own and ends when it may.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::db::{self, status};
use crate::engine::early_tests::{download, package};
use crate::engine::engine_tests::engine_with;
use crate::engine::script_extract_tests::seven;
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

pub(super) struct Setup {
    pub(super) e: Arc<Engine>,
    dir: tempfile::TempDir,
    _path: tokio::sync::MutexGuard<'static, ()>,
}

impl Drop for Setup {
    fn drop(&mut self) {
        std::env::remove_var("HAUL_7Z");
    }
}

impl Setup {
    pub(super) async fn new() -> Self {
        let _path = extract::PATH_LOCK.lock().await;
        let dir = tempfile::tempdir().unwrap();
        waiting_7z(dir.path());
        let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
        Self { e, dir, _path }
    }

    pub(super) async fn at_once(&self, archives: u32) {
        let mut settings = self.e.settings();
        settings.extract_at_once = archives;
        self.e.update_settings(settings).await.unwrap();
    }

    /// A finished package in `folder` with `<name>.zip`.
    pub(super) async fn package(&self, folder: &str, name: &str) -> i64 {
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

    pub(super) fn finish(&self, package: i64) {
        tokio::spawn(self.e.clone().on_download_finished(package));
    }

    pub(super) fn lines(&self, file: &str) -> Vec<String> {
        let text = std::fs::read_to_string(self.dir.path().join(file)).unwrap_or_default();
        text.lines().map(str::to_string).collect()
    }

    /// Waits until the extractor started `count` times.
    pub(super) async fn started(&self, count: usize) {
        for _ in 0..400 {
            if self.lines("running").len() >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("started: {:?}", self.lines("running"));
    }

    pub(super) fn go(&self) {
        std::fs::write(self.dir.path().join("go"), "").unwrap();
    }

    pub(super) async fn state(&self, package: i64) -> Option<String> {
        let package = db::get_package(&self.e.db, package).await.unwrap();
        package.unwrap().extract
    }

    pub(super) async fn done(&self, package: i64) {
        for _ in 0..400 {
            if self.state(package).await.as_deref() == Some("done") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{:?}", self.state(package).await);
    }

    /// Whether an extractor, or something it started, still runs.
    pub(super) fn alive(&self) -> bool {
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
pub(super) async fn settle() {
    tokio::time::sleep(Duration::from_millis(500)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_are_extracted_at_once_and_the_others_wait() {
    let s = Setup::new().await;
    s.at_once(2).await;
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
    s.at_once(2).await;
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

/// A 7-Zip that is done with an extraction (`x`) only once `<dir>/go` is there. It writes down each.
fn seven_that_waits(dir: &Path, seven: &str) {
    let script = format!(
        "#!/bin/sh\n'{seven}' \"$@\"; r=$?\n[ $1 = x ] || exit $r\necho x >> '{0}/runs'\n\
         while [ ! -f '{0}/go' ]; do sleep 0.05; done\nexit $r\n",
        dir.display()
    );
    let path = dir.join("7z");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("HAUL_7Z", path);
}

fn runs(dir: &Path) -> usize {
    let runs = std::fs::read_to_string(dir.join("runs")).unwrap_or_default();
    runs.lines().count()
}

async fn first_run(dir: &Path) {
    let started = async {
        while runs(dir) == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let in_time = tokio::time::timeout(Duration::from_secs(20), started).await;
    assert!(in_time.is_ok(), "never started");
}

/// Packs `film.bin` into `Season/film.7z`, with `args`.
fn film(e: &Engine, seven: &str, dir: &Path, args: &[&str]) {
    let folder = e.cfg.done_dir.join("Season");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(dir.join("film.bin"), [7; 3000]).unwrap();
    let packed = std::process::Command::new(seven)
        .current_dir(dir)
        .arg("a")
        .args(args)
        .arg(folder.join("film.7z"))
        .arg("film.bin")
        .output()
        .unwrap();
    assert!(packed.status.success());
}

/// The Done view knows the folder by its real path, the package through the symlink.
#[tokio::test(flavor = "multi_thread")]
async fn a_symlinked_folder_is_still_one_folder() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let real = dir.path().join("real");
    std::fs::create_dir_all(&real).unwrap();
    let _ = std::fs::remove_dir_all(&e.cfg.done_dir);
    std::os::unix::fs::symlink(&real, &e.cfg.done_dir).unwrap();
    film(&e, &seven, dir.path(), &[]);
    let pkg = package(&e).await;
    download(&e, pkg, "film.7z", status::FINISHED).await;
    seven_that_waits(dir.path(), &seven);
    e.extract_paths(&["Season/film.7z".into()]).unwrap();
    first_run(dir.path()).await;
    let second = tokio::spawn({
        let e = e.clone();
        async move { e.extract_package(pkg).await.map_err(|e| e.to_string()) }
    });
    tokio::time::sleep(Duration::from_millis(700)).await;
    let at_once = runs(dir.path());
    std::fs::write(dir.path().join("go"), "").unwrap();
    let second = second.await.unwrap();
    std::env::remove_var("HAUL_7Z");
    assert_eq!(at_once, 1);
    assert!(second.is_ok(), "{second:?}");
    e.shutdown().await;
}

/// Two packages have a volume each of one archive. The second waits while the first extracts and
/// deletes it: nothing is left to do, and nothing went wrong.
#[tokio::test(flavor = "multi_thread")]
async fn an_archive_of_two_packages_is_extracted_once() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let mut settings = e.settings();
    settings.delete_archives = true;
    e.update_settings(settings).await.unwrap();
    film(&e, &seven, dir.path(), &["-mx0", "-v2000b"]);
    let (a, b) = (package(&e).await, package(&e).await);
    download(&e, a, "film.7z.001", status::FINISHED).await;
    download(&e, b, "film.7z.002", status::FINISHED).await;
    seven_that_waits(dir.path(), &seven);
    let extract = |id| {
        let e = e.clone();
        tokio::spawn(async move { e.extract_package(id).await.map_err(|e| e.to_string()) })
    };
    let first = extract(a);
    first_run(dir.path()).await;
    let second = extract(b);
    tokio::time::sleep(Duration::from_millis(400)).await;
    std::fs::write(dir.path().join("go"), "").unwrap();
    let ended = (first.await.unwrap(), second.await.unwrap());
    std::env::remove_var("HAUL_7Z");
    assert_eq!(
        ended,
        (Ok(extract::Extraction::Done), Ok(extract::Extraction::Done))
    );
    assert_eq!(runs(dir.path()), 1);
    assert!(e.cfg.done_dir.join("Season/film.bin").exists());
    for id in [a, b] {
        let pkg = crate::db::get_package(&e.db, id).await.unwrap().unwrap();
        assert!(pkg.extracted && pkg.extract.as_deref() == Some("done"));
    }
    e.shutdown().await;
}

/// Only who waited has old names in hand: whoever comes later means the file that is there now.
#[tokio::test]
async fn an_archive_is_used_up_for_those_that_waited() {
    let dir = tempfile::tempdir().unwrap();
    let queue = Arc::new(super::Queue::new(crate::events::Events::new(), 1));
    let begin = || queue.begin(None, &Default::default());
    let (first, waiting) = (begin(), begin());
    let mut folder = first.folder(dir.path()).await.unwrap();
    let next = waiting.folder(dir.path());
    tokio::pin!(next);
    assert!(futures::poll!(&mut next).is_pending());
    folder.add([("film.7z".to_string(), true)].into(), &first);
    let later = begin();
    assert_eq!(folder.meanwhile(&waiting).get("film.7z"), Some(&true));
    assert!(folder.meanwhile(&later).is_empty());
}
