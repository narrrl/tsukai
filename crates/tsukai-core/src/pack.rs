//! What is in a release, file by file.
//!
//! A release of a whole show often holds each season under a name of its own,
//! `Harbor` and `Harbor Blaze`, and numbers each from one. The library keeps
//! them as seasons of one series, so every name has to be given its season.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use crate::layout;
use crate::naming::{self, FolderRole};
use crate::numbers::Numbers;
use crate::plan::TorrentFile;
use crate::positions::{self, Placed};
use crate::release::{Item, Kind, Release, fold};

/// A season as a metadata provider files it: an entry with its own name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Season {
    pub number: u32,
    /// Episodes of the same season in entries before this one. The second half
    /// of a season is often an entry of its own that starts at one again.
    pub before: u32,
    pub count: Option<u32>,
    /// The two it is best known by first.
    pub titles: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Sort {
    Season,
    Film,
    Extras,
    Books,
    /// The files of anything else.
    Files,
}

/// Files that belong together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Part {
    /// What its files call it. Empty when they only carry numbers.
    pub name: String,
    pub sort: Sort,
    /// `None` when nobody can tell which season this is.
    pub season: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub index: usize,
    /// Its place in [`Pack::parts`].
    pub part: usize,
    /// The episode's number, which waits for a season when `item` is `None`.
    pub number: Option<u32>,
    pub item: Option<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Pack {
    pub parts: Vec<Part>,
    pub entries: Vec<Entry>,
}

/// A name that ends by saying it is not part of the run: `Harbor - OVA 2`.
static ASIDE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^a-z0-9])(?:ova|oav|oad|sp|specials?)\s?\d{0,2}$").unwrap()
});

/// One of the films of a show, which are counted: `Harbor Movie 2 - The Pier`.
static COUNTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)[^a-z0-9](?:movie|film|gekij[oō]u?-?ban)$").unwrap());

/// A file that calls itself a film: `Harbor Movie Night Train`.
static FILM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[^a-z0-9](?:movie|film|gekij[oō]u?-?ban)(?:[^a-z0-9]|$)").unwrap()
});

/// What a disc holds beside its film: `Harbor the Movie (BD Menu)`.
static BONUS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^a-z0-9])(?:menus?|trailers?|teasers?|previews?|pv|cm|interviews?|making[ ._-]of)\s?\d{0,2}(?:[^a-z0-9]|$)")
        .unwrap()
});

/// Whether a video calls itself a menu, a trailer or the like, unless that is
/// what one of `titles` is called.
pub fn is_bonus(name: &str, titles: &[String]) -> bool {
    BONUS.is_match(name) && !titles.iter().any(|title| BONUS.is_match(title))
}

fn is_any(name: &str, titles: &[String]) -> bool {
    titles.iter().any(|title| layout::same_series(title, name))
}

/// Whether a name is one of `titles` with more words after it, which is how
/// sequels are called.
pub fn is_sequel(name: &str, titles: &[String]) -> bool {
    let words = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let name = words(name);
    !titles.iter().any(|title| words(title) == name)
        && titles.iter().any(|title| {
            let title = words(title);
            !title.is_empty() && name.starts_with(&title)
        })
}

