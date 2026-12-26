//! Checks that an extraction wrote the files the archive lists, and restores the archive's paths
//! after a path-less (`unrar e`) extraction.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Component, Path, PathBuf};

use super::contents::ArchiveFile;

/// How a folder compares with the archive's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    /// Every listed file is there under its listed name and size.
    Exact,
    /// The same number of files with the same sizes, but their names could not be compared: unrar
    /// prints names outside the terminal's charset with replacements (`?`, U+FFFD).
    CountOnly,
    /// Files are missing or have the wrong size.
    Incomplete,
}

/// Listing names can carry unrar's replacement for a character the terminal cannot show. The
/// file then has another name on disk, so paths built from the list would be invented.
fn readable_name(name: &str) -> bool {
    !name.contains(['?', '\u{fffd}', '\u{fffe}'])
}

impl State {
    pub(super) fn incomplete(self) -> bool {
        self == Self::Incomplete
    }
}

/// A relative path from an archive name, or `None` when it could leave the extraction folder:
/// absolute paths, `..`, drive prefixes and backslashes are not trusted.
fn safe_path(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.contains('\0') {
        return None;
    }
    let mut path = PathBuf::new();
    for part in name.split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.contains('\\')
            || part.contains(':')
        {
            return None;
        }
        path.push(part);
    }
    path.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then_some(path)
}

/// Every regular file below `root`, with its path relative to `root` and its size. Symlinks and
/// special files do not count (the merge refuses them later).
fn files_below(root: &Path) -> io::Result<Vec<(PathBuf, u64)>> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(PathBuf, u64)>) -> io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            let path = entry.path();
            if file_type.is_dir() {
                walk(root, &path, out)?;
            } else if file_type.is_file() {
                let relative = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
                out.push((relative, entry.metadata()?.len()));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(root, root, &mut out)?;
    Ok(out)
}

/// Compares what was extracted into `staging` with the archive's listing.
pub(super) fn check(staging: &Path, listed: &[ArchiveFile]) -> State {
    let Ok(staged) = files_below(staging) else {
        return State::Incomplete;
    };
    let mut staged_sizes: Vec<u64> = staged.iter().map(|(_, size)| *size).collect();
    let mut listed_sizes: Vec<u64> = listed.iter().map(|f| f.size).collect();
    staged_sizes.sort_unstable();
    listed_sizes.sort_unstable();
    if staged_sizes != listed_sizes {
        return State::Incomplete;
    }
    // A folder name unrar prints with `?` cannot be compared, but file names usually are plain and
    // show that the right files came out under some folder.
    let listed_bases: Option<Vec<&str>> = listed
        .iter()
        .map(|file| {
            file.name
                .rsplit('/')
                .next()
                .filter(|base| readable_name(base))
        })
        .collect();
    if let Some(listed_bases) = listed_bases {
        let mut staged_names: Vec<String> = staged
            .iter()
            .filter_map(|(path, _)| path.file_name().map(|n| n.to_string_lossy().to_string()))
            .collect();
        let mut listed_names: Vec<String> = listed_bases.iter().map(|b| (*b).to_string()).collect();
        staged_names.sort_unstable();
        listed_names.sort_unstable();
        if staged_names != listed_names {
            return State::Incomplete;
        }
    }
    let exact = listed.iter().all(|file| {
        safe_path(&file.name).is_some_and(|relative| {
            std::fs::metadata(staging.join(relative))
                .is_ok_and(|m| m.is_file() && m.len() == file.size)
        })
    });
    if exact {
        State::Exact
    } else {
        State::CountOnly
    }
}

