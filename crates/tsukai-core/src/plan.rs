//! Which files of a release to download, given what the library has.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::edition::Edition;
use crate::follow::{Rule, Unit, VolumePolicy};
use crate::naming;
use crate::positions;
use crate::release::{Item, Kind, fold, same_group, version};

/// A file listed in a torrent. `index` is its place there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentFile {
    pub index: usize,
    pub path: String,
    pub size: u64,
}

impl TorrentFile {
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

/// An item the library has, or is about to have.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Owned {
    pub version: u32,
    pub group: Option<String>,
    pub edition: Edition,
}

pub type Library = BTreeMap<Item, Owned>;

impl Owned {
    /// Whether another file for the same item is the group's correction of
    /// this one. A `v2` of the stream corrects nothing about the disc.
    pub fn is_corrected_by(&self, rule: &Rule, version: u32, edition: &Edition) -> bool {
        rule.corrections
            && same_group(self.group.as_deref(), rule.group.as_deref())
            && version > self.version.max(1)
            && !self.edition.conflicts(edition)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub index: usize,
    pub item: Item,
    pub version: u32,
    /// The library has an earlier version, which this one takes the place of.
    pub corrects: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plan {
    pub picks: Vec<Pick>,
    /// Volumes of a series followed by chapter, waiting for a decision.
    pub volumes: Vec<Pick>,
    /// Chapters left out because the volumes that are here may hold them, and
    /// nothing tells where those end.
    pub unsure: Vec<Item>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.picks.is_empty() && self.volumes.is_empty()
    }
}

/// Choose the files of a release that `rule` wants and `owned` lacks.
pub fn select(rule: &Rule, title: &str, files: &[TorrentFile], owned: &Library) -> Plan {
    let mut best: BTreeMap<Item, Pick> = BTreeMap::new();
    let title_version = version(title, rule.kind);
    let edition = match rule.kind {
        Kind::Anime => Edition::of(title),
        Kind::Manga | Kind::Other => Edition::default(),
    };
    let mixed = rule.kind == Kind::Anime && holds_several(files);
    let placed = match rule.kind {
        Kind::Anime => positions::read(files),
        Kind::Manga | Kind::Other => HashMap::new(),
    };
    // The last volume of this release, whether it is wanted or not.
    let mut ends_with = None;
    for file in files {
        let placed = placed.get(&file.index);
        // Its other seasons number from one as well.
        if mixed {
            let called = placed.map(|placed| placed.title.clone());
            if !rule.is_titled(&called.unwrap_or_else(|| naming::parse(file.name()).title)) {
                continue;
            }
        }
        let number = placed.map(|placed| placed.number);
        let Some(item) = rule.identify_placed(&file.path, title, number) else {
            continue;
        };
        if let Item::Volume(number) = item {
            ends_with = ends_with.max(Some(number));
        }
        let version = version(file.name(), rule.kind).max(title_version);
        let corrects = match owned.get(&item) {
            None => false,
            Some(have) => {
                if !have.is_corrected_by(rule, version, &edition) {
                    continue;
                }
                true
            }
        };
        let pick = Pick {
            index: file.index,
            item: item.clone(),
            version,
            corrects,
        };
        // Two files for one item: the later version, else the first listed.
        match best.get(&item) {
            Some(other) if other.version >= pick.version => {}
            _ => {
                best.insert(item, pick);
            }
        }
    }

    // Beside a run of episodes, a file without a number is no film of its own.
    if best.keys().any(|item| matches!(item, Item::Episode { .. })) {
        best.remove(&Item::Film);
    }

    let shelf = Shelf::of(owned);
    let mut plan = Plan::default();
    for (item, pick) in best {
        match (rule.kind, rule.unit, &item) {
            (Kind::Manga, Unit::Chapters, Item::Volume(_)) => match rule.volumes {
                VolumePolicy::Ignore => {}
                VolumePolicy::Ask if shelf.first_chapter.is_some() => plan.volumes.push(pick),
                // Without chapters there is nothing it could replace.
                VolumePolicy::Ask | VolumePolicy::Replace | VolumePolicy::KeepBoth => {
                    plan.picks.push(pick);
                }
            },
            (Kind::Manga, Unit::Chapters, Item::Chapter(number))
                if rule.from.is_none() && shelf.may_cover(number, ends_with) =>
            {
                if shelf.first_chapter.is_none() {
                    plan.unsure.push(item);
                }
            }
            (Kind::Manga, Unit::Volumes, Item::Chapter(_)) => {}
            _ => plan.picks.push(pick),
        }
    }
    plan
}

/// What a library has of a manga, as far as it tells which chapters are in
/// the volumes.
struct Shelf {
    last_volume: Option<u32>,
    first_chapter: Option<f64>,
}

impl Shelf {
    fn of(owned: &Library) -> Self {
        let chapters = owned.keys().filter_map(|item| match item {
            Item::Chapter(number) => number.parse().ok(),
            _ => None,
        });
        Self {
            last_volume: owned.keys().filter_map(Item::volume).max(),
            first_chapter: chapters.min_by(f64::total_cmp),
        }
    }

