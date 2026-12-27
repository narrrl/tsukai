//! What a library has of a show, whatever its folders look like.
//!
//! A metadata provider files each season, film and special as an entry of its
//! own and links them. Libraries file them however their owner did: seasons in
//! one folder, four films in another, episodes counted straight through. Here
//! every file finds its entry and its number in it, one by one, and only then
//! is anything said about what is missing or lies in an odd place.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::release::{Item, Kind, Release, fold};
use crate::store::{LibraryFile, Meta, Series};
use crate::{layout, naming, pack};

/// One season, film or special, as a metadata provider files it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub id: u64,
    pub meta: Meta,
    /// `TV`, `ONA`, `MOVIE`, `OVA`, `SPECIAL` and the like.
    pub format: Option<String>,
    /// Year, month and day of its start, as far as they are known.
    pub start: Option<(u32, u32, u32)>,
    pub links: Vec<Link>,
    /// Where television guides, and so most releases, put each episode.
    pub numbering: Vec<Aired>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub relation: Relation,
    pub id: u64,
}

/// The links that keep to one story. Others lead to other shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    Prequel,
    Sequel,
    Parent,
    SideStory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Aired {
    pub season: u32,
    pub number: u32,
    /// Counted from the first season on.
    pub through: Option<u32>,
}

impl Entry {
    pub fn title(&self) -> &str {
        self.meta.titles.first().map_or("", String::as_str)
    }

    /// Whether it makes up a season, rather than a film or special.
    pub fn is_season(&self) -> bool {
        is_season(self.format.as_deref()) && self.meta.count != Some(1)
    }

    /// How many episodes are out, when that can be known.
    fn out(&self) -> Option<u32> {
        match self.meta.status.as_deref() {
            Some("NOT_YET_RELEASED") => Some(0),
            Some("RELEASING" | "HIATUS") => self.meta.next.map(|(next, _)| next.saturating_sub(1)),
            _ => self.meta.count,
        }
    }
}

/// Entries that make up seasons, where films and specials only come between.
pub fn is_season(format: Option<&str>) -> bool {
    matches!(format, Some("TV" | "TV_SHORT" | "ONA"))
}

/// The season of each entry of a run, and how many of its episodes come before
/// the entry's first: the second half of a season is often an entry of its own.
pub fn count_seasons<'a>(
    entries: impl IntoIterator<Item = (&'a [String], Option<u32>)>,
) -> Vec<(u32, u32)> {
    const HALVES: [&str; 9] = [
        "part 2",
        "part 3",
        "part 4",
        "part two",
        "part three",
        "part ii",
        "cour 2",
        "2nd cour",
        "second cour",
    ];
    let mut out: Vec<(u32, u32)> = Vec::new();
    let mut last: Option<(u32, u32, Option<u32>)> = None;
    for (titles, count) in entries {
        let known = || titles.iter().take(2);
        let stated = known().find_map(|title| naming::parse(title).season);
        let halved = known().any(|title| {
            let title = title.to_lowercase();
            HALVES.iter().any(|end| title.ends_with(end))
        });
        let (number, before) = match last {
            None => (1, 0),
            Some((number, before, count))
                if halved && stated.is_none_or(|stated| stated == number) =>
            {
                (number, before + count.unwrap_or(0))
            }
            // Never backwards: a number in a name may mean something else.
            Some((number, ..)) => (
                stated
                    .filter(|stated| *stated > number)
                    .unwrap_or(number + 1),
                0,
            ),
        };
        out.push((number, before));
        last = Some((number, before, count));
    }
    out
}

/// A series folder with what is in it.
#[derive(Debug, Clone)]
pub struct Shelf {
    pub series: Series,
    pub files: Vec<LibraryFile>,
}

impl Shelf {
    fn entry(&self) -> Option<u64> {
        self.series.meta.as_ref()?.anilist_id
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Part of the run the library is about.
    Season,
    Film,
    /// Specials, shorts and shows beside it.
    Side,
}

/// One entry of a story and what the library has of it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Part {
    pub id: u64,
    pub title: String,
    /// The names it is best known by.
    #[serde(skip)]
    pub titles: Vec<String>,
    pub role: Role,
    pub format: Option<String>,
    pub year: Option<u32>,
    pub status: Option<String>,
    pub count: Option<u32>,
    pub next: Option<(u32, i64)>,
    /// The season it is, or belongs to.
    pub season: Option<u32>,
    /// Episodes of that season before its first.
    pub before: u32,
    /// Files by the number they have within this entry.
    pub held: BTreeMap<u32, Vec<String>>,
    /// Numbers that are out and not here.
    pub missing: Vec<u32>,
    /// The same as releases number them. Empty for films and specials.
    pub wanted: Vec<Item>,
    /// How releases number each episode, those here and those missing.
    pub numbers: BTreeMap<u32, Item>,
    /// How television numbers each episode, as far as that is known.
    #[serde(skip)]
    pub aired: Vec<Aired>,
    /// The series folder with most of it.
    pub series: Option<i64>,
    /// Which run it is part of: the entries of one show that follow one another
    /// share it.
    pub line: usize,
}

impl Part {
    /// How releases number an episode of it.
    pub fn item(&self, number: u32) -> Option<Item> {
        if let Some(item) = self.numbers.get(&number) {
            return Some(item.clone());
        }
        // One that is not out yet, or that nobody knows to be.
        let season = self.season?;
        let number = self.before + number;
        Some(Item::Episode { season, number })
    }
}

/// Everything a library has, or could have, around one show.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Story {
    /// The lowest entry its folders are matched with.
    pub key: u64,
    pub root_id: i64,
    pub title: String,
    pub parts: Vec<Part>,
    /// Its folders, the one with most files first.
    pub series: Vec<i64>,
    /// Episodes that fit no entry.
    pub lost: Vec<String>,
    /// Numbers with more than one file.
    pub twice: Vec<Vec<String>>,
}

impl Part {
    /// The name closest to how its show is called in the library, which may be
    /// in either language.
    pub fn titled_like(&self, show: &str) -> &str {
        let show = words(show);
        let close = |title: &&String| words(title).intersection(&show).count();
        let most = self.titles.iter().map(|title| close(&title)).max();
        let mut titles = self.titles.iter();
        titles
            .find(|title| Some(close(title)) == most)
            .unwrap_or(&self.title)
    }
}

