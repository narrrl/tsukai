//! Where a file goes in the library, and what it is called there.

use std::sync::LazyLock;

use regex::Regex;

use crate::follow::Rule;
use crate::release::{Item, Kind, fold};
use crate::{chapters, naming};

/// Drive refuses longer names.
const MAX_NAME: usize = 255;

/// The place of a file below its series folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub shelf: Shelf,
    pub name: String,
}

/// Which folder of a series.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shelf {
    /// The series folder itself.
    Series,
    /// `Season 03`.
    Season(u32),
    /// What is not part of the run, which Proton Stream lists apart.
    Extras,
    /// The folders a file of anything else lies in, as `Harbor/disc 1`.
    Within(String),
}

pub const EXTRAS: &str = "Extras";

/// What a video beside the run is, going by its file name.
pub fn extra(name: &str) -> Option<Item> {
    let name = clean_name(name).filter(|name| naming::is_video_file(name))?;
    let (stem, _) = name.rsplit_once('.')?;
    Some(Item::Extra(stem.to_owned()))
}

/// `Harbor - 07.5`, or `S01E07.5`: between two episodes, mostly a recap. It is
/// neither of them, and no film. A show whose own name has such a number, as
/// `2.5 Lanterns`, does not write it behind a dash.
pub fn is_half(name: &str) -> bool {
    static HALF: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:[ _.]-[ _.]*|[ _.\-\[](?:s\d{1,2})?e(?:p|pisode)?[ _.]?)\d{1,4}\.5(?:v\d)?(?:[ _\[(-]|\.(?:\D|\d\d)|$)")
            .unwrap()
    });
    HALF.is_match(name)
}

/// `Harbor Movie 2 High Tide - 02`: one film, with its place among the films of
/// the show said twice, or numbered as if it had episodes.
pub fn is_counted_film(name: &str) -> bool {
    static PLACE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)[^a-z0-9](?:movie|film|gekij[oō]u?-?ban)[ ._-]*(\d{1,2})[ ._-]+\p{L}")
            .unwrap()
    });
    let parsed = naming::parse(name);
    let place = PLACE.captures(&parsed.title);
    let place: Option<u32> = place.and_then(|found| found[1].parse().ok());
    parsed.season.is_none()
        && place.is_some()
        && (parsed.episode == place || parsed.episode == Some(1))
}

/// Whether a folder of the library holds extras, however it is called.
pub fn is_extras(folder: &str) -> bool {
    matches!(
        naming::classify_folder(folder),
        naming::FolderRole::Container
    )
}

/// The folder a new season is made under.
pub fn season_folder(season: u32) -> String {
    format!("Season {season:02}")
}

/// The season a folder of the library stands for, however it is written.
pub fn season_of(folder: &str) -> Option<u32> {
    match naming::classify_folder(folder) {
        naming::FolderRole::Season(season) => Some(season),
        _ => None,
    }
}