    /// Whether a chapter may be in a volume that is here already. A release
    /// with both starts its chapters where its own volumes end, so one that
    /// ends with an earlier volume repeats what a later one has.
    fn may_cover(&self, chapter: &str, release_ends_with: Option<u32>) -> bool {
        release_ends_with < self.last_volume
            && self
                .first_chapter
                .is_none_or(|first| chapter.parse::<f64>().is_ok_and(|number| number < first))
    }
}

/// Whether numbered videos that state no season go by more than one name.
fn holds_several(files: &[TorrentFile]) -> bool {
    let names: std::collections::BTreeSet<String> = files
        .iter()
        .filter(|file| naming::is_video_file(file.name()))
        .map(|file| naming::parse(file.name()))
        .filter(|parsed| parsed.episode.is_some() && parsed.season.is_none())
        .map(|parsed| fold(&parsed.title))
        .filter(|name| !name.is_empty())
        .collect();
    names.len() > 1
}

/// Subtitles lying beside the chosen videos, by index.
///
/// A subtitle goes along when its name starts with the video's.
pub fn companions(files: &[TorrentFile], video: &TorrentFile) -> Vec<usize> {
    let stem = |path: &str| match path.rsplit_once('.') {
        Some((stem, _)) => stem.to_owned(),
        None => path.to_owned(),
    };
    let video = stem(video.name());
    files
        .iter()
        .filter(|file| naming::is_subtitle_file(file.name()))
        .filter(|file| {
            file.name()
                .strip_prefix(&video)
                .is_some_and(|rest| rest.starts_with('.'))
        })
        .map(|file| file.index)
        .collect()
}

/// Numbers missing between the first and the last a library has.
///
/// `known` is how many there are in all, when somebody knows.
pub fn gaps(have: impl IntoIterator<Item = u32>, known: Option<u32>) -> Vec<u32> {
    let have: std::collections::BTreeSet<u32> = have.into_iter().filter(|n| *n > 0).collect();
    let Some(last) = have.last().copied().max(known) else {
        return Vec::new();
    };
    // A library that starts at chapter 187 is not missing 186 of them, unless
    // the full count is known.
    let first = match known {
        Some(_) => 1,
        None => have.first().copied().unwrap_or(1),
    };
    // A sane bound: a bad match must not list a million numbers.
    (first..=last.min(first.saturating_add(5_000)))
        .filter(|number| !have.contains(number))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(names: &[&str]) -> Vec<TorrentFile> {
        names
            .iter()
            .enumerate()
            .map(|(index, path)| TorrentFile {
                index,
                path: (*path).into(),
                size: 1,
            })
            .collect()
    }

    fn manga() -> Rule {
        Rule {
            kind: Kind::Manga,
            titles: vec!["Glass Harbor".into()],
            group: Some("Oak".into()),
            ..Rule::default()
        }
    }

    fn have(items: &[(&str, u32)]) -> Library {
        items
            .iter()
            .map(|(item, version)| {
                let owned = Owned {
                    version: *version,
                    group: Some("Oak".into()),
                    edition: Edition::default(),
                };
                (item.parse().unwrap(), owned)
            })
            .collect()
    }

    fn indexes(picks: &[Pick]) -> Vec<usize> {
        picks.iter().map(|pick| pick.index).collect()
    }

    #[test]
    fn only_the_missing_chapters_of_a_growing_batch_are_taken() {
        let listing = files(&[
            "Glass Harbor 014 (2026) (Oak).cbz",
            "Glass Harbor 015 (2026) (Oak).cbz",
            "Glass Harbor 016 (2026) (Oak).cbz",
        ]);
        let plan = select(
            &manga(),
            "Glass Harbor 001-016 (2026) (Digital) (Oak)",
            &listing,
            &have(&[("c14", 1), ("c15", 1)]),
        );
        assert_eq!(indexes(&plan.picks), [2]);
    }

    #[test]
    fn a_batch_without_plain_numbers_is_no_film() {
        let listing = files(&[
            "[Oak]_Glass_Harbor_01_Low_Tide_(1080p_FLAC)_(59041B89).mkv",
            "[Oak]_Glass_Harbor_02_High_Tide_(1080p_FLAC)_(1A3F4F76).mkv",
            "[Oak]_Glass_Harbor_03_Fog_(1080p_FLAC)_(05ABF677).mkv",
            "[Oak]_Glass_Harbor_Making_Of_(1080p_FLAC)_(187E7CB9).mkv",
        ]);
        let rule = Rule {
            titles: vec!["Glass Harbor".into()],
            group: Some("Oak".into()),
            ..Rule::default()
        };
        let title = "[Oak] Glass Harbor (1080p Dual Audio FLAC)";
        let plan = select(&rule, title, &listing, &Library::new());
        let items: Vec<String> = plan.picks.iter().map(|p| p.item.to_string()).collect();
        assert_eq!(items, ["s01e01", "s01e02", "s01e03"]);
    }

    #[test]
    fn a_recap_between_two_episodes_is_no_film() {
        let rule = Rule {
            titles: vec!["Harbor".into()],
            group: Some("Oak".into()),
            ..Rule::default()
        };
        for title in [
            "[Oak] Harbor - 07.5 [1080p]",
            "[Oak] Harbor - S01E07.5 [1080p]",
        ] {
            let listing = files(&[&format!("{title}.mkv")]);
            let plan = select(&rule, title, &listing, &Library::new());
            assert!(plan.is_empty(), "{title}: {plan:?}");
        }
        let listing = files(&["[Oak] Harbor [1080p].mkv"]);
        let plan = select(&rule, "[Oak] Harbor [1080p]", &listing, &Library::new());
        assert_eq!(plan.picks[0].item, Item::Film);
    }

    #[test]
    fn a_volume_waits_for_a_decision_unless_the_rule_has_one() {
        let title = "Glass Harbor v02 (2026) (Digital) (Oak)";
        let listing = files(&["Glass Harbor v02 (2026) (Digital) (Oak).cbz"]);
        let mut rule = manga();
        let plan = select(&rule, title, &listing, &have(&[("c1", 1)]));
        assert_eq!((plan.picks.len(), plan.volumes.len()), (0, 1));
        // There is nothing to decide when it replaces nothing.
        let plan = select(&rule, title, &listing, &Library::new());
        assert_eq!((plan.picks.len(), plan.volumes.len()), (1, 0));
        rule.volumes = VolumePolicy::Replace;
        assert_eq!(
            select(&rule, title, &listing, &Library::new()).picks.len(),
            1
        );
        rule.volumes = VolumePolicy::Ignore;
        assert!(select(&rule, title, &listing, &Library::new()).is_empty());
    }

    #[test]
    fn a_correction_replaces_only_the_same_groups_earlier_version() {
        let rule = Rule {
            titles: vec!["Glass Harbor".into()],
            group: Some("Oak".into()),
            ..Rule::default()
        };
        let title = "[Oak] Glass Harbor - 05v2 [1080p].mkv";
        let listing = files(&[title]);
        let plan = select(&rule, title, &listing, &have(&[("s01e05", 1)]));
        assert!(plan.picks[0].corrects);
        assert!(select(&rule, title, &listing, &have(&[("s01e05", 2)])).is_empty());

        // The same `v2` corrects nothing about another version of the episode.
        let mut disc = have(&[("s01e05", 1)]);
        disc.values_mut()
            .for_each(|owned| owned.edition = Edition::of("[Oak] Glass Harbor [BD 1080p]"));
        assert!(select(&rule, title, &listing, &disc).is_empty());

        let mut other = have(&[("s01e05", 1)]);
        other
            .values_mut()
            .for_each(|owned| owned.group = Some("Elm".into()));
        assert!(select(&rule, title, &listing, &other).is_empty());
    }

    #[test]
    fn subtitles_go_with_their_video() {
        let listing = files(&["a/Show - 01.mkv", "a/Show - 01.en.ass", "a/Show - 010.ass"]);
        assert_eq!(companions(&listing, &listing[0]), [1]);
    }

    #[test]
    fn gaps_run_from_the_first_owned_unless_the_count_is_known() {
        assert_eq!(gaps([187, 188, 190], None), [189]);
        assert_eq!(gaps([2, 3], Some(5)), [1, 4, 5]);
        assert!(gaps([], None).is_empty());
    }

    #[test]
    fn a_pack_of_sequels_gives_a_follow_its_own_season_only() {
        let rule = Rule {
            titles: vec!["Harbor".into()],
            group: Some("Oak".into()),
            ..Rule::default()
        };
        let files = files(&[
            "Harbor Dawn/[Oak]Harbor Dawn_-_01.mkv",
            "Harbor Dawn/[Oak]Harbor Dawn_-_02.mkv",
            "Harbor/[Oak]Harbor_-_01.mkv",
        ]);
        let plan = select(&rule, "[Oak] Harbor [Batch]", &files, &Library::new());
        let picks: Vec<_> = plan.picks.iter().map(|pick| pick.index).collect();
        assert_eq!(picks, [2]);
    }
}