/// A name for the folder of a later season that lies beside the one called
/// `first`. Proton Stream takes what stands before `Season 2` for the show, so
/// `Harbor: Low Tide Season 2` would be another one than `Harbor`.
pub fn beside(name: &str, first: &str) -> String {
    let read = |name: &str| match naming::classify_folder(name) {
        naming::FolderRole::Title(parsed) => Some((parsed.title, parsed.season)),
        _ => None,
    };
    let (Some((show, Some(season))), Some((first, _))) = (read(name), read(first)) else {
        return name.to_owned();
    };
    if first.is_empty() || layout::same_series(&show, &first) {
        return name.to_owned();
    }
    match name.strip_prefix(show.as_str()) {
        Some(rest) => format!("{first}{rest}"),
        None => format!("{first} Season {season}"),
    }
}

impl Story {
    /// What the folder of a season is to be called where each has its own.
    /// `title` tells what a series is called.
    pub fn folder_name(&self, part: &Part, title: impl Fn(i64) -> Option<String>) -> String {
        let first = match part.role {
            Role::Season => self.home(part.line).and_then(title),
            _ => None,
        };
        match first {
            Some(first) => beside(part.titled_like(&first), &first),
            None => part.titled_like(&self.title).to_owned(),
        }
    }

    /// The entry and number of a file.
    pub fn place_of(&self, uid: &str) -> Option<(&Part, u32)> {
        self.parts.iter().find_map(|part| {
            let mut held = part.held.iter();
            let (number, _) = held.find(|(_, files)| files.iter().any(|file| file == uid))?;
            Some((part, *number))
        })
    }

    /// The entry of every file that has one.
    pub fn places(&self) -> HashMap<&str, u64> {
        let parts = self.parts.iter();
        parts
            .flat_map(|part| {
                let files = part.held.values().flatten();
                files.map(|uid| (uid.as_str(), part.id))
            })
            .collect()
    }

    /// The folder that stands for the run a part belongs to.
    pub fn home(&self, line: usize) -> Option<i64> {
        let mut own = self
            .parts
            .iter()
            .filter(|part| part.line == line && part.role == Role::Season);
        let most = |parts: &mut dyn Iterator<Item = &Part>| {
            parts
                .filter(|part| part.series.is_some())
                .max_by_key(|part| part.held.len())
                .and_then(|part| part.series)
        };
        own.clone()
            .filter(|part| part.before == 0)
            .min_by_key(|part| part.season)
            .and_then(|part| part.series)
            .or_else(|| most(&mut own))
    }

    /// The episode a release means that names a later season by its own title
    /// and counts from there: `Harbor Low Tide - 26`, or the same as `S01E26`.
    /// It may count on into the entries after it, or from the first season on.
    /// Returns the entry and the
    /// number within it.
    pub fn episode_called(
        &self,
        name: &str,
        season: Option<u32>,
        number: u32,
    ) -> Option<(&Part, u32)> {
        let seasons = || self.parts.iter().filter(|part| part.role == Role::Season);
        let called = |title: &String| layout::same_series(title, name);
        let named = seasons().find(|part| part.titles.iter().any(called))?;
        let first = seasons().find(|part| part.line == named.line)?;
        // By the name of the show, a season says which one it is.
        if first.id == named.id || season.is_some_and(|season| season != 1) || number == 0 {
            return None;
        }
        let end = |part: &Part| part.count.unwrap_or(u32::MAX);
        if let Some(within) = number.checked_sub(named.before)
            && number > end(named)
            && named.before > 0
            && (1..=end(named)).contains(&within)
        {
            return Some((named, within));
        }
        let mut left = number;
        for part in seasons().skip_while(|part| part.id != named.id) {
            if part.line != named.line || part.season != named.season {
                break;
            }
            if left <= end(part) {
                return Some((part, left));
            }
            left -= end(part);
        }
        // Or counted from the very first episode of the show.
        let mut left = number;
        let mut begun = false;
        for part in seasons().filter(|part| part.line == named.line) {
            begun |= part.id == named.id;
            if left <= end(part) {
                return begun.then_some((part, left));
            }
            left -= end(part);
        }
        None
    }
}

/// How a run of files is numbered. Each season of a folder uses one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scheme {
    /// As its entry counts: the folder is that entry.
    Own,
    /// As on television, by season.
    Aired,
    /// By the entries that make up a season.
    Entries,
    /// The same, with an episode 0 that the entry counts as its first.
    FromZero,
    /// As on television, straight through all seasons.
    AiredThrough,
    /// Straight through all entries.
    Through,
}

/// An entry on its way to a part.
struct Slot<'a> {
    entry: &'a Entry,
    line: usize,
    /// Season and episodes before it, for what makes up the run.
    place: Option<(u32, u32)>,
    held: BTreeMap<u32, Vec<Spot<'a>>>,
}

/// A file in its place, and the group of files it came with.
#[derive(Clone, Copy)]
struct Spot<'a> {
    file: &'a LibraryFile,
    series: i64,
    group: usize,
}

impl Slot<'_> {
    /// Whether `number` can be one of its episodes.
    fn has(&self, number: u32) -> bool {
        number > 0 && self.entry.meta.count.is_none_or(|count| number <= count)
    }

    fn aired_season(&self) -> Option<u32> {
        self.entry.numbering.first().map(|aired| aired.season)
    }

    fn is_of(&self, season: Option<u32>) -> bool {
        season.is_none_or(|season| {
            self.place.is_some_and(|(own, _)| own == season) || self.aired_season() == Some(season)
        })
    }
}

/// The ids linked to `from` within one story, itself included.
fn reach(entries: &HashMap<u64, Entry>, from: u64, along: &[Relation]) -> BTreeSet<u64> {
    // Links are not always there in both directions.
    let mut back: HashMap<u64, Vec<u64>> = HashMap::new();
    for entry in entries.values() {
        for link in entry.links.iter().filter(|l| along.contains(&l.relation)) {
            back.entry(link.id).or_default().push(entry.id);
        }
    }
    let mut seen = BTreeSet::new();
    let mut open = vec![from];
    while let Some(id) = open.pop() {
        let Some(entry) = entries.get(&id).filter(|_| !seen.contains(&id)) else {
            continue;
        };
        seen.insert(id);
        let ahead = entry.links.iter().filter(|l| along.contains(&l.relation));
        open.extend(ahead.map(|link| link.id));
        open.extend(back.get(&id).into_iter().flatten());
    }
    seen
}

