//! Mirrors: links of the same file on other hosters. After the online check a package can hold
//! several links with the same name and size; one stays the download and the others become its
//! mirrors. The engine tries a main link first and, when it is limited or fails, a mirror
//! (`resolve.rs`). A mirror that resolves becomes the main link, so retries and the hoster column
//! follow the hoster that works (JD's mirror detection and link selection).

mod tries;

use std::collections::HashMap;

use anyhow::Result;

use super::worker::Failure;
use super::Engine;
use crate::db::{self, status, Download, Mirror};

use tries::Tries;

/// What the engine keeps for mirrors.
#[derive(Default)]
pub(super) struct Mirrors {
    /// Serializes grouping a package's mirrors and making a mirror its main link.
    lock: tokio::sync::Mutex<()>,
    /// Links of a file that resolved but did not load it.
    pub(super) tries: Tries,
}

/// A stop cut a check short: its links start now, without mirrors.
pub(super) async fn release_holds_after_stop(db: &db::Db) -> Result<()> {
    sqlx::query("UPDATE downloads SET hold = 0 WHERE hold = 1")
        .execute(db)
        .await?;
    Ok(())
}

/// Groups the links of a package that point to the same file and releases the links that waited
/// for this check. Runs after every online check of a package.
pub(super) async fn settle_after_check(
    engine: &std::sync::Arc<Engine>,
    package_id: i64,
    checked: &[i64],
) -> Result<()> {
    // Two checks of one package (or two packages) must not group the same link twice.
    let _guard = engine.mirrors.lock.lock().await;
    let Some(pkg) = db::get_package(&engine.db, package_id).await? else {
        return Ok(());
    };
    let downloads = db::package_downloads(&engine.db, package_id).await?;
    let mut tx = engine.db.begin().await?;
    let (touched, waited) = group(&mut tx, &downloads, pkg.collector).await?;
    if waited {
        super::extract::expect_extraction(&mut tx, package_id, engine.settings().auto_extract)
            .await?;
    }
    let released = sqlx::query(
        "UPDATE downloads SET hold = 0 WHERE id IN (SELECT value FROM json_each(?)) AND hold = 1",
    )
    .bind(serde_json::to_string(checked)?)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let woken = wake_with_mirror(&mut tx, &touched).await?;
    tx.commit().await?;
    if waited {
        // The link that became a mirror was the last one its package waited for.
        engine.script_state.begin_completing();
        let e = engine.clone();
        tokio::spawn(async move {
            e.clone().on_download_finished(package_id).await;
            e.script_state.end_completing();
            e.check_queue_end().await;
        });
    }
    if released > 0 || woken > 0 {
        engine.wake();
    }
    Ok(())
}

/// Moves the new links of each file to its main link's `download_mirrors`; returns the main links
/// that got a mirror, with whether that mirror is known online.
async fn group(
    tx: &mut sqlx::SqliteConnection,
    downloads: &[Download],
    collector: bool,
) -> Result<(Vec<(i64, bool)>, bool)> {
    // One main link per file: the first one in the package that is not a new link itself.
    let mut main: HashMap<String, Main> = HashMap::new();
    let mut touched: HashMap<i64, bool> = HashMap::new();
    let mut waited = false;
    let mut gone = Vec::new();
    for d in downloads {
        let Some(key) = mirror_key(d) else { continue };
        let source = source_of(d);
        let Some(m) = main.get(&key) else {
            main.insert(
                key,
                Main {
                    id: d.id,
                    hash: d.hash.clone(),
                    source,
                    password: d.password.clone(),
                },
            );
            continue;
        };
        if !can_become_mirror(d, collector)
            || m.source == source
            || (d.password.is_some() && d.password != m.password)
            || !same_hash(m.hash.as_deref(), d.hash.as_deref())
        {
            continue;
        }
        // Not one started or paused since the links were read.
        let taken = sqlx::query("DELETE FROM downloads WHERE id = ? AND status = ? AND hold = ? AND custom_name IS NULL")
            .bind(d.id)
            .bind(&d.status)
            .bind(d.hold)
            .execute(&mut *tx)
            .await?;
        if taken.rows_affected() == 0 {
            continue;
        }
        gone.push(d.id);
        waited |= downloads
            .iter()
            .any(|f| f.finished_at.is_some_and(|t| t >= d.created_at));
        sqlx::query(
            "INSERT INTO download_mirrors(download_id, url, plugin_id, online)
             VALUES(?, ?, ?, ?)",
        )
        .bind(m.id)
        .bind(&d.url)
        .bind(&d.plugin_id)
        .bind(&d.online)
        .execute(&mut *tx)
        .await?;
        *touched.entry(m.id).or_default() |= d.online == "online";
    }
    let left: Vec<&Download> = downloads.iter().filter(|d| !gone.contains(&d.id)).collect();
    waited &= left.iter().all(|d| d.status == status::FINISHED);
    Ok((touched.into_iter().collect(), waited))
}

