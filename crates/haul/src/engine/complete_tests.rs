//! A download whose bytes are all there does not need its hoster any more.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use sha2::Digest;

use super::super::engine_tests::{engine_with, range_server, wait_for};
use super::super::{AddLinks, Engine, PHASE_HASH_WAIT};
use crate::db::{self, status};
use crate::plugins::PluginManager;

/// An engine with a hoster that tells name and checksum only when a link is resolved.
async fn engine(dir: &std::path::Path, base: &str, data: &[u8]) -> Arc<Engine> {
    let plugin_dir = dir.join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let sum = hex::encode(sha2::Sha256::digest(data));
    let code = format!(
        r#"var __plugin = {{ default: {{ id: "sum", version: 1, matches: [/https?:\/\/sum\.test\//],
            async resolve() {{
                return {{ url: "{base}/file.bin", hash: {{ type: "sha256", value: "{sum}" }} }};
            }},
        }}}};"#
    );
    std::fs::write(plugin_dir.join("sum.js"), code).unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    engine_with(dir, plugins).await
}

async fn add(e: &Arc<Engine>) -> i64 {
    let links = AddLinks {
        links: "https://sum.test/f/1".into(),
        package_name: Some("P".into()),
        start: true,
        ..Default::default()
    };
    let pkg = e.add_links(links).await.unwrap();
    e.package_ids(pkg).await.unwrap()[0]
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_could_not_be_moved_is_not_asked_for_again() {
    let data = Arc::new(vec![7; 9 << 20]);
    let requests = Arc::new(AtomicU64::new(0));
    let base = range_server(data.clone(), requests.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), &base, &data).await;
    // No folder can be made there.
    let blocked = dir.path().join("done");
    std::fs::write(&blocked, "").unwrap();
    let id = add(&e).await;
    let waiting = async |attempts: i64| {
        for _ in 0..400 {
            let d = db::get_download(&e.db, id).await.unwrap().unwrap();
            if (d.status.as_str(), d.attempts) == (status::QUEUED, attempts) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{:?}", db::get_download(&e.db, id).await.unwrap());
    };
    let again = async || {
        sqlx::query("UPDATE downloads SET retry_at = 0")
            .execute(&e.db)
            .await
            .unwrap();
        e.wake();
    };
    waiting(1).await;
    let asked = requests.load(Ordering::SeqCst);
    again().await;
    waiting(2).await;
    std::fs::remove_file(&blocked).unwrap();
    again().await;
    let d = wait_for(&e, id, status::FINISHED).await;
    assert_eq!(requests.load(Ordering::SeqCst), asked);
    assert_eq!((d.name.as_str(), d.size), ("file.bin", Some(9 << 20)));
    assert!(std::fs::read(blocked.join("P/file.bin")).unwrap() == *data);
    e.shutdown().await;
}

/// Also when the server stopped in front of the checksum, which only the hoster knew.
#[tokio::test(flavor = "multi_thread")]
async fn after_a_restart_only_the_checksum_is_left() {
    for (whole, wrong) in [(true, false), (false, false), (true, true)] {
        let data = Arc::new(vec![7; 9 << 20]);
        let requests = Arc::new(AtomicU64::new(0));
        let base = range_server(data.clone(), requests.clone()).await;
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path(), &base, &data).await;
        let turn = e.hash_checks.acquire().await.unwrap();
        let id = add(&e).await;
        let waits = || {
            let active = e.active.lock().unwrap();
            let phase = active
                .get(&id)
                .map(|a| a.progress.phase.load(Ordering::Relaxed));
            phase == Some(PHASE_HASH_WAIT)
        };
        for _ in 0..400 {
            if waits() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(waits());
        e.shutdown().await;
        drop(turn);
        let asked = requests.load(Ordering::SeqCst);
        if !whole {
            // The disk lost some of it.
            let part = std::fs::OpenOptions::new().write(true).open(e.tmp_path(id));
            part.unwrap().set_len(1000).unwrap();
        }
        if wrong {
            // The hoster may have corrected the file or its checksum since.
            let wrong = "UPDATE downloads SET hash_ok = 0";
            sqlx::query(wrong).execute(&e.db).await.unwrap();
        }
        drop(e);

        let e = engine(dir.path(), &base, &data).await;
        let d = wait_for(&e, id, status::FINISHED).await;
        assert_eq!(d.hash_ok, Some(true));
        assert_eq!(requests.load(Ordering::SeqCst) == asked, whole && !wrong);
        assert!(std::fs::read(dir.path().join("done/P/file.bin")).unwrap() == *data);
        e.shutdown().await;
    }
}
