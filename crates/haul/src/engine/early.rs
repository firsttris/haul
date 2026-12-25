//! Extracting an archive as soon as its volumes are there, while the package still loads (JD does
//! the same). The package's own extraction at the end (`extract.rs`) does what is left and tells
//! how it went: a failure here is only logged, and nobody is asked for a password yet.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::extract::{
    file_names, missing_volumes, package_passwords, rar_ends, ArchiveSet, Attempts, Loading, Sets,
};
use super::worker::has_extension;
use super::Engine;
use crate::db::{self, status};
use crate::events::Topic;
use crate::files;
use crate::scripts::Event;

/// Held while archives are extracted early, one package after the other. Inside: the archives
/// of each package that failed, which wait for the package's own extraction.
pub(super) type Early = tokio::sync::Mutex<HashMap<i64, HashSet<PathBuf>>>;

impl Engine {
    /// Extracts the archives of a package that still loads whose volumes are all there.
    pub(super) async fn extract_early(&self, package_id: i64) {
        let mut early = self.early.lock().await;
        // The folder must not change under it.
        let folder = self.folder_lock(package_id);
        let _folder = folder.read().await;
        // Only now: the package may have ended, or been deleted, while this waited.
        let Ok(Some(pkg)) = db::get_package(&self.db, package_id).await else {
            early.remove(&package_id);
            return;
        };
        let loads = db::package_downloads(&self.db, package_id)
            .await
            .is_ok_and(|d| d.iter().any(|d| d.status != status::FINISHED));
        if !loads || pkg.extract.as_deref() == Some("running") {
            return;
        }
        // Its extraction started with the first archive tried.
        let mut failed = early.remove(&package_id).unwrap_or_default();
        let mut started = pkg.extracted || !failed.is_empty();
        let quiet = db::Package {
            ask_archive_password: Some(false),
            ..pkg
        };
        let passwords = package_passwords(Some(&quiet));
        let job = self.extractions.begin(Some(package_id), &self.shutdown);
        let mut attempts = Attempts::new(job);
        for (dir, sets) in self.package_sets(package_id, Sets::Left).await {
            let rel = files::relative(&self.done_dir(), &dir);
            for set in self.complete_sets(&dir, sets).await {
                let archive = dir.join(&set.0);
                if failed.contains(&archive) || self.extracting_near(&rel) {
                    continue;
                }
                if !started {
                    self.package_script_event(Event::ExtractStarted, &quiet, None);
                    started = true;
                }
                let volumes = set.1.clone();
                let only = Some(vec![set]);
                let run =
                    self.extract_dir(&dir, &rel, Some(&quiet), &passwords, only, &mut attempts);
                match run.await {
                    Ok(()) => self.mark_extracted(&dir, &volumes).await,
                    // The package is gone, or goes on after the restart.
                    Err(_) if attempts.job.cancelled() => return,
                    Err(e) => {
                        tracing::warn!(package_id, "extract early: {e:#}");
                        failed.insert(archive);
                    }
                }
                self.events.changed(Topic::Downloads);
                self.events.changed(Topic::Files);
            }
        }
        if !failed.is_empty() {
            early.insert(package_id, failed);
        }
    }

    /// The sets among `sets` that nothing still loading can belong to. A download whose name is
    /// not known yet could be a further volume, unless the RAR itself says it has none.
    async fn complete_sets(&self, dir: &Path, sets: Vec<ArchiveSet>) -> Vec<ArchiveSet> {
        let mut loading = self.downloads_in_dir(dir).await;
        loading.retain(|d| d.status != status::FINISHED);
        let named = loading
            .iter()
            .all(|d| d.online != "unknown" && has_extension(&d.name));
        let loading = Loading::new(loading.into_iter().map(|d| d.name), &file_names(dir).await);
        sets.into_iter()
            .filter(|(_, volumes)| {
                loading.volumes(volumes).is_none()
                    && missing_volumes(dir, volumes).is_empty()
                    && (named || rar_ends(dir, volumes))
            })
            .collect()
    }

    /// The package's own extraction leaves these volumes out.
    async fn mark_extracted(&self, dir: &Path, volumes: &[String]) {
        for d in self.finished_in_dir(dir, volumes).await {
            let marked = sqlx::query("UPDATE downloads SET extracted = 1 WHERE id = ?")
                .bind(d.id)
                .execute(&self.db)
                .await;
            if let Err(e) = marked {
                tracing::warn!("extract early: {e}");
            }
        }
    }
}