const STORY: &[Relation] = &[
    Relation::Prequel,
    Relation::Sequel,
    Relation::Parent,
    Relation::SideStory,
];
const RUN: &[Relation] = &[Relation::Prequel, Relation::Sequel];

/// The stories of the anime series of a library.
pub fn stories(entries: &HashMap<u64, Entry>, shelves: &[Shelf]) -> Vec<Story> {
    let shelves: Vec<&Shelf> = shelves
        .iter()
        .filter(|shelf| shelf.series.kind == Kind::Anime)
        .collect();
    let mut groups: Vec<(i64, BTreeSet<u64>, Vec<&Shelf>)> = Vec::new();
    let mut unmatched = Vec::new();
    for shelf in shelves {
        let Some(id) = shelf.entry().filter(|id| entries.contains_key(id)) else {
            unmatched.push(shelf);
            continue;
        };
        let root = shelf.series.root_id;
        match groups
            .iter_mut()
            .find(|(own, ids, _)| *own == root && ids.contains(&id))
        {
            Some((_, _, shelves)) => shelves.push(shelf),
            None => groups.push((root, reach(entries, id, STORY), vec![shelf])),
        }
    }
    // A box of films has no entry of its own, but its files do.
    for shelf in unmatched {
        let home = groups.iter_mut().find(|(root, ids, _)| {
            let films = || ids.iter().filter_map(|id| entries.get(id));
            *root == shelf.series.root_id
                && shelf
                    .files
                    .iter()
                    .any(|file| named(file, films().filter(|e| !e.is_season())).is_some())
        });
        if let Some((_, _, shelves)) = home {
            shelves.push(shelf);
        }
    }
    groups
        .into_iter()
        .map(|(root, ids, shelves)| tell(entries, root, &ids, &shelves))
        .collect()
}

fn tell(
    entries: &HashMap<u64, Entry>,
    root_id: i64,
    ids: &BTreeSet<u64>,
    shelves: &[&Shelf],
) -> Story {
    let mut slots = lines(entries, ids);
    let mut lost: Vec<Spot> = Vec::new();
    let mut from_zero: HashSet<(usize, u32)> = HashSet::new();
    let mut as_aired: HashSet<usize> = HashSet::new();
    let mut groups = 0;
    for shelf in shelves {
        shelve(
            shelf,
            &mut slots,
            &mut lost,
            &mut from_zero,
            &mut as_aired,
            &mut groups,
        );
    }
    settle_ties(&mut slots, &mut lost);
    fill_breaks(&mut slots, &mut lost);
    place_specials(&mut slots, &mut lost);
    finish_run(&mut slots, &mut lost);
    set_strangers_apart(&mut slots, &mut lost, shelves);

    // Only what continues something the library has is part of the run.
    let matched: HashSet<u64> = shelves.iter().filter_map(|shelf| shelf.entry()).collect();
    let begun: HashSet<usize> = slots
        .iter()
        .filter(|slot| slot.place.is_some())
        .filter(|slot| !slot.held.is_empty() || matched.contains(&slot.entry.id))
        .map(|slot| slot.line)
        .collect();
    let parts: Vec<Part> = slots
        .iter()
        .map(|slot| {
            let (begun, aired) = (begun.contains(&slot.line), as_aired.contains(&slot.line));
            part(slot, begun, &from_zero, aired)
        })
        .collect();

    let mut sizes: Vec<(usize, i64)> = shelves
        .iter()
        .map(|shelf| (shelf.files.len(), shelf.series.id))
        .collect();
    sizes.sort_by_key(|(count, id)| (std::cmp::Reverse(*count), *id));
    let names: HashMap<&String, &String> = shelves
        .iter()
        .flat_map(|shelf| shelf.files.iter().map(|file| (&file.uid, &file.name)))
        .collect();
    let mut twice: Vec<Vec<String>> = Vec::new();
    for part in &parts {
        for files in part.held.values() {
            let mut cuts: BTreeMap<BTreeSet<String>, Vec<String>> = BTreeMap::new();
            for uid in files {
                // Two cuts of a film are one entry, but not the same thing.
                let cut = match part.role {
                    Role::Season => BTreeSet::new(),
                    _ => words(&naming::parse(names[uid]).title),
                };
                cuts.entry(cut).or_default().push(uid.clone());
            }
            twice.extend(cuts.into_values().filter(|files| files.len() > 1));
        }
    }
    let mut lost: Vec<&LibraryFile> = lost.iter().map(|spot| spot.file).collect();
    lost.sort_by(|a, b| (&a.item, &a.name).cmp(&(&b.item, &b.name)));
    let mut story = Story {
        key: shelves.iter().filter_map(|s| s.entry()).min().unwrap_or(0),
        root_id,
        title: String::new(),
        parts,
        series: sizes.iter().map(|(_, id)| *id).collect(),
        lost: lost.iter().map(|file| file.uid.clone()).collect(),
        twice,
    };
    let lead = story
        .parts
        .iter()
        .find(|part| part.role == Role::Season && part.series.is_some())
        .and_then(|part| story.home(part.line))
        .or_else(|| sizes.first().map(|(_, id)| *id));
    if let Some(shelf) = shelves.iter().find(|shelf| Some(shelf.series.id) == lead) {
        story.title.clone_from(&shelf.series.title);
    }
    story
}

/// Put the entries of a story in order and number the seasons of each run.
fn lines<'a>(entries: &'a HashMap<u64, Entry>, ids: &BTreeSet<u64>) -> Vec<Slot<'a>> {
    let mut own: Vec<&Entry> = ids.iter().filter_map(|id| entries.get(id)).collect();
    own.sort_by_key(|entry| (entry.start.unwrap_or((u32::MAX, 0, 0)), entry.id));
    let mut slots: Vec<Slot> = own
        .into_iter()
        .map(|entry| Slot {
            entry,
            line: usize::MAX,
            place: None,
            held: BTreeMap::new(),
        })
        .collect();
    let mut line = 0;
    while let Some(first) = slots.iter().find(|slot| slot.line == usize::MAX) {
        let run = reach(entries, first.entry.id, RUN);
        let own: Vec<usize> = (0..slots.len())
            .filter(|at| run.contains(&slots[*at].entry.id))
            .collect();
        let seasons: Vec<usize> = own
            .iter()
            .copied()
            .filter(|at| slots[*at].entry.is_season())
            .collect();
        // A show may go on as another: `Lanterns` ends, and `Lighthouse` tells
        // of the children. Everyone counts the seasons of each on their own.
        let mut shows: Vec<Vec<usize>> = Vec::new();
        for at in seasons {
            match shows.last_mut() {
                Some(show)
                    if goes_on(show.iter().map(|own| slots[*own].entry), slots[at].entry) =>
                {
                    show.push(at);
                }
                _ => shows.push(vec![at]),
            }
        }
        for show in &shows {
            let numbers = count_seasons(show.iter().map(|at| {
                let meta = &slots[*at].entry.meta;
                (meta.titles.as_slice(), meta.count)
            }));
            for (at, place) in show.iter().zip(numbers) {
                slots[*at].place = Some(place);
            }
        }
        // A film or special goes with the show that was on before it.
        for at in own {
            let show = shows.iter().rposition(|show| show[0] <= at).unwrap_or(0);
            slots[at].line = line + show;
        }
        line += shows.len().max(1);
    }
    slots
}

