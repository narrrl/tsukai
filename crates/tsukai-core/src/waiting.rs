//! Following a show before anybody has released it: several groups are fine,
//! and the first good release decides which one it is from then on.

use serde::{Deserialize, Serialize};

use crate::edition::{Audio, Codec};
use crate::follow::Rule;
use crate::release::Release;

/// Who may start a show, and in which versions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset {
    /// The best first. Nobody else is ever taken.
    pub groups: Vec<String>,
    /// The best first. Any will do when there are none.
    pub codecs: Vec<Codec>,
    pub min_height: Option<u32>,
    /// How long a release waits for one from a group higher up. 0 takes the
    /// first there is.
    pub wait_hours: u32,
}

impl Default for Preset {
    fn default() -> Self {
        Self {
            groups: Vec::new(),
            // Many groups name none in their titles.
            codecs: Vec::new(),
            min_height: Some(1080),
            wait_hours: 0,
        }
    }
}

/// How good a release is, the lowest being the best: the place of its group,
/// the place of its codec, and its lines of picture.
pub type Rank = (usize, usize, u32);

impl Preset {
    /// Where a release stands, or nothing when it is not one of those wanted.
    /// What a title leaves unsaid does not count as wanted.
    pub fn rank(&self, release: &Release) -> Option<Rank> {
        let mut groups = self.groups.iter();
        let group = groups.position(|group| release.is_by_any_name(group))?;
        self.version(release)
            .map(|(codec, height)| (group, codec, height))
    }

    fn version(&self, release: &Release) -> Option<(usize, u32)> {
        if release.edition.audio == Some(Audio::Dub) {
            return None;
        }
        let codec = match self.codecs.is_empty() {
            true => 0,
            false => {
                let own = release.edition.codec?;
                self.codecs.iter().position(|codec| *codec == own)?
            }
        };
        let height = match self.min_height {
            Some(least) => release.height.filter(|height| *height >= least)?,
            None => release.height.unwrap_or(u32::MAX),
        };
        Some((codec, height))
    }
}

/// What a follow knows until its show has a first release.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Waiting {
    pub preset: Preset,
    /// The entry on AniList, and what it is called there.
    pub entry: u64,
    pub title: String,
    /// The names of its show, when this is a later season.
    pub show: Vec<String>,
    pub season: Option<u32>,
    /// Episodes of that season before its first.
    pub before: u32,
    /// Episodes of the seasons before, when they are known.
    pub offset: Option<u32>,
    /// It goes into the folder of its show rather than one of its own.
    pub within: bool,
    /// When its first episode airs.
    pub airs: Option<i64>,
    /// It has begun, whether or not anybody knows when.
    pub out: bool,
    /// Its owner knows that nobody on the list has it.
    pub told: bool,
}

const HOUR: i64 = 3600;
const WEEK: i64 = 7 * 24 * HOUR;
/// Some releases are out before the broadcast is over.
const EARLY: i64 = 2 * HOUR;

/// When to look for the first release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// No day is known yet.
    Undated,
    /// Not before this moment.
    From(i64),
    Open,
}

impl Waiting {
    pub fn stage(&self, now: i64) -> Stage {
        match self.airs {
            Some(at) if now < at - EARLY => Stage::From(at - EARLY),
            Some(_) => Stage::Open,
            None if self.out => Stage::Open,
            None => Stage::Undated,
        }
    }

    /// Take over what the schedule says: the next episode and its time.
    pub fn learn(&mut self, next: Option<(u32, i64)>, out: bool) {
        self.out |= out;
        match next {
            Some((1, at)) => self.airs = Some(at),
            // Looked up for the first time after it began.
            Some((number, at)) if self.airs.is_none() => {
                self.airs = Some(at - i64::from(number.saturating_sub(1)) * WEEK);
            }
            _ => {}
        }
    }

    /// Releases from before this moment are of an older show with its name.
    pub fn since(&self) -> Option<i64> {
        self.airs.map(|at| at - WEEK)
    }

    /// Whether `number` can be out by now. An old show with the same name
    /// would begin anywhere.
    pub fn can_be_out(&self, number: u32, now: i64) -> bool {
        let Some(airs) = self.airs else {
            return true;
        };
        // A few start with several at once.
        let weeks = u32::try_from((now - airs).max(0) / WEEK).unwrap_or(u32::MAX);
        number.saturating_sub(self.before) <= weeks.saturating_add(3)
    }

