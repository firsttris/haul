//! Extracting the archives of one folder, and the downloads that go there.

use std::path::Path;

use anyhow::{anyhow, Result};

use super::file_names;
use super::passwords::Attempts;
use super::volumes::{archive_set, find_archives, missing_volumes, set_key, ArchiveSet};
use crate::db::{self, status};
use crate::engine::Engine;

impl Engine {
    /// Extracts every archive set directly inside `dir` (or only the sets `only`: first volume
    /// and all volumes), reporting the overall percentage under `rel` (the folder relative to
    /// the done folder).
    pub(in crate::engine) async fn extract_dir(
        &self,
        dir: &Path,
        rel: &str,
        package: Option<&db::Package>,
        passwords: &[String],
        only: Option<Vec<ArchiveSet>>,
        attempts: &mut Attempts,
    ) -> Result<()> {
        let package_id = package.map(|p| p.id);
        let sets: Vec<ArchiveSet> = match only {
            Some(sets) => sets,
            None => {
                let names = file_names(dir).await;
                find_archives(&names)
                    .0
                    .iter()
                    .filter_map(|first| archive_set(&names, first))
                    .collect()
            }
        };
        let (ready, mut errors) = self.complete_only(dir, sets).await;
        let n = ready.len().max(1) as u32;
        self.set_extract_progress(rel, package_id, Some(0));
        // One that fails does not keep the others packed; what went wrong is told at the end.
        for (i, (first, volumes)) in ready.iter().enumerate() {
            let mut report = |p: u8| {
                self.set_extract_progress(
                    rel,
                    package_id,
                    Some(((i as u32 * 100 + p as u32) / n) as u8),
                );
            };
            let run = self.extract_archive(dir, first, package, passwords, attempts, &mut report);
            match run.await {
                Ok(()) => self.archive_extracted(dir, volumes, package).await,
                Err(e) => {
                    errors.push(format!("{first}: {}", e.message));
                    if e.ends_run {
                        break;
                    }
                }
            }
        }
        self.set_extract_progress(rel, package_id, None);
        match errors.is_empty() {
            true => Ok(()),
            false => Err(anyhow!(errors.join("\n"))),
        }
    }

    /// The sets with all their volumes, and what is wrong with the others (JD leaves an
    /// incomplete archive alone and says so).
    async fn complete_only(
        &self,
        dir: &Path,
        sets: Vec<ArchiveSet>,
    ) -> (Vec<ArchiveSet>, Vec<String>) {
        let loading = self.loading_names(dir).await;
        let mut incomplete = Vec::new();
        let mut ready = Vec::new();
        for (first, volumes) in sets {
            if let Some(names) = self.loading_volumes(&volumes, &loading) {
                incomplete.push(crate::msg!(
                    "server_extract_notDownloaded",
                    archive = first,
                    names = names.join(", ")
                ));
                continue;
            }
            let missing = missing_volumes(dir, &volumes);
            if missing.is_empty() {
                ready.push((first, volumes));
                continue;
            }
            tracing::info!(archive = %first, missing = ?missing, "extract: archive incomplete");
            incomplete.push(crate::msg!(
                "server_extract_partsMissing",
                archive = first,
                missing = missing.join(", ")
            ));
        }
        (ready, incomplete)
    }

    /// Marks the package and, if that is on, removes the archive's files and downloads: at once,
    /// so a package of many archives needs less room, and one that fails keeps only its own.
    async fn archive_extracted(
        &self,
        dir: &Path,
        volumes: &[String],
        package: Option<&db::Package>,
    ) {
        let marked = sqlx::query("UPDATE packages SET extracted = 1 WHERE id = ?")
            .bind(package.map(|p| p.id))
            .execute(&self.db)
            .await;
        if let Err(e) = marked {
            tracing::warn!("extract: {e}");
        }
        let settings = self.extraction_settings(package);
        if settings.delete_archives {
            for name in volumes {
                let _ = tokio::fs::remove_file(dir.join(name)).await;
            }
        }
        // JD `isDeleteArchiveDownloadlinksAfterExtraction`: the extracted volumes' entries go
        // from the list (an emptied package with them); the package's other files stay.
        if settings.remove_archive_downloads {
            self.remove_finished(dir, volumes).await;
        }
    }

    /// Takes the finished downloads called `names` in `dir` off the list.
    async fn remove_finished(&self, dir: &Path, names: &[String]) {
        let ids: Vec<i64> = self
            .downloads_in_dir(dir)
            .await
            .into_iter()
            .filter(|d| d.status == status::FINISHED && names.contains(&d.name))
            .map(|d| d.id)
            .collect();
        if let Err(e) = self.delete(&ids).await {
            tracing::warn!("extract: removing the archive downloads: {e:#}");
        }
    }

    /// The downloads that go into `dir`, of any package there (into its folder or a subfolder).
    pub(in crate::engine) async fn downloads_in_dir(&self, dir: &Path) -> Vec<db::Download> {
        let Ok(dir) = dir.canonicalize() else {
            return Vec::new();
        };
        let packages: Vec<db::Package> = sqlx::query_as("SELECT * FROM packages")
            .fetch_all(&self.db)
            .await
            .unwrap_or_default();
        let mut downloads = Vec::new();
        for p in packages {
            let Ok(base) = self.package_dir(&p).canonicalize() else {
                continue;
            };
            if !dir.starts_with(&base) {
                continue;
            }
            downloads.extend(
                db::package_downloads(&self.db, p.id)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|d| {
                        self.download_dir(&p, d)
                            .canonicalize()
                            .is_ok_and(|d| d == dir)
                    }),
            );
        }
        downloads
    }

    /// Names of the downloads not finished yet that go into `dir` (any package there).
    pub(super) async fn loading_names(&self, dir: &Path) -> Vec<String> {
        self.downloads_in_dir(dir)
            .await
            .into_iter()
            .filter(|d| d.status != status::FINISHED)
            .map(|d| d.name)
            .collect()
    }

    /// The downloads among `loading` that belong to the set of `members` (JD: an archive with
    /// a part not downloaded yet is incomplete), if any.
    pub(in crate::engine) fn loading_volumes(
        &self,
        members: &[String],
        loading: &[String],
    ) -> Option<Vec<String>> {
        let key = members.iter().find_map(|m| set_key(m))?.0;
        let names: Vec<String> = loading
            .iter()
            .filter(|n| set_key(n).is_some_and(|(k, _)| k == key))
            .cloned()
            .collect();
        (!names.is_empty()).then_some(names)
    }
}