/// The words of a name, with a season or part of one written one way only:
/// `Harbor Second Season Part II` is `harbor`, `s2`, `p2`.
fn spelled(name: &str) -> Vec<String> {
    let words: Vec<String> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    let mark = |word: &str| match word {
        "season" => Some('s'),
        "part" | "cour" => Some('p'),
        _ => None,
    };
    let counted = |word: &str| match word {
        "one" | "i" => Some(1),
        "two" | "ii" => Some(2),
        "three" | "iii" => Some(3),
        "four" | "iv" => Some(4),
        _ => word.parse::<u32>().ok().filter(|number| *number < 100),
    };
    let ordinal = |word: &str| match word {
        "first" => Some(1),
        "second" => Some(2),
        "third" => Some(3),
        "fourth" => Some(4),
        "fifth" => Some(5),
        "sixth" => Some(6),
        _ => ["st", "nd", "rd", "th"]
            .iter()
            .find_map(|end| word.strip_suffix(end)?.parse::<u32>().ok()),
    };
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(word) = words.get(at) {
        let next = words.get(at + 1).map_or("", String::as_str);
        let found = match (mark(word), mark(next)) {
            (Some(mark), _) => counted(next).map(|number| (mark, number)),
            (None, Some(mark)) => ordinal(word).map(|number| (mark, number)),
            _ => None,
        };
        match found {
            Some((mark, number)) => {
                out.push(format!("{mark}{number}"));
                at += 2;
            }
            None => {
                out.push(word.clone());
                at += 1;
            }
        }
    }
    out
}

/// Whether two names differ only in how they write which season or part they
/// are. One may leave out what its number counts: `Harbor 2`.
fn is_spelled_alike(a: &str, b: &str) -> bool {
    let (a, b) = (spelled(a), spelled(b));
    let (Some((last, a)), Some((other, b))) = (a.split_last(), b.split_last()) else {
        return false;
    };
    let bare = |long: &str, short: &str| {
        short.parse::<u32>().is_ok() && long.strip_prefix(['s', 'p']) == Some(short)
    };
    !a.is_empty() && a == b && (last == other || bare(last, other) || bare(other, last))
}

/// The season that goes by a name.
pub fn season_named<'a>(name: &str, seasons: &'a [Season]) -> Option<&'a Season> {
    // Further names are looser, and one of them may be another season's own.
    let known = |season: &&Season, many: usize| {
        let titles = &season.titles[..season.titles.len().min(many)];
        is_any(name, titles)
    };
    seasons
        .iter()
        .find(|season| known(season, 2))
        .or_else(|| seasons.iter().find(|season| known(season, usize::MAX)))
        // `Harbor: Night Train (TV)` is only told from its film that way.
        .or_else(|| {
            seasons.iter().find(|season| {
                let mut plain = season
                    .titles
                    .iter()
                    .filter_map(|title| title.strip_suffix("(TV)"));
                plain.any(|title| layout::same_series(title, name))
            })
        })
        .or_else(|| {
            let mut alike = seasons.iter().filter(|season| {
                let mut titles = season.titles.iter();
                titles.any(|title| is_spelled_alike(title, name))
            });
            let found = alike.next()?;
            alike.next().is_none().then_some(found)
        })
}

/// A video on its way to a part.
struct Video {
    index: usize,
    name: String,
    title: String,
    stated: Option<u32>,
    episode: Option<u32>,
    aside: bool,
}

/// Sort the files of a release titled `title`. `own` are the names of the
/// series they are for, and `seasons` what is known of its seasons.
pub fn read(
    kind: Kind,
    files: &[TorrentFile],
    title: &str,
    own: &[String],
    seasons: &[Season],
) -> Pack {
    match kind {
        Kind::Anime => videos(files, title, own, seasons),
        Kind::Manga => books(files),
        // Where its files go depends on the torrent, which `bundle` knows.
        Kind::Other => Pack::default(),
    }
}

fn books(files: &[TorrentFile]) -> Pack {
    let entries: Vec<Entry> = files
        .iter()
        .filter_map(|file| {
            Some(Entry {
                index: file.index,
                part: 0,
                number: None,
                item: Some(layout::reads_as(Kind::Manga, None, file.name())?),
            })
        })
        .collect();
    let parts = (!entries.is_empty()).then(|| Part {
        name: String::new(),
        sort: Sort::Books,
        season: None,
    });
    Pack {
        parts: parts.into_iter().collect(),
        entries,
    }
}

