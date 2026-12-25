//! "Extract" in the Done view.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, Result};

use super::passwords::{package_passwords, Attempts};
use super::sets::{archive_set, ArchiveSet};
use crate::db;
use crate::engine::Engine;
use crate::events::Topic;
use crate::files;

impl Engine {
    /// "Entpacken" in the Fertig view for the selected entries. A folder: all archive sets in it
    /// (through its package if it has one, which keeps passwords and status). A file: the set
    /// it belongs to, whichever volume was picked; several volumes of one set run once. Runs in
    /// the background, one job after the other.
    pub fn extract_paths(self: &Arc<Self>, paths: &[String]) -> Result<()> {
        let mut jobs: Vec<(PathBuf, Option<ArchiveSet>)> = Vec::new();
        for rel in paths {
            let path = files::resolve(&self.done_dir(), rel)?;
            let job = if path.is_dir() {
                (path, None)
            } else {
                let dir = path
                    .parent()
                    .ok_or_else(|| anyhow!(crate::msg!("server_files_invalidPath")))?
                    .to_path_buf();
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let set = archive_set(&files::file_names(&dir), &name).ok_or_else(|| {
                    anyhow!(crate::msg!("server_extract_notArchive", name = name))
                })?;
                (dir, Some(set))
            };
            // A whole folder covers its sets; a set is only needed once.
            let covered = jobs.iter().any(|(d, s)| {
                *d == job.0
                    && (s.is_none() || s.as_ref().map(|x| &x.0) == job.1.as_ref().map(|x| &x.0))
            });
            if !covered {
                if job.1.is_none() {
                    jobs.retain(|(d, _)| *d != job.0);
                }
                jobs.push(job);
            }
        }
        if jobs.is_empty() {
            anyhow::bail!(crate::msg!("server_extract_nothingSelected"));
        }
        for (dir, _) in &jobs {
            if self
                .extract_progress_of(&files::relative(&self.done_dir(), dir))
                .is_some()
            {
                anyhow::bail!(crate::msg!(
                    "server_extract_alreadyRunning",
                    path = dir.display()
                ));
            }
        }
        // All of them from now on: those that wait count as being extracted too.
        for (dir, _) in &jobs {
            let folder = files::relative(&self.done_dir(), dir);
            self.set_extract_progress(&folder, None, Some(0));
        }
        let this = self.clone();
        tokio::spawn(async move {
            let mut jobs = std::collections::VecDeque::from(jobs);
            while let Some((dir, set)) = jobs.pop_front() {
                let folder = files::relative(&this.done_dir(), &dir);
                this.extract_selected(&dir, &folder, set).await;
                let more = jobs.iter().any(|(d, _)| *d == dir);
                this.set_extract_progress(&folder, None, more.then_some(0));
                this.events.changed(Topic::Files);
            }
            // The queue may have waited for it.
            this.check_queue_end().await;
        });
        Ok(())
    }

    /// One folder, or one archive in it, and what the Done view says about it afterwards.
    async fn extract_selected(&self, dir: &Path, folder: &str, set: Option<ArchiveSet>) {
        let package = self.package_for_dir(dir).await;
        let result = match (package, set) {
            (Some(id), None) => self.extract_package(id).await.map(|_| ()),
            (package, set) => {
                let package = match package {
                    Some(id) => db::get_package(&self.db, id).await.ok().flatten(),
                    None => None,
                };
                let passwords = package_passwords(package.as_ref());
                let only = set.map(|s| vec![s]);
                let id = package.as_ref().map(|p| p.id);
                let mut attempts = Attempts::new(self.extractions.begin(id, &self.shutdown));
                let run = self.extract_dir(
                    dir,
                    folder,
                    package.as_ref(),
                    &passwords,
                    only,
                    &mut attempts,
                );
                let result = run.await;
                if attempts.job.cancelled() {
                    return;
                }
                result
            }
        };
        let mut errors = self.folder_errors.lock().unwrap();
        match result {
            Ok(()) => errors.remove(folder),
            Err(e) => errors.insert(folder.to_string(), format!("{e:#}")),
        };
    }

    /// The package whose folder `dir` is, if any.
    pub async fn package_for_dir(&self, dir: &Path) -> Option<i64> {
        let packages: Vec<db::Package> = sqlx::query_as("SELECT * FROM packages")
            .fetch_all(&self.db)
            .await
            .ok()?;
        let dir = dir.canonicalize().ok()?;
        packages
            .into_iter()
            .find(|p| self.package_dir(p).canonicalize().is_ok_and(|d| d == dir))
            .map(|p| p.id)
    }
}