/// Whether `entry` goes on with a show, going by its name.
fn goes_on<'a>(mut show: impl Iterator<Item = &'a Entry>, entry: &Entry) -> bool {
    let best = |entry: &'a Entry| &entry.meta.titles[..entry.meta.titles.len().min(2)];
    let titles = || entry.meta.titles.iter().take(2);
    // Television counts on where only the name has changed.
    let anew = |own: &Aired| (own.season, own.number) == (1, 1);
    !entry.numbering.first().is_none_or(anew)
        || show.any(|own| {
            let known = best(own);
            titles().any(|title| {
                let same = known.iter().any(|own| layout::same_series(own, title));
                same || pack::is_sequel(title, known)
            })
        })
}

/// The first episode of a file that holds a few, given the last: 133 for
/// `Harbor_-_133-134`. A season before a dash, as in `S02-03`, is none.
fn first_of(name: &str, last: u32) -> Option<u32> {
    static RANGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|[^a-z0-9]|\de|[^a-z0-9]e)(\d{2,4})-e?(\d{2,4})(?:[^0-9]|$)").unwrap()
    });
    const MOST: u32 = 4;
    RANGE.captures_iter(name).find_map(|found| {
        let first: u32 = found[1].parse().ok()?;
        let fits = found[2].parse() == Ok(last) && first < last && last - first < MOST;
        fits.then_some(first)
    })
}

/// The season a file's name or folder says it is of.
fn stated(file: &LibraryFile) -> Option<u32> {
    let folder = || file.folder.rsplit('/').find_map(layout::season_of);
    naming::parse(&file.name).season.or_else(folder)
}

fn shelve<'a>(
    shelf: &'a Shelf,
    slots: &mut [Slot<'a>],
    lost: &mut Vec<Spot<'a>>,
    from_zero: &mut HashSet<(usize, u32)>,
    as_aired: &mut HashSet<usize>,
    groups: &mut usize,
) {
    let own = shelf
        .entry()
        .and_then(|id| slots.iter().position(|slot| slot.entry.id == id));
    let videos: Vec<&LibraryFile> = shelf
        .files
        .iter()
        .filter(|file| {
            !file.leftover && matches!(file.item, Some(Item::Film | Item::Episode { .. }))
        })
        .filter(|file| !file.folder.rsplit('/').any(layout::is_extras))
        .collect();
    // Whole films often lie among the extras of the show they belong to.
    for file in shelf.files.iter().filter(|file| is_beside(file)) {
        if let Some(at) = film_called(file, slots) {
            *groups += 1;
            slots[at].held.entry(1).or_default().push(Spot {
                file,
                series: shelf.series.id,
                group: *groups,
            });
        }
    }
    let mut runs: BTreeMap<Option<u32>, Vec<(u32, &LibraryFile)>> = BTreeMap::new();
    let film = own.filter(|at| slots[*at].place.is_none());
    for file in &videos {
        *groups += 1;
        let spot = Spot {
            file,
            series: shelf.series.id,
            group: *groups,
        };
        // The folder of one film holds that film, whatever number it carries.
        if let Some(at) = film.filter(|at| slots[*at].entry.meta.count.is_none_or(|n| n == 1))
            && videos.len() == 1
        {
            slots[at].held.entry(1).or_default().push(spot);
            continue;
        }
        if film.is_some() || own.is_none() || file.item == Some(Item::Film) {
            let films = slots.iter().filter(|slot| slot.place.is_none());
            if let Some(id) = named(file, films.map(|slot| slot.entry))
                && let Some(slot) = slots.iter_mut().find(|slot| slot.entry.id == id)
            {
                slot.held.entry(1).or_default().push(spot);
                continue;
            }
        }
        if let Some(Item::Episode { number, .. }) = file.item
            && own.is_some()
        {
            runs.entry(stated(file)).or_default().push((number, file));
        }
    }
    let Some(own) = own else { return };
    let line = slots[own].line;
    let several = runs.keys().flatten().count() > 1;
    for (season, run) in runs {
        *groups += 1;
        let ladder = schemes(slots, own, season, several);
        let fits = |scheme: Scheme| {
            let numbers: BTreeSet<u32> = run.iter().map(|(number, _)| *number).collect();
            let found = |number: &&u32| find(slots, line, own, scheme, season, **number).is_some();
            match scheme {
                Scheme::FromZero if !starts_at_zero(slots, line, season, &numbers) => 0,
                _ => numbers.iter().filter(found).count(),
            }
        };
        // The first of the best: they are in the order of how likely they are.
        let mut best: Option<(usize, Scheme)> = None;
        for scheme in &ladder {
            let count = fits(*scheme);
            if count > best.map_or(0, |(most, _)| most) {
                best = Some((count, *scheme));
            }
        }
        let main = best.map(|(_, scheme)| scheme);
        if main == Some(Scheme::FromZero) {
            from_zero.extend(season.map(|season| (line, season)));
        }
        if matches!(main, Some(Scheme::Aired | Scheme::AiredThrough)) {
            as_aired.insert(line);
        }
        let mut open = Vec::new();
        for (number, file) in run {
            let spot = Spot {
                file,
                series: shelf.series.id,
                group: *groups,
            };
            // One that slipped, such as `S03E49`, is read another way.
            let others = ladder
                .iter()
                .copied()
                .filter(|other| Some(*other) != main && *other != Scheme::FromZero);
            let place = main
                .into_iter()
                .chain(others)
                .find_map(|scheme| find(slots, line, own, scheme, season, number));
            match place {
                Some((at, last)) => {
                    // `133-134` is both of them.
                    let first = first_of(&file.name, number).unwrap_or(number);
                    for back in 0..=number - first {
                        if back < last {
                            slots[at].held.entry(last - back).or_default().push(spot);
                        }
                    }
                }
                None => open.push((number, spot)),
            }
        }
        for (number, spot) in open {
            // An episode 0 that its entry counts in, but nobody else.
            let first = slots.iter_mut().find(|slot| {
                slot.line == line
                    && slot
                        .place
                        .is_some_and(|(own, before)| Some(own) == season && before == 0)
            });
            match first {
                Some(slot) if number == 0 => {
                    let last = slot.entry.meta.count.unwrap_or(0);
                    let full = (1..last).all(|n| slot.held.contains_key(&n));
                    if last > 1 && full && !slot.held.contains_key(&last) {
                        slot.held.entry(last).or_default().push(spot);
                    }
                }
                _ if number == 0 => {}
                _ => lost.push(spot),
            }
        }
    }
}

