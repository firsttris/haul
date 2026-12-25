//! The database of a new version. Before it changes, the old one is copied: an older Haul cannot
//! read the changed one, and going back would lose everything.

use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use sqlx::migrate::{MigrateError, Migrator};

use super::Db;

pub(super) static MIGRATIONS: Migrator = sqlx::migrate!("./migrations");

/// Before the version of Haul that is behind this in the file's name.
const COPY: &str = "haul.db.before-";

/// Settings key while an update runs: how many migrations the database had before it.
const STARTED: &str = "update_started";

/// What has to stay free besides the copy and as much again for the update itself.
const RESERVE: u64 = 16 << 20;

/// Brings the database at `path` up to this version.
pub(super) async fn run(db: &Db, path: &Path) -> Result<()> {
    let done = done(db).await?;
    // A new one has nothing to keep
    let update = !done.is_empty() && !MIGRATIONS.iter().all(|m| done.contains(&m.version));
    if update && !broke_off(db, done.len()).await? {
        let copy = path.with_file_name(format!("{COPY}{}", env!("CARGO_PKG_VERSION")));
        match keep(db, path, &copy).await {
            Ok(()) => tracing::info!("the database before the update is in {}", copy.display()),
            // It has to work without one, too: Haul would not start any more
            Err(e) => tracing::warn!("no copy of the database before the update: {e:#}"),
        }
        super::set_setting(db, STARTED, &done.len().to_string()).await?;
    }
    match MIGRATIONS.run(db).await {
        Err(MigrateError::VersionMissing(_)) => return Err(newer(path)),
        result => result?,
    }
    if update {
        sqlx::query("DELETE FROM settings WHERE key = ?")
            .bind(STARTED)
            .execute(db)
            .await?;
    }
    Ok(())
}

/// Whether an update got through only a part of its migrations. The database is then no longer
/// the one before the update, and the copy from the first try stays.
async fn broke_off(db: &Db, done: usize) -> Result<bool> {
    let before = super::get_setting(db, STARTED).await?;
    let before = before.and_then(|n| n.parse::<usize>().ok());
    Ok(before.is_some_and(|before| before < done))
}

/// The migrations it already has.
async fn done(db: &Db) -> Result<Vec<i64>> {
    let made: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = '_sqlx_migrations')",
    )
    .fetch_one(db)
    .await?;
    if !made {
        return Ok(Vec::new());
    }
    let done = sqlx::query_scalar("SELECT version FROM _sqlx_migrations");
    Ok(done.fetch_all(db).await?)
}

/// A whole copy, readable for the same people as the database. Only the last one is kept.
async fn keep(db: &Db, path: &Path, copy: &Path) -> Result<()> {
    let length = |file: &Path| std::fs::metadata(file).map_or(0, |m| m.len());
    let size = length(path) + length(&path.with_extension("db-wal"));
    if let Some(space) = crate::disk::space(path) {
        room(size, space.free)?;
    }
    let half = copy.with_file_name("haul.db.copying");
    let _ = std::fs::remove_file(&half);
    // SQLite writes into an empty file that is there already, so nobody can read it meanwhile
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&half)?;
    let written = async {
        sqlx::query("VACUUM INTO ?")
            .bind(half.to_str().context("the path is not UTF-8")?)
            .execute(db)
            .await?;
        std::fs::set_permissions(&half, std::fs::metadata(path)?.permissions())?;
        std::fs::rename(&half, copy)?;
        anyhow::Ok(())
    };
    if let Err(e) = written.await {
        let _ = std::fs::remove_file(&half);
        return Err(e);
    }
    for old in copies(path).iter().filter(|old| *old != copy) {
        let _ = std::fs::remove_file(old);
    }
    Ok(())
}

/// The copy must not take the space the update needs.
fn room(size: u64, free: u64) -> Result<()> {
    let needed = 2 * size + RESERVE;
    if free < needed {
        let mb = |bytes: u64| bytes.div_ceil(1 << 20);
        bail!("{} MB are free, it needs {}", mb(free), mb(needed));
    }
    Ok(())
}

/// Only those Haul made: somebody may keep one of their own as `haul.db.before-update`.
fn copies(path: &Path) -> Vec<PathBuf> {
    let Some(files) = path.parent().and_then(|dir| dir.read_dir().ok()) else {
        return Vec::new();
    };
    let is_copy = |file: &std::fs::DirEntry| {
        let name = file.file_name();
        let version = name.to_str().and_then(|name| name.strip_prefix(COPY));
        version.is_some_and(|v| {
            v.split('.').count() == 3 && v.split('.').all(|n| n.parse::<u32>().is_ok())
        })
    };
    files
        .flatten()
        .filter(is_copy)
        .map(|file| file.path())
        .collect()
}