fn video(
    file: &TorrentFile,
    title: &str,
    own: &[String],
    placed: Option<&Placed>,
) -> Option<Video> {
    let name = file.name();
    let mut parsed = naming::parse(name);
    if let Some(placed) = placed {
        parsed.episode = Some(placed.number);
        parsed.title.clone_from(&placed.title);
    }
    if !naming::is_video_file(name) || layout::is_credits(name) {
        return None;
    }
    let folders: Vec<FolderRole> = file
        .path
        .split('/')
        .rev()
        .skip(1)
        .map(naming::classify_folder)
        .collect();
    let stated = parsed.season.or_else(|| {
        folders.iter().find_map(|folder| match folder {
            FolderRole::Season(season) => Some(*season),
            FolderRole::Title(parsed) => parsed.season,
            FolderRole::Container => None,
        })
    });
    // `01.mkv` goes by the name of its folder, or of the release.
    let called = Some(parsed.title.clone())
        .filter(|title| !title.is_empty())
        .or_else(|| {
            folders.iter().find_map(|folder| match folder {
                FolderRole::Title(parsed) => Some(parsed.title.clone()),
                _ => None,
            })
        })
        .or_else(|| {
            let release = Release::parse(title, Kind::Anime);
            Some(release.aliases.into_iter().next()?.title)
        })
        .unwrap_or_default();
    let mut called = called.trim().to_owned();
    if layout::is_counted_film(name) {
        parsed.episode = None;
    }
    if let Some(number) = parsed.episode
        && stated.is_none()
        && COUNTED.is_match(&called)
        && !is_any(&called, own)
    {
        called = format!("{called} {number}");
        parsed.episode = None;
    }
    let aside = folders
        .iter()
        .any(|folder| matches!(folder, FolderRole::Container))
        || (ASIDE.is_match(&called) && !is_any(&called, own))
        || layout::is_half(name)
        || (parsed.episode.is_none() && is_bonus(name, own));
    Some(Video {
        index: file.index,
        name: name.to_owned(),
        title: called,
        stated,
        episode: parsed.episode,
        aside,
    })
}