/// The ways the files of one season may be numbered, the likeliest first.
fn schemes(slots: &[Slot], own: usize, season: Option<u32>, several: bool) -> Vec<Scheme> {
    let entry = &slots[own];
    let Some(season) = season else {
        return vec![Scheme::Own, Scheme::Through, Scheme::AiredThrough];
    };
    let later = entry
        .place
        .is_none_or(|(own, before)| own > 1 || before > 0);
    let mut ladder = vec![
        Scheme::Aired,
        Scheme::Entries,
        Scheme::FromZero,
        Scheme::AiredThrough,
        Scheme::Through,
    ];
    let says = |title: &String| {
        naming::parse(title).season == Some(season)
            || title
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| word == season.to_string())
    };
    let known = slots
        .iter()
        .any(|slot| slot.line == entry.line && slot.is_of(Some(season)));
    if season == 1 && later && !several {
        // The folder of a later entry, whose files start at one again.
        ladder.insert(0, Scheme::Own);
    } else if !known && entry.entry.meta.titles.iter().any(says) {
        ladder.push(Scheme::Own);
    }
    ladder
}

/// Where a number belongs in a scheme: the entry and the number in it.
fn find(
    slots: &[Slot],
    line: usize,
    own: usize,
    scheme: Scheme,
    season: Option<u32>,
    number: u32,
) -> Option<(usize, u32)> {
    let run = || {
        slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.line == line && slot.place.is_some())
    };
    let aired = |wanted: &dyn Fn(&Aired) -> bool| {
        run().find_map(|(at, slot)| {
            let within = slot.entry.numbering.iter().position(wanted)? as u32 + 1;
            slot.has(within).then_some((at, within))
        })
    };
    let by_entry = |number: u32| {
        run().find_map(|(at, slot)| {
            let (its, before) = slot.place?;
            let within = number.checked_sub(before)?;
            (Some(its) == season && slot.has(within)).then_some((at, within))
        })
    };
    match scheme {
        Scheme::Own => slots[own].has(number).then_some((own, number)),
        Scheme::Aired => aired(&|aired| Some(aired.season) == season && aired.number == number),
        Scheme::AiredThrough => aired(&|aired| {
            season.is_none_or(|season| season == aired.season) && aired.through == Some(number)
        }),
        Scheme::Entries => by_entry(number),
        Scheme::FromZero => by_entry(number + 1),
        Scheme::Through => {
            let mut before = 0;
            for (at, slot) in run() {
                if let Some(within) = number.checked_sub(before)
                    && slot.has(within)
                {
                    return slot.is_of(season).then_some((at, within));
                }
                before += slot.entry.meta.count?;
            }
            None
        }
    }
}

/// Whether a season runs from 0, with its last number one short of the count.
fn starts_at_zero(
    slots: &[Slot],
    line: usize,
    season: Option<u32>,
    numbers: &BTreeSet<u32>,
) -> bool {
    let last = numbers.last().map(|last| last + 1);
    numbers.contains(&0)
        && slots.iter().any(|slot| {
            let end = slot
                .place
                .filter(|(own, _)| slot.line == line && Some(*own) == season)
                .and_then(|(_, before)| Some(before + slot.entry.meta.count?));
            end.is_some() && end == last
        })
}

/// Where files of two seasons land on one number, the season that lies there
/// as a whole keeps it.
fn settle_ties<'a>(slots: &mut [Slot<'a>], lost: &mut Vec<Spot<'a>>) {
    let mut counts: HashMap<usize, HashMap<u64, usize>> = HashMap::new();
    for slot in slots.iter() {
        for spot in slot.held.values().flatten() {
            let own = counts.entry(spot.group).or_default();
            *own.entry(slot.entry.id).or_default() += 1;
        }
    }
    let at_home = |spot: &Spot, id: u64| {
        let own = &counts[&spot.group];
        own.values().all(|count| *count <= own[&id])
    };
    for slot in slots {
        let id = slot.entry.id;
        for spots in slot.held.values_mut().filter(|spots| spots.len() > 1) {
            if spots.iter().any(|spot| at_home(spot, id)) {
                lost.extend(spots.iter().filter(|spot| !at_home(spot, id)));
                spots.retain(|spot| at_home(spot, id));
            }
        }
    }
}

/// Whose name a file has, seen from the entry it was put under.
#[derive(PartialEq)]
enum Named {
    /// That of the entry or of the folder, or nothing that tells.
    Here,
    /// That of another entry, which has such a number too.
    Entry(usize),
    /// None that the show goes by.
    Nobody,
}

