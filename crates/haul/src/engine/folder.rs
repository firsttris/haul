//! Changing a package's folder, also once it runs: what is finished moves along, what is still
//! loading goes to the new folder when it is done.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use tokio::sync::RwLock;

use super::worker::{move_file, partial_path};
use super::Engine;
use crate::db::{self, status, Download, Package};
use crate::events::Topic;
use crate::{files, util};

/// How long to wait for a finished file that is just being moved (a copy to another disk).
const MOVE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Folders {
    /// Per package: read while its folder is used, written while it changes.
    locks: Mutex<HashMap<i64, Arc<RwLock<()>>>>,
    /// One package moves its files at a time, so two cannot take the same name.
    moving: tokio::sync::Mutex<()>,
}

/// `lock`, or an error if somebody holds it for long.
async fn soon<T>(lock: impl std::future::Future<Output = T>) -> Result<T> {
    tokio::time::timeout(MOVE_TIMEOUT, lock)
        .await
        .map_err(|_| anyhow!(crate::msg!("server_package_folderBusy")))
}

impl Engine {
    pub(super) fn folder_lock(&self, package: i64) -> Arc<RwLock<()>> {
        let mut locks = self.folders.locks.lock().unwrap();
        locks.retain(|_, lock| Arc::strong_count(lock) > 1);
        locks.entry(package).or_default().clone()
    }

    /// Gives the package the folder `dir` (relative to the done folder). Only the package's own
    /// files move: the folder may hold others. Nothing is overwritten.
    pub async fn change_folder(self: &Arc<Self>, id: i64, dir: &str) -> Result<()> {
        let (this, dir) = (self.clone(), util::sanitize_rel_dir(dir));
        // A task of its own: a browser that goes away must not stop it halfway.
        tokio::spawn(async move { this.move_to_folder(id, dir).await }).await?
    }

    async fn move_to_folder(&self, id: i64, dir: String) -> Result<()> {
        let old = db::get_package(&self.db, id)
            .await?
            .ok_or_else(|| anyhow!(crate::msg!("server_package_notFound")))?;
        if util::sanitize_rel_dir(&old.target_dir) == dir {
            return Ok(());
        }
        let lock = self.folder_lock(id);
        let _alone = soon(lock.write()).await?;
        // Again: its extraction may have started in the meantime.
        let old = db::get_package(&self.db, id)
            .await?
            .ok_or_else(|| anyhow!(crate::msg!("server_package_notFound")))?;
        let new = Package {
            target_dir: dir,
            ..old.clone()
        };
        let files = self.finished_files(&old, &new).await?;
        self.may_move(&old, &files)?;
        let _moving = match files.is_empty() {
            true => None,
            false => Some(soon(self.folders.moving.lock()).await?),
        };
        if let Some((_, taken)) = files.iter().find(|(_, to)| is_taken(to)) {
            bail!(crate::msg!(
                "server_api_alreadyExists",
                name = files::relative(&self.done_dir(), taken)
            ));
        }
        move_all(&files).await?;
        sqlx::query("UPDATE packages SET target_dir = ? WHERE id = ?")
            .bind(&new.target_dir)
            .bind(id)
            .execute(&self.db)
            .await?;
        self.remove_empty_folders(&old, &files).await;
        self.events.changed(Topic::Downloads);
        self.events.changed(Topic::Files);
        Ok(())
    }

    /// Where the package's finished files are and where they go. Those that are no longer there
    /// (deleted or moved under "Done") are left out, also if another package has loaded the
    /// same name there since.
    async fn finished_files(
        &self,
        old: &Package,
        new: &Package,
    ) -> Result<Vec<(PathBuf, PathBuf)>> {
        let mut files = Vec::new();
        for d in db::package_downloads(&self.db, old.id).await? {
            let from = self.download_dir(old, &d).join(&d.name);
            if d.status != status::FINISHED
                || !from.is_file()
                || self.loaded_since(&d, &from).await?
            {
                continue;
            }
            let file = (from, self.download_dir(new, &d).join(&d.name));
            // Deleted and loaded again in this package: one file, two entries.
            if !files.contains(&file) {
                files.push(file);
            }
        }
        Ok(files)
    }

    /// Whether the file `path` of `d` is by now that of another package.
    async fn loaded_since(&self, d: &Download, path: &Path) -> Result<bool> {
        let later: Vec<Download> = sqlx::query_as(
            "SELECT * FROM downloads
             WHERE name = ? AND status = ? AND package_id != ?
               AND (COALESCE(finished_at, 0), id) > (?, ?)",
        )
        .bind(&d.name)
        .bind(status::FINISHED)
        .bind(d.package_id)
        .bind(d.finished_at.unwrap_or(0))
        .bind(d.id)
        .fetch_all(&self.db)
        .await?;
        for other in later {
            let package = db::get_package(&self.db, other.package_id).await?;
            if package.is_some_and(|p| self.download_dir(&p, &other).join(&other.name) == path) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn may_move(&self, package: &Package, files: &[(PathBuf, PathBuf)]) -> Result<()> {
        // Nobody knows which of the files in the folder came out of the archives.
        if package.extracted {
            bail!(crate::msg!("server_package_extracted"));
        }
        let rel = files::relative(&self.done_dir(), &self.package_dir(package));
        if matches!(package.extract.as_deref(), Some("pending" | "running"))
            || (!files.is_empty() && self.extracting_near(&rel))
        {
            bail!(crate::msg!(
                "server_api_extracting",
                path = package.target_dir
            ));
        }
        Ok(())
    }

    /// The folders the files came from, if nothing else is in them; never the done folder.
    async fn remove_empty_folders(&self, old: &Package, files: &[(PathBuf, PathBuf)]) {
        let (root, base) = (self.done_dir(), self.package_dir(old));
        let mut dirs: Vec<&Path> = files
            .iter()
            .flat_map(|(from, _)| from.ancestors().skip(1))
            .filter(|dir| dir.starts_with(&base) && *dir != root)
            .collect();
        dirs.sort_by_key(|dir| std::cmp::Reverse(dir.components().count()));
        dirs.dedup();
        for dir in dirs {
            let _ = tokio::fs::remove_dir(dir).await;
        }
    }
}

/// Something is there, a link to nowhere too, or is just being copied there.
fn is_taken(path: &Path) -> bool {
    path.symlink_metadata().is_ok() || partial_path(path).symlink_metadata().is_ok()
}

/// All or none: if one cannot be moved, the others go back.
async fn move_all(files: &[(PathBuf, PathBuf)]) -> Result<()> {
    for (n, (from, to)) in files.iter().enumerate() {
        let moved = async {
            if let Some(dir) = to.parent() {
                tokio::fs::create_dir_all(dir).await?;
            }
            move_file(from, to).await
        };
        if let Err(e) = moved.await {
            for (from, to) in &files[..n] {
                if let Err(e) = move_file(to, from).await {
                    tracing::error!(file = %to.display(), "moving back: {e}");
                }
            }
            return Err(e.into());
        }
    }
    Ok(())
}
