//! Unpacks finished packages with `7z` (and `unrar` as fallback for RAR).

mod attempt;
mod causes;
mod contents;
mod folder;
mod full_disk;
mod manual;
mod nested;
#[cfg(test)]
mod nested_tests;
mod one;
#[cfg(test)]
mod package_extraction_tests;
#[cfg(test)]
mod password_tries_tests;
mod passwords;
#[cfg(test)]
mod pathless_tests;
mod queue;
#[cfg(all(test, target_os = "linux"))]
mod queue_limit_tests;
#[cfg(all(test, target_os = "linux"))]
mod queue_tests;
mod rar;
#[cfg(test)]
mod real_tools_tests;
mod sets;
#[cfg(test)]
mod several_archives_tests;
mod staging;
mod tools;
mod turns;
#[cfg(test)]
mod turns_tests;
mod verify;
mod volumes;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, Result};

pub(super) use passwords::{package_passwords, Attempts};
pub use queue::Queue;
use sets::archive_sets;
pub(super) use sets::Loading;
pub use sets::{is_archive, ArchiveSet};
pub use tools::available_tools;
pub(crate) use tools::find_program;
pub(super) use volumes::{missing_volumes, rar_ends};

use super::Engine;
use crate::db::{self, status};
use crate::events::Topic;
use crate::files;
use crate::scripts::Event;

/// [`files::file_names`] off the async runtime.
pub(super) async fn file_names(dir: &Path) -> Vec<String> {
    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || files::file_names(&dir))
        .await
        .unwrap_or_default()
}

/// How `Engine::extract_package` ended when it did not fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extraction {
    /// The package has no archives.
    Nothing,
    /// Its archives were extracted.
    Done,
    /// Another extraction of the package is running; that one carries on. Or this one was
    /// stopped: the package was deleted, or Haul ends.
    Busy,
}

/// Which of a package's archive sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sets {
    All,
    /// Without those already extracted while the package loaded (`early.rs`).
    Left,
}

/// Marks the package for its extraction once all its files are finished. `pending` survives a
/// restart (`resume_pending_extractions`) and goes again if there is nothing to extract.
/// `auto_extract`: the setting, for a package without its own.
pub(super) async fn expect_extraction(
    db: &mut sqlx::SqliteConnection,
    package_id: i64,
    auto_extract: bool,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE packages SET extract = 'pending', extract_error = NULL
         WHERE id = ?1 AND extract IS NOT 'running' AND COALESCE(auto_extract, ?3)
         AND NOT EXISTS (SELECT 1 FROM downloads WHERE package_id = ?1 AND status != ?2)",
    )
    .bind(package_id)
    .bind(status::FINISHED)
    .bind(auto_extract)
    .execute(db)
    .await?;
    Ok(())
}

/// Whether archives of the package were extracted already: by itself, or as volumes of an archive
/// it shares with another package in its folder.
fn extracted_early(pkg: &db::Package, downloads: &[db::Download]) -> bool {
    pkg.extracted || downloads.iter().any(|d| d.extracted)
}

impl Engine {
    /// The settings with what the package brings along instead (`AddLinks::auto_extract`, …).
    /// Takes the package itself, as read when its extraction began: it can be off the list
    /// before the end ("Clear finished"), and its choice still counts.
    fn extraction_settings(&self, package: Option<&db::Package>) -> db::Settings {
        let settings = self.settings();
        let Some(p) = package else { return settings };
        db::Settings {
            auto_extract: p.auto_extract.unwrap_or(settings.auto_extract),
            delete_archives: p.delete_archives.unwrap_or(settings.delete_archives),
            remove_archive_downloads: p
                .remove_archive_downloads
                .unwrap_or(settings.remove_archive_downloads),
            ask_archive_password: p
                .ask_archive_password
                .unwrap_or(settings.ask_archive_password),
            ..settings
        }
    }

    /// A download finished: once the whole package is done, extract it and/or move it.
    pub(super) async fn on_download_finished(self: Arc<Self>, package_id: i64) {
        let Ok(downloads) = db::package_downloads(&self.db, package_id).await else {
            return;
        };
        let Ok(package) = db::get_package(&self.db, package_id).await else {
            return;
        };
        let settings = self.extraction_settings(package.as_ref());
        let auto_extract = settings.auto_extract;
        if downloads.iter().any(|d| d.status != status::FINISHED) {
            if auto_extract && settings.extract_early {
                self.extract_early(package_id).await;
            }
            return;
        }
        // Without extraction there is nothing to wait for.
        if auto_extract && self.waits_for_volumes(package_id).await {
            tracing::info!(package_id, "extract: waiting for volumes still downloading");
            self.drop_pending_extraction(package_id).await;
            return;
        }
        self.complete_package(package_id, auto_extract).await;
    }

