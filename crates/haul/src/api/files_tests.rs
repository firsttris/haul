//! The Done view: which package a folder is.

use std::os::unix::fs::symlink;

use axum::extract::{Query, State};

use super::{list_files, PathQuery};

/// Also where the folder of a package or one above it is a symlink, for example to another disk.
#[tokio::test]
async fn a_folder_shows_its_package() {
    let dir = tempfile::tempdir().unwrap();
    let app = crate::auth::tests::app_from(dir.path(), |_| {}).await;
    let done = app.engine.done_dir();
    for folder in ["Plain", "Series/One", "Series/Two", "Series/Other"] {
        std::fs::create_dir_all(done.join(folder)).unwrap();
    }
    symlink("Series", done.join("Alias")).unwrap();
    symlink("Series/Two", done.join("Moved")).unwrap();
    for folder in ["Plain", "Alias/One", "Moved", "Gone", "Series/One"] {
        sqlx::query("INSERT INTO packages(name, target_dir, created_at) VALUES(?, ?, 0)")
            .bind(folder)
            .bind(folder)
            .execute(&app.engine.db)
            .await
            .unwrap();
    }
    let packages = async |path: &str| -> Vec<(String, Option<String>)> {
        let query = Query(PathQuery { path: path.into() });
        let Ok(view) = list_files(State(app.clone()), query).await else {
            panic!("no list of {path:?}");
        };
        let entries = view.0.entries.into_iter();
        entries
            .map(|e| (e.entry.path, e.package.map(|p| p.name)))
            .collect()
    };
    let entry = |path: &str, package: Option<&str>| (path.to_string(), package.map(str::to_string));
    let top = [
        entry("Plain", Some("Plain")),
        entry("Series", None),
        entry("Alias", None),
        entry("Moved", None),
    ];
    assert_eq!(packages("").await, top);
    let series = [
        entry("Series/One", Some("Alias/One")),
        entry("Series/Other", None),
        entry("Series/Two", Some("Moved")),
    ];
    assert_eq!(packages("Series").await, series);
    assert_eq!(packages("Alias").await, series);
    app.engine.shutdown().await;
}
