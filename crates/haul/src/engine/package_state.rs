//! A package as a whole, for programs that use the API (`GET /api/packages`): one status, its
//! folder on disk, its speed and the time left. The UI takes the status and adds up the rest live.

use serde::Serialize;

use super::Engine;
use crate::db::{status, Download, Package};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PackageStatus {
    /// In the Linksammler.
    Collected,
    /// A folder link is being expanded into its files.
    Crawling,
    /// Waits for a slot or for the next attempt.
    Queued,
    Downloading,
    Paused,
    /// All files are there; the extraction runs or is about to.
    Extracting,
    /// Nothing left to do: downloaded and, if that is on, extracted.
    Finished,
    /// Nothing runs any more, and a file is missing or the extraction failed.
    Failed,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageState {
    pub status: PackageStatus,
    /// The extraction does not run, it waits for its turn (`extract/queue.rs`). Apart from the
    /// status, which stays `extracting` for the programs that know it, and also while other files
    /// still load.
    pub extract_waiting: bool,
    /// The package folder on the server, as the scripts get it.
    pub folder: String,
    /// Bytes per second over all its downloads.
    pub speed: u64,
    /// Seconds until all files that still load are there, at the current speed. None while nothing
    /// loads or a size is unknown.
    pub eta: Option<u64>,
}

impl Engine {
    /// `downloads`: all of the package, read together with it (one snapshot), with the live
    /// byte counters.
    pub fn package_state(&self, pkg: &Package, downloads: &[Download]) -> PackageState {
        let speed = {
            let speeds = self.speeds.lock().unwrap();
            downloads.iter().filter_map(|d| speeds.get(&d.id)).sum()
        };
        let status = package_status(pkg, downloads);
        PackageState {
            status,
            // `pending` also behind its own archive that is extracted early: that one runs.
            extract_waiting: (self.extractions.waits(pkg.id))
                .unwrap_or(pkg.extract.as_deref() == Some("pending")),
            folder: self.package_dir(pkg).display().to_string(),
            speed,
            eta: (status == PackageStatus::Downloading)
                .then(|| seconds_left(downloads, speed))
                .flatten(),
        }
    }
}

/// What still happens decides: a failed file does not make the package failed while others load.
fn package_status(pkg: &Package, downloads: &[Download]) -> PackageStatus {
    let any = |wanted: &[&str]| {
        downloads
            .iter()
            .any(|d| wanted.contains(&d.status.as_str()))
    };
    if any(&[status::RESOLVING, status::DOWNLOADING]) {
        PackageStatus::Downloading
    } else if any(&[status::CRAWLING]) {
        PackageStatus::Crawling
    } else if pkg.collector {
        PackageStatus::Collected
    } else if any(&[status::QUEUED]) {
        PackageStatus::Queued
    } else if matches!(pkg.extract.as_deref(), Some("pending" | "running")) {
        PackageStatus::Extracting
    } else if any(&[status::PAUSED]) || downloads.is_empty() {
        // Empty: just being deleted, which pauses the downloads first.
        PackageStatus::Paused
    } else if any(&[status::FAILED, status::COLLECTED]) || pkg.extract.as_deref() == Some("failed")
    {
        // Collected in a started package: offline when it was started, so left behind.
        PackageStatus::Failed
    } else {
        PackageStatus::Finished
    }
}

/// Without the files that load no more (failed, or offline when the package was started): their
/// size is often unknown, and nobody waits for them.
fn seconds_left(downloads: &[Download], speed: u64) -> Option<u64> {
    let left = downloads
        .iter()
        .filter(|d| {
            ![status::FINISHED, status::FAILED, status::COLLECTED].contains(&d.status.as_str())
        })
        .map(|d| Some(d.size?.saturating_sub(d.bytes_done).max(0) as u64))
        .sum::<Option<u64>>()?;
    (speed > 0).then(|| left.div_ceil(speed))
}