/// A name from a torrent made safe: one path component, no control characters.
///
/// `None` when nothing usable is left.
pub fn clean_name(name: &str) -> Option<String> {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .filter(|c| !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect();
    let name = name.trim().trim_start_matches('.').trim();
    if name.is_empty() {
        return None;
    }
    if name.chars().count() <= MAX_NAME {
        return Some(name.to_owned());
    }
    // Keep the extension; it decides whether the file can be opened.
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let room = MAX_NAME.saturating_sub(ext.chars().count() + 1);
    let stem: String = stem.chars().take(room).collect();
    Some(format!("{}.{ext}", stem.trim_end()))
}

/// Decide where a release file goes.
///
/// The release's own name is kept as long as Proton Stream and Proton Read
/// would take it for the same episode or chapter there. When they would not,
/// such as episode 60 of a third season, it is named after what it is.
pub fn place(rule: &Rule, series: &str, item: &Item, release_name: &str) -> Option<Place> {
    // Settled when it was queued.
    if let Item::File(path) = item {
        let (shelf, name) = match path.rsplit_once('/') {
            Some((folders, name)) => (Shelf::Within(folders.to_owned()), name),
            None => (Shelf::Series, path.as_str()),
        };
        return Some(Place {
            shelf,
            name: clean_name(name)?,
        });
    }
    let original = clean_name(release_name)?;
    // Its name is all that says what it is.
    if let Item::Extra(_) = item {
        return Some(Place {
            shelf: Shelf::Extras,
            name: original,
        });
    }
    let season = match item {
        Item::Episode { season, .. } => rule.season.filter(|_| !rule.flat).map(|_| *season),
        _ => None,
    };
    let ext = original
        .rsplit_once('.')
        .map_or("", |(_, ext)| ext)
        .to_owned();
    let name = match &rule.rename {
        Some(template) => clean_name(&format!(
            "{}.{ext}",
            fill(template, series, item, rule.group.as_deref())
        ))?,
        None => original,
    };
    let shelf = season.map_or(Shelf::Series, Shelf::Season);
    // The reader would show `Volume 01` as a chapter.
    let misread = matches!(item, Item::Volume(_)) && chapters::chapter_number(&name).is_some();
    if !misread && reads_as(rule.kind, season, &name) == Some(item.clone()) {
        return Some(Place { shelf, name });
    }
    let group = rule
        .group
        .as_deref()
        .map(|group| match rule.kind {
            Kind::Anime | Kind::Other => format!(" [{group}]"),
            Kind::Manga => format!(" ({group})"),
        })
        .unwrap_or_default();
    let series = series.replace(['[', ']', '(', ')'], "");
    let name = match item {
        Item::Episode { season, number } => {
            format!("{series} - S{season:02}E{number:02}{group}.{ext}")
        }
        Item::Chapter(number) => format!("{series} - c{number:0>3}{group}.{ext}"),
        Item::Volume(number) => format!("{series} v{number:02}{group}.{ext}"),
        Item::Film | Item::Extra(_) | Item::File(_) => name,
    };
    Some(Place {
        shelf,
        name: clean_name(&name)?,
    })
}

fn fill(template: &str, series: &str, item: &Item, group: Option<&str>) -> String {
    let (season, number) = match item {
        Item::Episode { season, number } => (format!("{season:02}"), format!("{number:02}")),
        Item::Chapter(number) => (String::new(), format!("{number:0>3}")),
        Item::Volume(number) => (String::new(), format!("{number:02}")),
        Item::Film | Item::Extra(_) | Item::File(_) => (String::new(), String::new()),
    };
    template
        .replace("{series}", series)
        .replace("{season}", &season)
        .replace("{number}", &number)
        .replace("{group}", group.unwrap_or_default())
        .replace(['/', '\\'], "-")
        .trim()
        .to_owned()
}

/// What the apps take a library file for, from its season folder and its name.
pub fn reads_as(kind: Kind, folder_season: Option<u32>, name: &str) -> Option<Item> {
    match kind {
        Kind::Anime => {
            if !naming::is_video_file(name) {
                return None;
            }
            if is_credits(name) {
                return None;
            }
            if is_counted_film(name) {
                return Some(Item::Film);
            }
            let parsed = naming::parse(name);
            Some(match parsed.episode {
                Some(number) => Item::Episode {
                    season: parsed.season.or(folder_season).unwrap_or(1),
                    number,
                },
                None => Item::Film,
            })
        }
        Kind::Manga => {
            if !chapters::is_book_file(name) {
                return None;
            }
            let volume = || chapters::volume_number(name).map(Item::Volume);
            if chapters::is_volume(name) {
                return volume();
            }
            chapters::chapter_number(name)
                .map(Item::Chapter)
                .or_else(volume)
        }
        Kind::Other => Some(Item::File(name.to_owned())),
    }
}

/// `NCOP`, `NCED2`, wherever it stands in a name.
static CREDITLESS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[^a-z0-9])(?:nc[ ._-]?(?:op|ed)|creditless)\s?\d*[a-z]?(?:v\d)?(?:[^a-z0-9]|$)",
    )
    .unwrap()
});
/// `OP`, `ED 02`, `Ending 1a`, when that is all a name says at its end.
static CREDITS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:op|ed|opening|ending)\s?(\d{0,2})[a-z]?(?:v\d)?$").unwrap()
});