    /// The rules a first release may fit. A later season goes by a name of its
    /// own or by the name of its show and a number, and groups differ in that.
    pub fn ways(&self, follow: &Rule) -> Vec<Rule> {
        let base = Rule {
            waits: None,
            group: None,
            since: self.since(),
            ..follow.clone()
        };
        let later = self.season.filter(|season| *season > 1);
        let mut ways = Vec::new();
        if !self.show.is_empty() && (later.is_some() || self.before > 0) {
            let mut titles = self.show.clone();
            titles.extend(follow.titles.iter().cloned());
            ways.push(Rule {
                titles,
                season: later,
                offset: later.and(self.offset),
                from: Some(self.before + 1),
                ..base.clone()
            });
        }
        let own = Rule {
            titles: follow
                .titles
                .iter()
                .filter(|title| !self.show.contains(title))
                .cloned()
                .collect(),
            ..base
        };
        if !self.within {
            ways.push(Rule {
                season: None,
                offset: None,
                from: Some(1),
                ..own
            });
        } else if self.before == 0 {
            // Beside the seasons before it, its episodes need its number.
            ways.push(Rule {
                season: later,
                offset: later.map(|_| 0),
                from: Some(1),
                ..own
            });
        }
        ways
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::follow::Match;
    use crate::release::{Item, Kind};

    fn preset() -> Preset {
        Preset {
            groups: vec!["Oak".into(), "Elm".into()],
            codecs: vec![Codec::Hevc, Codec::Av1],
            ..Preset::default()
        }
    }

    #[test]
    fn only_what_is_wanted_has_a_rank_and_the_list_decides_it() {
        let rank = |title: &str| preset().rank(&Release::parse(title, Kind::Anime));
        assert_eq!(
            rank("[Oak] Harbor - S01E01 [1080p][HEVC]"),
            Some((0, 0, 1080))
        );
        assert_eq!(rank("[Elm] Harbor - 01 [2160p][AV1]"), Some((1, 1, 2160)));
        assert_eq!(
            rank("[Elm-raws] Harbor - 01 [1080p][HEVC]"),
            Some((1, 0, 1080))
        );
        for title in [
            "[Birch] Harbor - S01E01 [1080p][HEVC]",
            "[Elmwood] Harbor - S01E01 [1080p][HEVC]",
            "[Oak] Harbor - S01E01 [1080p][x264]",
            "[Oak] Harbor - S01E01 [1080p]",
            "[Oak] Harbor - S01E01 [720p][HEVC]",
            "[Oak] Harbor - S01E01 [HEVC]",
            "[Oak] Harbor - S01E01 (English Dub) [1080p][HEVC]",
        ] {
            assert_eq!(rank(title), None, "{title}");
        }
        let any = Preset {
            codecs: Vec::new(),
            min_height: None,
            ..preset()
        };
        assert!(
            any.rank(&Release::parse("[Elm] Harbor - 01", Kind::Anime))
                .is_some()
        );
    }

    #[test]
    fn nothing_is_asked_before_it_is_time() {
        let mut waiting = Waiting::default();
        assert_eq!(waiting.stage(0), Stage::Undated);
        waiting.learn(Some((1, 10 * WEEK)), false);
        assert_eq!(waiting.stage(0), Stage::From(10 * WEEK - EARLY));
        assert_eq!(waiting.stage(10 * WEEK), Stage::Open);
        // Moved, and then out: the second episode says nothing new.
        waiting.learn(Some((1, 11 * WEEK)), false);
        waiting.learn(Some((2, 13 * WEEK)), true);
        assert_eq!(waiting.airs, Some(11 * WEEK));

        let mut late = Waiting::default();
        late.learn(Some((4, 10 * WEEK)), true);
        assert_eq!(late.airs, Some(7 * WEEK));
        assert!(late.can_be_out(3, 7 * WEEK));
        assert!(!late.can_be_out(9, 7 * WEEK));
        assert!(late.can_be_out(9, 13 * WEEK));
    }

    #[test]
    fn a_later_season_is_known_by_either_name() {
        let follow = Rule {
            titles: vec!["Harbor: Low Tide".into(), "Harbor Season 2".into()],
            ..Rule::default()
        };
        let mut waiting = Waiting {
            show: vec!["Harbor".into()],
            season: Some(2),
            offset: Some(12),
            ..Waiting::default()
        };
        let judge = |waiting: &Waiting, title: &str| {
            waiting
                .ways(&follow)
                .iter()
                .find_map(|way| match way.judge(title) {
                    Match::One(Item::Episode { season, number }) => Some((season, number)),
                    _ => None,
                })
        };
        for (title, item) in [
            ("[Oak] Harbor - S02E01 [1080p]", Some((2, 1))),
            ("[Oak] Harbor Season 2 - 01 [1080p]", Some((2, 1))),
            ("[Oak] Harbor - 13 [1080p]", Some((2, 1))),
            ("[Oak] Harbor Low Tide - 01 [1080p]", Some((1, 1))),
            ("[Oak] Harbor Low Tide - S01E01 [1080p]", Some((1, 1))),
            // The first season, put out again.
            ("[Oak] Harbor - S01E01 [1080p]", None),
            ("[Oak] Harbor - 01 [1080p]", None),
            ("[Oak] Harborside - 01 [1080p]", None),
        ] {
            assert_eq!(judge(&waiting, title), item, "{title}");
        }
        waiting.within = true;
        let title = "[Oak] Harbor Low Tide - 01 [1080p]";
        assert_eq!(judge(&waiting, title), Some((2, 1)));

        // The second half of a season goes on counting where the first ended.
        let half = Waiting {
            before: 12,
            offset: Some(24),
            season: Some(3),
            within: false,
            ..waiting
        };
        for (title, item) in [
            ("[Oak] Harbor - S03E13 [1080p]", Some((3, 13))),
            ("[Oak] Harbor - S03E12 [1080p]", None),
            ("[Oak] Harbor - 37 [1080p]", Some((3, 13))),
        ] {
            assert_eq!(judge(&half, title), item, "{title}");
        }
    }
}
