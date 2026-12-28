//! Extracting the archives of one folder, and the downloads that go there.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};

use super::file_names;
use super::passwords::Attempts;
use super::queue::Gone;
use super::sets::{archive_sets, ArchiveSet, Loading};
use super::volumes::missing_volumes;
use crate::db::{self, status};
use crate::engine::Engine;

/// Whether an archive held a file called like its volume. On a file system that ignores case that file
/// has taken the volume's place also when only the case differs.
fn came_out(volume: &str, names: &[PathBuf]) -> bool {
    let volume = volume.to_lowercase();
    names
        .iter()
        .any(|n| n.to_string_lossy().to_lowercase() == volume)
}

fn nested_candidates<'a>(
    files: &'a [PathBuf],
    volumes: &[String],
) -> BTreeMap<&'a Path, Vec<String>> {
    let volumes: Vec<_> = volumes.iter().map(|name| name.to_lowercase()).collect();
    let mut folders = BTreeMap::<_, Vec<_>>::new();
    for path in files {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
        else {
            continue;
        };
        // A payload can replace a volume with a file bearing the same name.
        if parent.as_os_str().is_empty() && volumes.contains(&name.to_lowercase()) {
            continue;
        }
        if super::is_archive(name) {
            folders.entry(parent).or_default().push(name.to_owned());
        }
    }
    folders
}

