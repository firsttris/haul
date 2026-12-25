//! Archive sets: which files belong together, by their names.

use std::collections::{HashMap, HashSet};

use super::volumes::{volume, Numbering};

pub fn is_archive(name: &str) -> bool {
    place(name).is_some()
}

/// First volume and all volumes of one archive set.
pub type ArchiveSet = (String, Vec<String>);

/// The archive set of `name` among `names`: its first volume and all volumes.
/// Clicking any part (`part3.rar`, `.r01`, `.7z.002`) extracts the whole set.
pub(super) fn archive_set(names: &[String], name: &str) -> Option<ArchiveSet> {
    let mut sets = archive_sets(names).into_iter();
    sets.find(|(_, members)| members.iter().any(|m| m == name))
}

/// [`volume`], or the only place in an archive without volumes.
fn place(name: &str) -> Option<(String, Numbering, u32)> {
    if let Some((base, numbering, index, _)) = volume(name) {
        return Some((base, numbering, index));
    }
    let lower = name.to_lowercase();
    (lower.ends_with(".zip") || lower.ends_with(".7z"))
        .then(|| (name.to_string(), Numbering::Whole, 0))
}

type SetKey = (String, Numbering);

/// How exactly names must agree to be volumes of one set.
#[derive(Clone, Copy)]
enum Likeness {
    /// `x.part1.rar`, `X.PART2.RAR`
    AnyCase,
    /// `x.part1.rar`, `x.PART2.RAR`
    Base,
    /// `x.part1.rar`, `x.part12.rar`
    Ending,
    /// `x.part1.rar`, `x.part12.rar`, but not `x.part01.rar`
    Zeros,
}

impl Likeness {
    fn key(self, name: &str, base: &str, numbering: Numbering) -> SetKey {
        let key = match self {
            Self::AnyCase => base.to_lowercase(),
            Self::Base => base.to_string(),
            Self::Ending | Self::Zeros => {
                let ending = name[base.len()..].replace(|c: char| c.is_ascii_digit(), "");
                format!("{base}{ending}")
            }
        };
        (key, numbering)
    }
}

/// Which names belong to one archive set. Upper and lower case do not matter, except between names
/// that claim the same place: `A.zip` and `a.zip` are two archives, and so are `x.part1.rar` and
/// `x.part01.rar`.
struct Grouping {
    likeness: HashMap<SetKey, Likeness>,
    /// By [`Likeness::Zeros`]: a number of this width belongs to the set with zeros in front, also if
    /// it needs none (`x.part10.rar`). The value is the width of that set, which can have more
    /// volumes than fit (`x.part99.rar`, `x.part100.rar`).
    zeros: HashMap<(SetKey, usize), usize>,
}

/// Set and number of a volume.
type Numbered = (SetKey, String);

/// See [`Grouping::zeros`]: which numbers of the set with zeros need none. `x.part10.rar` can belong to
/// `x.part1.rar` or `x.part01.rar`; it goes to the one with more volumes.
fn full_numbers(volumes: &[Numbered]) -> HashMap<(SetKey, usize), usize> {
    let zeros = volumes.iter().filter(|(_, n)| has_zeros(n));
    let zeros: HashSet<_> = zeros.map(|(key, n)| (key, n.len())).collect();
    let wins = |(key, width): &(&SetKey, usize)| {
        let same = || volumes.iter().filter(|(k, _)| k == *key).map(|(_, n)| n);
        let with = same().filter(|n| has_zeros(n) && n.len() == *width);
        let without = same().filter(|n| !has_zeros(n) && n.len() < *width);
        with.count() >= without.count()
    };
    let won: Vec<_> = zeros.into_iter().filter(wins).collect();
    let own = won
        .iter()
        .map(|&(key, width)| ((key.clone(), width), width));
    let mut full: HashMap<_, _> = own.collect();
    let there: HashSet<_> = volumes.iter().map(|(key, n)| (key, n.as_str())).collect();
    for (key, width) in won {
        let past = (width..).take_while(|w| there.contains(&(key, "9".repeat(*w).as_str())));
        for w in past {
            full.entry((key.clone(), w + 1)).or_insert(width);
        }
    }
    full
}