/// Another show, or a season that goes by a name of its own, may lie in a folder
/// below this one. Where its episodes land on those of the first, they are no
/// second copies of them: they go to the entry they are named after, if any.
fn set_strangers_apart<'a>(slots: &mut [Slot<'a>], lost: &mut Vec<Spot<'a>>, shelves: &[&Shelf]) {
    let names = |titles: &[String]| -> HashSet<String> {
        let both = |title: &String| [fold(title), fold(&naming::parse(title).title)];
        titles.iter().flat_map(both).collect()
    };
    let entries: Vec<HashSet<String>> = slots
        .iter()
        .map(|slot| names(&slot.entry.meta.titles))
        .collect();
    let folders: Vec<String> = shelves.iter().map(|own| own.series.title.clone()).collect();
    let folders = names(&folders);
    let titled = |spot: &Spot| fold(&naming::parse(&spot.file.name).title);
    let by_name = |at: usize, spot: &Spot| {
        let title = titled(spot);
        entries[at].contains(&title) || folders.contains(&title)
    };
    let named = |slots: &[Slot], at: usize, spot: &Spot| {
        let title = titled(spot);
        if title.is_empty() || spot.file.folder.is_empty() || by_name(at, spot) {
            return Named::Here;
        }
        match entries.iter().position(|names| names.contains(&title)) {
            // By the name of the show, a season or a high number says which.
            Some(_) if stated(spot.file).is_some() => Named::Here,
            Some(other) if slots[other].has(episode(spot)) => Named::Entry(other),
            Some(_) => Named::Here,
            None => Named::Nobody,
        }
    };
    let mut apart: HashSet<(i64, &str, String)> = HashSet::new();
    for (at, slot) in slots.iter().enumerate() {
        for spots in slot.held.values().filter(|spots| spots.len() > 1) {
            for spot in spots {
                // Only a name that is right shows that another one is not.
                let beside =
                    |other: &Spot| other.file.folder != spot.file.folder && by_name(at, other);
                if named(slots, at, spot) != Named::Here && spots.iter().any(beside) {
                    apart.insert((spot.series, &spot.file.folder, titled(spot)));
                }
            }
        }
    }
    if apart.is_empty() {
        return;
    }
    let mut going: Vec<(usize, u32, Spot, Named)> = Vec::new();
    for (at, slot) in slots.iter().enumerate() {
        for (number, spots) in &slot.held {
            for spot in spots {
                let to = named(slots, at, spot);
                let own = (spot.series, spot.file.folder.as_str(), titled(spot));
                if to != Named::Here && apart.contains(&own) {
                    going.push((at, *number, *spot, to));
                }
            }
        }
    }
    for (at, number, spot, to) in going {
        if let Some(spots) = slots[at].held.get_mut(&number) {
            spots.retain(|other| other.file.uid != spot.file.uid);
            if spots.is_empty() {
                slots[at].held.remove(&number);
            }
        }
        let known = |other: &Spot| other.file.uid == spot.file.uid;
        match to {
            Named::Entry(other) => {
                let there = slots[other].held.entry(episode(&spot)).or_default();
                if !there.iter().any(known) {
                    there.push(spot);
                }
            }
            _ if lost.iter().any(known) => {}
            _ => lost.push(spot),
        }
    }
}

fn episode(spot: &Spot) -> u32 {
    match spot.file.item {
        Some(Item::Episode { number, .. }) => number,
        _ => 0,
    }
}

/// A special between two seasons is often numbered on from the first of them:
/// `S02E11` after ten episodes. When as many are left over as there are
/// specials before the next season, they are it.
fn fill_breaks<'a>(slots: &mut [Slot<'a>], lost: &mut Vec<Spot<'a>>) {
    for at in 0..slots.len() {
        if slots[at].place.is_none() {
            continue;
        }
        let held = slots[at].held.values().flatten();
        let Some(last) = held.max_by_key(|spot| episode(spot)).copied() else {
            continue;
        };
        let mut breaks: Vec<usize> = Vec::new();
        let mut from = at;
        while let Some(next) = slots.iter().position(|slot| {
            let mut links = slots[from].entry.links.iter();
            links.any(|link| link.relation == Relation::Sequel && link.id == slot.entry.id)
                && slot.place.is_none()
                && slot.held.is_empty()
                && slot.entry.meta.count == Some(1)
                && slot.entry.format.as_deref() != Some("MOVIE")
        }) {
            if breaks.contains(&next) {
                break;
            }
            breaks.push(next);
            from = next;
        }
        let mut after: Vec<Spot> = lost
            .iter()
            .copied()
            .filter(|spot| spot.series == last.series && stated(spot.file) == stated(last.file))
            .filter(|spot| episode(spot) > episode(&last))
            .collect();
        after.sort_by_key(episode);
        let runs_on = (episode(&last) + 1..)
            .zip(&after)
            .all(|(number, spot)| episode(spot) == number);
        if !runs_on || after.len() != breaks.len() {
            continue;
        }
        for (at, spot) in breaks.into_iter().zip(after) {
            lost.retain(|other| other.file.uid != spot.file.uid);
            slots[at].held.entry(1).or_default().push(spot);
        }
    }
}

/// Whether a name says it is no part of the run: `S01E14 [OVA]`.
fn is_aside(name: &str) -> bool {
    words(name).iter().any(|word| {
        let word = word.trim_end_matches(|c: char| c.is_ascii_digit());
        matches!(word, "ova" | "oav" | "oad" | "sp" | "special" | "specials")
    })
}

/// The disc of a season often brings its special along, numbered on from the
/// last episode: `S01E14 [OVA]` after thirteen. When as many files are left
/// over as the specials beside the run have episodes, they are those.
fn place_specials<'a>(slots: &mut [Slot<'a>], lost: &mut Vec<Spot<'a>>) {
    let lines: BTreeSet<usize> = slots
        .iter()
        .filter(|slot| slot.place.is_some() && !slot.held.is_empty())
        .map(|slot| slot.line)
        .collect();
    for line in lines {
        let own = || slots.iter().filter(|slot| slot.line == line);
        let linked = |a: &Entry, b: &Entry| a.links.iter().any(|link| link.id == b.id);
        let open: Vec<(usize, u32)> = slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.place.is_none() && slot.held.is_empty())
            .filter(|(_, slot)| {
                matches!(slot.entry.format.as_deref(), Some("OVA" | "SPECIAL"))
                    && slot.entry.out() != Some(0)
            })
            .filter(|(_, slot)| {
                let entry = slot.entry;
                slot.line == line
                    || own().any(|own| linked(own.entry, entry) || linked(entry, own.entry))
            })
            // One of unknown length fits any number of files, so none.
            .map(|(at, slot)| (at, slot.entry.meta.count.unwrap_or(u32::MAX)))
            .collect();

        // How far each season of each folder goes.
        let mut ends: HashMap<(i64, Option<u32>), u32> = HashMap::new();
        for spot in own().flat_map(|slot| slot.held.values().flatten()) {
            let end = ends.entry((spot.series, stated(spot.file))).or_default();
            *end = episode(spot).max(*end);
        }
        let mut left: Vec<Spot> = lost
            .iter()
            .copied()
            .filter(|spot| ends.keys().any(|(series, _)| *series == spot.series))
            .collect();
        if left.iter().any(|spot| is_aside(&spot.file.name)) {
            left.retain(|spot| is_aside(&spot.file.name));
        }
        left.sort_by_key(|spot| (spot.series, stated(spot.file), episode(spot)));
        let runs_on = left.iter().all(|spot| {
            let end = ends.entry((spot.series, stated(spot.file))).or_default();
            *end += 1;
            is_aside(&spot.file.name) || episode(spot) == *end
        });
        let wanted = open.iter().fold(0u32, |sum, (_, n)| sum.saturating_add(*n));
        if !runs_on || left.is_empty() || left.len() != wanted as usize {
            continue;
        }
        let places = open.iter().flat_map(|(at, n)| (1..=*n).map(|n| (*at, n)));
        for ((at, number), spot) in places.zip(left) {
            lost.retain(|other| other.file.uid != spot.file.uid);
            slots[at].held.entry(number).or_default().push(spot);
        }
    }
}