/// A new mirror may work right away: a main link that failed or waits for its hoster's limit tries
/// again now. Returns how many main links were woken.
async fn wake_with_mirror(tx: &mut sqlx::SqliteConnection, touched: &[(i64, bool)]) -> Result<u64> {
    let mut woken = 0;
    for &(id, online) in touched {
        if online {
            sqlx::query(
                "UPDATE downloads SET online = 'online' WHERE id = ? AND online = 'offline'",
            )
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
        woken += sqlx::query(
            "UPDATE downloads SET
               attempts = CASE WHEN status = ? THEN 0 ELSE attempts END,
               status = CASE WHEN status = ? THEN ? ELSE status END,
               retry_at = NULL, error = NULL
             WHERE id = ? AND status IN (?, ?)",
        )
        .bind(status::FAILED)
        .bind(status::FAILED)
        .bind(status::QUEUED)
        .bind(id)
        .bind(status::FAILED)
        .bind(status::QUEUED)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    }
    Ok(woken)
}

/// The link a file is already loaded from: plugins are told apart by their id, direct links by
/// their host. Two links of the same hoster are no mirrors of each other.
struct Main {
    id: i64,
    hash: Option<String>,
    source: String,
    password: Option<String>,
}

fn source_of(d: &Download) -> String {
    match &d.plugin_id {
        Some(id) => format!("plugin:{id}"),
        None => {
            let host = url::Url::parse(&d.url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_string))
                .unwrap_or_default();
            format!("host:{host}")
        }
    }
}

/// Name, size and folder of the file: two links of one package with the same three lead to the
/// same path and are mirrors of each other.
fn mirror_key(d: &Download) -> Option<String> {
    if d.status == status::CRAWLING || d.kind.as_deref() == Some(db::KIND_VIDEO) {
        return None;
    }
    let size = d.size?;
    let name = d.original_name.as_deref().unwrap_or(&d.name).trim();
    if name.is_empty() {
        return None;
    }
    let subdir = d.subdir.as_deref().unwrap_or("");
    Some(format!("{subdir}\u{0}{name}\u{0}{size}"))
}

/// Only links that have not started yet and that the user gave no name: the ones in the link grabber
/// and the new links of a started package that wait for this check. Existing downloads are never
/// taken off the list.
fn can_become_mirror(d: &Download, collector: bool) -> bool {
    d.bytes_done == 0
        && d.attempts == 0
        && d.custom_name.is_none()
        && ((collector && d.status == status::COLLECTED) || (d.hold && d.status == status::QUEUED))
}

fn same_hash(a: Option<&str>, b: Option<&str>) -> bool {
    !matches!((a, b), (Some(x), Some(y)) if x != y)
}

/// The mirrors of a download, in the order they were added.
pub(super) async fn of(engine: &Engine, download_id: i64) -> Result<Vec<Mirror>> {
    Ok(
        sqlx::query_as("SELECT * FROM download_mirrors WHERE download_id = ? ORDER BY id")
            .bind(download_id)
            .fetch_all(&engine.db)
            .await?,
    )
}

/// Every link a package has, mirrors too.
pub(super) async fn links_of_package(db: &db::Db, package_id: i64) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT url FROM downloads WHERE package_id = ?1
         UNION SELECT m.url FROM download_mirrors m JOIN downloads d ON d.id = m.download_id
         WHERE d.package_id = ?1",
    )
    .bind(package_id)
    .fetch_all(db)
    .await?)
}

/// Makes `mirror` the download's link and puts the old main link in its place, so retries and the
/// hoster column show the link that works. `d` is updated for the rest of the attempt.
pub(super) async fn promote(engine: &Engine, d: &mut Download, mirror: Mirror) -> Result<()> {
    let _guard = engine.mirrors.lock.lock().await;
    let online = match mirror.online.as_str() {
        "unknown" if d.online == "offline" => "unknown",
        "unknown" => d.online.as_str(),
        other => other,
    };
    let mut tx = engine.db.begin().await?;
    sqlx::query(
        "UPDATE download_mirrors SET url = ?, plugin_id = ?, online = ? WHERE id = ? AND download_id = ?",
    )
    .bind(&d.url)
    .bind(&d.plugin_id)
    .bind(&d.online)
    .bind(mirror.id)
    .bind(d.id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE downloads SET url = ?, plugin_id = ?, online = ? WHERE id = ?")
        .bind(&mirror.url)
        .bind(&mirror.plugin_id)
        .bind(online)
        .bind(d.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    d.url = mirror.url;
    d.plugin_id = mirror.plugin_id;
    d.online = online.to_string();
    Ok(())
}

/// A link that resolved does not load the file (its server lost it, or every attempt failed): the
/// download starts again with the links left. Returns `false` if there are none.
pub(super) async fn hand_over(engine: &Engine, d: &Download, f: &Failure) -> Result<bool> {
    let mirrors = of(engine, d.id).await?;
    let usable = mirrors.into_iter().filter(|m| m.online != "offline");
    let mut urls: Vec<String> = usable.map(|m| m.url).collect();
    urls.push(d.url.clone());
    let message = match f {
        Failure::Retry(m) | Failure::Fail(m) | Failure::Offline(m) => m.as_str(),
        _ => "",
    };
    if !engine.mirrors.tries.go_on(d.id, &urls, message) {
        return Ok(false);
    }
    let offline = matches!(f, Failure::Offline(_));
    sqlx::query(
        "UPDATE downloads SET status = ?, retry_at = NULL, attempts = 0,
           online = CASE WHEN ? THEN 'offline' ELSE online END
         WHERE id = ? AND status IN (?, ?)",
    )
    .bind(status::QUEUED)
    .bind(offline)
    .bind(d.id)
    .bind(status::RESOLVING)
    .bind(status::DOWNLOADING)
    .execute(&engine.db)
    .await?;
    tracing::info!(
        id = d.id,
        "the link does not load the file, trying a mirror"
    );
    engine.wake();
    Ok(true)
}

#[cfg(test)]
mod added_tests;
#[cfg(test)]
#[path = "mirror/tests.rs"]
mod tests;