fn videos(files: &[TorrentFile], title: &str, own: &[String], seasons: &[Season]) -> Pack {
    let placed = positions::read(files);
    let mut videos: Vec<Video> = files
        .iter()
        .filter_map(|file| video(file, title, own, placed.get(&file.index)))
        .collect();

    // Files that state no season may do so in the title they share.
    let stated: BTreeSet<Option<u32>> = videos.iter().map(|video| video.stated).collect();
    if stated.len() == 1 && stated.contains(&None) && names(&videos).len() <= 1 {
        let release = Release::parse(title, Kind::Anime);
        let said = release.aliases.iter().find_map(|alias| alias.season);
        for video in &mut videos {
            video.stated = said;
        }
        // A single file may leave even its number to the title.
        if let ([video], false) = (&mut videos[..], release.batch)
            && let Some(alias) = release.aliases.iter().find(|alias| alias.episode.is_some())
            && !video.aside
        {
            (video.stated, video.episode) = (alias.season, alias.episode);
            if !alias.title.trim().is_empty() {
                alias.title.trim().clone_into(&mut video.title);
            }
        }
    }

    count_from_one(&mut videos, seasons);

    let named = names(&videos);
    let alone = named.len() <= 1 && videos.iter().all(|video| video.stated.is_none());
    let numbered = videos
        .iter()
        .any(|video| !video.aside && video.episode.is_some());
    let films: Vec<&str> = videos
        .iter()
        .filter(|video| !video.aside && video.episode.is_none())
        .map(|video| video.title.as_str())
        .collect();
    // Among several, the film is the one that is called like the series.
    let main = match films[..] {
        _ if numbered => None,
        [film] => Some(film.to_owned()),
        _ => {
            let mut called = films.iter().filter(|film| is_any(film, own));
            let first = called.next().map(|film| (*film).to_owned());
            first.filter(|_| called.next().is_none())
        }
    };

    let mut pack = Pack::default();
    for video in videos {
        let (part, number, item) = match (video.aside, video.episode) {
            (false, Some(number)) => {
                let (season, before) = match video.stated {
                    Some(season) => (Some(season), 0),
                    None => match season_named(&video.title, seasons) {
                        Some(known) => {
                            let within = known.count.is_none_or(|count| number <= count);
                            (Some(known.number), if within { known.before } else { 0 })
                        }
                        None => {
                            let first = video.title.is_empty()
                                || is_any(&video.title, own)
                                || (alone && !is_sequel(&video.title, own));
                            (first.then_some(1), 0)
                        }
                    },
                };
                let number = number + before;
                (
                    Part {
                        name: video.title,
                        sort: Sort::Season,
                        season,
                    },
                    Some(number),
                    season.map(|season| Item::Episode { season, number }),
                )
            }
            (false, None) if main.as_ref() == Some(&video.title) => (
                Part {
                    name: video.title,
                    sort: Sort::Film,
                    season: None,
                },
                None,
                Some(Item::Film),
            ),
            _ => {
                let Some(item) = layout::extra(&video.name) else {
                    continue;
                };
                // Each film is one to choose, though it is filed as an extra
                // where nothing is known of it.
                let film = !video.aside && FILM.is_match(&video.title);
                (
                    Part {
                        name: if film { video.title } else { String::new() },
                        sort: if film { Sort::Film } else { Sort::Extras },
                        season: None,
                    },
                    None,
                    Some(item),
                )
            }
        };
        let same = |own: &Part| {
            own.sort == part.sort
                && own.season == part.season
                && (part.season.is_some() || fold(&own.name) == fold(&part.name))
        };
        let at = match pack.parts.iter().position(same) {
            Some(at) => at,
            None => {
                pack.parts.push(part);
                pack.parts.len() - 1
            }
        };
        pack.entries.push(Entry {
            index: video.index,
            part: at,
            number,
            item,
        });
    }
    sorted(pack)
}

/// A seventh season whose files run from 139 to 159 was counted on from the
/// six before. That shows once it is known how many episodes each has.
fn count_from_one(videos: &mut [Video], seasons: &[Season]) {
    let stated: BTreeSet<u32> = videos.iter().filter_map(|video| video.stated).collect();
    for season in stated {
        let run = |video: &&mut Video| !video.aside && video.stated == Some(season);
        let mut numbers = Numbers::default();
        numbers.learn(season, seasons);
        if numbers.count.is_none() {
            continue;
        }
        let found = videos.iter_mut().filter(run);
        numbers.out = found.filter_map(|video| video.episode).collect();
        for video in videos.iter_mut().filter(run) {
            // A number that fits nowhere is shown to a person as it is.
            video.episode = video.episode.map(|own| numbers.settle(own).unwrap_or(own));
        }
    }
}

/// The names of numbered files that state no season.
fn names(videos: &[Video]) -> BTreeSet<String> {
    videos
        .iter()
        .filter(|video| !video.aside && video.episode.is_some() && video.stated.is_none())
        .map(|video| fold(&video.title))
        .collect()
}