/// A show that ends in specials is often numbered on through them, in files of
/// several episodes each. When as many are left over as specials, they are it.
fn finish_run<'a>(slots: &mut [Slot<'a>], lost: &mut Vec<Spot<'a>>) {
    let lines: BTreeSet<usize> = slots.iter().map(|slot| slot.line).collect();
    for line in lines {
        let own = |slot: &Slot| slot.line == line;
        let Some(last) = slots
            .iter()
            .rposition(|slot| own(slot) && slot.place.is_some())
        else {
            continue;
        };
        let held = slots[last].held.values().flatten();
        let Some((series, highest)) = held
            .map(|spot| (spot.series, episode(spot)))
            .max_by_key(|(_, n)| *n)
        else {
            continue;
        };
        let ends: Vec<usize> = (last + 1..slots.len())
            .filter(|at| own(&slots[*at]) && slots[*at].entry.out() != Some(0))
            .collect();
        let mut after: Vec<Spot> = lost
            .iter()
            .copied()
            .filter(|spot| spot.series == series && episode(spot) > highest)
            .collect();
        after.sort_by_key(episode);
        let free = ends.iter().all(|at| slots[*at].held.is_empty());
        if ends.is_empty() || !free || ends.len() != after.len() {
            continue;
        }
        // What calls itself a special is no film.
        let odd = ends.iter().zip(&after).any(|(at, spot)| {
            slots[*at].entry.format.as_deref() == Some("MOVIE") && is_aside(&spot.file.name)
        });
        if odd {
            continue;
        }
        for (at, spot) in ends.into_iter().zip(after) {
            lost.retain(|other| other.file.uid != spot.file.uid);
            slots[at].held.entry(1).or_default().push(spot);
        }
    }
}

fn part(slot: &Slot, main: bool, from_zero: &HashSet<(usize, u32)>, as_aired: bool) -> Part {
    let entry = slot.entry;
    let role = match slot.place {
        Some(_) if main => Role::Season,
        _ if entry.format.as_deref() == Some("MOVIE") => Role::Film,
        _ => Role::Side,
    };
    let missing: Vec<u32> = match entry.out() {
        Some(out) => (1..=out).filter(|n| !slot.held.contains_key(n)).collect(),
        // Still running without a date: only holes in between are certain.
        None => {
            let last = slot.held.keys().max().copied().unwrap_or(0);
            (1..last).filter(|n| !slot.held.contains_key(n)).collect()
        }
    };
    let numbering = &entry.numbering;
    let last = slot.held.keys().chain(&missing).max().copied().unwrap_or(0);
    let one_season = numbering
        .iter()
        .all(|own| own.season == numbering[0].season);
    // A list that ends early is carried on within a season, but nobody can say
    // where the next one would begin.
    let known = one_season || numbering.len() >= last as usize;
    let aired = numbering.first().filter(|_| as_aired && known);
    let (season, before) = match (aired, slot.place) {
        (Some(aired), Some(_)) => (Some(aired.season), aired.number.saturating_sub(1)),
        (_, None) => (None, 0),
        (_, Some((season, before))) => {
            let zero = u32::from(from_zero.contains(&(slot.line, season)));
            (Some(season), before.saturating_sub(zero))
        }
    };
    let as_released = |number: &u32| {
        let (season, before) = slot.place?;
        let (season, number) = match (aired, numbering.get(*number as usize - 1)) {
            (Some(_), Some(own)) => (own.season, own.number),
            (Some(first), None) => (first.season, first.number + number - 1),
            _ if from_zero.contains(&(slot.line, season)) => (season, before + number - 1),
            _ => (season, before + number),
        };
        Some(Item::Episode { season, number })
    };
    let mut homes: BTreeMap<i64, usize> = BTreeMap::new();
    for spot in slot.held.values().flatten() {
        *homes.entry(spot.series).or_default() += 1;
    }
    Part {
        id: entry.id,
        title: entry.title().to_owned(),
        titles: entry.meta.titles.iter().take(2).cloned().collect(),
        role,
        format: entry.format.clone(),
        year: entry.meta.year,
        status: entry.meta.status.clone(),
        count: entry.meta.count,
        next: entry.meta.next,
        season,
        before,
        wanted: missing.iter().filter_map(as_released).collect(),
        numbers: slot
            .held
            .keys()
            .chain(&missing)
            .filter_map(|number| Some((*number, as_released(number)?)))
            .collect(),
        aired: numbering.clone(),
        missing,
        held: slot
            .held
            .iter()
            .filter(|(_, spots)| !spots.is_empty())
            .map(|(number, spots)| {
                let files = spots.iter().map(|spot| spot.file.uid.clone()).collect();
                (*number, files)
            })
            .collect(),
        series: homes
            .into_iter()
            .max_by_key(|(_, count)| *count)
            .map(|(id, _)| id),
        line: slot.line,
    }
}

/// The entry a file is named after, when one is clearly the closest.
fn named<'a>(file: &LibraryFile, entries: impl Iterator<Item = &'a Entry>) -> Option<u64> {
    let mut own = words(&without_notes(&file.name));
    if let Some(Item::Episode { number, .. }) = file.item {
        // The place in a collection, which is no part of its name.
        own.retain(|word| word.parse() != Ok(number));
    }
    let mut found: Vec<(f64, u64)> = entries
        .map(|entry| {
            let close = |title: &String| {
                let title = words(title);
                let shared = own.intersection(&title).count() as f64;
                shared / (own.union(&title).count().max(1)) as f64
            };
            let best = entry.meta.titles.iter().map(close).fold(0.0, f64::max);
            (best, entry.id)
        })
        .collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    match found[..] {
        [(best, id)] if best >= 0.6 => Some(id),
        [(best, id), (next, _), ..] if best >= 0.6 && best - next >= 0.05 => Some(id),
        _ => None,
    }
}

