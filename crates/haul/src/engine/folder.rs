//! Changing a package's folder, also once it runs: what is finished moves along, what is still
//! loading goes to the new folder when it is done.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};

use super::worker::move_file;
use super::Engine;
use crate::db::{self, status, Package};
use crate::events::Topic;
use crate::{files, util};

/// How long to wait for a finished file that is just being moved (a copy to another disk).
const MOVE_TIMEOUT: Duration = Duration::from_secs(5);

impl Engine {
    /// Gives the package the folder `dir` (relative to the done folder). Only the package's own
    /// files move: the folder may hold others. Nothing is overwritten.
    pub async fn change_folder(self: &Arc<Self>, id: i64, dir: &str) -> Result<()> {
        let (this, dir) = (self.clone(), util::sanitize_rel_dir(dir));
        // A task of its own: a browser that goes away must not stop it halfway.
        tokio::spawn(async move { this.move_to_folder(id, dir).await }).await?
    }

    async fn move_to_folder(&self, id: i64, dir: String) -> Result<()> {
        let _alone = tokio::time::timeout(MOVE_TIMEOUT, self.folders.write())
            .await
            .map_err(|_| anyhow!(crate::msg!("server_package_folderBusy")))?;
        let old = db::get_package(&self.db, id)
            .await?
            .ok_or_else(|| anyhow!(crate::msg!("server_package_notFound")))?;
        if util::sanitize_rel_dir(&old.target_dir) == dir {
            return Ok(());
        }
        let new = Package {
            target_dir: dir,
            ..old.clone()
        };
        let files = self.finished_files(&old, &new).await?;
        if !files.is_empty() {
            self.may_move(&old)?;
        }
        if let Some((_, taken)) = files.iter().find(|(_, to)| to.exists()) {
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
    /// (deleted or moved under "Done") are left out.
    async fn finished_files(
        &self,
        old: &Package,
        new: &Package,
    ) -> Result<Vec<(PathBuf, PathBuf)>> {
        Ok(db::package_downloads(&self.db, old.id)
            .await?
            .iter()
            .filter(|d| d.status == status::FINISHED)
            .map(|d| {
                let from = self.download_dir(old, d).join(&d.name);
                (from, self.download_dir(new, d).join(&d.name))
            })
            .filter(|(from, _)| from.is_file())
            .collect())
    }

    fn may_move(&self, package: &Package) -> Result<()> {
        let extract = package.extract.as_deref();
        // Nobody knows which of the files in the folder came out of the archives.
        if extract == Some("done") {
            bail!(crate::msg!("server_package_extracted"));
        }
        let rel = files::relative(&self.done_dir(), &self.package_dir(package));
        if matches!(extract, Some("pending" | "running")) || self.extracting_near(&rel) {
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