    /// Whether every archive of the package has a volume still loading in another package of
    /// its folder: that one's end starts the extraction.
    async fn waits_for_volumes(&self, package_id: i64) -> bool {
        let groups = self.package_sets(package_id, Sets::Left).await;
        for (dir, sets) in &groups {
            let loading = self.loading_in(dir).await;
            if !sets
                .iter()
                .all(|(_, members)| loading.volumes(members).is_some())
            {
                return false;
            }
        }
        !groups.is_empty()
    }

    /// The expected extraction does not come (see `expect_extraction`).
    async fn drop_pending_extraction(&self, package_id: i64) {
        let dropped =
            sqlx::query("UPDATE packages SET extract = NULL WHERE id = ? AND extract = 'pending'")
                .bind(package_id)
                .execute(&self.db)
                .await;
        match dropped {
            Ok(r) if r.rows_affected() > 0 => self.events.changed(Topic::Downloads),
            Ok(_) => {}
            Err(e) => tracing::warn!(package_id, "extract: {e:#}"),
        }
    }

    /// All files of the package are done: extract it if that is on, then tell the scripts it is
    /// finished. A failed extraction is `extract.failed` instead, and one that another run
    /// has in hand ends there.
    async fn complete_package(&self, package_id: i64, extract: bool) {
        // Before the extraction: it may take the downloads, and the package, off the list.
        let finished = self.finished_package(package_id).await;
        if extract {
            match self.extract_sets(package_id, Sets::Left).await {
                Ok(Extraction::Busy) => return,
                Ok(Extraction::Done) => {}
                Ok(Extraction::Nothing) => self.drop_pending_extraction(package_id).await,
                Err(e) => {
                    tracing::warn!(package_id, "extract: {e:#}");
                    return;
                }
            }
        } else {
            // Switched off since the last file ended.
            self.drop_pending_extraction(package_id).await;
        }
        if let Some(finished) = finished {
            self.package_finished_script_event(finished).await;
        }
    }