/// Whether a video is an opening or an ending on its own, rather than something
/// to watch. Episodes may play theirs from such a file; see [`crate::matroska`].
pub fn is_credits(name: &str) -> bool {
    if !naming::is_video_file(name) {
        return false;
    }
    let parsed = naming::parse(name);
    if parsed.is_credits() || CREDITLESS.is_match(name) {
        return true;
    }
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let mut deep = 0u32;
    let mut plain = String::new();
    for c in stem.chars() {
        match c {
            '[' | '(' => deep += 1,
            ']' | ')' => deep = deep.saturating_sub(1),
            '_' if deep == 0 => plain.push(' '),
            _ if deep == 0 => plain.push(c),
            _ => {}
        }
    }
    let last = plain.trim().trim_end_matches(['-', ' ']);
    let last = last.rsplit(" - ").next().unwrap_or(last).trim();
    CREDITS.captures(last).is_some_and(|found| {
        // `S01E12 - Ending` is an episode that is called so.
        parsed
            .episode
            .is_none_or(|number| found[1].parse() == Ok(number))
    })
}

/// Whether a file in a library is left over from an interrupted copy.
///
/// rsync writes `.name.mkv.51EoBz`; browsers and torrent clients write `.part`
/// and the like.
pub fn is_leftover(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if [".part", ".crdownload", ".!qb", ".tmp", ".aria2"]
        .iter()
        .any(|end| lower.ends_with(end))
    {
        return true;
    }
    let Some((stem, tail)) = name.strip_prefix('.').and_then(|n| n.rsplit_once('.')) else {
        return false;
    };
    tail.len() == 6
        && tail.chars().all(|c| c.is_ascii_alphanumeric())
        && (naming::is_video_file(stem) || chapters::is_book_file(stem))
}

