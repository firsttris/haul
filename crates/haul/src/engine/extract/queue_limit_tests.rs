//! How many archives are extracted at a time, and which packages only wait for that.

use std::sync::Arc;
use std::time::Duration;

use super::queue_tests::{settle, Setup};
use crate::captcha::Captchas;
use crate::db::{self, status};
use crate::engine::early_tests::{download, finish};
use crate::engine::engine_tests::engine_with;
use crate::engine::package_state::{PackageState, PackageStatus};
use crate::engine::script_extract_tests::seven;
use crate::engine::{extract, Engine};
use crate::events::{Event, Events, Topic, View};
use crate::plugins::PluginManager;

async fn state(e: &Engine, package: i64) -> PackageState {
    let pkg = db::get_package(&e.db, package).await.unwrap().unwrap();
    let downloads = db::package_downloads(&e.db, package).await.unwrap();
    e.package_state(&pkg, &downloads)
}

async fn waits(e: &Engine, package: i64) -> bool {
    state(e, package).await.extract_waiting
}

/// Three packages; the ones after the first come once it runs.
async fn three(s: &Setup) -> [i64; 3] {
    let mut packages = [0; 3];
    for (i, name) in ["a", "b", "c"].into_iter().enumerate() {
        packages[i] = s.package(name, name).await;
        s.finish(packages[i]);
        s.started(1).await;
        settle().await;
    }
    packages
}

#[tokio::test(flavor = "multi_thread")]
async fn one_is_extracted_at_a_time_unless_set_otherwise() {
    let s = Setup::new().await;
    let packages = three(&s).await;
    assert_eq!(s.lines("running").len(), 1);
    s.go();
    for p in packages {
        s.done(p).await;
    }
    s.e.shutdown().await;
}

/// Without a restart, and the one that runs goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_one_starts_as_soon_as_the_setting_allows_it() {
    let s = Setup::new().await;
    let packages = three(&s).await;
    assert_eq!(s.lines("running").len(), 1);
    s.at_once(2).await;
    s.started(2).await;
    settle().await;
    assert_eq!(s.lines("running").len(), 2);
    assert!(s.lines("ended").is_empty());
    s.go();
    for p in packages {
        s.done(p).await;
    }
    let mut ended = s.lines("ended");
    ended.sort();
    assert_eq!(ended, ["a.zip", "b.zip", "c.zip"]);
    s.e.shutdown().await;
}

/// Fewer at a time: those that run end by themselves, and only then the next one starts.
#[tokio::test(flavor = "multi_thread")]
async fn fewer_at_a_time_leaves_the_running_ones_alone() {
    let s = Setup::new().await;
    s.at_once(2).await;
    let packages = three(&s).await;
    assert_eq!(s.lines("running").len(), 2);
    s.at_once(1).await;
    settle().await;
    assert!(s.alive() && s.lines("ended").is_empty());
    s.go();
    for p in packages {
        s.done(p).await;
    }
    s.e.shutdown().await;
}

/// Its last file ends while its first archive is extracted early: that one runs, it does not wait.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_whose_archive_is_extracted_early_does_not_wait() {
    let s = Setup::new().await;
    let mut settings = s.e.settings();
    settings.extract_early = true;
    s.e.update_settings(settings).await.unwrap();
    let p = s.package("Season", "a").await;
    download(&s.e, p, "b.zip", status::DOWNLOADING).await;
    s.finish(p);
    s.started(1).await;
    assert!(!waits(&s.e, p).await);
    std::fs::write(s.e.cfg.done_dir.join("Season/b.zip"), "zip").unwrap();
    let e = s.e.clone();
    tokio::spawn(async move { finish(&e, p, "b.zip").await });
    settle().await;
    assert_eq!(s.state(p).await.as_deref(), Some("pending"));
    assert!(s.alive() && !waits(&s.e, p).await);
    s.go();
    s.done(p).await;
    s.e.shutdown().await;
}

/// `status` stays `extracting` for the programs that know it; `extractWaiting` tells the rest.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_tells_that_it_only_waits() {
    let s = Setup::new().await;
    let mut events = s.e.events.subscribe();
    let [a, b, c] = three(&s).await;
    for p in [a, b, c] {
        assert_eq!(state(&s.e, p).await.status, PackageStatus::Extracting);
    }
    assert!(!waits(&s.e, a).await);
    assert!(waits(&s.e, b).await && waits(&s.e, c).await);
    let json = serde_json::to_value(state(&s.e, b).await).unwrap();
    assert_eq!(json["status"], "extracting");
    assert_eq!(json["extractWaiting"], true);

    while events.try_recv().is_ok() {}
    s.at_once(2).await;
    s.started(2).await;
    assert!(!waits(&s.e, b).await && waits(&s.e, c).await);
    let mut told = false;
    while let Ok(event) = events.try_recv() {
        told |= matches!(
            event,
            Event::Changed {
                topic: Topic::Downloads,
                view: None | Some(View::Queue)
            }
        );
    }
    assert!(told, "the list shows it only after it was told");
    s.go();
    for p in [a, b, c] {
        s.done(p).await;
        assert!(!waits(&s.e, p).await);
    }
    s.e.shutdown().await;
}

