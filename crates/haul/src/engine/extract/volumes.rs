//! The volumes of an archive: how they are numbered and which ones are missing.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use super::rar::rar_continues;

/// How the volumes of a set are numbered: `x.part01.rar`, `x.7z.001`, or `x.rar`, `x.r00`, ….
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Numbering {
    /// `x.zip`, `x.7z`: no volumes.
    Whole,
    Part,
    Split,
    OldRar,
}

/// A volume's place in its set: `base`, numbering, index (`x.rar` is 0 and `x.r00` 1 in the
/// old RAR naming) and the width of its number.
pub(super) fn volume(name: &str) -> Option<(String, Numbering, u32, usize)> {
    static PART: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(.*)\.part(\d+)\.rar$").unwrap());
    static SPLIT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(.*\.(?:7z|zip|rar))\.(\d+)$").unwrap());
    static RAR_OLD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(.*)\.r(\d{2})$").unwrap());
    static RAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(.*)\.rar$").unwrap());
    let num = |s: &str| s.parse::<u32>().ok();
    if let Some(c) = PART.captures(name) {
        return Some((c[1].to_string(), Numbering::Part, num(&c[2])?, c[2].len()));
    }
    if let Some(c) = SPLIT.captures(name) {
        return Some((c[1].to_string(), Numbering::Split, num(&c[2])?, c[2].len()));
    }
    if let Some(c) = RAR_OLD.captures(name) {
        return Some((c[1].to_string(), Numbering::OldRar, num(&c[2])? + 1, 2));
    }
    RAR.captures(name)
        .map(|c| (c[1].to_string(), Numbering::OldRar, 0, 2))
}

fn volume_name(base: &str, numbering: Numbering, index: u32, width: usize) -> String {
    match numbering {
        Numbering::Whole => base.to_string(),
        Numbering::Part => format!("{base}.part{index:0width$}.rar"),
        Numbering::Split => format!("{base}.{index:0width$}"),
        Numbering::OldRar if index == 0 => format!("{base}.rar"),
        Numbering::OldRar => format!("{base}.r{:02}", index - 1),
    }
}

/// The volumes a set in `dir` lacks, like JD before it extracts (ExtractionExtension: an
/// incomplete archive is not extracted; ArchiveType.getMissingArchiveFiles: gaps in the
/// numbering). Beyond the numbering: the last RAR volume there says whether another follows,
/// so a lone `part01.rar` of a larger set counts as incomplete.
pub(in crate::engine) fn missing_volumes(dir: &Path, members: &[String]) -> Vec<String> {
    let vols: Vec<(String, Numbering, u32, usize)> =
        members.iter().filter_map(|m| volume(m)).collect();
    let Some((base, numbering, _, _)) = vols.first().cloned() else {
        return Vec::new();
    };
    let width = vols.iter().map(|v| v.3).max().unwrap_or(1);
    let present: std::collections::BTreeSet<u32> = vols.iter().map(|v| v.2).collect();
    let start = if numbering == Numbering::OldRar { 0 } else { 1 };
    let max = present.iter().max().copied().unwrap_or(start);
    let mut missing: Vec<String> = (start..=max)
        .filter(|i| !present.contains(i))
        .map(|i| volume_name(&base, numbering, i, width))
        .collect();
    if numbering != Numbering::Split {
        let last = members
            .iter()
            .find(|m| volume(m).is_some_and(|v| v.2 == max));
        if let Some(last) = last {
            if rar_continues(&dir.join(last)) == Some(true) {
                missing.push(volume_name(&base, numbering, max + 1, width));
            }
        }
    }
    missing
}

/// Whether the last volume there says that no other follows, or the archive has only one file.
pub(in crate::engine) fn rar_ends(dir: &Path, members: &[String]) -> bool {
    let last = members
        .iter()
        .filter_map(|m| volume(m).map(|v| (v.2, m)))
        .max();
    match last {
        Some((_, name)) => rar_continues(&dir.join(name)) == Some(false),
        // `x.zip`, `x.7z`
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::super::rar::tests::{rar4, rar5};
    use super::*;

    #[test]
    fn rar_ends_with_its_last_volume() {
        let dir = tempfile::tempdir().unwrap();
        let names = ["x.part1.rar", "x.part2.rar"].map(String::from);
        std::fs::write(dir.path().join(&names[0]), rar5(true)).unwrap();
        std::fs::write(dir.path().join(&names[1]), rar5(false)).unwrap();
        assert!(!rar_ends(dir.path(), &names[..1]));
        assert!(rar_ends(dir.path(), &names));
        assert!(rar_ends(dir.path(), &["x.zip".into()]));
        assert!(!rar_ends(dir.path(), &["x.7z.001".into()]));
    }

    #[test]
    fn missing_volumes_from_numbering_and_the_last_volume() {
        let dir = tempfile::tempdir().unwrap();
        let put =
            |name: &str, bytes: Vec<u8>| std::fs::write(dir.path().join(name), bytes).unwrap();
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // A lone first part of a larger set (the case of 2026-09-30).
        put("G.part01.rar", rar5(true));
        assert_eq!(
            missing_volumes(dir.path(), &names(&["G.part01.rar"])),
            ["G.part02.rar"]
        );
        // A gap, and the last one there says it is the last.
        put("G.part03.rar", rar5(false));
        assert_eq!(
            missing_volumes(dir.path(), &names(&["G.part01.rar", "G.part03.rar"])),
            ["G.part02.rar"]
        );
        put("G.part02.rar", rar5(true));
        assert!(missing_volumes(
            dir.path(),
            &names(&["G.part01.rar", "G.part02.rar", "G.part03.rar"])
        )
        .is_empty());
        // The last one there wants another: the next one is missing, in the set's width.
        put("H.part1.rar", rar5(true));
        put("H.part2.rar", rar5(true));
        assert_eq!(
            missing_volumes(dir.path(), &names(&["H.part1.rar", "H.part2.rar"])),
            ["H.part3.rar"]
        );
        // Old RAR naming: x.rar, x.r00, x.r01.
        put("Old.rar", rar4(true, None));
        assert_eq!(
            missing_volumes(dir.path(), &names(&["Old.rar"])),
            ["Old.r00"]
        );
        put("Old.r01", rar4(false, Some(2)));
        assert_eq!(
            missing_volumes(dir.path(), &names(&["Old.rar", "Old.r01"])),
            ["Old.r00"]
        );
        put("Old.r00", rar4(true, Some(1)));
        assert!(missing_volumes(dir.path(), &names(&["Old.rar", "Old.r00", "Old.r01"])).is_empty());
        // A single RAR that is no volume, split files (only gaps count) and 7z/zip: complete.
        put("One.rar", rar5(false));
        assert!(missing_volumes(dir.path(), &names(&["One.rar"])).is_empty());
        assert_eq!(
            missing_volumes(dir.path(), &names(&["B.7z.001", "B.7z.003"])),
            ["B.7z.002"]
        );
        assert!(missing_volumes(dir.path(), &names(&["B.7z.001"])).is_empty());
        assert!(missing_volumes(dir.path(), &names(&["Film.7z"])).is_empty());
        // Unreadable end (not written yet, other format): only the numbering decides.
        assert!(missing_volumes(dir.path(), &names(&["Gone.part01.rar"])).is_empty());
    }
}
