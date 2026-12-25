//! What a release title says: who made it, what it is called, what is in it.

use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::edition::Edition;
use crate::{chapters, naming};

/// What a library holds, which decides how names are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Anime,
    Manga,
    /// Anything else. Its names say nothing Tsukai would go by.
    Other,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Anime => "anime",
            Self::Manga => "manga",
            Self::Other => "other",
        }
    }
}

/// One thing a series can have or be missing.
///
/// Written as `s03e12`, `c12.5`, `v3`, `film`, `xHarbor - OVA` or
/// `/Harbor/disc 1.iso`, in the database and in JSON.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Item {
    /// A name without a season counts as season 1.
    Episode {
        season: u32,
        number: u32,
    },
    /// Normalised without leading zeros. Text, because `12.5` and `12a` exist.
    Chapter(String),
    Volume(u32),
    Film,
    /// Something beside the run, such as an OVA: its file name without ending.
    Extra(String),
    /// A file of a library for anything else: its place below the folder.
    File(String),
}

impl Item {
    /// The number of a volume, when it is one.
    pub fn volume(&self) -> Option<u32> {
        match self {
            Self::Volume(number) => Some(*number),
            _ => None,
        }
    }

    /// The whole number of a chapter: 12 for `12.5`.
    pub fn chapter(&self) -> Option<u32> {
        match self {
            Self::Chapter(number) => number
                .split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok(),
            _ => None,
        }
    }
}

impl fmt::Display for Item {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Episode { season, number } => write!(f, "s{season:02}e{number:02}"),
            Self::Chapter(number) => write!(f, "c{number}"),
            Self::Volume(number) => write!(f, "v{number}"),
            Self::Film => f.write_str("film"),
            Self::Extra(name) => write!(f, "x{name}"),
            Self::File(path) => write!(f, "/{path}"),
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{0:?} is not an episode, chapter or volume")]
pub struct BadItem(String);

impl FromStr for Item {
    type Err = BadItem;
    fn from_str(text: &str) -> Result<Self, BadItem> {
        let bad = || BadItem(text.to_owned());
        if text == "film" {
            return Ok(Self::Film);
        }
        let mut chars = text.chars();
        let (head, rest) = (chars.next(), chars.as_str());
        match head {
            Some('s') => {
                let (season, number) = rest.split_once('e').ok_or_else(bad)?;
                Ok(Self::Episode {
                    season: season.parse().map_err(|_| bad())?,
                    number: number.parse().map_err(|_| bad())?,
                })
            }
            Some('c') if rest.starts_with(|c: char| c.is_ascii_digit()) => {
                Ok(Self::Chapter(rest.to_owned()))
            }
            Some('x') if !rest.is_empty() => Ok(Self::Extra(rest.to_owned())),
            Some('/') if !rest.is_empty() => Ok(Self::File(rest.to_owned())),
            Some('v') => Ok(Self::Volume(rest.parse().map_err(|_| bad())?)),
            _ => Err(bad()),
        }
    }
}

impl Serialize for Item {
    fn serialize<S: serde::Serializer>(&self, out: S) -> Result<S::Ok, S::Error> {
        out.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Item {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        String::deserialize(input)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

impl Ord for Item {
    fn cmp(&self, other: &Self) -> Ordering {
        let rank = |item: &Self| match item {
            // Below the rest, so the last item is never one of these.
            Self::Extra(_) => 0,
            Self::Episode { .. } => 1,
            Self::Volume(_) => 2,
            Self::Chapter(_) => 3,
            Self::Film => 4,
            Self::File(_) => 5,
        };
        match (self, other) {
            (
                Self::Episode { season, number },
                Self::Episode {
                    season: other_season,
                    number: other_number,
                },
            ) => (season, number).cmp(&(other_season, other_number)),
            (Self::Chapter(a), Self::Chapter(b)) => chapters::natural(a, b),
            (Self::Volume(a), Self::Volume(b)) => a.cmp(b),
            (Self::Extra(a), Self::Extra(b)) | (Self::File(a), Self::File(b)) => a.cmp(b),
            _ => rank(self).cmp(&rank(other)),
        }
    }
}

impl PartialOrd for Item {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// One of the names a title gives, with the numbering that came with it.
///
/// `[Group] Show - S03E12 | Other Name - 60` is one release under two names,
/// and each counts episodes its own way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alias {
    pub title: String,
    pub season: Option<u32>,
    pub episode: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub group: Option<String>,
    pub aliases: Vec<Alias>,
    /// Lines of picture, when stated.
    pub height: Option<u32>,
    /// 2 for `12v2`: the group's own correction of an earlier release.
    pub version: u32,
    /// Which of the group's versions this is. Nothing for manga.
    pub edition: Edition,
    /// More than one episode, chapter or volume, or a number nobody states.
    pub batch: bool,
    /// Pages in a format Proton Read does not open.
    pub unreadable: bool,
    /// Lower-case words, for required and excluded terms.
    words: String,
}

static LEADING_GROUP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\[([^\]]+)\]").unwrap());
static TRAILING_GROUP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\s-]-([A-Za-z0-9]{2,20})$").unwrap());
static PARENTHESES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[(\[]([^()\[\]]+)[)\]]").unwrap());
static VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^a-z0-9])(?:s\d{1,2})?(?:e|ep)?\d{1,4}\s?v([2-9])(?:[^a-z0-9]|$)")
        .unwrap()
});
/// `v2` standing alone, before or after the technical words.
static LONE_VERSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|[\s\])(\[_])v([2-9])(?:[\s\])(\[_.]|$)").unwrap());
/// `(f)`, `(f2)`: a comic put right once, or twice.
static FIXED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\(f(\d?)\)").unwrap());
static FIX_NOTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^f\d?$").unwrap());
/// `(Oak)_(1175DA34).mkv`: the group before the checksum, as older files have it.
static CHECKED_GROUP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\(([A-Za-z][A-Za-z0-9-]{1,19})\)[ _]?[(\[][0-9A-Fa-f]{8}[)\]]").unwrap()
});
/// `Seasons 01-02`, `Season 1 + 2`, `S1+S2`, `S01-S04`. Not `Season 2 - 11`,
/// which is an episode.
static SEVERAL_SEASONS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:seasons\s?\d{1,2}(?:\s?[+&~,-]\s?\d{1,2})?|s(?:eason)?\s?\d{1,2}(?:\s?[+&~,]\s?|-)(?:s(?:eason)?\s?)?\d{1,2}\b)")
        .unwrap()
});
static BATCH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bbatch\b").unwrap());
/// A bracket that opens with a range: `01-51 + SP`, `EP: 01-50`.
static NOTED_RANGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:ep(?:isode)?s?[:.]?\s?)?\d{1,4}\s?[-~]\s?\d{1,4}(?:\s*\+.*)?$").unwrap()
});
/// `001 - 175`. Two numbers of three digits, or it would be an episode.
static WIDE_RANGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|\s)(\d{3})\s-\s(\d{3})(?:\s|$)").unwrap());
static FRAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(\d{3,4})x(\d{3,4})\b|\[(\d{3,4})\]").unwrap());
/// What follows a name when nothing sets it apart, up to the end.
static TAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s+(?:\+\s.*\b(?:ova|oad|ona|sp|specials?|movies?|ncop|nced|ost|extras?)s?\b.*|(?:bd|web|dvd)?\s?\d{3,4}p\b.*|(?:dual|multi)[- ]audio\b.*|(?:bd|dvd|v[2-9]|episodes|complete(?:\s(?:tv\s)?series)?)$)")
        .unwrap()
});
static BRACKETED_SEASON: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)[(\[]\s*(?:season\s*|s)(\d{1,2})\b").unwrap());
/// `01-12`, `01~12`, `S01E01-E12`. A spaced hyphen is not a range: it is what
/// stands before an episode number, and a title may end in a number.
static EPISODE_RANGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^a-z0-9.])(?:s\d{1,2})?e?(\d{1,4})(?:-|\s?[~～]\s?)(?:s\d{1,2})?e?(\d{1,4})(?:[^a-z0-9.]|$)").unwrap()
});
static BOOK_RANGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|\s)(?:v|vol\.?\s?|c|ch\.?\s?)?\d{1,4}(?:\.\d)?\s?[-–~+]\s?(?:v|c)?\d{1,4}(?:\s|$)").unwrap()
});