fn has_zeros(number: &str) -> bool {
    number.len() > 1 && number.starts_with('0')
}

fn number(name: &str, base: &str) -> String {
    let ending = name[base.len()..].chars();
    ending.filter(char::is_ascii_digit).collect()
}

impl Grouping {
    fn new<'a>(names: impl Iterator<Item = &'a String>) -> Self {
        let mut groups: HashMap<SetKey, Vec<(&str, String, u32)>> = HashMap::new();
        for name in names {
            if let Some((base, numbering, index)) = place(name) {
                let key = Likeness::AnyCase.key(name, &base, numbering);
                groups.entry(key).or_default().push((name, base, index));
            }
        }
        let mut zeros = HashMap::new();
        let likeness = |(key, group): (SetKey, Vec<(&str, String, u32)>)| {
            let shared = |likeness: &Likeness| {
                let mut taken = HashMap::new();
                group.iter().any(|(name, base, index)| {
                    let place = (likeness.key(name, base, key.1), index);
                    *taken.entry(place).or_insert(*name) != *name
                })
            };
            let free = [Likeness::AnyCase, Likeness::Base, Likeness::Ending]
                .into_iter()
                .find(|l| !shared(l));
            if free.is_none() {
                let volumes = group.iter().map(|(name, base, _)| {
                    (Likeness::Zeros.key(name, base, key.1), number(name, base))
                });
                zeros.extend(full_numbers(&volumes.collect::<Vec<_>>()));
            }
            (key, free.unwrap_or(Likeness::Zeros))
        };
        let likeness: HashMap<_, _> = groups.into_iter().map(likeness).collect();
        Self { likeness, zeros }
    }

    /// The set a file belongs to, and whether it is the set's first volume
    /// (`x.part3.rar` → set `x` of `.partN.rar`, not first).
    fn of(&self, name: &str) -> Option<(SetKey, bool)> {
        let (base, numbering, index) = place(name)?;
        let likeness = self
            .likeness
            .get(&Likeness::AnyCase.key(name, &base, numbering))?;
        let mut key = likeness.key(name, &base, numbering);
        if let Likeness::Zeros = likeness {
            let number = number(name, &base);
            let width = self.zeros.get(&(key.clone(), number.len())).copied();
            if let Some(width) = width.or(has_zeros(&number).then_some(number.len())) {
                key.0.push_str(&format!(" 0{width}"));
            }
        }
        let first = match numbering {
            Numbering::Part | Numbering::Split => 1,
            Numbering::OldRar | Numbering::Whole => 0,
        };
        Some((key, index == first))
    }
}

