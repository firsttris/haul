//! The hidden folder an archive is extracted into first, and the way from there into the package's.

use std::path::{Path, PathBuf};

/// Where one attempt extracts to: a hidden folder next to the archive, one per archive (two
/// packages may extract into the same folder at once).
pub(super) fn staging_dir(archive: &Path, dest: &Path) -> PathBuf {
    let name = archive
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    dest.join(format!(".haul-extract-{name}"))
}

/// Whether the file system refuses to set permissions in `dir` (see [`only_permissions_failed`]).
/// Tried on a file of its own: on `dir` itself it would drop the setgid bit if Haul is not in the
/// folder's group, and the extracted files would no longer get that group.
pub(super) fn refuses_permissions(dir: &Path) -> bool {
    let probe = dir.join(".haul-permissions");
    let refused = std::fs::File::create_new(&probe)
        .and_then(|f| f.set_permissions(f.metadata()?.permissions()))
        .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied);
    let _ = std::fs::remove_file(&probe);
    refused
}

/// Validates the staging tree and merges it into the destination folder; what is new there.
pub(super) fn validate_and_merge(from: &Path, to: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    validate_tree(from, from, &mut files)?;
    merge_into(from, to)?;
    Ok(files)
}

/// Rejects entries an archive must never put into the done folder: symlinks, special files and
/// anything that is neither a regular file nor a directory. Runs on the staging tree before it
/// is merged, so a symlink planted by an archive does not end up in the user's folders.
fn validate_tree(root: &Path, dir: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_symlink() || !(kind.is_dir() || kind.is_file()) {
            let name = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .display()
                .to_string();
            return Err(std::io::Error::other(crate::msg!(
                "server_extract_unsafeEntry",
                name = name
            )));
        }
        if kind.is_dir() {
            validate_tree(root, &path, files)?;
        } else {
            files.push(path.strip_prefix(root).unwrap_or(&path).to_path_buf());
        }
    }
    Ok(())
}

/// Moves everything from `from` into `to`, replacing files of the same name and merging
/// folders, then removes `from`. A file where `to` has a folder (or the other way round) is an
/// error: a folder of the user's is never replaced.
fn merge_into(from: &Path, to: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let src = entry.path();
        let dst = to.join(entry.file_name());
        let is_dir = entry.file_type()?.is_dir();
        match std::fs::symlink_metadata(&dst) {
            Ok(m) if m.is_dir() && is_dir => merge_into(&src, &dst)?,
            Ok(m) if m.is_dir() || is_dir => {
                return Err(std::io::Error::other(crate::msg!(
                    "server_extract_exists",
                    path = dst.display()
                )))
            }
            _ => std::fs::rename(&src, &dst)?,
        }
    }
    std::fs::remove_dir_all(from).or_else(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Ok(())
        } else {
            Err(e)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A download folder that hands its group on to new files (setgid), of a group Haul is not
    /// in: setting permissions on such a folder silently drops the setgid bit (chmod(2)), and
    /// the extracted files would get Haul's own group.
    #[cfg(target_os = "linux")]
    #[test]
    fn asking_for_permissions_keeps_the_folders_setgid_bit() {
        use std::os::unix::fs::{chown, MetadataExt, PermissionsExt};
        const HAUL: u32 = 65534;
        const MEDIA: u32 = 4242;
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("staging");
        std::fs::create_dir(&staging).unwrap();
        if chown(&staging, Some(HAUL), Some(MEDIA)).is_err() {
            eprintln!("skipped: needs root");
            return;
        }
        let mode = |m| std::fs::Permissions::from_mode(m);
        std::fs::set_permissions(dir.path(), mode(0o755)).unwrap();
        std::fs::set_permissions(&staging, mode(0o2775)).unwrap();
        // Another user for the file accesses of this thread only, as Haul runs in the container.
        let (refused, group) = std::thread::spawn(move || {
            unsafe {
                libc::setfsgid(HAUL);
                libc::setfsuid(HAUL);
            }
            let refused = refuses_permissions(&staging);
            std::fs::write(staging.join("film.mkv"), "x").unwrap();
            assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 1);
            let film = std::fs::metadata(staging.join("film.mkv")).unwrap();
            (refused, film.gid())
        })
        .join()
        .unwrap();
        assert!(!refused);
        assert_eq!(group, MEDIA, "the file got Haul's group, not the folder's");
    }

    #[test]
    fn a_tree_with_a_symlink_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("ok.txt"), "ok").unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/ok.txt"), "ok").unwrap();
        assert!(validate_tree(root, root, &mut Vec::new()).is_ok());
        std::os::unix::fs::symlink("/etc", root.join("sub/escape")).unwrap();
        assert!(validate_tree(root, root, &mut Vec::new()).is_err());
    }

    #[test]
    fn merge_never_replaces_a_folder_with_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(to.join("x")).unwrap();
        std::fs::write(to.join("x/keep.txt"), "keep").unwrap();
        std::fs::write(from.join("x"), "file").unwrap();
        assert!(merge_into(&from, &to).is_err());
        assert_eq!(
            std::fs::read_to_string(to.join("x/keep.txt")).unwrap(),
            "keep"
        );
    }
}
