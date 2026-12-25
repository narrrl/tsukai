//! A follow: which releases of a series are taken, and from whom.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::chapters;
use crate::edition::Edition;
use crate::layout;
use crate::naming;
use crate::numbers::Numbers;
use crate::plan::TorrentFile;
use crate::release::{Item, Kind, Release, fold};
use crate::seeding::SeedPolicy;
use crate::waiting::Waiting;

/// What a manga follow takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    #[default]
    Chapters,
    Volumes,
}

/// What happens when a volume appears for a series followed by chapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumePolicy {
    #[default]
    Ask,
    /// File the volume, and move the chapters it covers to Drive's trash.
    Replace,
    KeepBoth,
    Ignore,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    pub kind: Kind,
    /// Every name the series is released under.
    pub titles: Vec<String>,
    /// Feed addresses to watch. Several follows may share one.
    pub feeds: Vec<String>,
    /// The only group taken. `None` takes any, and is asked for explicitly.
    pub group: Option<String>,
    pub height: Option<u32>,
    /// Which of the group's versions. What is `None` in it may be any.
    pub edition: Edition,
    pub required: Vec<String>,
    pub excluded: Vec<String>,
    /// The season this follow is about. `None` for a show numbered straight
    /// through, which is filed without a season folder.
    pub season: Option<u32>,
    /// The series folder is this season's own, so it has no season folder.
    pub flat: bool,
    /// For a group that counts on from earlier seasons: how many episodes came
    /// before this one. Episode 60 with an offset of 48 is episode 12.
    /// `None` refuses a release that states no season when this is not the
    /// first, because it may be an old one.
    pub offset: Option<u32>,
    /// Nothing before this episode or chapter is taken.
    pub from: Option<u32>,
    /// What is taken although it is before that: numbers the library lacked
    /// when somebody asked for them.
    pub also: BTreeSet<u32>,
    pub unit: Unit,
    pub volumes: VolumePolicy,
    /// Words in the title of a pack holding many series, such as a weekly
    /// collection. Its files are then matched by their own names.
    pub packs: Vec<String>,
    /// Take the group's corrected `v2` in place of an earlier version.
    pub corrections: bool,
    pub seeding: Option<SeedPolicy>,
    /// File name to use, with `{series}`, `{season}`, `{number}`, `{group}`.
    /// `None` keeps the release's own.
    pub rename: Option<String>,
    /// Nothing published before this moment is taken: an older show may have
    /// the same name.
    pub since: Option<i64>,
    /// Nobody has released it yet. Until somebody does, this has neither a
    /// group nor feeds, and matches nothing.
    pub waits: Option<Waiting>,
    /// What is known of the season's numbers at the moment, to notice a wrong
    /// one. Looked up when it is needed and never stored.
    #[serde(skip)]
    pub numbers: Numbers,
}

impl Default for Rule {
    fn default() -> Self {
        Self {
            kind: Kind::Anime,
            titles: Vec::new(),
            feeds: Vec::new(),
            group: None,
            height: None,
            edition: Edition::default(),
            required: Vec::new(),
            excluded: Vec::new(),
            season: None,
            flat: false,
            offset: None,
            from: None,
            also: BTreeSet::new(),
            unit: Unit::Chapters,
            volumes: VolumePolicy::Ask,
            packs: Vec::new(),
            corrections: true,
            seeding: None,
            rename: None,
            since: None,
            waits: None,
            numbers: Numbers::default(),
        }
    }
}

const EARLY: &str = "before the first one wanted";

/// What a title promises, before its files are known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Match {
    /// Not for this follow, and why. Shown when a rule is tried out.
    No(&'static str),
    /// One episode, known from the title.
    One(Item),
    /// Only its file list can tell.
    Look,
}

impl Rule {
    /// Whether something was published too early to be of this show.
    pub fn is_older(&self, published: Option<i64>) -> bool {
        matches!((self.since, published), (Some(since), Some(at)) if at < since)
    }

    pub(crate) fn is_titled(&self, name: &str) -> bool {
        let name = fold(name);
        !name.is_empty() && self.titles.iter().any(|title| fold(title) == name)
    }