/// Bracketed words of a manga release that are never the group.
const BOOK_NOTES: &[&str] = &[
    "digital",
    "digital-compilation",
    "complete",
    "ongoing",
    "batch",
    "premium",
    "kobo",
    "digital-hd",
    "jpeg-xl",
    "jxl",
    "avif",
    "omnibus",
    "fixed",
    "partial",
    "scan",
    "webrip",
];

impl Release {
    pub fn parse(title: &str, kind: Kind) -> Self {
        let title = title.trim();
        match kind {
            Kind::Anime => Self::anime(title),
            Kind::Manga => Self::manga(title),
            Kind::Other => Self::other(title),
        }
    }

    /// Nothing is concluded from the name of anything else.
    fn other(title: &str) -> Self {
        Self {
            group: None,
            aliases: Vec::new(),
            height: None,
            version: 1,
            edition: Edition::default(),
            batch: false,
            unreadable: false,
            words: title.to_lowercase(),
        }
    }

    fn anime(title: &str) -> Self {
        let title = &mend_number(&mend_brackets(title));
        let group = LEADING_GROUP
            .captures(title)
            .or_else(|| {
                let first = title.split(" | ").next().unwrap_or(title);
                let first = match first.rsplit_once('.') {
                    Some((stem, _)) if naming::is_video_file(first) => stem,
                    _ => first,
                };
                // `Show.S01E02.1080p.WEB.x265-GROUP (Other Name)`.
                let end = first.find(" (").unwrap_or(first.len());
                TRAILING_GROUP.captures(first[..end].trim_end())
            })
            .or_else(|| CHECKED_GROUP.captures(title))
            .map(|found| found[1].trim().to_owned());

        let notes: Vec<&str> = PARENTHESES
            .captures_iter(title)
            .skip(usize::from(LEADING_GROUP.is_match(title)))
            .filter_map(|found| Some(found.get(1)?.as_str().trim()))
            .collect();
        let several = SEVERAL_SEASONS.is_match(title);
        // `[Batch]`, `(01-51 + SP)`, `(Episodes 1-12)`.
        let mut batch = several
            || notes
                .iter()
                .any(|note| BATCH.is_match(note) || NOTED_RANGE.is_match(note));

        let mut aliases = Vec::new();
        for segment in names_apart(title) {
            let bare = strip_notes(segment);
            let range = EPISODE_RANGE
                .captures(&bare)
                .or_else(|| WIDE_RANGE.captures(&bare));
            if let Some(range) = range
                && let (Ok(first), Ok(last)) = (range[1].parse::<u32>(), range[2].parse::<u32>())
                && first < last
            {
                batch = true;
                // Cut the range out, or its end reads as an episode.
                let start = range.get(0).map_or(0, |found| found.start());
                let parsed = naming::parse(&bare[..start]);
                aliases.push(Alias {
                    title: bare_name(&parsed.title),
                    season: parsed.season,
                    episode: None,
                });
                continue;
            }
            let parsed = naming::parse(segment);
            aliases.push(match (parsed.title.trim(), parsed.episode) {
                // A show called by a number: `[Oak] 86 (Eighty Six)`.
                ("", Some(number)) => Alias {
                    title: number.to_string(),
                    season: parsed.season,
                    episode: None,
                },
                (name, episode) => Alias {
                    title: bare_name(without_season(name, segment)),
                    season: parsed.season,
                    episode,
                },
            });
        }
        // `Show (Other Name) - 05`: the second name is only in the brackets.
        let numbering = aliases.first().map(|first| (first.season, first.episode));
        if let Some((season, episode)) = numbering {
            for name in notes.iter().flat_map(|note| note.split(" | ")) {
                let name = name.trim();
                if name.split_whitespace().count() < 2 || is_note(name) {
                    continue;
                }
                let parsed = naming::parse(name);
                aliases.push(Alias {
                    title: bare_name(&parsed.title),
                    season: parsed.season.or(season),
                    episode: parsed.episode.or(episode),
                });
            }
        }
        // `Show (Season 3) [Batch]`: a season that stands in brackets.
        if let Some(season) = BRACKETED_SEASON
            .captures(title)
            .and_then(|found| found[1].parse().ok())
        {
            for alias in &mut aliases {
                alias.season = alias.season.or(Some(season));
            }
        }
        if several {
            // The first of them would be taken for the season of every file.
            aliases.iter_mut().for_each(|alias| alias.season = None);
        }
        if batch {
            aliases.iter_mut().for_each(|alias| alias.episode = None);
        }
        aliases.retain(|alias| !alias.title.is_empty());
        // `Harbor | 1080p`, `Harbor (English Subbed)`: no show is called that.
        if aliases.iter().any(|alias| !says_only_how(&alias.title)) {
            aliases.retain(|alias| !says_only_how(&alias.title));
        }
        batch |= aliases.iter().all(|alias| alias.episode.is_none());

        Self {
            group,
            aliases,
            height: height(title),
            version: version(title, Kind::Anime),
            edition: Edition::of(title),
            batch,
            unreadable: false,
            words: title.to_lowercase(),
        }
    }

