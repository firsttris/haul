//! What becomes of the user's name until the file is finished, and what is left of it then.

use std::sync::Arc;
use std::time::Duration;

use super::engine_tests::{engine, wait_for};
use super::rename_tests::*;
use super::AddLinks;
use crate::db::status;

/// Extra checks of the review.
#[tokio::test]
async fn the_name_outlives_a_restart_of_haul() {
    let s = Setup::new().await;
    let id = s.loading("a8f3.mkv").await;
    s.rename(id, "Holiday").await.unwrap();
    s.e.shutdown().await;
    s.go.send(true).unwrap();
    let e = engine(s.dir.path()).await;
    let d = wait_for(&e, id, status::FINISHED).await;
    assert_eq!(d.name, "Holiday.mkv");
    assert_eq!(std::fs::read(s.done("Holiday.mkv")).unwrap(), data());
    e.shutdown().await;
}

#[tokio::test]
async fn a_wrong_checksum_keeps_the_name() {
    let s = Setup::new().await;
    let id = s.loading("a8f3.mkv").await;
    s.rename(id, "Holiday").await.unwrap();
    s.e.pause(&[id]).await.unwrap();
    sqlx::query("UPDATE downloads SET hash = 'md5:00000000000000000000000000000000' WHERE id = ?")
        .bind(id)
        .execute(&s.e.db)
        .await
        .unwrap();
    s.go.send(true).unwrap();
    s.e.resume(&[id]).await.unwrap();
    for _ in 0..200 {
        if s.get(id).await.hash_ok == Some(false) && s.get(id).await.status == "queued" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let d = s.get(id).await;
    assert_eq!(
        (d.hash_ok, d.renamed_to().as_deref()),
        (Some(false), Some("Holiday.mkv")),
        "{d:?}"
    );
    sqlx::query("UPDATE downloads SET hash = NULL WHERE id = ?")
        .bind(id)
        .execute(&s.e.db)
        .await
        .unwrap();
    s.e.pause(&[id]).await.unwrap();
    s.e.resume(&[id]).await.unwrap();
    assert_eq!(
        wait_for(&s.e, id, status::FINISHED).await.name,
        "Holiday.mkv"
    );
    s.e.shutdown().await;
}

#[tokio::test]
async fn another_folder_while_renamed_and_after() {
    let s = Setup::new().await;
    let id = s.loading("a8f3.mkv").await;
    s.rename(id, "Holiday").await.unwrap();
    let p = s.get(id).await.package_id;
    s.e.change_folder(p, "Q").await.unwrap();
    s.go.send(true).unwrap();
    wait_for(&s.e, id, status::FINISHED).await;
    assert!(s.dir.path().join("done/Q/Holiday.mkv").exists());
    tokio::time::sleep(Duration::from_millis(300)).await;
    s.e.change_folder(p, "R").await.unwrap();
    assert!(s.dir.path().join("done/R/Holiday.mkv").exists());
    s.e.shutdown().await;
}

#[tokio::test]
async fn an_archive_told_by_the_server() {
    let base = super::engine_tests::range_server(Arc::new(data()), Default::default()).await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let req = AddLinks {
        links: format!("{base}/ry772kx58yfh"),
        package_name: Some("P".into()),
        ..Default::default()
    };
    let pkg = e.add_links(req).await.unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    sqlx::raw_sql("UPDATE downloads SET status = 'paused', name = 'ry772kx58yfh'; UPDATE packages SET collector = 0").execute(&e.db).await.unwrap();
    assert!(e.rename_download(id, Some("Holiday")).await.unwrap());
    e.resume(&[id]).await.unwrap();
    let d = wait_for(&e, id, status::FINISHED).await;
    assert_eq!(
        (d.name.as_str(), d.original_name, d.custom_name),
        ("Movie.2026.part1.rar", None, None)
    );
    e.shutdown().await;
}

/// The link does not tell the name: the server does, after the user gave one.
#[tokio::test]
async fn an_archive_that_shows_later_keeps_its_name() {
    let s = Setup::new().await;
    let id = s.loading("a8f3").await;
    s.rename(id, "Holiday").await.unwrap();
    sqlx::query("UPDATE downloads SET name = 'Film.part1.rar' WHERE id = ?")
        .bind(id)
        .execute(&s.e.db)
        .await
        .unwrap();
    let d = s.get(id).await;
    assert_eq!(
        (d.target_name().as_str(), d.renamed_to()),
        ("Film.part1.rar", None)
    );
    s.e.shutdown().await;
}

/// The user typed the ending too, and the server tells another one when the download starts.
#[tokio::test]
async fn a_typed_ending_goes_with_the_hosters() {
    let s = Setup::new().await;
    let id = s.loading("a8f3.avi").await;
    s.rename(id, "Holiday.avi").await.unwrap();
    assert_eq!(s.get(id).await.renamed_to().as_deref(), Some("Holiday.avi"));
    sqlx::query("UPDATE downloads SET name = 'a8f3.mkv' WHERE id = ?")
        .bind(id)
        .execute(&s.e.db)
        .await
        .unwrap();
    assert_eq!(s.get(id).await.renamed_to().as_deref(), Some("Holiday.mkv"));
}

/// The user's name is used up: a finished file says nothing about another one, also if it had to be
/// called `Holiday (1).mkv`.
#[tokio::test]
async fn a_finished_file_has_no_new_name() {
    let s = Setup::new().await;
    let id = s.loading("a8f3.mkv").await;
    s.rename(id, "Holiday").await.unwrap();
    std::fs::create_dir_all(s.done("")).unwrap();
    std::fs::write(s.done("Holiday.mkv"), "mine").unwrap();
    s.go.send(true).unwrap();
    let d = wait_for(&s.e, id, status::FINISHED).await;
    assert_eq!((d.name.as_str(), d.renamed_to()), ("Holiday (1).mkv", None));
    s.e.shutdown().await;
}

/// Room for the ` (1)` of a taken name.
#[tokio::test]
async fn a_long_name_that_is_taken_still_fits() {
    let s = Setup::new().await;
    let id = s.loading("a8f3.mkv").await;
    s.rename(id, &"ü".repeat(1000)).await.unwrap();
    let name = s.get(id).await.renamed_to().unwrap();
    std::fs::create_dir_all(s.done("")).unwrap();
    std::fs::write(s.done(&name), "mine").unwrap();
    s.go.send(true).unwrap();
    let d = wait_for(&s.e, id, status::FINISHED).await;
    assert!(d.name.ends_with("ü (1).mkv"), "{}", d.name);
    s.e.shutdown().await;
}