    /// Whether a title is a pack this rule watches.
    pub fn is_pack(&self, title: &str) -> bool {
        let title = title.to_lowercase();
        self.packs
            .iter()
            .any(|pack| !pack.trim().is_empty() && title.contains(&pack.trim().to_lowercase()))
    }

    /// Judge a feed entry by its title.
    pub fn judge(&self, title: &str) -> Match {
        let release = Release::parse(title, self.kind);
        let pack = self.is_pack(title);
        if !pack
            && !release
                .aliases
                .iter()
                .any(|alias| self.is_titled(&alias.title))
        {
            return Match::No("another series");
        }
        if let Some(group) = &self.group
            && !release.is_by(group)
        {
            return Match::No("another group");
        }
        if let Some(height) = self.height
            && release.height.is_some_and(|own| own != height)
        {
            return Match::No("another resolution");
        }
        if !pack && release.edition.conflicts(&self.edition) {
            return Match::No("another version of it");
        }
        if !self.required.iter().all(|term| release.contains(term)) {
            return Match::No("a required word is missing");
        }
        if self
            .excluded
            .iter()
            .any(|term| !term.trim().is_empty() && release.contains(term))
        {
            return Match::No("an excluded word");
        }
        if release.unreadable {
            return Match::No("pages in a format the reader cannot open");
        }
        if !pack
            && !release.batch
            && self.kind == Kind::Manga
            && layout::reads_as(self.kind, None, &format!("{title}.cbz"))
                .is_some_and(|item| self.is_early(&item))
        {
            return Match::No(EARLY);
        }
        if pack || release.batch || self.kind == Kind::Manga {
            return Match::Look;
        }

        // Prefer the name that states this follow's season over one that counts
        // straight through.
        let mut seasonless = None;
        let mut elsewhere = false;
        for alias in release
            .aliases
            .iter()
            .filter(|alias| self.is_titled(&alias.title))
        {
            let Some(episode) = alias.episode else {
                continue;
            };
            match alias.season {
                Some(season) if season == self.season.unwrap_or(1) => {
                    return self.numbered(season, episode);
                }
                Some(_) => elsewhere = true,
                None => seasonless = Some(episode),
            }
        }
        if elsewhere {
            return Match::No("another season");
        }
        match seasonless {
            Some(episode) => match self.absolute(episode) {
                Some(number) => self.numbered(self.season.unwrap_or(1), number),
                None => Match::No("no season stated, and no offset set"),
            },
            None => Match::Look,
        }
    }

    /// The number within the season for a release that states no season.
    fn absolute(&self, episode: u32) -> Option<u32> {
        match self.offset {
            Some(offset) => episode.checked_sub(offset).filter(|number| *number > 0),
            None => (self.season.unwrap_or(1) == 1).then_some(episode),
        }
    }

    fn numbered(&self, season: u32, number: u32) -> Match {
        let Some(number) = self.numbers.settle(number) else {
            return Match::No("a number this season does not have");
        };
        let item = Item::Episode { season, number };
        match self.is_early(&item) {
            true => Match::No(EARLY),
            false => Match::One(item),
        }
    }

    /// Whether something comes before the first one wanted.
    fn is_early(&self, item: &Item) -> bool {
        let number = match item {
            Item::Episode { number, .. } => Some(*number),
            Item::Chapter(_) => item.chapter(),
            Item::Volume(number) if self.unit == Unit::Volumes => Some(*number),
            Item::Volume(_) | Item::Film | Item::Extra(_) | Item::File(_) => None,
        };
        matches!(
            (self.from, number),
            (Some(from), Some(number)) if number < from && !self.also.contains(&number)
        )
    }

    /// The number a title states for this follow's season, right or wrong.
    pub fn stated(&self, title: &str) -> Option<u32> {
        let release = Release::parse(title, self.kind);
        if release.batch
            || self
                .group
                .as_ref()
                .is_some_and(|group| !release.is_by(group))
        {
            return None;
        }
        release
            .aliases
            .iter()
            .filter(|alias| self.is_titled(&alias.title))
            .find(|alias| alias.season == Some(self.season.unwrap_or(1)))?
            .episode
    }