    fn manga(title: &str) -> Self {
        let unreadable = {
            let lower = title.to_lowercase();
            ["jxl", "jpeg-xl", "avif"]
                .iter()
                .any(|format| lower.contains(format))
        };
        // The group stands last in brackets: `(2026) (Digital) (Oak)`, with a
        // mark behind it when the file was put right: `(Oak) (f2)`.
        let group = PARENTHESES
            .captures_iter(title)
            .map(|found| found[1].trim().to_owned())
            .filter(|note| !FIX_NOTE.is_match(note))
            .filter(|note| {
                !BOOK_NOTES.contains(&note.to_lowercase().as_str())
                    && !note.starts_with(|c: char| c.is_ascii_digit() && note.len() >= 4)
                    || note.chars().any(|c| c.is_ascii_alphabetic())
                        && !BOOK_NOTES.contains(&note.to_lowercase().as_str())
            })
            .last()
            .map(|group| {
                ["-JXL", "-AVIF"]
                    .iter()
                    .find_map(|format| group.strip_suffix(format))
                    .map_or(group.clone(), str::to_owned)
            });

        let head = title.split(['(', '[']).find(|part| !part.trim().is_empty());
        let batch = head.is_some_and(|head| BOOK_RANGE.is_match(head.trim()))
            || title.contains(" as v")
            || title.contains(" + ");
        let aliases = title
            .split(" | ")
            .map(|segment| {
                let mut name = chapters::series_name(segment);
                // `Title 054-074 as v11-14`: the name ends where a range starts.
                if let Some(found) = BOOK_RANGE.find(&name) {
                    name.truncate(found.start());
                }
                Alias {
                    title: name
                        .trim()
                        .trim_end_matches(['-', ':', ','])
                        .trim()
                        .to_owned(),
                    season: None,
                    episode: None,
                }
            })
            .filter(|alias| !alias.title.is_empty())
            .collect();
        Self {
            group,
            aliases,
            height: None,
            version: version(title, Kind::Manga),
            edition: Edition::default(),
            batch,
            unreadable,
            words: title.to_lowercase(),
        }
    }

