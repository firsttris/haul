//! Scripts: a package's events come in the order of what happened, also when its files end
//! together.

use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;

use super::engine_tests::{engine_with, range_server};
use super::script_queue_tests::{add, LOG};
use super::script_tests::{appears, choose, data, script, settle};
use crate::plugins::PluginManager;

/// The file saved first can be the one told last: the package waits for it all the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_is_finished_only_after_all_its_files_are_told() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let base = range_server(data(), Arc::new(AtomicU64::new(0))).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "log.sh", LOG);
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let events = "download.finished,package.finished,queue.finished";
    choose(&e, "log.sh", true, events).await;
    *e.script_state.stall.lock().unwrap() = Some(Duration::from_secs(1));
    add(&e, &base, "Two", &["file.bin?a=1", "file.bin?a=2"]).await;
    appears(out.join("queue.finished.done")).await;
    settle().await;
    let order = std::fs::read_to_string(out.join("events")).unwrap();
    assert_eq!(
        order.lines().collect::<Vec<_>>(),
        [
            "download.finished",
            "download.finished",
            "package.finished",
            "queue.finished"
        ]
    );
    e.shutdown().await;
}
