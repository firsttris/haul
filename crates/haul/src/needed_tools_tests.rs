//! Tests that need a program or the built plugins pass without them, so that `cargo test` works
//! everywhere. In CI they have to run: without this, a runner image that no longer brings 7-Zip
//! would switch the extraction tests off unnoticed.

use crate::engine::extract;

#[tokio::test]
async fn ci_has_what_the_tests_need() {
    if std::env::var_os("CI").is_none() {
        return;
    }
    let _path = extract::PATH_LOCK.lock().await;
    let plugins = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins/dist/mega.js");
    let missing: Vec<&str> = [
        (
            "7-Zip",
            ["7zz", "7z", "7za"]
                .iter()
                .any(|name| extract::find_program(name).is_some()),
        ),
        ("Xvfb", extract::find_program("Xvfb").is_some()),
        ("built plugins", std::path::Path::new(plugins).is_file()),
    ]
    .into_iter()
    .filter_map(|(name, there)| (!there).then_some(name))
    .collect();
    assert!(
        missing.is_empty(),
        "the tests for these would be skipped: {missing:?}"
    );
}
