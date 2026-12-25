//! Archive sets: which files belong together, by their names, and which ones are missing.

use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use super::rar::rar_continues;

/// Which archive set a file belongs to, and whether it is the set's first volume
/// (`x.part3.rar` → set `x` of `.partN.rar`, not first).
pub(super) fn set_key(name: &str) -> Option<(String, bool)> {
    let lower = name.to_lowercase();
    static PART: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.*)\.part0*(\d+)\.rar$").unwrap());
    static SPLIT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.*\.(?:7z|zip|rar))\.0*(\d+)$").unwrap());
    static RAR_OLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.*)\.r\d{2}$").unwrap());
    if let Some(c) = PART.captures(&lower) {
        return Some((format!("{}|part", &c[1]), &c[2] == "1"));
    }
    if let Some(c) = SPLIT.captures(&lower) {
        return Some((format!("{}|split", &c[1]), &c[2] == "1"));
    }
    if let Some(c) = RAR_OLD.captures(&lower) {
        return Some((format!("{}|rar", &c[1]), false));
    }
    if let Some(stem) = lower.strip_suffix(".rar") {
        return Some((format!("{stem}|rar"), true));
    }
    (lower.ends_with(".zip") || lower.ends_with(".7z")).then(|| (lower.clone(), true))
}

pub fn is_archive(name: &str) -> bool {
    set_key(name).is_some()
}

/// First volume and all volumes of one archive set.
pub type ArchiveSet = (String, Vec<String>);

/// The archive set of `name` among `names`: its first volume and all volumes.
/// Clicking any part (`part3.rar`, `.r01`, `.7z.002`) extracts the whole set.
pub(super) fn archive_set(names: &[String], name: &str) -> Option<(String, Vec<String>)> {
    let (key, _) = set_key(name)?;
    let members: Vec<String> = names
        .iter()
        .filter(|n| set_key(n).is_some_and(|(k, _)| k == key))
        .cloned()
        .collect();
    let first = members
        .iter()
        .find(|n| set_key(n).is_some_and(|(_, f)| f))?
        .clone();
    Some((first, members))
}

/// How the volumes of a set are numbered: `x.part01.rar`, `x.7z.001`, or `x.rar`, `x.r00`, ….
#[derive(Clone, Copy, PartialEq, Debug)]
enum Numbering {
    Part,
    Split,
    OldRar,
}

/// A volume's place in its set: `base`, numbering, index (`x.rar` is 0 and `x.r00` 1 in the
/// old RAR naming) and the width of its number.
fn volume(name: &str) -> Option<(String, Numbering, u32, usize)> {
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

/// The archive sets among `names`, each once, in the order their files come. A set without its first
/// volume is none.
pub(super) fn archive_sets(names: &[String]) -> Vec<ArchiveSet> {
    let mut places: HashMap<String, usize> = HashMap::new();
    let mut sets: Vec<(Option<String>, Vec<String>)> = Vec::new();
    for name in names {
        let Some((key, is_first)) = set_key(name) else {
            continue;
        };
        let place = *places.entry(key).or_insert(sets.len());
        if place == sets.len() {
            sets.push((None, Vec::new()));
        }
        let (first, volumes) = &mut sets[place];
        if is_first && first.is_none() {
            *first = Some(name.clone());
        }
        volumes.push(name.clone());
    }
    let complete = |(first, volumes): (Option<String>, _)| Some((first?, volumes));
    sets.into_iter().filter_map(complete).collect()
}

/// Names of the files that still load, by the archive set they belong to.
pub(in crate::engine) struct Loading(HashMap<String, Vec<String>>);

impl Loading {
    pub(in crate::engine) fn new(names: impl IntoIterator<Item = String>) -> Self {
        let mut sets: HashMap<String, Vec<String>> = HashMap::new();
        for name in names {
            if let Some((key, _)) = set_key(&name) {
                sets.entry(key).or_default().push(name);
            }
        }
        Self(sets)
    }

    /// Those that belong to the set of `members` (JD: an archive with a part not downloaded yet
    /// is incomplete), if any.
    pub(in crate::engine) fn volumes(&self, members: &[String]) -> Option<&[String]> {
        let (key, _) = members.iter().find_map(|m| set_key(m))?;
        self.0.get(&key).map(Vec::as_slice)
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

    #[test]
    fn set_of_any_volume() {
        let names: Vec<String> = [
            "X.part1.rar",
            "X.part2.rar",
            "X.part3.rar",
            "Y.part1.rar",
            "old.rar",
            "old.r00",
            "a.7z.001",
            "a.7z.002",
            "m.mkv",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let (first, members) = archive_set(&names, "X.part3.rar").unwrap();
        assert_eq!(first, "X.part1.rar");
        assert_eq!(members, ["X.part1.rar", "X.part2.rar", "X.part3.rar"]);
        assert_eq!(archive_set(&names, "old.r00").unwrap().0, "old.rar");
        assert_eq!(archive_set(&names, "a.7z.002").unwrap().1.len(), 2);
        assert!(archive_set(&names, "m.mkv").is_none());
        // First part missing: nothing to start with.
        assert!(archive_set(&names[1..3], "X.part2.rar").is_none());
    }

    #[test]
    fn sets_of_a_folder() {
        let names: Vec<String> = [
            "a.part1.rar",
            "a.part2.rar",
            "b.part01.rar",
            "b.part02.rar",
            "c.zip",
            "d.7z.001",
            "d.7z.002",
            "e.rar",
            "e.r00",
            "movie.mkv",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let sets = archive_sets(&names);
        let firsts: Vec<_> = sets.iter().map(|(first, _)| first.as_str()).collect();
        assert_eq!(
            firsts,
            ["a.part1.rar", "b.part01.rar", "c.zip", "d.7z.001", "e.rar"]
        );
        assert_eq!(sets[4].1, ["e.rar", "e.r00"]);
        assert_eq!(names.iter().filter(|n| is_archive(n)).count(), 9);
        // The first volume may come last, and without it there is nothing to start with.
        let mixed = ["f.part2.rar", "g.part2.rar", "f.part1.rar"].map(String::from);
        assert_eq!(
            archive_sets(&mixed),
            [(
                "f.part1.rar".into(),
                vec![mixed[0].clone(), mixed[2].clone()]
            )]
        );
    }

    /// Thousands of small archives in one folder: looking at all names for each of them took
    /// minutes in a debug build (6.5 s in a release).
    #[test]
    fn many_archives_are_found_in_one_go() {
        let names: Vec<String> = (0..5000).map(|i| format!("Book.{i:04}.zip")).collect();
        let started = std::time::Instant::now();
        assert_eq!(archive_sets(&names).len(), 5000);
        assert!(Loading::new(names.clone())
            .volumes(&names[4999..])
            .is_some());
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }
}