    pub fn contains(&self, term: &str) -> bool {
        self.words.contains(&term.trim().to_lowercase())
    }

    pub fn is_by(&self, group: &str) -> bool {
        same_group(self.group.as_deref(), Some(group))
    }

    /// The same for a name a person wrote down, who may leave out what so many
    /// groups end in: `Elm` is `Elm-raws`.
    pub fn is_by_any_name(&self, group: &str) -> bool {
        let short = self.group.as_deref().and_then(|own| {
            let own = fold(own);
            let mut ends = ["raws", "subs"].iter();
            ends.find_map(|end| own.strip_suffix(end).map(str::to_owned))
        });
        self.is_by(group) || short.is_some_and(|own| !own.is_empty() && own == fold(group))
    }
}

/// A title for comparing: lower case, letters and digits only.
///
/// `Re:Zero kara Hajimeru` and `Re Zero kara Hajimeru` are one show.
pub fn fold(title: &str) -> String {
    title
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The seasons a title says its release holds. Empty when it says nothing, or
/// that there are several without saying which.
pub fn stated_seasons(title: &str, release: &Release) -> Vec<u32> {
    if let Some(found) = SEVERAL_SEASONS.find(title) {
        let numbers: Vec<u32> = found
            .as_str()
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|number| number.parse().ok())
            .collect();
        return match numbers[..] {
            [first, last] if first < last && last < 100 => (first..=last).collect(),
            _ => Vec::new(),
        };
    }
    let mut seasons: Vec<u32> = release
        .aliases
        .iter()
        .filter_map(|alias| alias.season)
        .collect();
    seasons.sort_unstable();
    seasons.dedup();
    seasons
}

/// Whether two groups are one, or have released something together:
/// `Oak, Elm` is both of them.
pub fn same_group(a: Option<&str>, b: Option<&str>) -> bool {
    let (Some(a), Some(b)) = (a, b) else {
        return false;
    };
    let members = |group: &str| -> Vec<String> {
        let parts = group.split([',', '&', '+']).map(fold);
        parts.filter(|name| !name.is_empty()).collect()
    };
    let others = members(b);
    fold(a) == fold(b) || members(a).iter().any(|name| others.contains(name))
}

/// Which take of a release this is: 2 for `12v2`, `[1080p] V2` or, for a
/// comic, `(f)`.
pub fn version(name: &str, kind: Kind) -> u32 {
    match kind {
        Kind::Anime => VERSION
            .captures(name)
            .or_else(|| LONE_VERSION.captures(name))
            .and_then(|found| found[1].parse().ok())
            .unwrap_or(1),
        // `v2` is the second volume here.
        Kind::Manga => FIXED.captures(name).map_or(1, |found| {
            found[1].parse::<u32>().unwrap_or(1).saturating_add(1)
        }),
        Kind::Other => 1,
    }
}

/// Lines of picture. A cropped film of 1920x816 counts as 1080, like others
/// of its width.
fn height(title: &str) -> Option<u32> {
    naming::quality(title).height.or_else(|| {
        let found = FRAME.captures(title)?;
        let number = |at: usize| found.get(at)?.as_str().parse::<u32>().ok();
        match (number(1), number(2), number(3)) {
            (Some(3000..), ..) => Some(2160),
            (Some(1800..), ..) => Some(1080),
            (Some(1200..), ..) => Some(720),
            (_, Some(lines), _) => Some(lines),
            (.., lines) => lines.filter(|lines| [480, 576, 720, 1080, 2160].contains(lines)),
        }
    })
}

/// `第02話`.
static COUNTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s*第\s?(\d{1,4})\s?[話话集]").unwrap());
/// `Harbor_01_(1080p)`: a number with a zero before it, last of all words.
static PADDED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(.*[^\s_-])[\s_]+(0\d{1,2}(?:v\d)?)([\s_]*[(\[].*|\.\w{2,4})$").unwrap()
});
/// `Harbor_12_(1080p)_[36C868C3].mkv`: a file with its checksum is one episode.
static CHECKED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(.*[^\s_-])[\s_]+(\d{2}(?:v\d)?)([\s_]*[(\[].*[(\[][0-9A-Fa-f]{8}[)\]]\.\w{2,4})$",
    )
    .unwrap()
});
/// What a number belongs to that is no episode.
static NO_EPISODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^a-z])(?:seasons?|parts?|cours?|vol(?:ume)?s?|movies?|films?|ovas?|oads?|sp|specials?|disc|nc(?:op|ed)|op|ed)$")
        .unwrap()
});

