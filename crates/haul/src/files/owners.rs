//! Which package a folder of the Done view belongs to.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The folders directly in `dir` that are one of `packages`, with its index; the first one wins.
/// `dir` is a real path, `packages` may lead through symlinks. There can be thousands, and few are
/// in `dir`: the folder a package is in is resolved once for all in it, then a look at each is
/// enough, instead of one per part of its path.
pub fn owners(dir: &Path, packages: &[PathBuf]) -> HashMap<PathBuf, usize> {
    let mut parents: HashMap<&Path, Option<PathBuf>> = HashMap::new();
    let mut found = HashMap::new();
    for (index, folder) in packages.iter().enumerate() {
        let (Some(parent), Some(name)) = (folder.parent(), folder.file_name()) else {
            continue;
        };
        let parent = parents
            .entry(parent)
            .or_insert_with(|| parent.canonicalize().ok());
        let Some(place) = parent.as_ref().map(|p| p.join(name)) else {
            continue;
        };
        let real = match place.symlink_metadata() {
            Ok(m) if m.is_symlink() => place.canonicalize().ok(),
            Ok(_) => Some(place),
            Err(_) => None,
        };
        if let Some(real) = real.filter(|r| r.parent() == Some(dir)) {
            found.entry(real).or_insert(index);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn a_folder_finds_its_package_also_through_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let done = tmp.path().canonicalize().unwrap();
        for dir in ["Plain", "Series/One", "Series/Two", "Series/Other"] {
            std::fs::create_dir_all(done.join(dir)).unwrap();
        }
        symlink(done.join("Series"), done.join("Alias")).unwrap();
        symlink(done.join("Series/Two"), done.join("Moved")).unwrap();
        let packages: Vec<_> = [
            "Plain",
            "Alias/One",
            "Moved",
            "Gone",
            "Series/One",
            "No/Where",
        ]
        .iter()
        .map(|p| done.join(p))
        .collect();
        let series = done.join("Series");
        let want = [(series.join("One"), 1), (series.join("Two"), 2)];
        assert_eq!(owners(&series, &packages), HashMap::from(want));
        let want = [(done.join("Plain"), 0)];
        assert_eq!(owners(&done, &packages), HashMap::from(want));
    }
}