/// The archive sets among `names`, each once, in the order their files come. A set without its first
/// volume is none.
pub(super) fn archive_sets(names: &[String]) -> Vec<ArchiveSet> {
    let grouping = Grouping::new(names.iter());
    let mut places: HashMap<SetKey, usize> = HashMap::new();
    let mut sets: Vec<(Option<String>, Vec<String>)> = Vec::new();
    for name in names {
        let Some((key, is_first)) = grouping.of(name) else {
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
pub(in crate::engine) struct Loading {
    grouping: Grouping,
    sets: HashMap<SetKey, Vec<String>>,
}

impl Loading {
    /// `there`: the names in the folder they go to.
    pub(in crate::engine) fn new(
        names: impl IntoIterator<Item = String>,
        there: &[String],
    ) -> Self {
        let names: Vec<String> = names.into_iter().collect();
        let grouping = Grouping::new(names.iter().chain(there));
        let mut sets: HashMap<SetKey, Vec<String>> = HashMap::new();
        for name in names {
            if let Some((key, _)) = grouping.of(&name) {
                sets.entry(key).or_default().push(name);
            }
        }
        Self { grouping, sets }
    }

    /// Those that belong to the set of `members` (JD: an archive with a part not downloaded yet
    /// is incomplete), if any.
    pub(in crate::engine) fn volumes(&self, members: &[String]) -> Option<&[String]> {
        let mut keys = members.iter().filter_map(|m| self.grouping.of(m));
        keys.find_map(|(key, _)| self.sets.get(&key))
            .map(Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// Names that differ only in case are two archives where they claim the same place in a set, and
    /// one where they complete each other.
    #[test]
    fn names_that_differ_in_case() {
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let sets = |names: &[&str]| -> Vec<String> {
            let sets = archive_sets(&list(names));
            sets.into_iter().map(|(_, v)| v.join(" ")).collect()
        };
        assert_eq!(sets(&["A.zip", "a.zip"]), ["A.zip", "a.zip"]);
        assert_eq!(sets(&["A.7z", "A.7Z"]), ["A.7z", "A.7Z"]);
        assert_eq!(
            sets(&["x.part1.rar", "X.PART2.RAR"]),
            ["x.part1.rar X.PART2.RAR"]
        );
        assert_eq!(sets(&["x.rar", "x.R00"]), ["x.rar x.R00"]);
        assert_eq!(
            sets(&["X.part1.rar", "X.part2.RAR", "x.part1.rar", "x.part2.rar"]),
            ["X.part1.rar X.part2.RAR", "x.part1.rar x.part2.rar"]
        );
        assert_eq!(
            sets(&["B.rar", "b.RAR", "b.r00", "B.r00"]),
            ["B.rar B.r00", "b.RAR b.r00"]
        );
        assert_eq!(
            sets(&["x.part1.rar", "x.part01.rar", "x.part2.rar", "x.part02.rar"]),
            ["x.part1.rar x.part2.rar", "x.part01.rar x.part02.rar"]
        );
        // A number that needs no zero belongs to the larger set.
        let numbers = |style: fn(u32) -> String| (1..=12).map(style).collect::<Vec<_>>();
        let plain = numbers(|i| format!("x.part{i}.rar"));
        let padded = numbers(|i| format!("x.part{i:02}.rar"));
        for (mut names, stray) in [(plain, "x.part01.rar"), (padded, "x.part1.rar")] {
            let set = (names[0].clone(), names.clone());
            names.push(stray.into());
            assert_eq!(
                archive_sets(&names),
                [set, (stray.into(), vec![stray.into()])]
            );
        }
        // One that outgrows its zeros stays whole.
        for (count, width) in [(120, 2), (1005, 2), (1005, 3)] {
            let mut names: Vec<_> = (1..=count)
                .map(|i| format!("x.part{i:0width$}.rar"))
                .collect();
            let set = (names[0].clone(), names.clone());
            names.push("x.part1.rar".into());
            assert_eq!(archive_sets(&names)[0], set, "{count} {width}");
        }
        let both = list(&["A.zip", "a.zip"]);
        assert_eq!(archive_set(&both, "a.zip").unwrap().1, ["a.zip"]);

        // One that loads keeps only its own set waiting.
        let loading = |loads: &str, there: &[&str]| Loading::new([loads.to_string()], &list(there));
        let there = ["a.zip", "x.part1.rar", "y.part1.rar", "Y.part1.rar"];
        assert!(loading("A.zip", &there)
            .volumes(&list(&["a.zip"]))
            .is_none());
        let part = loading("X.PART2.RAR", &there);
        assert!(part.volumes(&list(&["x.part1.rar"])).is_some());
        let part = loading("Y.part2.rar", &there);
        assert!(part.volumes(&list(&["y.part1.rar"])).is_none());
        assert!(part.volumes(&list(&["Y.part1.rar"])).is_some());
    }

    /// Thousands of small archives in one folder: looking at all names for each of them took
    /// minutes in a debug build (6.5 s in a release).
    #[test]
    fn many_archives_are_found_in_one_go() {
        let names: Vec<String> = (0..5000).map(|i| format!("Book.{i:04}.zip")).collect();
        let started = std::time::Instant::now();
        assert_eq!(archive_sets(&names).len(), 5000);
        assert!(Loading::new(names.clone(), &names)
            .volumes(&names[4999..])
            .is_some());
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }
}