/// Puts files from a flat (`unrar e`) extraction back under the paths the archive lists, when the
/// list's names can be matched to the extracted base names and no two files share a base name.
/// Returns whether every file was moved into its folder; otherwise the flat files stay as they
/// are, all at the top of `staging`.
pub(super) fn restore_flat(staging: &Path, listed: &[ArchiveFile]) -> bool {
    let Ok(entries) = std::fs::read_dir(staging) else {
        return false;
    };
    let mut flat: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else { return false };
        let name = entry.file_name().to_string_lossy().to_string();
        let Ok(file_type) = entry.file_type() else {
            return false;
        };
        if !file_type.is_file() || flat.iter().any(|(n, _)| *n == name) {
            return false;
        }
        flat.push((name, entry.path()));
    }
    let mut targets: HashMap<String, PathBuf> = HashMap::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for file in listed {
        if !readable_name(&file.name) {
            return false;
        }
        let Some(relative) = safe_path(&file.name) else {
            return false;
        };
        let Some(base) = relative
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
        else {
            return false;
        };
        if base.is_empty() || targets.contains_key(&base) || !seen.insert(relative.clone()) {
            return false;
        }
        targets.insert(base, relative);
    }
    let mut moves: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (name, source) in &flat {
        let Some(relative) = targets.get(name) else {
            return false;
        };
        let target = staging.join(relative);
        if target != *source {
            moves.push((source.clone(), target));
        }
    }
    if moves.iter().any(|(_, target)| target.exists()) {
        return false;
    }
    for (source, target) in moves {
        let Some(parent) = target.parent() else {
            return false;
        };
        if std::fs::create_dir_all(parent).is_err() || std::fs::rename(&source, &target).is_err() {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(names: &[(&str, u64)]) -> Vec<ArchiveFile> {
        names
            .iter()
            .map(|(name, size)| ArchiveFile {
                name: (*name).to_string(),
                size: *size,
            })
            .collect()
    }

    fn put(path: &Path, bytes: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn compares_names_and_sizes() {
        let dir = tempfile::tempdir().unwrap();
        put(&dir.path().join("Top (x.y)/film.pkg"), "12345");
        let list = listed(&[("Top (x.y)/film.pkg", 5)]);
        assert_eq!(check(dir.path(), &list), State::Exact);
        // A truncated name still holds the complete file: only count and size can be compared.
        let lossy = listed(&[("Top (x.y)/???.pkg", 5)]);
        assert_eq!(check(dir.path(), &lossy), State::CountOnly);
        // A file the archive lists but the extractor never wrote.
        let two = listed(&[("Top (x.y)/film.pkg", 5), ("DLC´s/extra.pkg", 3)]);
        assert_eq!(check(dir.path(), &two), State::Incomplete);
        // Same count, wrong size.
        let wrong = listed(&[("Top (x.y)/film.pkg", 6)]);
        assert_eq!(check(dir.path(), &wrong), State::Incomplete);
        // Same size, but under a truncated name: a folder name became the file (`<Top Name>`).
        put(&dir.path().join("Top Name"), "12345");
        std::fs::remove_dir_all(dir.path().join("Top (x.y)")).unwrap();
        let truncated = listed(&[("Top (x.y)/film.pkg", 5)]);
        assert_eq!(check(dir.path(), &truncated), State::Incomplete);
        let lossy = listed(&[("Top ??/film.pkg", 5)]);
        assert_eq!(check(dir.path(), &lossy), State::Incomplete);
    }

    #[test]
    fn puts_flat_files_back_under_their_paths() {
        let dir = tempfile::tempdir().unwrap();
        put(&dir.path().join("base.pkg"), "abc");
        put(&dir.path().join("extra.pkg"), "hello");
        let list = listed(&[
            ("Top (x.y)/base.pkg", 3),
            ("Top (x.y)/DLC (1.0)/extra.pkg", 5),
        ]);
        // The fake extraction's flat names are only the base names.
        assert!(restore_flat(dir.path(), &list));
        assert_eq!(
            std::fs::read(dir.path().join("Top (x.y)/base.pkg")).unwrap(),
            b"abc"
        );
        assert_eq!(
            std::fs::read(dir.path().join("Top (x.y)/DLC (1.0)/extra.pkg")).unwrap(),
            b"hello"
        );
        assert_eq!(check(dir.path(), &list), State::Exact);

        // A file at the top of the archive stays where it is; the nested one moves.
        let dir = tempfile::tempdir().unwrap();
        put(&dir.path().join("base.pkg"), "abc");
        put(&dir.path().join("extra.pkg"), "hello");
        let list = listed(&[("base.pkg", 3), ("DLC (1.0)/extra.pkg", 5)]);
        assert!(restore_flat(dir.path(), &list));
        assert_eq!(
            std::fs::read(dir.path().join("DLC (1.0)/extra.pkg")).unwrap(),
            b"hello"
        );
        assert_eq!(check(dir.path(), &list), State::Exact);
    }

    #[test]
    fn leaves_flat_files_alone_when_paths_cannot_be_trusted_or_matched() {
        for names in [
            vec![("../escape/file.pkg", 3)],
            vec![("/absolute/file.pkg", 3)],
            vec![("a\\b/file.pkg", 3)],
            // Two files with one base name: flat extraction overwrites one.
            vec![("a/same.pkg", 3), ("b/same.pkg", 3)],
            // The listing's name is lossy: no folder can be built from its replacement characters.
            vec![("Top ??/file.pkg", 3)],
            vec![("Top (x.y)/f???.pkg", 3)],
        ] {
            let dir = tempfile::tempdir().unwrap();
            put(&dir.path().join("file.pkg"), "abc");
            let list = listed(&names);
            assert!(!restore_flat(dir.path(), &list), "{names:?}");
            assert!(dir.path().join("file.pkg").is_file(), "{names:?}");
            assert_eq!(std::fs::read(dir.path().join("file.pkg")).unwrap(), b"abc");
        }
    }
}
