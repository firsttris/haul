//! Whether an extractor failed because the disk is full. Its output only raises the suspicion.

use std::path::Path;

use super::causes::{causes, Causes};
use super::tools::Run;
use super::volumes::archive_set;

/// A full disk can have a few blocks left.
const NOTHING_FREE: u64 = 1 << 20;

/// Whether the disk has no room for the archive: nothing is free after the run that failed, whose
/// output is still in `staging`, or less than the archive itself takes, which is about the least
/// that comes out of it. A disk that does not tell is believed to be full.
fn disk_full(archive: &Path, staging: &Path) -> bool {
    let Some(space) = crate::disk::space(staging) else {
        return true;
    };
    let dir = archive.parent().unwrap_or(staging);
    let name = archive.file_name().unwrap_or_default().to_string_lossy();
    let set = archive_set(&crate::files::file_names(dir), &name);
    let volumes = set.map(|(_, volumes)| volumes).unwrap_or_default();
    let packed: u64 = volumes
        .iter()
        .filter_map(|v| std::fs::metadata(dir.join(v)).ok())
        .map(|m| m.len())
        .sum();
    space.free < NOTHING_FREE || space.free + occupied_below(staging) < packed
}

fn occupied_below(dir: &Path) -> u64 {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .map(|e| match e.file_type().is_ok_and(|t| t.is_dir()) {
            true => occupied_below(&e.path()),
            false => crate::disk::occupied(&e.path()),
        })
        .sum()
}

/// [`causes`], with a look at the disk where the output sounds like a full one.
pub(super) async fn causes_there(run: &Run, archive: &Path, staging: &Path) -> Causes {
    let mut causes = causes(run, archive);
    if causes.maybe_full && !causes.no_space {
        let (archive, staging) = (archive.to_path_buf(), staging.to_path_buf());
        let look = tokio::task::spawn_blocking(move || disk_full(&archive, &staging));
        causes.no_space = look.await.unwrap_or(false);
    }
    causes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What 7-Zip 23.01 and p7zip 16.02 say on a full disk. A name can say so as well: it counts
    /// only if the disk is full.
    #[tokio::test]
    async fn a_full_disk_counts_only_if_it_is_full() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("Film.rar");
        for full in [false, true] {
            // Larger than any disk, with holes.
            let file = std::fs::File::create(&archive).unwrap();
            file.set_len(if full { 8 << 40 } else { 1 }).unwrap();
            for (code, line) in [
                (2, "System ERROR:\nerrno=28 : No space left on device"),
                (2, "ERROR: E_FAIL"),
                (3, "Disk full.mkv             - checksum error"),
            ] {
                let run = Run {
                    ok: false,
                    code: Some(code),
                    signal: None,
                    stdout: String::new(),
                    stderr: line.into(),
                };
                let c = causes_there(&run, &archive, dir.path()).await;
                assert_eq!(c.no_space, full, "{line}");
                assert!(!c.crashed, "{line}");
            }
        }
    }
}