    /// The package's archive sets, per folder it downloaded into (its folder and the
    /// subfolders of a crawled folder, each extracted where it is): those with at least one
    /// file the package downloaded, with all their volumes. Another package's archives in the
    /// same folder stay out (a Linksammler package started in parts shares its folder), so they
    /// are neither extracted twice nor, half downloaded, the reason this package fails. If none
    /// of the package's files is there any more (renamed or moved in Fertig): every set in the
    /// folder. Folders without sets are left out.
    pub(super) async fn package_sets(
        &self,
        package_id: i64,
        which: Sets,
    ) -> Vec<(PathBuf, Vec<ArchiveSet>)> {
        let Ok(Some(pkg)) = db::get_package(&self.db, package_id).await else {
            return Vec::new();
        };
        let downloads = db::package_downloads(&self.db, package_id)
            .await
            .unwrap_or_default();
        // Only the folders it downloads into: a package wholly in subfolders leaves the
        // archives of another package in its main folder alone.
        let mut dirs = Vec::new();
        for d in &downloads {
            let dir = self.download_dir(&pkg, d);
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        if dirs.is_empty() {
            dirs.push(self.package_dir(&pkg));
        }
        let mut groups = Vec::new();
        for dir in dirs {
            let names = file_names(&dir).await;
            let finished: Vec<&db::Download> = downloads
                .iter()
                .filter(|d| d.status == status::FINISHED && self.download_dir(&pkg, d) == dir)
                .collect();
            // Archives extracted before and deleted since were not renamed, also if another
            // package in the folder extracted them.
            let present = (which == Sets::Left && extracted_early(&pkg, &downloads))
                || finished.iter().any(|d| names.contains(&d.name));
            let own: HashSet<&str> = finished
                .iter()
                .filter(|d| which == Sets::All || !d.extracted)
                .map(|d| d.name.as_str())
                .collect();
            let mut sets = archive_sets(&names);
            sets.retain(|(_, members)| {
                !present || members.iter().any(|m| own.contains(m.as_str()))
            });
            if !sets.is_empty() {
                groups.push((dir, sets));
            }
        }
        groups
    }

    /// Extracts the package's archives in its folder (see `package_sets`) and records the
    /// result on the package.
    pub async fn extract_package(&self, package_id: i64) -> Result<Extraction> {
        let outcome = self.extract_sets(package_id, Sets::All).await;
        // Also after one that was stopped: the queue may have waited for it.
        self.check_queue_end().await;
        outcome
    }

    /// Whether nothing is left for the extraction at the end of the package because its archives
    /// were extracted early; the package is done then.
    async fn all_extracted_early(&self, pkg: &db::Package) -> Result<bool> {
        let downloads = db::package_downloads(&self.db, pkg.id).await?;
        if !extracted_early(pkg, &downloads) {
            return Ok(false);
        }
        sqlx::query(
            "UPDATE packages SET extracted = 1,
             extract = CASE extract WHEN 'pending' THEN 'done' ELSE extract END WHERE id = ?",
        )
        .bind(pkg.id)
        .execute(&self.db)
        .await?;
        self.events.changed(Topic::Downloads);
        Ok(true)
    }

    async fn store_outcome(&self, package_id: i64, error: Option<&str>) -> Result<()> {
        sqlx::query(
            "UPDATE packages SET extract = ?, extract_error = ?, extract_ended_at = ? WHERE id = ?",
        )
        .bind(if error.is_some() { "failed" } else { "done" })
        .bind(error)
        .bind(crate::util::now_ms())
        .bind(package_id)
        .execute(&self.db)
        .await?;
        self.events.changed(Topic::Downloads);
        self.events.changed(Topic::Files);
        Ok(())
    }

    /// For the caller to do afterwards: [`Self::check_queue_end`].
    async fn extract_sets(&self, package_id: i64, which: Sets) -> Result<Extraction> {
        // An archive being extracted early ends first; none starts once this counts as running.
        let mut early_failed = self.early.lock().await;
        // Until it counts as running: from then on the folder cannot change.
        let folder = self.folder_lock(package_id);
        let folder = folder.read().await;
        let pkg = match db::get_package(&self.db, package_id).await? {
            Some(pkg) => pkg,
            // Emptied while this waited, by the early extraction of an archive it shares.
            None if which == Sets::Left => return Ok(Extraction::Nothing),
            None => return Err(anyhow!(crate::msg!("server_package_notFound"))),
        };
        let groups = self.package_sets(package_id, which).await;
        let failed_early = early_failed.remove(&package_id).is_some();
        let started =
            which == Sets::Left && self.settings().extract_early && (pkg.extracted || failed_early);
        if groups.is_empty() && which == Sets::Left && self.all_extracted_early(&pkg).await? {
            return Ok(Extraction::Done);
        }
        if groups.is_empty() {
            return Ok(Extraction::Nothing);
        }
        // Before it counts as running: whoever deletes the package from now on stops it.
        let mut attempts = Attempts::new(self.extractions.begin(Some(package_id), &self.shutdown));
        let claimed = sqlx::query(
            "UPDATE packages SET extract = 'running', extract_error = NULL
             WHERE id = ? AND (extract IS NULL OR extract != 'running')",
        )
        .bind(package_id)
        .execute(&self.db)
        .await?;
        if claimed.rows_affected() == 0 || attempts.job.cancelled() {
            return Ok(Extraction::Busy);
        }
        let _completing = self.script_state.completing();
        drop(folder);
        drop(early_failed);
        self.events.changed(Topic::Downloads);
        if !started {
            self.package_script_event(Event::ExtractStarted, &pkg, None);
        }
        let passwords = package_passwords(Some(&pkg));
        let mut errors = Vec::new();
        let mut left = groups.len();
        for (dir, sets) in groups {
            left -= 1;
            let rel = files::relative(&self.done_dir(), &dir);
            if let Err(e) = self
                .extract_dir(
                    &dir,
                    &rel,
                    Some(&pkg),
                    &passwords,
                    Some(sets),
                    &mut attempts,
                )
                .await
            {
                errors.push(format!("{e:#}"));
            }
            let all_out = left == 0 && errors.is_empty();
            if attempts.job.cancelled() && !(all_out && self.shutdown.is_cancelled()) {
                // Deleted; or Haul ends, and `running` goes on after the restart.
                return Ok(Extraction::Busy);
            }
            if attempts.hopeless {
                break;
            }
        }
        drop(attempts);
        let error = (!errors.is_empty()).then(|| errors.join("\n"));
        self.store_outcome(package_id, error.as_deref()).await?;
        match error {
            Some(e) => {
                self.package_script_event(Event::ExtractFailed, &pkg, Some(&e));
                Err(anyhow!(e))
            }
            None => Ok(Extraction::Done),
        }
    }
}

/// Held by tests that change `PATH` or need the real extractors on it.
#[cfg(test)]
pub(crate) static PATH_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
