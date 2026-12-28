//! Archives that came out of an archive (JD: deep extraction, `ExtractionExtension.onNewFile`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};

use super::file_names;
use super::passwords::Attempts;
use super::queue::Gone;
use super::sets::archive_sets;
use super::volumes::{missing_volumes, rar_ends};
use crate::db;
use crate::engine::Engine;

const MAX_DEPTH: usize = 8;

/// By folder, the names of the archives in it.
type Candidates<'a> = BTreeMap<&'a Path, Vec<String>>;

/// Extracted archives whose nested sets may go on in the next ones.
#[derive(Default)]
pub(super) struct Held<'a> {
    /// First volume and all volumes.
    pub(super) sets: Vec<(&'a String, &'a Vec<String>)>,
    /// What came out of them.
    pub(super) names: Vec<PathBuf>,
}

/// Next to one of these, archives belong to a program and stay as they are (JD:
/// `DeepExtractionBlacklistPatterns`; Haul also takes them in upper case).
fn is_program(path: &Path) -> bool {
    let ending = path.extension().and_then(|e| e.to_str());
    ending.is_some_and(|e| {
        ["exe", "msi", "bat"]
            .iter()
            .any(|p| e.eq_ignore_ascii_case(p))
    })
}

/// The archives among `files`, which came out of the archive `volumes`.
pub(super) fn candidates<'a>(files: &'a [PathBuf], volumes: &[String]) -> Candidates<'a> {
    let mut folders = Candidates::new();
    if files.iter().any(|f| is_program(f)) {
        return folders;
    }
    let volumes: Vec<_> = volumes.iter().map(|name| name.to_lowercase()).collect();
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

/// Whether volumes of a nested set may still be in another archive: not when all are there and the
/// last one says so.
pub(super) fn may_go_on(dir: &Path, files: &[PathBuf], volumes: &[String]) -> bool {
    candidates(files, volumes).iter().any(|(parent, names)| {
        let folder = dir.join(parent);
        let sets = archive_sets(names).into_iter();
        let whole: usize = sets
            .filter(|(_, v)| missing_volumes(&folder, v).is_empty() && rar_ends(&folder, v))
            .map(|(_, v)| v.len())
            .sum();
        whole < names.len()
    })
}

impl Engine {
    /// The nested sets of all `held` archives together, then these archives are done. They stay if
    /// one of the sets fails: which of them it came from is not known.
    pub(super) async fn extract_held(
        &self,
        dir: &Path,
        held: Held<'_>,
        package: Option<&db::Package>,
        passwords: &[String],
        attempts: &mut Attempts,
    ) -> Result<Gone> {
        let volumes: Vec<String> = held.sets.iter().flat_map(|(_, v)| (*v).clone()).collect();
        let nested = candidates(&held.names, &volumes);
        if let Err(e) = self
            .extract_nested(dir, nested, package, passwords, attempts, 1)
            .await
        {
            let firsts: Vec<_> = held.sets.iter().map(|(first, _)| first.as_str()).collect();
            return Err(anyhow!("{}: {e:#}", firsts.join(", ")));
        }
        let mut gone = Gone::new();
        for (_, volumes) in held.sets {
            gone.extend(
                self.archive_extracted(dir, volumes, &held.names, package)
                    .await,
            );
        }
        Ok(gone)
    }

    /// Only sets with a file produced by this extraction. The caller already holds the lock for
    /// `dir`; locks for subfolders are acquired from parent to child.
    pub(super) async fn extract_nested(
        &self,
        dir: &Path,
        candidates: Candidates<'_>,
        package: Option<&db::Package>,
        passwords: &[String],
        attempts: &mut Attempts,
        depth: usize,
    ) -> Result<()> {
        let mut errors = Vec::new();
        for (parent, names) in candidates {
            if depth > MAX_DEPTH {
                anyhow::bail!(crate::msg!("server_extract_nestedLimit", limit = MAX_DEPTH));
            }
            let folder = dir.join(parent);
            let mut used = if parent.as_os_str().is_empty() {
                None
            } else {
                let lock = attempts.job.folder(&folder).await;
                Some(lock.map_err(|_| anyhow!("cancelled"))?)
            };
            // With the volumes an earlier extraction left there (JD: `FileArchiveFactory`).
            let mut sets = archive_sets(&file_names(&folder).await);
            sets.retain(|(_, volumes)| volumes.iter().any(|v| names.contains(v)));
            let (sets, incomplete) = self.complete_only(&folder, sets).await;
            errors.extend(incomplete);
            for (first, volumes) in sets {
                match self
                    .extract_inner(
                        &folder, &first, &volumes, package, passwords, attempts, depth,
                    )
                    .await
                {
                    Ok(gone) => {
                        if let Some(used) = &mut used {
                            used.add(gone, &attempts.job);
                        }
                    }
                    Err(e) => errors.push(format!("{first}: {e:#}")),
                }
                if attempts.hopeless {
                    return Err(anyhow!(errors.join("\n")));
                }
            }
        }
        match errors.is_empty() {
            true => Ok(()),
            false => Err(anyhow!(errors.join("\n"))),
        }
    }

    /// One nested set, with what is nested in it.
    #[allow(clippy::too_many_arguments)]
    async fn extract_inner(
        &self,
        folder: &Path,
        first: &str,
        volumes: &[String],
        package: Option<&db::Package>,
        passwords: &[String],
        attempts: &mut Attempts,
        depth: usize,
    ) -> Result<Gone> {
        let files = match self
            .extract_archive(folder, first, package, passwords, attempts, &mut |_| {})
            .await
        {
            Ok(files) => files,
            Err(e) => {
                attempts.hopeless |= e.ends_run;
                return Err(anyhow!(e.message));
            }
        };
        let nested = candidates(&files, volumes);
        Box::pin(self.extract_nested(folder, nested, package, passwords, attempts, depth + 1))
            .await?;
        Ok(self.remove_volumes(folder, volumes, &files, package).await)
    }
}