/// Seasons in order, the unknown ones after them, extras last.
fn sorted(pack: Pack) -> Pack {
    let mut order: Vec<usize> = (0..pack.parts.len()).collect();
    order.sort_by_key(|at| {
        let part = &pack.parts[*at];
        (
            part.sort == Sort::Extras,
            part.season.is_none(),
            part.season,
        )
    });
    let mut entries = pack.entries;
    for entry in &mut entries {
        entry.part = order.iter().position(|at| *at == entry.part).unwrap_or(0);
    }
    entries.sort_by(|a, b| (a.part, a.number, &a.item).cmp(&(b.part, b.number, &b.item)));
    let mut parts: Vec<Option<Part>> = pack.parts.into_iter().map(Some).collect();
    Pack {
        parts: order.iter().filter_map(|at| parts[*at].take()).collect(),
        entries,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(paths: &[&str]) -> Vec<TorrentFile> {
        paths
            .iter()
            .enumerate()
            .map(|(index, path)| TorrentFile {
                index,
                path: (*path).into(),
                size: 1,
            })
            .collect()
    }

    fn season(number: u32, before: u32, titles: &[&str]) -> Season {
        Season {
            number,
            before,
            count: Some(12),
            titles: titles.iter().map(|title| (*title).into()).collect(),
        }
    }

    /// `S01E01` and so on by path, `?` for an episode of an unknown season.
    fn items(paths: &[&str], title: &str, seasons: &[Season]) -> Vec<String> {
        let own = ["Harbor".to_owned()];
        let pack = read(Kind::Anime, &files(paths), title, &own, seasons);
        let mut out = vec!["-".to_owned(); paths.len()];
        for entry in pack.entries {
            out[entry.index] = match entry.item {
                Some(item) => item.to_string(),
                None => format!("?{}", entry.number.unwrap()),
            };
        }
        out
    }

    const WHOLE: &[&str] = &[
        "Harbor/[Oak]Harbor_-_01_(BD1080p).mkv",
        "Harbor/Extras/[Oak]Harbor_-_NCOP_(BD1080p).mkv",
        "Harbor/Extras/[Oak]Harbor_-_OVA01_(BD1080p).mkv",
        "Harbor Dawn/[Oak]Harbor Dawn_-_01_(BD1080p).mkv",
        "Harbor Dawn/Extras/[Oak]Harbor Dawn_-_OVA_(BD1080p).mkv",
        "Harbor New/[Oak]Harbor New_-_01_(BD1080p).mkv",
    ];

    #[test]
    fn seasons_under_their_own_names_are_told_apart() {
        let title = "[Oak] Harbor (Complete Series+OVAs) [BD1080p]";
        let known = [
            season(1, 0, &["Harbor"]),
            season(2, 0, &["Harbor NEW"]),
            season(3, 0, &["Harbor DAWN"]),
        ];
        assert_eq!(
            items(WHOLE, title, &known),
            [
                "s01e01",
                "-",
                "x[Oak]Harbor_-_OVA01_(BD1080p)",
                "s03e01",
                "x[Oak]Harbor Dawn_-_OVA_(BD1080p)",
                "s02e01"
            ]
        );
        // Knowing nothing, it asks rather than calling everything season one.
        let unsure = items(WHOLE, title, &[]);
        assert_eq!(
            (&*unsure[0], &*unsure[3], &*unsure[5]),
            ("s01e01", "?1", "?1")
        );

        let own = ["Harbor".to_owned()];
        let pack = read(Kind::Anime, &files(WHOLE), title, &own, &known);
        let parts: Vec<_> = pack.parts.iter().map(|p| (&*p.name, p.season)).collect();
        assert_eq!(
            parts,
            [
                ("Harbor", Some(1)),
                ("Harbor New", Some(2)),
                ("Harbor Dawn", Some(3)),
                ("", None)
            ]
        );
    }

    #[test]
    fn a_season_is_told_from_the_film_of_the_same_name() {
        let known = [
            season(1, 0, &["Harbor"]),
            season(
                2,
                0,
                &["Harbor Night Train Arc", "Harbor: Yakou Ressha (TV)"],
            ),
        ];
        let paths = [
            "Harbor/[Oak]Harbor_-_01_(BD1080p).mkv",
            "Harbor Movie Yakou Ressha/[Oak]Harbor Movie Yakou Ressha_-_(BD1080p).mkv",
            "Harbor Yakou Ressha/[Oak]Harbor Yakou Ressha_-_01_(BD1080p).mkv",
        ];
        assert_eq!(
            items(&paths, "[Oak] Harbor (Season 1+2+Movie)", &known),
            [
                "s01e01",
                "x[Oak]Harbor Movie Yakou Ressha_-_(BD1080p)",
                "s02e01"
            ]
        );
    }

    #[test]
    fn a_season_comes_from_wherever_it_is_stated() {
        let table: &[(&str, &str, &str)] = &[
            ("Harbor - S02E03.mkv", "[Oak] Harbor", "s02e03"),
            ("Season 2/03.mkv", "[Oak] Harbor (S1-S2) [Batch]", "s02e03"),
            ("Harbor - 03.mkv", "[Oak] Harbor S02 [Batch]", "s02e03"),
            ("Harbor - 03.mkv", "[Oak] Harbor [Batch]", "s01e03"),
            ("Minato - 03.mkv", "[Oak] Minato [Batch]", "s01e03"),
            ("Harbor New - 03.mkv", "[Oak] Harbor New [Batch]", "?3"),
            ("03.mkv", "[Oak] Harbor New [Batch]", "?3"),
            ("video.mkv", "[Oak] Harbor - S02E03 [1080p]", "s02e03"),
            ("Harbor.mkv", "[Oak] Harbor [BD]", "film"),
            ("Harbor - OVA 2.mkv", "[Oak] Harbor OVA", "xHarbor - OVA 2"),
        ];
        for (path, title, item) in table {
            assert_eq!(items(&[path], title, &[]), [*item], "{path} in {title}");
        }
    }

    #[test]
    fn the_second_half_of_a_season_counts_on() {
        let known = [season(1, 0, &["Harbor"]), season(1, 12, &["Harbor Part 2"])];
        let title = "[Oak] Harbor [Batch]";
        let paths = [
            "Harbor - 12.mkv",
            "Harbor Part 2 - 01.mkv",
            "Harbor Part 2 - 13.mkv",
        ];
        assert_eq!(items(&paths, title, &known), ["s01e12", "s01e13", "s01e13"]);
    }

    #[test]
    fn a_season_is_known_however_its_number_is_written() {
        let known = [
            season(1, 0, &["Harbor"]),
            season(2, 0, &["Harbor 2nd Season"]),
            season(3, 0, &["Harbor High Tide"]),
            season(3, 12, &["HARBOUR High Tide Part 2", "Harbor High Tide 2"]),
        ];
        let paths = [
            "Harbor/[Oak]Harbor_-_01_(BD).mkv",
            "Harbor Second Season/[Oak]Harbor Second Season_-_01_(BD).mkv",
            "Harbor High Tide/[Oak]Harbor High Tide_-_01_(BD).mkv",
            "Harbor High Tide Part 2/[Oak]Harbor High Tide Part 2_-_01_(BD).mkv",
        ];
        assert_eq!(
            items(&paths, "[Oak] Harbor (Season 1-3) [BD]", &known),
            ["s01e01", "s02e01", "s03e01", "s03e13"]
        );
        // A second part is no second season, and two that fit are none.
        assert!(!is_spelled_alike("Harbor Part 2", "Harbor 2nd Season"));
        assert!(!is_spelled_alike("Harbor 2", "Harbor 3rd Season"));
        assert!(!is_spelled_alike("Harbor", "Harbor 2"));
        let both = [
            season(1, 12, &["Harbor Part 2"]),
            season(2, 0, &["Harbor Season 2"]),
        ];
        assert_eq!(season_named("Harbor 2", &both), None);
    }

    #[test]
    fn a_film_beside_a_series_is_an_extra() {
        let paths = ["Harbor - 01.mkv", "Harbor The Movie.mkv"];
        assert_eq!(
            items(&paths, "[Oak] Harbor [Batch]", &[]),
            ["s01e01", "xHarbor The Movie"]
        );
    }

    /// The number of a film is not that of an episode, and no season has it.
    #[test]
    fn counted_films_keep_their_names() {
        let paths = [
            "[Oak] Harbor - S01E01.mkv",
            "[Oak] Harbor Movie 1 - Low Tide [1080p].mkv",
            "[Oak] Harbor Movie 2 - High Tide [1080p].mkv",
        ];
        let own = "[Oak] Harbor (Season 1 + Movies) [1080p]";
        assert_eq!(
            items(&paths, own, &[]),
            [
                "s01e01",
                "x[Oak] Harbor Movie 1 - Low Tide [1080p]",
                "x[Oak] Harbor Movie 2 - High Tide [1080p]"
            ]
        );
        // Some give the place again where the episode would be.
        let paths = [
            "Harbor/[Oak]Harbor_-_01_(BD).mkv",
            "Harbor Movies/[Oak]Harbor Movie 1 Low Tide_-_01_(BD).mkv",
            "Harbor Movies/[Oak]Harbor Movie 2 High Tide_-_02_(BD).mkv",
        ];
        let harbor = ["Harbor".to_owned()];
        let pack = read(Kind::Anime, &files(&paths), own, &harbor, &[]);
        let parts: Vec<_> = pack.parts.iter().map(|p| (&*p.name, p.sort)).collect();
        assert_eq!(
            parts,
            [
                ("Harbor", Sort::Season),
                ("Harbor Movie 1 Low Tide", Sort::Film),
                ("Harbor Movie 2 High Tide", Sort::Film)
            ]
        );
        assert!(pack.entries.iter().all(|entry| entry.item.is_some()));
        // A show that is called so has episodes like any other.
        let own = ["Night Movie".to_owned()];
        let files = files(&["[Oak] Night Movie - 01.mkv", "[Oak] Night Movie - 02.mkv"]);
        let pack = read(Kind::Anime, &files, "[Oak] Night Movie", &own, &[]);
        assert!(pack.entries.iter().all(|entry| entry.number.is_some()));
    }

    /// The menu is called like the film, which made two films and so none.
    #[test]
    fn the_menu_of_a_disc_leaves_its_film_the_film() {
        let paths = [
            "[Oak-Raws] Harbor the Movie [BDRip 3840x1612 HEVC].mkv",
            "BD Menu/[Oak-Raws] Harbor the Movie (BD Menu) [BDRip 3840x2160 HEVC].mkv",
        ];
        assert_eq!(
            items(&paths, "[Oak-Raws] Harbor the Movie [BDRip]", &[]),
            [
                "film",
                "x[Oak-Raws] Harbor the Movie (BD Menu) [BDRip 3840x2160 HEVC]"
            ]
        );
        let called = ["The Menu of Harbor".to_owned()];
        assert!(!is_bonus("The Menu of Harbor (2020).mkv", &called));
        assert!(!is_bonus("Harbor Menuet.mkv", &[]));
    }

    #[test]
    fn a_later_season_counted_on_starts_at_one() {
        let names: Vec<String> = (26..=37)
            .map(|number| format!("Harbor Season 2/[Oak] Harbor - {number}.mkv"))
            .collect();
        let files: Vec<TorrentFile> = names
            .iter()
            .enumerate()
            .map(|(index, path)| TorrentFile {
                index,
                path: path.clone(),
                size: 1,
            })
            .collect();
        let known = |number, count| Season {
            number,
            before: 0,
            count: Some(count),
            titles: Vec::new(),
        };
        let numbers = |seasons: &[Season]| -> Vec<u32> {
            let own = ["Harbor".to_owned()];
            let pack = read(Kind::Anime, &files, "[Oak] Harbor (S01-S02)", &own, seasons);
            pack.entries.iter().filter_map(|e| e.number).collect()
        };
        assert_eq!(
            numbers(&[known(1, 25), known(2, 12)]),
            Vec::from_iter(1..=12)
        );
        // Nobody knows how long the first one was, so nothing is made up.
        assert_eq!(numbers(&[]), Vec::from_iter(26..=37));
    }
}