    /// The numbers the files of a release state for this follow's season,
    /// right or wrong.
    pub fn stated_within(&self, title: &str, files: &[TorrentFile]) -> BTreeSet<u32> {
        let trusting = Self {
            numbers: Numbers::default(),
            from: None,
            ..self.clone()
        };
        files
            .iter()
            .filter_map(|file| match trusting.identify(&file.path, title)? {
                Item::Episode { number, .. } => Some(number),
                _ => None,
            })
            .collect()
    }

    /// What one file of a release is, if it belongs to this follow.
    ///
    /// `path` is the file's path inside the torrent, `title` the torrent's.
    pub fn identify(&self, path: &str, title: &str) -> Option<Item> {
        self.identify_placed(path, title, None)
    }

    /// The same, with the number a file's neighbours give away.
    pub fn identify_placed(&self, path: &str, title: &str, placed: Option<u32>) -> Option<Item> {
        let name = path.rsplit('/').next().unwrap_or(path);
        let item = match self.kind {
            Kind::Anime => self.episode(path, name, title, placed)?,
            Kind::Manga => self.book(name, title)?,
            // An errand decides about those, not a follow.
            Kind::Other => return None,
        };
        (!self.is_early(&item)).then_some(item)
    }

    fn episode(&self, path: &str, name: &str, title: &str, placed: Option<u32>) -> Option<Item> {
        if !naming::is_video_file(name) {
            return None;
        }
        let folders: Vec<_> = path.split('/').rev().skip(1).collect();
        if folders.iter().any(|folder| {
            matches!(
                naming::classify_folder(folder),
                naming::FolderRole::Container
            )
        }) {
            return None;
        }
        let parsed = naming::parse(name);
        if layout::is_credits(name) || layout::is_half(name) {
            return None;
        }
        if self.is_pack(title) && !self.is_titled(&parsed.title) {
            return None;
        }
        // The title has already named the episode of a single release, and may
        // do so under a name the file does not carry.
        let release = Release::parse(title, self.kind);
        if !release.batch
            && !self.is_pack(title)
            && let Match::One(item) = self.judge(title)
        {
            return Some(item);
        }
        let Some(episode) = placed.or(parsed.episode) else {
            let film = self.season.is_none() && parsed.season.is_none();
            return film.then_some(Item::Film);
        };
        let stated = parsed.season.or_else(|| {
            folders
                .iter()
                .find_map(|folder| match naming::classify_folder(folder) {
                    naming::FolderRole::Season(season) => Some(season),
                    naming::FolderRole::Title(parsed) => parsed.season,
                    naming::FolderRole::Container => None,
                })
        });
        let stated = stated.or_else(|| release.aliases.iter().find_map(|alias| alias.season));
        let season = self.season.unwrap_or(1);
        match stated {
            Some(own) if own == season => {
                // `Season 03/Show - 60`: right season, counted straight through.
                let number = match self.offset {
                    Some(offset) if parsed.season.is_none() && episode > offset => episode - offset,
                    _ => self.numbers.settle(episode)?,
                };
                Some(Item::Episode { season, number })
            }
            Some(_) => None,
            None => Some(Item::Episode {
                season,
                number: self.absolute(episode)?,
            }),
        }
    }

