//! Episode numbers read from where they stand in the files of one release.
//!
//! A name alone can mislead: `Harbor - 116 - 360 Degrees.mkv`, or
//! `[Oak]_Harbor_01_Low_Tide_(1080p).mkv`. Beside its neighbours it does not.
//! What changes from file to file, behind the same words, is the number.

use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

use regex::Regex;

use crate::naming;
use crate::plan::TorrentFile;

/// So few files behind the same words prove nothing.
const FAMILY: usize = 3;
/// How many numbers into a name to look: a show may have some in its own.
const DEPTH: usize = 3;

static NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(\d{2,3})(?:v\d)?(?:[ _\])\[(-]|\.[^\d]|$)").unwrap());
/// `Harbor.Episode.03.The.Pier`, which says it alone.
static WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(.*?)[ ._-]+episode[ ._]?(\d{1,4})(?:v\d)?(?:[ ._\[(-]|$)").unwrap()
});

/// Things that are numbered as well and are no episodes: `Harbor OP 03`.
static ASIDE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^a-z0-9])(?:op|ed|opening|ending|pv|cm|menu|trailer|teaser|preview|sp|special|ova|oad|extra|bonus)s?$")
        .unwrap()
});

/// What a file is called before its number, and the number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub title: String,
    pub number: u32,
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// The numbers standing free in a name: where each starts, and what it is.
fn numbers(name: &str) -> Vec<(usize, u32)> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(hit) = NUMBER.captures_at(name, from).and_then(|hit| hit.get(1)) {
        let free = !name[..hit.start()].ends_with(|c: char| c.is_alphanumeric() || c == '.')
            || name[..hit.start()].ends_with('.')
                && !name[..hit.start() - 1].ends_with(|c: char| c.is_ascii_digit());
        if free && let Ok(number) = hit.as_str().parse() {
            found.push((hit.start(), number));
        }
        from = hit.end();
    }
    found
}

/// Whether what follows a number makes it `10.5`.
fn is_half(rest: &str) -> bool {
    let mut rest = rest.chars();
    rest.next() == Some('.')
        && rest.next().is_some_and(|c| c.is_ascii_digit())
        && !rest.next().is_some_and(|c| c.is_ascii_digit())
}

fn title(before: &str) -> String {
    let before = before.trim_end_matches([' ', '_', '.', '-', '[', '(', '#']);
    let called = naming::parse(before).title.trim().to_owned();
    if !called.is_empty() {
        return called;
    }
    // `[1080P][Oak][Harbor][001]` has nothing outside brackets.
    let last = before.trim_end_matches(']').rsplit('[').next();
    last.unwrap_or_default().trim().to_owned()
}

/// Files, by index, whose number their neighbours give away. Those that state
/// a season, as `S01E02` does, need no such help and are left out.
pub fn read(files: &[TorrentFile]) -> HashMap<usize, Placed> {
    let mut left: Vec<(usize, &str)> = files
        .iter()
        .filter(|file| naming::is_video_file(file.name()))
        .filter(|file| {
            let parsed = naming::parse(file.name());
            parsed.season.is_none() && !parsed.is_credits()
        })
        .map(|file| (file.index, stem(file.name())))
        .collect();
    let mut placed = HashMap::new();
    for (index, name) in &left {
        if let Some(found) = WORD.captures(name)
            && let Ok(number) = found[2].parse()
            && !is_half(&name[found.get(2).map_or(0, |number| number.end())..])
        {
            let title = title(&found[1]);
            placed.insert(*index, Placed { title, number });
        }
    }
    for depth in 0..DEPTH {
        left.retain(|(index, _)| !placed.contains_key(index));
        let mut families: HashMap<String, Vec<(usize, &str, u32)>> = HashMap::new();
        for (index, name) in &left {
            if let Some((start, number)) = numbers(name).get(depth) {
                let before = &name[..*start];
                let family = families.entry(before.to_lowercase()).or_default();
                family.push((*index, before, *number));
            }
        }
        for family in families.into_values() {
            let distinct: BTreeSet<u32> = family.iter().map(|(.., number)| *number).collect();
            if family.len() < FAMILY || distinct.len() < family.len() {
                continue;
            }
            for (index, before, number) in family {
                let title = title(before);
                if ASIDE.is_match(&title) {
                    continue;
                }
                placed.insert(index, Placed { title, number });
            }
        }
    }
    placed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_names(names: &[&str]) -> Vec<Option<(String, u32)>> {
        let files: Vec<TorrentFile> = names
            .iter()
            .enumerate()
            .map(|(index, name)| TorrentFile {
                index,
                path: (*name).into(),
                size: 1,
            })
            .collect();
        let placed = read(&files);
        (0..names.len())
            .map(|index| placed.get(&index).map(|p| (p.title.clone(), p.number)))
            .collect()
    }

    #[test]
    fn neighbours_give_a_number_away() {
        for (names, title) in [
            (
                [
                    "[Oak]_Harbor_01_Low_Tide_(Blu-Ray_1920x1080_FLAC)_(8BDB9EE5).mkv",
                    "[Oak]_Harbor_02v2_High_Tide_(Blu-Ray_1920x1080_FLAC)_(972DE7DB).mkv",
                    "[Oak]_Harbor_10_12_Boats_(Blu-Ray_1920x1080_FLAC)_(A39C0121).mkv",
                ],
                "Harbor",
            ),
            (
                [
                    "[Oak] Harbor - 01 - The Pier.mkv",
                    "[Oak] Harbor - 02 - 360 Degrees.mkv",
                    "[Oak] Harbor - 10 - Fog.mkv",
                ],
                "Harbor",
            ),
            (
                [
                    "[1080P][Oak][Harbor][001][HEVC-10bit].mkv",
                    "[1080P][Oak][Harbor][002][HEVC-10bit].mkv",
                    "[1080P][Oak][Harbor][010][HEVC-10bit].mkv",
                ],
                "Harbor",
            ),
        ] {
            let found = read_names(&names);
            let numbers: Vec<u32> = found.iter().flatten().map(|(_, number)| *number).collect();
            assert_eq!(numbers, [1, 2, 10], "{names:?}");
            assert_eq!(found[0].as_ref().unwrap().0, title, "{names:?}");
        }
        assert_eq!(
            read_names(&["[Oak].Harbor.Episode.03.The.Pier.1080p.mkv"]),
            [Some(("Harbor".into(), 3))]
        );
    }

    #[test]
    fn what_does_not_change_is_no_number() {
        // The show is called 86, and its files say so each time.
        let found = read_names(&["86 - 01.mkv", "86 - 02.mkv", "86 - 03.mkv"]);
        assert_eq!(found[1].as_ref().map(|(_, number)| *number), Some(2));
        let found = read_names(&["Harbor OP 01.mkv", "Harbor OP 02.mkv", "Harbor OP 03.mkv"]);
        assert_eq!(found, [None, None, None]);
        assert_eq!(read_names(&["Harbor.Episode.10.5.Recap.mkv"]), [None]);
        // Two files, a half episode and stated seasons are left alone.
        assert_eq!(read_names(&["A 01 x.mkv", "A 02 x.mkv"]), [None, None]);
        let found = read_names(&[
            "Harbor - 16.mkv",
            "Harbor - 17.mkv",
            "Harbor - 17.5 (OVA).mkv",
            "Harbor - 18.mkv",
            "Harbor - S01E19 - 20 Boats.mkv",
        ]);
        assert!(found[2].is_none() && found[4].is_none() && found[3].is_some());
    }
}