/// What to do about a database of a newer version.
fn newer(path: &Path) -> anyhow::Error {
    let copy = match copies(path).first() {
        Some(copy) => format!(" or go back to {}", copy.display()),
        None => String::new(),
    };
    anyhow!(
        "{} was changed by a newer version of Haul, this is {}. Start the newer one again{copy}: \
         https://firsttris.github.io/haul/installation.html#going-back-to-an-older-version",
        path.display(),
        env!("CARGO_PKG_VERSION")
    )
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use sqlx::sqlite::SqliteConnectOptions;
    use sqlx::Connection;

    use super::*;

    /// A database as Haul 0.1.24 and older made it, with one setting.
    async fn old(path: &Path) {
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true);
        let db = Db::connect_with(opts).await.unwrap();
        MIGRATIONS.run_to(10, &db).await.unwrap();
        crate::db::set_setting(&db, "kept", "yes").await.unwrap();
        db.close().await;
        std::fs::set_permissions(path, PermissionsExt::from_mode(0o640)).unwrap();
    }

    async fn count(path: &Path, table: &str) -> i64 {
        let url = format!("sqlite://{}", path.display());
        let mut db = sqlx::SqliteConnection::connect(&url).await.unwrap();
        sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE name = ?")
            .bind(table)
            .fetch_one(&mut db)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn an_update_keeps_the_database_from_before() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("haul.db");
        old(&path).await;
        std::fs::write(dir.path().join("haul.db.before-0.0.1"), "older").unwrap();

        let db = crate::db::connect(&path).await.unwrap();
        let kept = crate::db::get_setting(&db, "kept").await.unwrap();
        assert_eq!(kept.as_deref(), Some("yes"));

        let copy = dir
            .path()
            .join(concat!("haul.db.before-", env!("CARGO_PKG_VERSION")));
        assert_eq!(copies(&path), std::slice::from_ref(&copy));
        assert_eq!(count(&copy, "settings").await, 1);
        assert_eq!(count(&copy, "api_tokens").await, 0);
        assert_eq!(count(&path, "api_tokens").await, 1);
        let mode = std::fs::metadata(&copy).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);

        // The next start changes nothing, so it also copies nothing
        std::fs::remove_file(&copy).unwrap();
        db.close().await;
        crate::db::connect(&path).await.unwrap();
        assert!(copies(&path).is_empty());
    }

    /// The first try stops in between. The database is then neither the old one nor the new one.
    #[tokio::test]
    async fn a_second_try_keeps_the_copy_of_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("haul.db");
        old(&path).await;
        let change = async |sql: &'static str| {
            let url = format!("sqlite://{}", path.display());
            let mut db = sqlx::SqliteConnection::connect(&url).await.unwrap();
            sqlx::query(sql).execute(&mut db).await.unwrap();
        };
        // In the way of the second of the migrations
        change("ALTER TABLE packages ADD COLUMN auto_extract INTEGER").await;
        crate::db::connect(&path).await.unwrap_err();
        assert_eq!(count(&path, "api_tokens").await, 1);
        change("ALTER TABLE packages DROP COLUMN auto_extract").await;
        crate::db::connect(&path).await.unwrap().close().await;
        let copy = copies(&path).pop().unwrap();
        assert_eq!(count(&copy, "api_tokens").await, 0);

        // Back to the old one, and later the update again: a copy of what is there now
        std::fs::rename(&copy, &path).unwrap();
        change("ALTER TABLE packages DROP COLUMN auto_extract").await;
        change("INSERT INTO settings(key, value) VALUES('later', 'yes')").await;
        crate::db::connect(&path).await.unwrap().close().await;
        let copy = copies(&path).pop().unwrap();
        let db = Db::connect_with(SqliteConnectOptions::new().filename(&copy)).await;
        let later = crate::db::get_setting(&db.unwrap(), "later").await.unwrap();
        assert_eq!(later.as_deref(), Some("yes"));
    }

    #[tokio::test]
    async fn a_copy_somebody_made_stays() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("haul.db");
        old(&path).await;
        let own = ["before-update", "before-2026-12-01", "before-0.1.9-mine"];
        let own = own.map(|name| dir.path().join(format!("haul.db.{name}")));
        for file in &own {
            std::fs::write(file, "own").unwrap();
        }
        crate::db::connect(&path).await.unwrap();
        assert!(own.iter().all(|file| file.exists()));
        assert_eq!(copies(&path).len(), 1);
    }

    #[tokio::test]
    async fn a_new_database_leaves_no_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("haul.db");
        crate::db::connect(&path).await.unwrap();
        assert!(copies(&path).is_empty());
    }

    /// Without room for the copy the update goes on, as before.
    #[tokio::test]
    async fn an_update_does_not_fail_with_its_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("haul.db");
        old(&path).await;
        std::fs::create_dir_all(dir.path().join("haul.db.copying/taken")).unwrap();
        crate::db::connect(&path).await.unwrap();
        assert!(copies(&path).is_empty());
    }

    /// Else the update fails for lack of space, and Haul does not start.
    #[test]
    fn a_copy_leaves_room_for_the_update() {
        let mb = 1 << 20;
        assert!(room(100 * mb, 216 * mb).is_ok());
        assert!(room(100 * mb, 215 * mb).is_err());
    }

    #[tokio::test]
    async fn an_older_haul_says_how_to_go_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("haul.db");
        let db = crate::db::connect(&path).await.unwrap();
        sqlx::query(
            "INSERT INTO _sqlx_migrations(version, description, success, checksum, execution_time)
             VALUES(9999, 'later', 1, x'00', 0)",
        )
        .execute(&db)
        .await
        .unwrap();
        db.close().await;
        let copy = dir.path().join("haul.db.before-99.0.0");
        std::fs::write(&copy, "").unwrap();
        let error = crate::db::connect(&path).await.unwrap_err().to_string();
        assert!(error.contains(copy.to_str().unwrap()), "{error}");
    }
}