impl Engine {
    /// Extracts every archive set directly inside `dir` (or only the sets `only`: first volume
    /// and all volumes), reporting the overall percentage under `rel` (the folder relative to
    /// the done folder). Waits while another extraction has the folder.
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
            None => archive_sets(&file_names(dir).await),
        };
        let Ok(mut used) = attempts.job.folder(dir).await else {
            return Err(anyhow!("cancelled"));
        };
        let gone = used.meanwhile(&attempts.job);
        let sets = self.without_used(dir, sets, &gone, package_id).await;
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
                Ok(names) => {
                    match self
                        .extract_nested(
                            dir,
                            nested_candidates(&names, volumes),
                            package,
                            passwords,
                            attempts,
                            1,
                        )
                        .await
                    {
                        Ok(()) => {
                            let gone = self.archive_extracted(dir, volumes, &names, package).await;
                            used.add(gone, &attempts.job);
                        }
                        Err(e) => errors.push(format!("{first}: {e:#}")),
                    }
                }
                Err(e) => {
                    errors.push(format!("{first}: {}", e.message));
                    if e.ends_run {
                        attempts.hopeless = true;
                    }
                }
            }
            if attempts.hopeless {
                break;
            }
        }
        self.set_extract_progress(rel, package_id, None);
        match errors.is_empty() {
            true => Ok(()),
            false => Err(anyhow!(errors.join("\n"))),
        }
    }

    /// Only files produced by this extraction can form nested sets. The caller already
    /// holds the lock for `dir`; locks for subfolders are acquired from parent to child.
    async fn extract_nested(
        &self,
        dir: &Path,
        candidates: BTreeMap<&Path, Vec<String>>,
        package: Option<&db::Package>,
        passwords: &[String],
        attempts: &mut Attempts,
        depth: usize,
    ) -> Result<()> {
        const MAX_DEPTH: usize = 8;
        let mut errors = Vec::new();
        for (parent, names) in candidates {
            if depth > MAX_DEPTH {
                anyhow::bail!(crate::msg!("server_extract_nestedLimit", limit = MAX_DEPTH));
            }
            let folder = dir.join(parent);
            let mut used = if parent.as_os_str().is_empty() {
                None
            } else {
                Some(
                    attempts
                        .job
                        .folder(&folder)
                        .await
                        .map_err(|_| anyhow!("cancelled"))?,
                )
            };
            let (sets, incomplete) = self.complete_only(&folder, archive_sets(&names)).await;
            errors.extend(incomplete);
            for (first, volumes) in sets {
                let result = self
                    .extract_archive(&folder, &first, package, passwords, attempts, &mut |_| {})
                    .await;
                match result {
                    Ok(files) => {
                        let nested = Box::pin(self.extract_nested(
                            &folder,
                            nested_candidates(&files, &volumes),
                            package,
                            passwords,
                            attempts,
                            depth + 1,
                        ))
                        .await;
                        match nested {
                            Ok(()) => {
                                let gone = self
                                    .remove_volumes(&folder, &volumes, &files, package)
                                    .await;
                                if let Some(used) = &mut used {
                                    used.add(gone, &attempts.job);
                                }
                            }
                            Err(e) => errors.push(format!("{first}: {e:#}")),
                        }
                    }
                    Err(e) => {
                        errors.push(format!("{first}: {}", e.message));
                        attempts.hopeless |= e.ends_run;
                    }
                }
                if attempts.hopeless {
                    break;
                }
            }
            if attempts.hopeless {
                break;
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(anyhow!(errors.join("\n")))
        }
    }

    /// Without the archives another extraction was done with while this one waited for the folder.
    async fn without_used(
        &self,
        dir: &Path,
        mut sets: Vec<ArchiveSet>,
        used: &Gone,
        package_id: Option<i64>,
    ) -> Vec<ArchiveSet> {
        if used.is_empty() {
            return sets;
        }
        let there = file_names(dir).await;
        let before = sets.len();
        sets.retain(|(first, _)| match used.get(first) {
            Some(replaced) => !replaced && there.contains(first),
            None => true,
        });
        if sets.len() < before {
            self.note_extracted(package_id).await;
        }
        sets
    }

    /// The sets with all their volumes, and what is wrong with the others (JD leaves an
    /// incomplete archive alone and says so).
    async fn complete_only(
        &self,
        dir: &Path,
        sets: Vec<ArchiveSet>,
    ) -> (Vec<ArchiveSet>, Vec<String>) {
        let loading = self.loading_in(dir).await;
        let mut incomplete = Vec::new();
        let mut ready = Vec::new();
        for (first, volumes) in sets {
            if let Some(names) = loading.volumes(&volumes) {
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
    /// `names` came out of the archive: one of them can have taken the place of a volume. Returns
    /// the volumes that are not there any more.
    async fn archive_extracted(
        &self,
        dir: &Path,
        volumes: &[String],
        names: &[PathBuf],
        package: Option<&db::Package>,
    ) -> Gone {
        self.note_extracted(package.map(|p| p.id)).await;
        let gone = self.remove_volumes(dir, volumes, names, package).await;
        // Only the directly downloaded archive can remove entries from the download list.
        if self.extraction_settings(package).remove_archive_downloads {
            self.remove_finished(dir, volumes).await;
        }
        gone
    }

    async fn remove_volumes(
        &self,
        dir: &Path,
        volumes: &[String],
        names: &[PathBuf],
        package: Option<&db::Package>,
    ) -> Gone {
        let mut gone: Gone = volumes
            .iter()
            .filter(|v| came_out(v, names))
            .map(|v| (v.clone(), true))
            .collect();
        if self.extraction_settings(package).delete_archives {
            for name in volumes.iter().filter(|v| !came_out(v, names)) {
                let _ = tokio::fs::remove_file(dir.join(name)).await;
                gone.insert(name.clone(), false);
            }
        }
        gone
    }

    /// Takes the finished downloads called `names` in `dir` off the list. The extraction goes on.
    async fn remove_finished(&self, dir: &Path, names: &[String]) {
        let finished = self.finished_in_dir(dir, names).await;
        let ids: Vec<i64> = finished.into_iter().map(|d| d.id).collect();
        if let Err(e) = self.take_off_list(&ids).await {
            tracing::warn!("extract: removing the archive downloads: {e:#}");
        }
    }

    /// The finished downloads called `names` that went into `dir`, of any package. Only their
    /// packages are looked at: this runs once per archive.
    pub(in crate::engine) async fn finished_in_dir(
        &self,
        dir: &Path,
        names: &[String],
    ) -> Vec<db::Download> {
        let Ok(dir) = dir.canonicalize() else {
            return Vec::new();
        };
        let called: Vec<db::Download> = sqlx::query_as(
            "SELECT * FROM downloads WHERE status = ? AND name IN (SELECT value FROM json_each(?))",
        )
        .bind(status::FINISHED)
        .bind(serde_json::json!(names).to_string())
        .fetch_all(&self.db)
        .await
        .unwrap_or_default();
        let mut here = Vec::new();
        for d in called {
            if let Ok(Some(p)) = db::get_package(&self.db, d.package_id).await {
                let place = self.download_dir(&p, &d).canonicalize();
                if place.is_ok_and(|place| place == dir) {
                    here.push(d);
                }
            }
        }
        here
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

    /// The downloads not finished yet that go into `dir` (any package there).
    pub(super) async fn loading_in(&self, dir: &Path) -> Loading {
        let downloads = self.downloads_in_dir(dir).await.into_iter();
        let loading = downloads.filter(|d| d.status != status::FINISHED);
        Loading::new(loading.map(|d| d.name), &file_names(dir).await)
    }
}