async fn restarted(s: &Setup) -> Arc<Engine> {
    let (db, cfg) = (s.e.db.clone(), s.e.cfg.clone());
    let started = Engine::new(db, cfg, s.e.plugins.clone(), Events::new()).await;
    started.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_setting_counts_after_a_restart() {
    let s = Setup::new().await;
    s.at_once(2).await;
    s.e.shutdown().await;
    let again = restarted(&s).await;
    for name in ["a", "b", "c"] {
        let p = s.package(name, name).await;
        tokio::spawn(again.clone().on_download_finished(p));
    }
    s.started(2).await;
    settle().await;
    assert_eq!(s.lines("running").len(), 2);
    s.go();
    again.shutdown().await;
}

/// A row edited by hand: with no turn at all nothing would ever be extracted.
#[tokio::test(flavor = "multi_thread")]
async fn a_stored_zero_still_extracts() {
    let s = Setup::new().await;
    s.go();
    let p = s.package("a", "a").await;
    db::set_setting(&s.e.db, "settings", r#"{"extractAtOnce": 0}"#)
        .await
        .unwrap();
    s.e.shutdown().await;
    let again = restarted(&s).await;
    let run = tokio::time::timeout(Duration::from_secs(10), again.extract_package(p)).await;
    assert!(run.is_ok(), "waits forever for its turn");
    again.shutdown().await;
}

/// Deleted while it waits: never extracted, and the next one has its turn.
#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_package_that_is_deleted_is_not_extracted() {
    let s = Setup::new().await;
    let [a, b, c] = three(&s).await;
    let files = s.e.package_ids(b).await.unwrap();
    s.e.delete(&files).await.unwrap();
    s.go();
    s.done(a).await;
    s.done(c).await;
    assert_eq!(s.lines("running").len(), 2);
    assert!(s.e.cfg.done_dir.join("b/b.zip").exists());
    s.e.shutdown().await;
}

/// The second package of a folder waits for the first, however many may run.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_that_waits_for_its_folder_waits_too() {
    let s = Setup::new().await;
    s.at_once(2).await;
    let (a, b) = (s.package("Film", "a").await, s.package("Film", "b").await);
    s.finish(a);
    s.started(1).await;
    s.finish(b);
    settle().await;
    assert!(!waits(&s.e, a).await && waits(&s.e, b).await);
    s.go();
    s.done(b).await;
    s.e.shutdown().await;
}

/// Marked for its extraction, which has not begun: after a restart, or behind an early one.
#[tokio::test(flavor = "multi_thread")]
async fn an_extraction_that_has_not_begun_waits() {
    let s = Setup::new().await;
    let p = s.package("a", "a").await;
    assert!(!waits(&s.e, p).await);
    sqlx::query("UPDATE packages SET extract = 'pending'")
        .execute(&s.e.db)
        .await
        .unwrap();
    assert!(waits(&s.e, p).await);
    s.e.shutdown().await;
}

/// One at a time, and nobody answers yet: the next archive has its turn meanwhile.
#[tokio::test(flavor = "multi_thread")]
async fn an_archive_that_waits_for_its_password_lets_the_next_one_pass() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let plugins = PluginManager::new(vec![], None);
    let captchas = Arc::new(Captchas::new(Events::new()));
    plugins.set_captchas(captchas.clone());
    let e = engine_with(dir.path(), plugins).await;
    let mut packages = Vec::new();
    for (name, arg) in [("locked", "-psecret"), ("open", "-mx1")] {
        let folder = e.cfg.done_dir.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(dir.path().join("film.txt"), name).unwrap();
        let packed = std::process::Command::new(&seven)
            .current_dir(dir.path())
            .args(["a", arg])
            .arg(folder.join("film.7z"))
            .arg("film.txt")
            .output()
            .unwrap();
        assert!(packed.status.success());
        let id = sqlx::query(
            "INSERT INTO packages(name, target_dir, collector, created_at) VALUES (?1, ?1, 0, 0)",
        )
        .bind(name)
        .execute(&e.db)
        .await
        .unwrap()
        .last_insert_rowid();
        download(&e, id, "film.7z", status::FINISHED).await;
        packages.push(id);
    }
    let (locked, open) = (packages[0], packages[1]);
    tokio::spawn(e.clone().on_download_finished(locked));
    let question = async {
        loop {
            if let Some(q) = captchas.list().pop() {
                break q;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let question = tokio::time::timeout(Duration::from_secs(20), question);
    let question = question.await.expect("asks for the password");
    let run = tokio::time::timeout(Duration::from_secs(20), e.extract_package(open)).await;
    assert_eq!(run.unwrap().unwrap(), extract::Extraction::Done);
    assert!(e.cfg.done_dir.join("open/film.txt").exists());
    // It waits for the user, not for its turn.
    let asking = state(&e, locked).await;
    assert_eq!(asking.status, PackageStatus::Extracting);
    assert!(!asking.extract_waiting);
    assert!(captchas.solve(&question.id, &question.secret, "secret"));
    for _ in 0..400 {
        if state(&e, locked).await.status == PackageStatus::Finished {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(e.cfg.done_dir.join("locked/film.txt").exists());
    e.shutdown().await;
}
