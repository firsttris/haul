//! A package that moves while another one loads into the same folder.

use std::time::Duration;

use super::folder_tests::{engine, finished, read, write};
use crate::db;

#[tokio::test(flavor = "multi_thread")]
async fn the_leftover_of_a_crash_does_not_block() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let pkg = finished(&e, &["a.bin"]).await;
    write(&e, "New/.haul-move-1", "half");
    e.change_folder(pkg, "New").await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_finishes_into_a_folder_that_is_being_emptied() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let a = finished(&e, &["a.bin"]).await;
    let b = finished(&e, &["b.bin"]).await;
    let d = db::package_downloads(&e.db, b).await.unwrap().remove(0);
    let p = db::get_package(&e.db, b).await.unwrap().unwrap();
    let mut failed = 0;
    for i in 0..400 {
        let _ = std::fs::remove_file(e.done_dir().join("Old/b.bin"));
        let tmp = dir.path().join("b.tmp");
        std::fs::write(&tmp, "b").unwrap();
        let e2 = e.clone();
        let change = tokio::spawn(async move { e2.change_folder(a, "Side").await });
        tokio::time::sleep(Duration::from_micros(i * 20 % 4000)).await;
        if crate::engine::worker::finish_file(
            &e,
            &d,
            p.clone(),
            &tmp,
            "b.bin".into(),
            1,
            &Default::default(),
        )
        .await
        .is_err()
        {
            failed += 1;
        }
        change.await.unwrap().unwrap();
        e.change_folder(a, "Old").await.unwrap();
    }
    assert_eq!(failed, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn of_two_moves_to_one_name_one_wins() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    for i in 0..60 {
        let (o1, o2, n) = (format!("A{i}"), format!("B{i}"), format!("N{i}"));
        let mut ids = vec![];
        for o in [&o1, &o2] {
            let id = finished(&e, &["a.bin"]).await;
            sqlx::query("UPDATE packages SET target_dir = ? WHERE id = ?")
                .bind(o)
                .bind(id)
                .execute(&e.db)
                .await
                .unwrap();
            write(&e, &format!("{o}/a.bin"), o);
            ids.push(id);
        }
        let (x, y) = tokio::join!(e.change_folder(ids[0], &n), e.change_folder(ids[1], &n));
        assert!(x.is_ok() != y.is_ok());
        let left = if x.is_ok() { &o2 } else { &o1 };
        assert_eq!(
            read(&e, &format!("{left}/a.bin")).as_deref(),
            Some(left.as_str())
        );
    }
}