/// Whether two names are the same series, for finding its folder.
pub fn same_series(a: &str, b: &str) -> bool {
    !fold(a).is_empty() && fold(a) == fold(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(season: u32, number: u32) -> Item {
        Item::Episode { season, number }
    }

    #[test]
    fn a_half_episode_is_told_from_a_name_with_a_number() {
        for name in [
            "[Oak] Harbor - 07.5 [1080p].mkv",
            "[Oak] Harbor 2nd Season - 10.5v2 (1080p).mkv",
            "Harbor_-_07.5_(1080p).mkv",
            "Harbor.S01E07.5.1080p.mkv",
            "Harbor.Episode.10.5.Recap.mkv",
        ] {
            assert!(is_half(name), "{name}");
        }
        for name in [
            "[Oak] 2.5 Lanterns - 07 [1080p].mkv",
            "[Oak] Harbor - 07 [1080p].mkv",
            "[Oak] Harbor - 07 [AAC 2.0].mkv",
            "Harbor.S01E07.5.1.AAC.mkv",
            "Harbor 3.5.mkv",
        ] {
            assert!(!is_half(name), "{name}");
        }
    }

    #[test]
    fn every_filed_name_reads_back_as_what_it_is() {
        let anime = |season| Rule {
            season,
            group: Some("Rowan".into()),
            ..Rule::default()
        };
        let manga = Rule {
            kind: Kind::Manga,
            group: Some("Oak".into()),
            ..Rule::default()
        };
        let table = [
            (
                anime(Some(3)),
                episode(3, 12),
                "[Rowan] Show - S03E12.mkv",
                "[Rowan] Show - S03E12.mkv",
            ),
            (
                anime(Some(3)),
                episode(3, 12),
                "[Rowan] Show - 12.mkv",
                "[Rowan] Show - 12.mkv",
            ),
            (
                anime(Some(3)),
                episode(3, 12),
                "[Rowan] Show - 60.mkv",
                "Harbor - S03E12 [Rowan].mkv",
            ),
            (
                anime(None),
                episode(1, 60),
                "[Rowan] Show - 60.mkv",
                "[Rowan] Show - 60.mkv",
            ),
            (
                anime(None),
                Item::Film,
                "[Rowan] Harbor (2025).mkv",
                "[Rowan] Harbor (2025).mkv",
            ),
            (
                manga.clone(),
                Item::Chapter("16".into()),
                "Harbor 016 (2026) (Oak).cbz",
                "Harbor 016 (2026) (Oak).cbz",
            ),
            (
                manga.clone(),
                Item::Chapter("16".into()),
                "sixteen.cbz",
                "Harbor - c016 (Oak).cbz",
            ),
            (
                manga,
                Item::Volume(2),
                "Harbor v02 (Oak).cbz",
                "Harbor v02 (Oak).cbz",
            ),
        ];
        for (rule, item, release, filed) in table {
            let place = place(&rule, "Harbor", &item, release).unwrap();
            assert_eq!(place.name, filed);
            assert_eq!(
                match place.shelf {
                    Shelf::Extras => extra(&place.name),
                    Shelf::Season(season) => reads_as(rule.kind, Some(season), &place.name),
                    Shelf::Series | Shelf::Within(_) => reads_as(rule.kind, None, &place.name),
                },
                Some(item),
                "{filed}"
            );
        }
    }

    #[test]
    fn a_template_is_used_only_when_it_still_says_what_the_file_is() {
        let mut rule = Rule {
            season: Some(2),
            group: Some("Rowan".into()),
            rename: Some("S{season}E{number}".into()),
            ..Rule::default()
        };
        let named = |rule: &Rule| {
            place(rule, "Harbor", &episode(2, 5), "x - 05.mkv")
                .unwrap()
                .name
        };
        assert_eq!(named(&rule), "S02E05.mkv");
        rule.rename = Some("{series}".into());
        assert_eq!(named(&rule), "Harbor - S02E05 [Rowan].mkv");
    }

    #[test]
    fn a_name_cannot_leave_its_folder_or_hide() {
        assert_eq!(clean_name("../../etc/passwd").as_deref(), Some("passwd"));
        assert_eq!(
            clean_name("a\\b\u{202e}\u{7}.mkv").as_deref(),
            Some("b.mkv")
        );
        assert_eq!(clean_name("..hidden.mkv").as_deref(), Some("hidden.mkv"));
        assert_eq!(clean_name("..").as_deref(), None);
        let long = clean_name(&format!("{}.mkv", "ü".repeat(400))).unwrap();
        assert_eq!(long.chars().count(), MAX_NAME);
        assert!(long.ends_with(".mkv"));
    }

    #[test]
    fn openings_and_endings_are_known_by_their_names() {
        for name in [
            "OP.mkv",
            "ED 02.mkv",
            "Harbor - OP2.mkv",
            "(Hi10)_Harbor_-_ED3_(DVD_480p)_(Oak)_(173C8572).mkv",
            "[Oak] Harbor - Ending 01.mkv",
            "[Oak] Harbor - NCOP1a [1080p].mkv",
            "[Oak]Harbor_-_NCED_(BD).mkv",
        ] {
            assert!(is_credits(name), "{name}");
            assert_eq!(reads_as(Kind::Anime, None, name), None, "{name}");
        }
        for name in [
            "Harbor - 01.mkv",
            "Harbor - S01E12 - Ending.mkv",
            "Harbor The Ending.mkv",
            "Edgewater - 02.mkv",
            "Harbor - OVA.mkv",
            "OP.ass",
        ] {
            assert!(!is_credits(name), "{name}");
        }
    }

    #[test]
    fn leftovers_of_a_copy_are_recognised() {
        assert!(is_leftover(".[Rowan] Show (Name).mkv.51EoBz"));
        assert!(is_leftover("Show - 01.mkv.part"));
        assert!(!is_leftover("[Rowan] Show - 01.mkv"));
        assert!(!is_leftover(".directory"));
    }

    #[test]
    fn season_folders_are_found_however_they_are_written() {
        for name in ["Season 03", "Season 3", "S03", "3rd Season"] {
            assert_eq!(season_of(name), Some(3), "{name}");
        }
        assert_eq!(season_of("Extras"), None);
        assert_eq!(season_of(&season_folder(3)), Some(3));
    }

    #[test]
    fn a_volume_written_out_is_no_chapter() {
        let read = |name: &str| reads_as(Kind::Manga, None, name);
        for name in ["Harbor - Volume 01.cbz", "Harbor Vol. 1 (2026) (Oak).cbz"] {
            assert_eq!(read(name), Some(Item::Volume(1)), "{name}");
        }
        assert_eq!(
            read("Harbor Volume 01 Chapter 3.cbz"),
            Some(Item::Chapter("3".into()))
        );
        assert_eq!(read("Harbor v01 012.cbz"), Some(Item::Chapter("12".into())));
        // Filed under a name the reader takes for the same.
        let rule = Rule {
            kind: Kind::Manga,
            ..Rule::default()
        };
        let place = place(&rule, "Harbor", &Item::Volume(1), "Harbor - Volume 01.cbz").unwrap();
        assert_eq!(place.name, "Harbor v01.cbz");
        assert_eq!(chapters::chapter_number(&place.name), None);
    }
}