/// Set an episode number apart that nothing but its place gives away. A show
/// may end in a number, as `Pier 88`, so only one that cannot be part of a name
/// counts.
fn mend_number(title: &str) -> String {
    if naming::parse(title).episode.is_some() {
        return title.to_owned();
    }
    if COUNTED.is_match(title) {
        return COUNTED.replace(title, " - $1 ").trim_end().to_owned();
    }
    let found = PADDED.captures(title).or_else(|| CHECKED.captures(title));
    match found {
        Some(found) if !NO_EPISODE.is_match(&found[1]) => {
            format!("{} - {}{}", &found[1], &found[2], &found[3])
        }
        _ => title.to_owned(),
    }
}

/// Close what was opened and open what was closed: `[AAC] BD][x265]`.
fn mend_brackets(title: &str) -> String {
    let mut out = String::with_capacity(title.len() + 2);
    let mut open: Vec<char> = Vec::new();
    for c in title.chars() {
        match c {
            '[' if open.last() == Some(&'[') && out.ends_with('[') => {}
            '[' | '(' => {
                open.push(c);
                out.push(c);
            }
            ']' | ')' | '}' => match open.pop() {
                Some('[') => out.push(']'),
                Some(_) => out.push(')'),
                None if c == '}' => out.push(c),
                None => {
                    // It belongs to the words since the bracket before.
                    let since = out.rfind([']', ')']).map_or(0, |at| at + 1);
                    let opening = if c == ']' { '[' } else { '(' };
                    let words = out.split_off(since);
                    if since == 0 {
                        out.push_str(&words);
                    } else {
                        out.push(' ');
                        out.push(opening);
                        out.push_str(words.trim_start());
                        out.push(c);
                    }
                }
            },
            _ => out.push(c),
        }
    }
    // `(Batch`, where a title was cut off or never finished.
    while let Some(opening) = open.pop() {
        out.push(if opening == '[' { ']' } else { ')' });
    }
    out
}

/// The names of a title that stand side by side: `Harbor | Minato [1080p]`.
/// A bar within brackets is no such place.
fn names_apart(title: &str) -> Vec<&str> {
    let mut depth = 0usize;
    let mut start = 0;
    let mut names = Vec::new();
    for (at, c) in title.char_indices() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            '|' if depth == 0 && title[..at].ends_with(' ') && title[at + 1..].starts_with(' ') => {
                names.push(&title[start..at - 1]);
                start = at + 2;
            }
            _ => {}
        }
    }
    names.push(&title[start..]);
    names
}

/// A name without technical words that no bracket keeps away from it.
fn bare_name(name: &str) -> String {
    let name = name.trim();
    match TAIL.find(name) {
        Some(tail) if tail.start() > 0 => name[..tail.start()].trim_end().to_owned(),
        _ => name.to_owned(),
    }
}

/// `Harbor Season S2` is season two of Harbor, not of `Harbor Season`.
fn without_season<'a>(name: &'a str, segment: &str) -> &'a str {
    static TWICE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\sseason\s+s\d{1,2}\b").unwrap());
    static LAST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\s+season$").unwrap());
    match LAST.find(name) {
        Some(last) if last.start() > 0 && TWICE.is_match(segment) => &name[..last.start()],
        _ => name,
    }
}

/// Whether a name holds nothing but languages, subtitles and picture sizes.
fn says_only_how(name: &str) -> bool {
    const WORDS: &[&str] = &[
        "english",
        "eng",
        "japanese",
        "jpn",
        "german",
        "ger",
        "french",
        "spanish",
        "italian",
        "ita",
        "vostfr",
        "vf",
        "multi",
        "dual",
        "audio",
        "dub",
        "dubs",
        "dubbed",
        "sub",
        "subs",
        "subbed",
        "subtitles",
        "hardsub",
        "hardsubs",
        "hardsubbed",
        "softsub",
        "softsubs",
        "480p",
        "720p",
        "1080p",
        "2160p",
        "4k",
    ];
    let mut words = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .peekable();
    words.peek().is_some() && words.all(|word| WORDS.contains(&word.to_lowercase().as_str()))
}

fn strip_notes(text: &str) -> String {
    let mut text = text.to_owned();
    // Brackets within brackets go from the inside out.
    while PARENTHESES.is_match(&text) {
        text = PARENTHESES.replace_all(&text, " ").into_owned();
    }
    text
}

/// Whether a bracket says something about the release and is no other name.
fn is_note(text: &str) -> bool {
    static NOTE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:ep(?:isode)?s?\b[:.]?\s?\d|cour \d|part \d|with |fixed|missing|colou?r)|\b(?:seasons|fixed|corrected|disney\+?|only|ncop|nced|ovas?|dub(?:bed|s)?)\b")
            .unwrap()
    });
    looks_technical(text) || NOTED_RANGE.is_match(text) || NOTE.is_match(text)
}