/// Whether a video is kept apart from the episodes of its folder.
fn is_beside(file: &LibraryFile) -> bool {
    !file.leftover
        && naming::is_video_file(&file.name)
        && (matches!(file.item, Some(Item::Extra(_)))
            || file.folder.rsplit('/').any(layout::is_extras))
}

/// `Harbor Movie 2 - High Tide` without the place among its films, which would
/// be read as that of an episode. The name after it says which one it is.
fn uncounted(name: &str) -> Cow<'_, str> {
    static PLACE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)([ ._](?:movie|film|gekij[oō]u?-?ban))[ ._-]+\d{1,2}[ ._-]+(\p{L})")
            .unwrap()
    });
    PLACE.replace(name, "$1 $2")
}

/// The film or single special a file among the extras is. Its name has to be
/// the whole name of one, or the beginning no other shares, as `Harbor Gaiden`
/// of `Harbor Gaiden: The Long Night`.
fn film_called(file: &LibraryFile, slots: &[Slot]) -> Option<usize> {
    let counted = layout::is_counted_film(&file.name);
    let called = uncounted(&file.name);
    let parsed = naming::parse(&called);
    let bonus = slots
        .iter()
        .all(|slot| pack::is_bonus(&file.name, &slot.entry.meta.titles));
    if (parsed.is_episode() && !counted) || layout::is_credits(&file.name) || bonus {
        return None;
    }
    let name = film_title(&file.name)?;
    let is_called = |slot: &Slot| {
        let mut titles = slot.entry.meta.titles.iter();
        titles.any(|title| layout::same_series(title, &name))
    };
    if slots
        .iter()
        .any(|slot| slot.place.is_some() && is_called(slot))
    {
        return None;
    }
    let films: Vec<usize> = (0..slots.len())
        .filter(|at| {
            let entry = slots[*at].entry;
            let years = parsed.year.zip(entry.meta.year);
            slots[*at].place.is_none()
                && entry.meta.count.is_none_or(|count| count == 1)
                && entry.out() != Some(0)
                && years.is_none_or(|(own, its)| own.abs_diff(its) <= 1)
        })
        .collect();
    let mut whole = films.iter().filter(|at| is_called(&slots[**at]));
    if let Some(at) = whole.next() {
        return whole.next().is_none().then_some(*at);
    }
    let own = std::slice::from_ref(&name);
    let mut begun = films.iter().filter(|at| {
        let mut titles = slots[**at].entry.meta.titles.iter();
        titles.any(|title| pack::is_sequel(title, own))
    });
    if let Some(at) = begun.next() {
        return begun.next().is_none().then_some(*at);
    }
    // `Harbor OVA`, when the show has only the one.
    let ova = name.rsplit_once(' ').filter(|(_, last)| {
        let last = last.to_lowercase();
        matches!(last.as_str(), "ova" | "oad" | "oav")
    });
    if let Some((show, _)) = ova {
        let own = |slot: &Slot| {
            let mut titles = slot.entry.meta.titles.iter();
            slot.place.is_some() && titles.any(|title| layout::same_series(title, show))
        };
        let is_ova = |at: &&usize| slots[**at].entry.format.as_deref() == Some("OVA");
        let mut ovas = films.iter().filter(is_ova);
        let at = ovas.next().filter(|_| slots.iter().any(own))?;
        return ovas.next().is_none().then_some(*at);
    }
    let name = without_movie(&name)?;
    let mut called = films
        .iter()
        .filter(|at| is_film_named(slots[**at].entry, &name));
    let at = called.next()?;
    called.next().is_none().then_some(*at)
}

/// What the file of a film calls it, without its place among the films.
fn film_title(file: &str) -> Option<String> {
    let called = uncounted(file);
    if layout::is_counted_film(file) {
        return Some(naming::parse(&called).title);
    }
    let release = Release::parse(&called, Kind::Anime);
    Some(release.aliases.into_iter().next()?.title)
}

fn plain(title: &str) -> String {
    let words = title.split(|c: char| !c.is_alphanumeric());
    let words = words.filter(|word| !word.is_empty() && !word.eq_ignore_ascii_case("movie"));
    without_accents(&words.collect::<Vec<_>>().join(" "))
}

/// `Harbor Movie Deja Vu` is `Harbor: Déjà Vu` on AniList. `None` for a name
/// that does not say it is a film.
fn without_movie(name: &str) -> Option<String> {
    words(name).contains("movie").then(|| plain(name))
}

/// The name to look a film up by, when its file says that it is one.
pub fn film_name(file: &str) -> Option<String> {
    without_movie(&film_title(file)?)
}

/// Whether an entry is the film that [`film_name`] gave a name for.
pub fn is_film_named(entry: &Entry, name: &str) -> bool {
    let mut titles = entry.meta.titles.iter();
    entry.format.as_deref() == Some("MOVIE")
        && titles.any(|title| layout::same_series(&plain(title), name))
}

/// Release names leave them out.
fn without_accents(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|c| match c {
            'à'..='å' | 'ā' => 'a',
            'ç' => 'c',
            'è'..='ë' | 'ē' => 'e',
            'ì'..='ï' | 'ī' => 'i',
            'ñ' => 'n',
            'ò'..='ö' | 'ō' => 'o',
            'ù'..='ü' | 'ū' => 'u',
            c => c,
        })
        .collect()
}

fn words(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// A file name without its ending and what stands in square brackets.
fn without_notes(name: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let mut deep = 0u32;
    stem.chars()
        .filter(|c| {
            match c {
                '[' => deep += 1,
                ']' => deep = deep.saturating_sub(1),
                _ => return deep == 0,
            }
            false
        })
        .collect()
}

/// The entries of the story one belongs to: its seasons, films and specials.
pub fn around(entries: &HashMap<u64, Entry>, id: u64) -> BTreeSet<u64> {
    reach(entries, id, STORY)
}

/// The seasons of the show an entry belongs to, from its first one on.
pub fn seasons(entries: &HashMap<u64, Entry>, id: u64) -> Vec<pack::Season> {
    let slots = lines(entries, &reach(entries, id, RUN));
    slots
        .into_iter()
        .filter_map(|slot| {
            let (number, before) = slot.place?;
            Some(pack::Season {
                number,
                before,
                count: slot.entry.meta.count,
                titles: slot.entry.meta.titles.clone(),
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "story_tests.rs"]
mod tests;
