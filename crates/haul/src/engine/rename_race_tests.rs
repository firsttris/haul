//! Renaming a file just when it finishes, or when its link becomes a mirror.

use std::path::Path;
use std::time::Duration;

use super::engine_tests::wait_for;
use super::rename_tests::*;
use crate::db::status;

/// Polls `rename` until it waits for the database for the `step`th time (its answer is there by then,
/// but not read yet). Returns what it said if it was done before.
async fn up_to<F: std::future::Future>(
    rename: &mut std::pin::Pin<&mut F>,
    step: usize,
) -> Option<F::Output> {
    for _ in 0..step {
        if let std::task::Poll::Ready(said) = futures::poll!(rename.as_mut()) {
            return Some(said);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    None
}

/// The file gets to its folder while the rename is under way: refused, or it has the name.
#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_comes_while_the_file_finishes_is_not_lost() {
    let s = Setup::new().await;
    let mut lost = vec![];
    for step in 1..8 {
        let hosters = format!("file{step}.mkv");
        // Finishing, but not told yet: the last moment before it is marked as finished.
        let telling = s.e.script_state.telling.write().await;
        s.go.send(true).unwrap();
        let id = s.add(&[&hosters], true).await[0];
        appears(&s.done(&hosters)).await;
        let new = format!("new{step}");
        let rename = s.e.rename_download(id, Some(&new));
        let mut rename = std::pin::pin!(rename);
        let said = up_to(&mut rename, step).await;
        drop(telling);
        wait_for(&s.e, id, status::FINISHED).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let said = match said {
            Some(said) => said,
            None => rename.await,
        };
        let name = s.get(id).await.name;
        if said.is_ok() && name == hosters {
            lost.push((step, name, s.get(id).await.custom_name));
        }
    }
    assert!(
        lost.is_empty(),
        "accepted, but the file kept its name: {lost:?}"
    );
    s.e.shutdown().await;
}

async fn appears(path: &Path) {
    for _ in 0..400 {
        if path.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no {}", path.display());
}

/// Whenever the new name comes: it is the file's, or the user is told.
#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_was_taken_counts() {
    let s = Setup::new().await;
    s.go.send(true).unwrap();
    let mut both = [0, 0];
    for n in 0..60u64 {
        let id = s.add(&[&format!("file{n}.mkv")], true).await[0];
        let mut last = Ok(true);
        let mut kept = None;
        let mut tries = 0;
        while last.is_ok() {
            tries += 1;
            let name = format!("new{n}-{tries}");
            last = s.rename(id, &name).await;
            if last.is_ok() {
                kept = Some(name);
            }
            tokio::time::sleep(Duration::from_micros(n * 50)).await;
        }
        assert_eq!(last.unwrap_err(), "server_rename_finished");
        let d = wait_for(&s.e, id, status::FINISHED).await;
        both[usize::from(kept.is_some())] += 1;
        let want = kept.unwrap_or_else(|| format!("file{n}"));
        assert_eq!(d.name, format!("{want}.mkv"));
        assert!(s.done(&d.name).exists());
    }
    assert!(both[1] > 0, "{both:?}");
    s.e.shutdown().await;
}

/// On its way to its folder, which can take long to another disk.
#[tokio::test]
async fn a_file_on_its_way_to_its_folder_is_not_renamed() {
    let s = Setup::new().await;
    let id = s.loading("a8f3.mkv").await;
    let (_, finishing) = s.e.begin_finishing(id).await.unwrap().unwrap();
    let refused = s.rename(id, "Holiday").await;
    assert_eq!(refused.unwrap_err(), "server_rename_finished");
    assert_eq!(s.get(id).await.custom_name, None);
    // It did not get there: the next try takes the name.
    drop(finishing);
    s.rename(id, "Holiday").await.unwrap();
    s.e.shutdown().await;
}

/// A new link of a started package becomes a mirror of another one while it is renamed.
#[tokio::test(flavor = "multi_thread")]
async fn a_name_for_a_link_that_becomes_a_mirror_is_not_lost() {
    let s = Setup::new().await;
    let mut lost = vec![];
    for step in 1..8 {
        let main = s.add(&["held.mkv"], true).await[0];
        s.e.pause(&[main]).await.unwrap();
        let package = s.get(main).await.package_id;
        sqlx::query("UPDATE downloads SET size = 5 WHERE id = ?")
            .bind(main)
            .execute(&s.e.db)
            .await
            .unwrap();
        let new: i64 = sqlx::query_scalar(
            "INSERT INTO downloads(package_id, url, status, hold, name, size, created_at)
             VALUES(?, 'http://other.test/held.mkv', 'queued', 1, 'held.mkv', 5, 9) RETURNING id",
        )
        .bind(package)
        .fetch_one(&s.e.db)
        .await
        .unwrap();
        let rename = s.e.rename_download(new, Some("Holiday"));
        let mut rename = std::pin::pin!(rename);
        let said = up_to(&mut rename, step).await;
        super::mirror::settle_after_check(&s.e, package, &[new])
            .await
            .unwrap();
        let said = match said {
            Some(said) => said,
            None => rename.await,
        };
        if matches!(said, Ok(true)) && s.e.package_ids(package).await.unwrap() == [main] {
            lost.push(step);
        }
        let all = s.e.package_ids(package).await.unwrap();
        s.e.delete(&all).await.unwrap();
    }
    assert!(
        lost.is_empty(),
        "accepted for a file that is gone: {lost:?}"
    );
    s.e.shutdown().await;
}

/// The same file on another hoster, added later, is told by the hoster's name.
#[tokio::test]
async fn a_mirror_still_finds_a_renamed_file() {
    let s = Setup::new().await;
    for finished in [false, true] {
        let main = s.add(&["held.mkv"], false).await[0];
        let package = s.get(main).await.package_id;
        let mirror: i64 = sqlx::query_scalar(
            "INSERT INTO downloads(package_id, url, status, name, size, created_at)
             VALUES(?, 'http://other.test/held.mkv', 'collected', 'held.mkv', 5, 9) RETURNING id",
        )
        .bind(package)
        .fetch_one(&s.e.db)
        .await
        .unwrap();
        let (now, name, custom, original) = match finished {
            true => ("finished", "Holiday.mkv", None, Some("held.mkv")),
            false => ("paused", "held.mkv", Some("Holiday"), None),
        };
        sqlx::query(
            "UPDATE downloads SET status = ?, name = ?, custom_name = ?, original_name = ?, size = 5 WHERE id = ?",
        )
        .bind(now)
        .bind(name)
        .bind(custom)
        .bind(original)
        .bind(main)
        .execute(&s.e.db)
        .await
        .unwrap();
        super::mirror::settle_after_check(&s.e, package, &[mirror])
            .await
            .unwrap();
        assert_eq!(s.e.package_ids(package).await.unwrap(), [main], "{now}");
    }
    s.e.shutdown().await;
}

/// A new link the user gave a name stays a file of its own.
#[tokio::test]
async fn a_renamed_link_does_not_become_a_mirror() {
    let s = Setup::new().await;
    let main = s.add(&["held.mkv"], true).await[0];
    s.e.pause(&[main]).await.unwrap();
    let package = s.get(main).await.package_id;
    sqlx::query("UPDATE downloads SET size = 5 WHERE id = ?")
        .bind(main)
        .execute(&s.e.db)
        .await
        .unwrap();
    let new: i64 = sqlx::query_scalar(
        "INSERT INTO downloads(package_id, url, status, hold, name, custom_name, size, created_at)
         VALUES(?, 'http://other.test/held.mkv', 'queued', 1, 'held.mkv', 'Holiday', 5, 9) RETURNING id",
    )
    .bind(package)
    .fetch_one(&s.e.db)
    .await
    .unwrap();
    super::mirror::settle_after_check(&s.e, package, &[new])
        .await
        .unwrap();
    assert_eq!(s.e.package_ids(package).await.unwrap(), [main, new]);
    s.e.shutdown().await;
}