    fn book(&self, name: &str, title: &str) -> Option<Item> {
        if !chapters::is_book_file(name) {
            return None;
        }
        let named = self.is_titled(&chapters::series_name(name));
        // In a release of one series, a bare `c012.cbz` can only be that one.
        let unnamed = fold(&chapters::series_name(name)).is_empty()
            || chapters::series_name(name).starts_with(['c', 'v'])
                && chapters::series_name(name).len() <= 5;
        if !named && (self.is_pack(title) || !unnamed) {
            return None;
        }
        if Release::parse(name, Kind::Manga).unreadable {
            return None;
        }
        layout::reads_as(Kind::Manga, None, name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anime() -> Rule {
        Rule {
            titles: vec!["The Paper Lantern".into(), "Kami no Akari".into()],
            group: Some("Half-Moon".into()),
            height: Some(1080),
            season: Some(3),
            ..Rule::default()
        }
    }

    fn manga() -> Rule {
        Rule {
            kind: Kind::Manga,
            titles: vec!["Glass Harbor".into()],
            group: Some("Oak".into()),
            packs: vec!["Weekly Manga Post!".into()],
            ..Rule::default()
        }
    }

    fn episode(season: u32, number: u32) -> Item {
        Item::Episode { season, number }
    }

    const TWELVE: &str = "[Half-Moon] The Paper Lantern - S03E12 [WEB 1080p HEVC AAC] | \
                          Kami no Akari - 60 | The Paper Lantern Season 3 - 12";

    #[test]
    fn a_translated_name_in_brackets_is_a_name_too() {
        let title = "[Oak] Minato no Akari (Glass Harbor) - S01E11 [1080p][HEVC x265 10bit][Multi-Subs] (Weekly)";
        // The folder goes by one name and the files in it by the other.
        for names in [
            vec!["Minato no Akari", "Glass Harbor"],
            vec!["Minato no Akari"],
        ] {
            let rule = Rule {
                titles: names.into_iter().map(String::from).collect(),
                group: Some("Oak".into()),
                season: Some(1),
                from: Some(11),
                ..Rule::default()
            };
            assert_eq!(rule.judge(title), Match::One(episode(1, 11)));
            assert!(matches!(
                rule.judge(&title.replace("E11", "E10")),
                Match::No(_)
            ));
            let file = "[Oak] Glass Harbor - S01E11.mkv";
            assert_eq!(rule.identify(file, title), Some(episode(1, 11)));
        }
    }

    #[test]
    fn the_season_wins_over_the_running_count() {
        assert_eq!(anime().judge(TWELVE), Match::One(episode(3, 12)));
    }

    #[test]
    fn only_the_chosen_group_quality_and_season_are_taken() {
        let no = [
            (
                "[Willow] The Paper Lantern S03E10 1080p WEBRip",
                "another group",
            ),
            (
                "[Half-Moon] The Paper Lantern - S03E12 [720p]",
                "another resolution",
            ),
            (
                "[Half-Moon] The Paper Lantern - S02E12 [1080p]",
                "another season",
            ),
            (
                "[Half-Moon] Glass Harbor - S03E12 [1080p]",
                "another series",
            ),
            (
                "[Half-Moon] Kami no Akari - 12 [1080p]",
                "no season stated, and no offset set",
            ),
        ];
        for (title, why) in no {
            assert_eq!(anime().judge(title), Match::No(why), "{title}");
        }
    }

    #[test]
    fn words_can_be_required_and_excluded() {
        let mut rule = anime();
        rule.required = vec!["hevc".into()];
        assert_eq!(rule.judge(TWELVE), Match::One(episode(3, 12)));
        rule.excluded = vec!["web".into()];
        assert_eq!(rule.judge(TWELVE), Match::No("an excluded word"));
        rule.excluded = vec![String::new()];
        rule.required = vec!["dual audio".into()];
        assert_eq!(rule.judge(TWELVE), Match::No("a required word is missing"));
    }

    #[test]
    fn an_offset_turns_a_running_count_into_the_season() {
        let mut rule = anime();
        rule.offset = Some(48);
        let title = "[Half-Moon] Kami no Akari - 60 [1080p]";
        assert_eq!(rule.judge(title), Match::One(episode(3, 12)));
        assert_eq!(
            rule.judge("[Half-Moon] Kami no Akari - 48 [1080p]"),
            Match::No("no season stated, and no offset set")
        );
        assert_eq!(
            rule.identify("Kami no Akari - 60.mkv", title),
            Some(episode(3, 12))
        );
    }

    #[test]
    fn episodes_before_the_first_wanted_one_are_left() {
        let mut rule = anime();
        rule.from = Some(13);
        assert_eq!(rule.judge(TWELVE), Match::No("before the first one wanted"));
    }

    #[test]
    fn a_batch_is_read_file_by_file() {
        let title = "[Half-Moon] The Paper Lantern (Season 3) [1080p] [Batch]";
        let rule = anime();
        assert_eq!(rule.judge(title), Match::Look);
        let table = [
            ("Batch/The Paper Lantern - S03E01.mkv", Some(episode(3, 1))),
            (
                "Batch/Season 03/The Paper Lantern - 02.mkv",
                Some(episode(3, 2)),
            ),
            ("Batch/The Paper Lantern - 03.mkv", Some(episode(3, 3))),
            ("Batch/Extras/The Paper Lantern - 04.mkv", None),
            ("Batch/The Paper Lantern - NCOP1.mkv", None),
            ("Batch/The Paper Lantern - S02E01.mkv", None),
            ("Batch/readme.txt", None),
        ];
        for (path, item) in table {
            assert_eq!(rule.identify(path, title), item, "{path}");
        }
    }

    #[test]
    fn a_growing_batch_and_a_weekly_pack_give_their_chapters() {
        let rule = manga();
        let batch = "Glass Harbor 001-016 (2026) (Digital) (Oak)";
        let pack = "Weekly Manga Post! Chapter Updates - Weeks 49-50 2026 (Digital) (Oak)";
        assert_eq!(rule.judge(batch), Match::Look);
        assert_eq!(rule.judge(pack), Match::Look);
        let file = "Glass Harbor/Glass Harbor 016 (2026) (Digital) (Oak).cbz";
        for title in [batch, pack] {
            assert_eq!(rule.identify(file, title), Some(Item::Chapter("16".into())));
        }
        let other = "Glass Harbor: Side Story/Glass Harbor: Side Story 003 (2026) (Oak).cbz";
        assert_eq!(rule.identify(other, pack), None);
        assert_eq!(rule.identify(other, batch), None);
        assert_eq!(
            rule.judge("Weekly K Manga Chapter Updates - Week 51 2026 (Digital) (The K-Team)"),
            Match::No("another series")
        );
    }

    #[test]
    fn a_volume_is_told_from_a_chapter() {
        let title = "Glass Harbor v02 (2026) (Digital) (Oak)";
        assert_eq!(
            manga().identify("Glass Harbor v02 (2026) (Digital) (Oak).cbz", title),
            Some(Item::Volume(2))
        );
    }

    #[test]
    fn pages_the_reader_cannot_open_are_refused() {
        assert_eq!(
            manga().judge("Glass Harbor 001-016 (2026) (Digital) (Oak-JXL) [JPEG-XL]"),
            Match::No("pages in a format the reader cannot open")
        );
    }

    #[test]
    fn a_rule_from_an_older_version_still_loads() {
        let rule: Rule = serde_json::from_str(r#"{"titles":["Glass Harbor"]}"#).unwrap();
        assert!(rule.corrections);
        assert_eq!(rule.volumes, VolumePolicy::Ask);
    }

    #[test]
    fn what_was_missing_is_taken_and_nothing_else_before_the_first() {
        let rule = Rule {
            from: Some(13),
            also: BTreeSet::from([4]),
            ..anime()
        };
        let judge = |number| rule.judge(&format!("[Half-Moon] Kami no Akari - S03E{number:02}"));
        assert_eq!(judge(4), Match::One(episode(3, 4)));
        assert_eq!(judge(13), Match::One(episode(3, 13)));
        assert!(matches!(judge(5), Match::No(_)));
        let within = |number| {
            let name = format!("[Half-Moon] Kami no Akari - S03E{number:02}.mkv");
            rule.identify(&name, "[Half-Moon] Kami no Akari - S03 [Batch]")
        };
        assert_eq!(within(4), Some(episode(3, 4)));
        assert_eq!(within(5), None);

        let manga = Rule {
            from: Some(20),
            ..manga()
        };
        let title = |number| format!("Glass Harbor {number:03} (2026) (Digital) (Oak)");
        assert!(matches!(manga.judge(&title(19)), Match::No(_)));
        assert_eq!(manga.judge(&title(20)), Match::Look);
    }
}