/// Whether a bracket holds codecs and sources rather than a name.
fn looks_technical(text: &str) -> bool {
    static TECHNICAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:\d{3,4}p|x26[45]|h\.?26[45]|hevc|avc|av1|aac|flac|opus|ddp?|eac3|web|webrip|web-dl|bd|bdrip|blu-?ray|10-?bits?|hi10p?|dual|multi|subs?|subtitles?|audio|batch|remux|dvd|cr|amzn|nf|season|complete|uncensored|weekly|v\d)\b").unwrap()
    });
    TECHNICAL.is_match(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alias(title: &str, season: Option<u32>, episode: Option<u32>) -> Alias {
        Alias {
            title: title.into(),
            season,
            episode,
        }
    }

    #[test]
    fn a_name_is_never_a_note_and_never_ends_in_a_season_said_twice() {
        let names = |title: &str| -> Vec<String> {
            let aliases = Release::parse(title, Kind::Anime).aliases.into_iter();
            aliases.map(|alias| alias.title).collect()
        };
        assert_eq!(
            names("[Oak] Minato S02 v2 (Batch) [WEBRip 1080p] (Multi Subs) | Harbor Season S2"),
            ["Minato", "Harbor"]
        );
        assert_eq!(
            names("[Oak] Harbor - S04E05 (HEVC AAC) | 1080p"),
            ["Harbor"]
        );
        assert_eq!(
            names("[Oak] Harbor [DVD 480p] (English Subbed)"),
            ["Harbor"]
        );
        assert_eq!(names("Harbor (1991) (VHS | English Hardsubs)"), ["Harbor"]);
        // Names that only look like it.
        assert_eq!(
            names("[Oak] Harbor - The Final Season - 28 [1080p]"),
            ["Harbor - The Final Season"]
        );
        assert_eq!(names("[Oak] Dub - 05 [1080p]"), ["Dub"]);
    }

    /// Every case is the way some group writes its titles.
    #[test]
    fn what_a_title_leaves_untidy_is_read_all_the_same() {
        for (title, name, season, episode, batch, version) in [
            // A bar within brackets.
            (
                "[Oak] Harbor S03E11 [1080p] (Harbor: Minato | The Pier Part 1)",
                "Harbor",
                Some(3),
                Some(11),
                false,
                1,
            ),
            // Several seasons are not the first of them.
            (
                "[Oak] Harbor (Seasons 01-02) [BD 1080p] (Batch)",
                "Harbor",
                None,
                None,
                true,
                1,
            ),
            (
                "[Oak] Harbor (2024-2025) (Season 1 + 2 + Special) [BDRip] (Batch)",
                "Harbor",
                None,
                None,
                true,
                1,
            ),
            (
                "[Oak] Harbor S1+S2 [BD][1080p]",
                "Harbor",
                None,
                None,
                true,
                1,
            ),
            (
                "[Oak] Harbor (Ultimate Collection) (S01-S04+OVA+Movies) [BD]",
                "Harbor",
                None,
                None,
                true,
                1,
            ),
            (
                "[Oak] Harbor (Season 1 + OVA) [BD 1080p]",
                "Harbor",
                Some(1),
                None,
                true,
                1,
            ),
            (
                "[Oak] Harbor Season 2 - 12 [1080p]",
                "Harbor",
                Some(2),
                Some(12),
                false,
                1,
            ),
            // Ranges in brackets, and with spaces.
            (
                "[Oak] Harbor (2006) (Season 1 + 2 [EP: 01-50]) [BDRip]",
                "Harbor",
                None,
                None,
                true,
                1,
            ),
            ("[Oak] Harbor (01-51 + SP)", "Harbor", None, None, true, 1),
            (
                "[Oak] Harbor - Season 3 (Episodes 1-12) [1080p] [Batch]",
                "Harbor",
                Some(3),
                None,
                true,
                1,
            ),
            (
                "[Oak] Harbor 001 - 175 [1080p BD] (Dual Audio)",
                "Harbor",
                None,
                None,
                true,
                1,
            ),
            (
                "[Oak] Harbor 3199 - 23 [1080p]",
                "Harbor 3199",
                None,
                Some(23),
                false,
                1,
            ),
            // A show that is called by a number.
            (
                "[Oak] 86 (Eighty Six) [BD] [1080p] [Batch]",
                "86",
                None,
                None,
                true,
                1,
            ),
            // `v2` anywhere but at the number.
            (
                "[Oak] Harbor S01E17 [1080p] [HEVC] V2",
                "Harbor",
                Some(1),
                Some(17),
                false,
                2,
            ),
            (
                "[Oak] Harbor - S01E06  V2 [1080p]",
                "Harbor",
                Some(1),
                Some(6),
                false,
                2,
            ),
            (
                "[Oak] Harbor - S01E12 [1080p][Multi-Subs]v2 (Weekly)",
                "Harbor",
                Some(1),
                Some(12),
                false,
                2,
            ),
            (
                "[Oak] Harbor - Movie (V2) [1080p]",
                "Harbor - Movie",
                None,
                None,
                true,
                2,
            ),
            (
                "[Oak] Harbor + OVA v2 [1080p][BD]",
                "Harbor",
                None,
                None,
                true,
                2,
            ),
            // Technical words outside brackets, and brackets left open.
            (
                "[Oak] Harbor BD 1080p Dual Audio",
                "Harbor",
                None,
                None,
                true,
                1,
            ),
            (
                "[Oak] Harbor [AAC] BD][Dual-Audio] [Batch]",
                "Harbor",
                None,
                None,
                true,
                1,
            ),
            (
                "[Oak] Harbor (2007) [DUAL-AUDIO] [[x265] [HEVC]",
                "Harbor",
                None,
                None,
                true,
                1,
            ),
            (
                "[Oak] Harbor S01E05 [1080p] (The Long Pier V2",
                "Harbor",
                Some(1),
                Some(5),
                false,
                2,
            ),
            (
                "[Oak] Harbor - Part 1 [WEB} [1080p]",
                "Harbor - Part 1",
                None,
                None,
                true,
                1,
            ),
        ] {
            let release = Release::parse(title, Kind::Anime);
            assert_eq!(release.group.as_deref(), Some("Oak"), "{title}");
            assert_eq!(release.aliases[0], alias(name, season, episode), "{title}");
            assert_eq!(
                (release.batch, release.version),
                (batch, version),
                "{title}"
            );
        }
        let names = Release::parse(
            "[Oak] Harbor S03E11 (Minato no Akari | The Long Pier)",
            Kind::Anime,
        );
        assert_eq!(names.aliases[2], alias("The Long Pier", Some(3), Some(11)));
    }

    #[test]
    fn a_frame_size_is_a_resolution_too() {
        for (title, lines) in [
            ("[Oak] Harbor [BD 1920x816 AV1]", Some(1080)),
            ("[Oak] Harbor (DVD x264 960x540)", Some(540)),
            ("[Oak] Harbor - S01E02 [1080][HEVC]", Some(1080)),
            ("[Oak] Harbor [2024]", None),
        ] {
            assert_eq!(Release::parse(title, Kind::Anime).height, lines, "{title}");
        }
    }

    #[test]
    fn groups_that_work_together_are_each_of_them() {
        let release = Release::parse("Harbor v01-09 (2026) (Digital) (Oak, Elm)", Kind::Manga);
        assert!(release.is_by("Oak") && release.is_by("elm") && !release.is_by("Ash"));
        let fixed = Release::parse("Harbor v02 (2020) (Digital) (Oak) (f2)", Kind::Manga);
        assert_eq!((fixed.group.as_deref(), fixed.version), (Some("Oak"), 3));
        let old = Release::parse(
            "(Hi10)_Harbor_-_002_(DVD_480p)_(Oak)_(F15BD6AB).mkv",
            Kind::Anime,
        );
        assert_eq!(old.group.as_deref(), Some("Oak"));
    }

    #[test]
    fn items_survive_being_written_down() {
        for text in ["s03e12", "s01e1071", "c12.5", "c7a", "v3", "film"] {
            assert_eq!(text.parse::<Item>().unwrap().to_string(), text);
        }
        for bad in ["", "x", "s3", "c", "vv", "é"] {
            assert!(bad.parse::<Item>().is_err(), "{bad}");
        }
    }

    #[test]
    fn every_name_of_a_title_keeps_its_own_numbering() {
        let release = Release::parse(
            "[Half-Moon] The Paper Lantern - S03E12 [WEB 1080p HEVC AAC] | \
             Kami no Akari - 60 | The Paper Lantern Season 3 - 12",
            Kind::Anime,
        );
        assert_eq!(release.group.as_deref(), Some("Half-Moon"));
        assert_eq!(release.height, Some(1080));
        assert_eq!(
            release.aliases,
            [
                alias("The Paper Lantern", Some(3), Some(12)),
                alias("Kami no Akari", None, Some(60)),
                alias("The Paper Lantern", Some(3), Some(12)),
            ]
        );
        assert!(!release.batch);
    }

    #[test]
    fn anime_titles_give_group_version_and_batch() {
        let table = [
            ("[Rowan] Minatoraku - S01E02v2.mkv", Some("Rowan"), 2, false),
            (
                "[Aspen] Glass Harbor - E01 v2 [1080p][x265]",
                Some("Aspen"),
                2,
                false,
            ),
            (
                "[Group] Glass Harbor - 05 (1080p) [ABCD1234].mkv",
                Some("Group"),
                1,
                false,
            ),
            (
                "[Group] Glass Harbor - 01-12 (1080p) [Batch]",
                Some("Group"),
                1,
                true,
            ),
            (
                "[Group] Glass Harbor 01 ~ 12 [1080p]",
                Some("Group"),
                1,
                true,
            ),
            (
                "[Group] Glass Harbor (Season 1) [1080p]",
                Some("Group"),
                1,
                true,
            ),
            (
                "Glass.Harbor.S02E05.1080p.WEB-DL.x265-EMBER.mkv",
                Some("EMBER"),
                1,
                false,
            ),
            (
                "[Group] Kaikyou 8-gou - 03 [1080p]",
                Some("Group"),
                1,
                false,
            ),
        ];
        for (title, group, version, batch) in table {
            let release = Release::parse(title, Kind::Anime);
            assert_eq!(release.group.as_deref(), group, "{title}");
            assert_eq!(release.version, version, "{title}");
            assert_eq!(release.batch, batch, "{title}: {release:?}");
        }
    }

    #[test]
    fn a_second_name_in_brackets_is_a_name() {
        let release = Release::parse(
            "[Group] Glass Harbor (Garasu no Minato) - 05 (WEB 1080p) [ABCD1234]",
            Kind::Anime,
        );
        assert_eq!(
            release.aliases,
            [
                alias("Glass Harbor", None, Some(5)),
                alias("Garasu no Minato", None, Some(5)),
            ]
        );
    }

    #[test]
    fn manga_titles_give_group_name_and_batch() {
        let table = [
            (
                "Glass Harbor 001-016 (2026) (Digital) (Oak)",
                "Oak",
                "Glass Harbor",
                true,
                false,
            ),
            (
                "Glass Harbor 017 (2026) (Digital) (Oak)",
                "Oak",
                "Glass Harbor",
                false,
                false,
            ),
            (
                "Glass Harbor v08 (2026) (Digital) (Maple)",
                "Maple",
                "Glass Harbor",
                false,
                false,
            ),
            (
                "Glass Harbor v13-14 (2026) (Digital) (Oak)",
                "Oak",
                "Glass Harbor",
                true,
                false,
            ),
            (
                "Glass Harbor 001-008 as v01-02 (2026) (Digital) (Oak-AVIF) [Complete]",
                "Oak",
                "Glass Harbor",
                true,
                true,
            ),
            (
                "Garasu no Minato | Glass Harbor v01-15 (2020-2026) (Digital) (Maple)",
                "Maple",
                "Garasu no Minato",
                true,
                false,
            ),
        ];
        for (title, group, name, batch, unreadable) in table {
            let release = Release::parse(title, Kind::Manga);
            assert_eq!(release.group.as_deref(), Some(group), "{title}");
            assert_eq!(release.aliases[0].title, name, "{title}");
            assert_eq!(release.batch, batch, "{title}");
            assert_eq!(release.unreadable, unreadable, "{title}");
        }
        let both = Release::parse(table[5].0, Kind::Manga);
        assert_eq!(both.aliases[1].title, "Glass Harbor");
    }

    #[test]
    fn what_it_is_spoken_in_is_no_name() {
        let title = "[Oak] Harbor - S04E07 [English Dub] [WEB-DL 1080p] (Glass Harbor III | S4)";
        let release = Release::parse(title, Kind::Anime);
        assert_eq!(
            release.aliases,
            [
                alias("Harbor", Some(4), Some(7)),
                alias("Glass Harbor III", Some(4), Some(7)),
            ]
        );
    }

    #[test]
    fn titles_compare_without_their_punctuation() {
        assert_eq!(fold("Re:Zero kara"), fold("re zero Kara"));
        assert_ne!(fold("Glass Harbor"), fold("Glass Harbor 2"));
        assert_eq!(fold("薬屋のひとりごと"), "薬屋のひとりごと");
    }

    #[test]
    fn a_title_says_which_seasons_it_holds() {
        for (title, seasons) in [
            ("[Oak] Harbor S2 (01-24) (1080p) [Batch]", &[2][..]),
            ("[Oak] Harbor (Season 1-3) [1080p]", &[1, 2, 3]),
            ("[Oak] Harbor (Seasons 01-03) [1080p]", &[1, 2, 3]),
            ("[Oak] Harbor S01+S02 [BD]", &[1, 2]),
            ("[Oak] Harbor (Complete Series) [BD]", &[]),
        ] {
            let release = Release::parse(title, Kind::Anime);
            assert_eq!(stated_seasons(title, &release), seasons, "{title}");
        }
    }

    #[test]
    fn a_number_is_found_where_only_its_place_tells() {
        let read = |title: &str| {
            let release = Release::parse(title, Kind::Anime);
            (release.aliases[0].title.clone(), release.aliases[0].episode)
        };
        for (title, name, number) in [
            (
                "[Oak]_Harbor_01_(1920x1080_Blu-ray_FLAC)_[36C868C3].mkv",
                "Harbor",
                Some(1),
            ),
            (
                "[Oak]_Harbor_12_(1920x1080_Blu-ray_FLAC)_[36C868C3].mkv",
                "Harbor",
                Some(12),
            ),
            ("[Oak] Harbor 01 (1080p) [36C868C3].mkv", "Harbor", Some(1)),
            ("[Oak] Harbor 02v2 [1080p]", "Harbor", Some(2)),
            ("[Elm] Harbor 第02話 [1080p]", "Harbor", Some(2)),
            // A number that may belong to the name is left alone.
            ("[Oak] Pier 88 [1080p]", "Pier 88", None),
            (
                "[Oak] Harbor Psycho 100 (BD 1080p)",
                "Harbor Psycho 100",
                None,
            ),
            ("[Oak] Harbor Movie 01 [1080p]", "Harbor Movie 01", None),
        ] {
            assert_eq!(read(title), (name.to_owned(), number), "{title}");
        }
        assert_eq!(
            Release::parse("[Oak] Harbor Season 01 [1080p]", Kind::Anime).aliases[0].episode,
            None
        );
    }
}
