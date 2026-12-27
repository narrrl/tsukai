//! The collection as a whole: what is missing around each show, and putting
//! its folders in the order the owner chose.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tsukai_core::arrange::{self, Into, Layout, Move, Plan};
use tsukai_core::follow::Rule;
use tsukai_core::layout;
use tsukai_core::naming;
use tsukai_core::pack::{self, Pack, Season};
use tsukai_core::plan::TorrentFile;
use tsukai_core::release::{Item, Kind, Release, stated_seasons};
use tsukai_core::store::{FileState, Follow, LibraryFile, Series};
use tsukai_core::story::{self, Entry, Part, Role, Shelf, Story};

use crate::app::{App, now};
use crate::{anilist, numbering, propose, upkeep};

const DAY: i64 = 86_400;
/// Links lead from show to show; this is more than any library reaches.
const MAX_ENTRIES: usize = 3000;

/// Looking entries up, which takes a while the first time.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Progress {
    pub running: bool,
    pub error: Option<String>,
}

/// What the owner decided about the collection.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    /// How shows are laid out. `None` until it is chosen.
    pub layout: Option<Layout>,
    /// Shows laid out another way, by story.
    pub own: BTreeMap<u64, Layout>,
    /// Entries that are fine with what is there of them.
    pub enough: BTreeSet<u64>,
    /// Entries that are to have more than one file for a number.
    pub several: BTreeSet<u64>,
}

impl Choices {
    pub const KEY: &str = "collection";

    fn layout_of(&self, key: u64) -> Layout {
        let own = self.own.get(&key).copied();
        own.or(self.layout).unwrap_or_default()
    }
}

/// Whether every season gets a series folder of its own. So it is for what is
/// new until something else is chosen; what is there is left alone until then.
pub fn is_by_entry(app: &App) -> Result<bool> {
    let choices: Choices = app.store.setting(Choices::KEY)?.unwrap_or_default();
    Ok(choices
        .layout
        .is_none_or(|layout| layout == Layout::Entries))
}

/// Where a file of a release goes in a library with a folder for each entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Home {
    pub into: Into,
    /// What it is there, which may be numbered another way.
    pub item: Item,
}

/// A file of a release on its way into the library.
#[derive(Debug, Clone)]
pub struct Coming {
    pub index: usize,
    pub name: String,
    pub item: Item,
    /// The entry it is of, when that is not the one of the series it came for.
    pub entry: Option<u64>,
}

/// Where the chosen files of a release for `series` belong, by their index.
/// Those that are not named here stay with `series`, which need not be stored
/// yet.
pub async fn homes(app: &App, series: &Series, files: &[Coming]) -> Result<HashMap<usize, Home>> {
    let mut parts: BTreeMap<Option<u64>, Vec<&Coming>> = BTreeMap::new();
    for file in files {
        parts.entry(file.entry).or_default().push(file);
    }
    let mut homes = HashMap::new();
    for (entry, files) in parts {
        let Some(id) = entry else {
            homes.extend(homes_around(app, series, &files).await?);
            continue;
        };
        let here = app.store.all_series()?.into_iter().find(|own| {
            own.root_id == series.root_id && own.id != series.id && anilist_id(own) == Some(id)
        });
        let known = entries(app)?.remove(&id);
        let meta = known.context("look at the release again")?.meta;
        let title = meta.titles.first().cloned().unwrap_or_default();
        let into = match &here {
            Some(own) => Into::Series(own.id),
            None => Into::New {
                entry: id,
                title: title.clone(),
            },
        };
        let own = here.unwrap_or(Series {
            // None that is stored has such a number.
            id: -1,
            root_id: series.root_id,
            kind: series.kind,
            folder_uid: None,
            title,
            meta: Some(meta),
        });
        let mut found = homes_around(app, &own, &files).await?;
        for file in files {
            let mut home = found.remove(&file.index).unwrap_or_else(|| Home {
                into: into.clone(),
                item: file.item.clone(),
            });
            if home.into == Into::Series(own.id) {
                home.into = into.clone();
            }
            homes.insert(file.index, home);
        }
    }
    Ok(homes)
}

/// Find out what the parts of a release are that `series` does not explain, by
/// their names. AniList may know nothing of two shows belonging together, and
/// a number of a season would not say which show it is of. Gives the entry of
/// each file that is of another one, and puts its number right.
pub async fn tell_apart(
    app: &App,
    series: &Series,
    pack: &mut Pack,
    files: &[TorrentFile],
) -> Result<HashMap<usize, u64>> {
    let mut found = HashMap::new();
    let main = anilist_id(series);
    if series.kind != Kind::Anime || !is_by_entry(app)? || !app.settings()?.anilist {
        return Ok(found);
    }
    find_films(app, pack, files).await?;
    // The entries this is about, each with the names it goes by.
    let mut shows: Vec<(Option<u64>, Vec<String>)> = Vec::new();
    let mut own = vec![series.title.clone()];
    own.extend(series.meta.iter().flat_map(|meta| meta.titles.clone()));
    shows.push((None, own));
    for at in 0..pack.parts.len() {
        let part = &pack.parts[at];
        if part.sort != pack::Sort::Season || part.season.is_some() || part.name.is_empty() {
            continue;
        }
        let Some((id, titles)) = entry_called(app, &part.name).await? else {
            continue;
        };
        gather(app, BTreeSet::from([id])).await?;
        let known = seasons(app, id)?;
        let place = known.iter().find(|season| season.titles == titles);
        let (season, before) = place.map_or((1, 0), |own| (own.number, own.before));
        let count = place.and_then(|own| own.count);
        for entry in pack.entries.iter_mut().filter(|entry| entry.part == at) {
            let Some(number) = entry.number else { continue };
            let within = count.is_none_or(|count| number <= count);
            let number = number + if within { before } else { 0 };
            entry.item = Some(Item::Episode { season, number });
            found.insert(entry.index, id);
        }
        pack.parts[at].season = Some(season);
        shows.push((Some(id), titles));
    }
    if shows.len() == 1 {
        return Ok(found);
    }

    // The films and specials around all of them.
    if let Some(id) = main {
        gather(app, BTreeSet::from([id])).await?;
    }
    let known = entries(app)?;
    let ids = shows.iter().filter_map(|(id, _)| id.or(main));
    let near: BTreeSet<u64> = ids.flat_map(|id| story::around(&known, id)).collect();
    let single = |name: &str| {
        near.iter().copied().find(|id| {
            let entry = &known[id];
            let mut titles = entry.meta.titles.iter();
            !entry.is_season() && titles.any(|title| layout::same_series(title, name))
        })
    };
    let words = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    for entry in &mut pack.entries {
        let Some(file) = files.iter().find(|file| file.index == entry.index) else {
            continue;
        };
        // `Harbor Night Train/Harbor - 11b.mkv` is no eleventh episode.
        let folder = file.path.rsplit('/').nth(1).unwrap_or_default();
        let folder = naming::parse(folder).title;
        if let Some(id) = single(&folder).filter(|id| Some(*id) != main) {
            entry.item = layout::reads_as(Kind::Anime, None, file.name()).or(entry.item.take());
            found.insert(entry.index, id);
            continue;
        }
        if !matches!(entry.item, Some(Item::Extra(_))) {
            continue;
        }
        // Beside the show whose name it begins with.
        let name = words(&naming::parse(file.name()).title);
        let begins = shows.iter().filter_map(|(id, titles)| {
            let titles = titles.iter().map(|title| words(title));
            let fits = titles.filter(|title| !title.is_empty() && name.starts_with(title));
            Some((fits.map(|title| title.len()).max()?, *id))
        });
        if let Some((_, Some(id))) = begins.max_by_key(|(len, _)| *len) {
            found.insert(entry.index, id);
        }
    }
    Ok(found)
}

/// Look up the films of a release that nothing leads to. AniList links a film
/// that tells a season again as its summary, and those links are not followed:
/// nobody misses such a film. Once it is known, it goes where it belongs.
async fn find_films(app: &App, pack: &Pack, files: &[TorrentFile]) -> Result<()> {
    let known = entries(app)?;
    for entry in &pack.entries {
        if pack.parts[entry.part].sort != pack::Sort::Film || entry.item == Some(Item::Film) {
            continue;
        }
        let file = files.iter().find(|file| file.index == entry.index);
        let Some(name) = file.and_then(|file| story::film_name(file.name())) else {
            continue;
        };
        if known.values().any(|own| story::is_film_named(own, &name)) {
            continue;
        }
        let look = async {
            let found = app.anilist.search(&name, Kind::Anime).await?;
            let ids: Vec<u64> = found
                .iter()
                .filter(|found| found.format.as_deref() == Some("MOVIE"))
                .filter_map(|found| found.meta.anilist_id)
                .collect();
            if ids.is_empty() {
                return Ok(());
            }
            let found = app.anilist.entries(&ids).await?;
            for own in found.iter().filter(|own| story::is_film_named(own, &name)) {
                app.store.put_entry(own, now())?;
            }
            anyhow::Ok(())
        };
        if let Err(e) = look.await {
            // It is filed with the extras then, and can be moved later.
            tracing::warn!("the film {name:?} could not be looked up: {e:#}");
        }
    }
    Ok(())
}

/// The show that goes by a name, from what is known already or from AniList.
async fn entry_called(app: &App, name: &str) -> Result<Option<(u64, Vec<String>)>> {
    let called = |titles: &[String]| titles.iter().any(|own| layout::same_series(own, name));
    let known = entries(app)?.into_values();
    let known = known.filter(|entry| entry.is_season() && called(&entry.meta.titles));
    if let Some(entry) = known.min_by_key(|entry| entry.id) {
        return Ok(Some((entry.id, entry.meta.titles)));
    }
    let found = match app.anilist.identify(name, Kind::Anime).await {
        Ok(found) => found,
        Err(e) => {
            // Its season can still be said by hand.
            tracing::warn!("{name:?} could not be looked up: {e:#}");
            None
        }
    };
    Ok(found.and_then(|found| Some((found.meta.anilist_id?, found.meta.titles))))
}

/// Where files belong that came for a series or stand beside it. It is where
/// laying the show out would move them once they were filed.
async fn homes_around(
    app: &App,
    series: &Series,
    files: &[&Coming],
) -> Result<HashMap<usize, Home>> {
    let mut homes = HashMap::new();
    let choices: Choices = app.store.setting(Choices::KEY)?.unwrap_or_default();
    let by_entry = is_by_entry(app)?;
    let Some(entry) = anilist_id(series).filter(|_| {
        let ever = by_entry || choices.own.values().any(|own| *own == Layout::Entries);
        ever && series.kind == Kind::Anime
    }) else {
        return Ok(homes);
    };
    if !app.settings()?.anilist {
        return Ok(homes);
    }
    if let Err(e) = gather(app, BTreeSet::from([entry])).await {
        // They can still be moved later.
        tracing::warn!("the seasons around {:?} are not known: {e:#}", series.title);
    }
    let (_, mut shelves) = tell(app)?;
    let at = shelves.iter().position(|own| own.series.id == series.id);
    let at = at.unwrap_or_else(|| {
        shelves.push(Shelf {
            series: series.clone(),
            files: Vec::new(),
        });
        shelves.len() - 1
    });
    let uid = |index: usize| format!("coming:{index}");
    for Coming {
        index, name, item, ..
    } in files
    {
        // As in one folder for the show, which keeps the seasons apart.
        let rule = Rule {
            season: Some(1),
            group: Release::parse(name, series.kind).group,
            ..Rule::default()
        };
        let Some(place) = layout::place(&rule, &series.title, item, name) else {
            continue;
        };
        shelves[at].files.push(LibraryFile {
            uid: uid(*index),
            parent_uid: String::new(),
            folder: match place.shelf {
                layout::Shelf::Season(season) => layout::season_folder(season),
                layout::Shelf::Extras => layout::EXTRAS.to_owned(),
                layout::Shelf::Within(folder) => folder,
                layout::Shelf::Series => String::new(),
            },
            name: place.name,
            size: 0,
            item: Some(item.clone()),
            group: rule.group,
            height: None,
            version: 1,
            leftover: false,
        });
    }
    let stories = story::stories(&entries(app)?, &shelves).into_iter();
    let Some(story) = stories
        .filter(|story| story.series.contains(&series.id))
        .max_by_key(|story| story.parts.len())
    else {
        return Ok(homes);
    };
    let own = choices.own.get(&story.key);
    if !own.map_or(by_entry, |own| *own == Layout::Entries) {
        return Ok(homes);
    }
    let mut plan = arrange::plan(&story, &shelves, &[], Layout::Entries);
    for Coming { index, .. } in files {
        let Some(at) = plan.moves.iter().position(|step| step.uid == uid(*index)) else {
            continue;
        };
        let step = plan.moves.swap_remove(at);
        let name = step.rename.as_ref().unwrap_or(&step.name);
        if let Some(item) = layout::reads_as(Kind::Anime, None, name) {
            let into = step.into;
            homes.insert(*index, Home { into, item });
        }
    }
    Ok(homes)
}

/// Look up what is known of the library. The entries come first: a page waits
/// for them, while covers take their time. Series matched on the way have
/// theirs fetched after that.
pub async fn describe(app: &App) -> Result<()> {
    refresh(app).await?;
    upkeep::describe(app).await?;
    refresh(app).await
}

/// Fetch the entries around everything in the library, and refresh old ones.
pub async fn refresh(app: &App) -> Result<()> {
    let settings = app.settings()?;
    if !settings.anilist || std::mem::replace(&mut app.collecting.lock().running, true) {
        return Ok(());
    }
    let result = match look_up(app).await {
        Ok(()) if settings.numbering => number(app).await,
        result => result,
    };
    *app.collecting.lock() = Progress {
        running: false,
        error: result.as_ref().err().map(|e| format!("{e:#}")),
    };
    result
}

/// How long an entry stays good: one that has ended hardly changes.
fn is_old(entry: &Entry, at: i64) -> bool {
    let settled = entry.meta.status.as_deref() == Some("FINISHED");
    now() - at > if settled { 30 * DAY } else { DAY }
}

async fn look_up(app: &App) -> Result<()> {
    let own: BTreeSet<u64> = app
        .store
        .all_series()?
        .iter()
        .filter(|series| series.kind == Kind::Anime)
        .filter_map(|series| series.meta.as_ref()?.anilist_id)
        .collect();
    gather(app, own).await?;
    match_by_files(app)?;
    look_up_films(app).await
}

/// Fetch entries and all that is linked with them, except what is known well
/// enough.
pub async fn gather(app: &App, mut open: BTreeSet<u64>) -> Result<()> {
    let known = app.store.entries()?;
    let mut links: HashMap<u64, Vec<u64>> = HashMap::new();
    let mut asked: BTreeSet<u64> = BTreeSet::new();
    while !open.is_empty() && asked.len() < MAX_ENTRIES {
        let mut ask = Vec::new();
        for id in std::mem::take(&mut open) {
            asked.insert(id);
            match known.get(&id) {
                Some(known) if !is_old(&known.entry, known.fetched_at) => {
                    let next = known.entry.links.iter().map(|link| link.id);
                    links.insert(id, next.collect());
                }
                _ => ask.push(id),
            }
        }
        for ids in ask.chunks(anilist::BATCH) {
            for entry in app.anilist.entries(ids).await? {
                app.store.put_entry(&entry, now())?;
                links.insert(entry.id, entry.links.iter().map(|link| link.id).collect());
            }
        }
        let next = links.values().flatten();
        open = next.filter(|id| !asked.contains(id)).copied().collect();
    }
    Ok(())
}

/// A folder whose name says nothing to AniList is matched by what is in it,
/// when that is of one entry throughout.
fn match_by_files(app: &App) -> Result<()> {
    let (stories, shelves) = tell(app)?;
    let mut known = app.store.entries()?;
    for shelf in shelves.iter().filter(|s| anilist_id(&s.series).is_none()) {
        let id = shelf.series.id;
        let Some(story) = stories.iter().find(|story| story.series.contains(&id)) else {
            continue;
        };
        let videos = shelf.files.iter().filter(|file| {
            !file.leftover && matches!(file.item, Some(Item::Film | Item::Episode { .. }))
        });
        let own: BTreeSet<Option<u64>> = videos
            .map(|file| story.place_of(&file.uid).map(|(part, _)| part.id))
            .collect();
        if own.len() == 1
            && let Some(Some(entry)) = own.first()
            && let Some(known) = known.remove(entry)
        {
            app.store.set_meta(id, Some(&known.entry.meta))?;
        }
    }
    Ok(())
}

/// Names of films in boxes that were looked up, found or not.
const FILMS: &str = "films";

/// Films that only share a folder have nothing that leads to them, so each is
/// looked up by its own name, once.
async fn look_up_films(app: &App) -> Result<()> {
    let mut asked: BTreeSet<String> = app.store.setting(FILMS)?.unwrap_or_default();
    let (stories, shelves) = tell(app)?;
    let boxes = boxes(&stories, &shelves, &app.store.follows()?);
    for (shelf, _) in boxes.iter().filter(|(_, story)| story.is_none()) {
        for (_, name) in arrange::boxed(shelf) {
            if asked.contains(&name) {
                continue;
            }
            let found = app.anilist.search(&name, Kind::Anime).await?;
            let own = found.iter().filter(|found| {
                let mut titles = found.meta.titles.iter();
                titles.any(|title| layout::same_series(title, &name))
            });
            let ids: Vec<u64> = own.filter_map(|found| found.meta.anilist_id).collect();
            if !ids.is_empty() {
                for entry in app.anilist.entries(&ids).await? {
                    app.store.put_entry(&entry, now())?;
                }
            }
            asked.insert(name);
            app.store.set_setting(FILMS, &asked)?;
        }
    }
    Ok(())
}

/// Folders without an entry of their own that hold several films, and the show
/// they belong to, if they do.
fn boxes(stories: &[Story], shelves: &[Shelf], follows: &[Follow]) -> Vec<(Shelf, Option<Story>)> {
    shelves
        .iter()
        .filter(|shelf| anilist_id(&shelf.series).is_none())
        .filter(|shelf| !follows.iter().any(|own| own.series_id == shelf.series.id))
        .filter(|shelf| !arrange::boxed(shelf).is_empty())
        .map(|shelf| {
            let mut own = stories.iter();
            let story = own.find(|story| story.series.contains(&shelf.series.id));
            (shelf.clone(), story.cloned())
        })
        .collect()
}

fn anilist_id(series: &Series) -> Option<u64> {
    series.meta.as_ref()?.anilist_id
}

/// Ask how television numbers the seasons the library is about.
async fn number(app: &App) -> Result<()> {
    let known = app.store.entries()?;
    let (stories, _) = tell(app)?;
    let seasons = stories
        .iter()
        .flat_map(|story| &story.parts)
        .filter(|part| part.role == Role::Season)
        .filter_map(|part| known.get(&part.id));
    for season in seasons {
        let old = season.numbered_at.is_none_or(|at| {
            // Few shows change once they are numbered.
            is_old(&season.entry, at + 2 * DAY)
        });
        if old {
            let id = season.entry.id;
            let found = app.numbering.of(id).await?;
            app.store.set_numbering(id, &found, now())?;
            tokio::time::sleep(numbering::SPACING).await;
        }
    }
    Ok(())
}

fn entries(app: &App) -> Result<HashMap<u64, Entry>> {
    let known = app.store.entries()?.into_iter();
    Ok(known.map(|(id, known)| (id, known.entry)).collect())
}

fn tell(app: &App) -> Result<(Vec<Story>, Vec<Shelf>)> {
    let mut shelves = Vec::new();
    for series in app.store.all_series()? {
        if series.kind == Kind::Anime {
            let files = app.store.files(series.id)?;
            shelves.push(Shelf { series, files });
        }
    }
    Ok((story::stories(&entries(app)?, &shelves), shelves))
}

/// The seasons of a show from its very first one on, whichever of them its
/// folder is matched with. Empty when they have not been looked up.
pub fn seasons(app: &App, id: u64) -> Result<Vec<Season>> {
    Ok(story::seasons(&entries(app)?, id))
}

/// The names an entry goes by. None when it has not been looked up.
pub fn titles_of(app: &App, id: u64) -> Result<Vec<String>> {
    let entry = entries(app)?.remove(&id);
    Ok(entry.map(|entry| entry.meta.titles).unwrap_or_default())
}

/// Where the library has something of each entry, or waits for it.
pub fn held(app: &App) -> Result<HashMap<u64, i64>> {
    let mut held = HashMap::new();
    for part in tell(app)?.0.into_iter().flat_map(|story| story.parts) {
        if let Some(series) = part.series {
            held.insert(part.id, series);
        }
    }
    for follow in app.store.follows()? {
        if let Some(waiting) = &follow.rule.waits {
            held.entry(waiting.entry).or_insert(follow.series_id);
        }
    }
    Ok(held)
}

/// Every episode the library has of the run a series belongs to, in whichever
/// folder it lies, as releases number them.
pub fn held_around(app: &App, series: i64) -> Result<BTreeSet<Item>> {
    let Some(story) = story_of(app, series)? else {
        return Ok(BTreeSet::new());
    };
    let entry = app.store.series(series)?;
    let entry = entry.as_ref().and_then(anilist_id);
    let lines: BTreeSet<usize> = story
        .parts
        .iter()
        .filter(|part| part.role == Role::Season)
        .filter(|part| part.series == Some(series) || Some(part.id) == entry)
        .map(|part| part.line)
        .collect();
    let seasons = story.parts.iter().filter(|part| part.role == Role::Season);
    Ok(seasons
        .filter(|part| lines.contains(&part.line))
        .flat_map(|part| part.held.keys().filter_map(|number| part.item(*number)))
        .collect())
}

/// The story a series is part of. None when AniList knows nothing of it.
pub fn story_of(app: &App, series: i64) -> Result<Option<Story>> {
    let stories = tell(app)?.0.into_iter();
    Ok(stories
        .filter(|story| story.series.contains(&series))
        .max_by_key(|story| story.parts.len()))
}

/// Files that count in a way nobody knows leave it open what is missing.
fn is_unclear(story: &Story) -> bool {
    story.lost.len() > 2
}

/// What seasons lack that the library has begun, by series. A series that is
/// not in it is one AniList knows nothing of.
pub fn missing(app: &App) -> Result<HashMap<i64, Vec<Item>>> {
    let choices: Choices = app.store.setting(Choices::KEY)?.unwrap_or_default();
    let mut out: HashMap<i64, Vec<Item>> = HashMap::new();
    for story in tell(app)?.0 {
        for series in &story.series {
            out.entry(*series).or_default();
        }
        if is_unclear(&story) {
            continue;
        }
        for part in story.parts {
            if let Some(series) = part.series.filter(|_| !choices.enough.contains(&part.id)) {
                out.entry(series).or_default().extend(part.wanted);
            }
        }
    }
    Ok(out)
}

/// A file as the collection lists it.
#[derive(Debug, Serialize)]
pub struct Listed {
    series: i64,
    folder: String,
    name: String,
    size: u64,
    group: Option<String>,
    height: Option<u32>,
}

#[derive(Debug, Serialize)]
pub struct Told {
    #[serde(flatten)]
    story: Story,
    layout: Layout,
    /// Files that would move for the layout it is to have.
    moves: usize,
    /// The same for either one, to choose by.
    by_seasons: usize,
    by_entries: usize,
    /// Too many of its files fit nowhere for saying what is missing.
    unclear: bool,
    /// What is left behind by broken copies.
    leftovers: Vec<String>,
    /// The files named above, by id.
    files: HashMap<String, Listed>,
    /// The group most of its files are from.
    group: Option<String>,
    /// The folder downloads for the run go to, by entry. A season that is still
    /// to get a series of its own has none.
    into: HashMap<u64, i64>,
    /// Seasons with something on its way.
    coming: BTreeSet<u64>,
    /// Folders that players take for another show by their names.
    renames: Vec<Rename>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Rename {
    series: i64,
    from: String,
    to: String,
}

/// Where an entry stands in its show, for finding the right releases of it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Place {
    /// The season it is, counted from the first of its show.
    season: Option<u32>,
    /// Episodes of that season before its first.
    before: u32,
    /// What its folder is to be called, beside those there are.
    pub folder: Option<String>,
    /// What of it is out and not here, as releases number it.
    wanted: Vec<Item>,
    /// How many it has, when that is known.
    #[serde(skip)]
    count: Option<u32>,
    /// What the show is called, whichever season it is.
    #[serde(skip)]
    pub show: Vec<String>,
    /// The series of its show, when that has the seasons in one folder.
    #[serde(skip)]
    pub into: Option<(i64, String)>,
    /// The group the season before it is from.
    #[serde(skip)]
    pub group: Option<String>,
}

impl Place {
    /// What to search for besides the entry's own names. Groups mostly write
    /// the name of the show and the number of the season. Each is a name and
    /// what goes with it.
    pub fn searches(&self) -> Vec<(String, String)> {
        let Some(season) = self.season else {
            return Vec::new();
        };
        let mut names: Vec<&String> = Vec::new();
        for name in &self.show {
            // Every word is looked for, so the shorter name finds the longer.
            let known = names.iter().any(|own| {
                let own = std::slice::from_ref(*own);
                layout::same_series(&own[0], name) || pack::is_sequel(name, own)
            });
            if !known {
                names.push(name);
            }
        }
        let names = names.into_iter().take(2);
        names
            .flat_map(|name| {
                [format!("Season {season}"), format!("S{season:02}")]
                    .map(|rest| (name.clone(), rest))
            })
            .collect()
    }

    /// Whether a release under the name of the show holds any of this entry.
    pub fn is_in(&self, title: &str) -> bool {
        let release = Release::parse(title, Kind::Anime);
        let named = release.aliases.iter().any(|alias| {
            let same = |own: &String| layout::same_series(own, &alias.title);
            self.show.iter().any(same) || pack::is_sequel(&alias.title, &self.show)
        });
        let Some(season) = self.season.filter(|_| named) else {
            return false;
        };
        match propose::stated_item(title, &release, Kind::Anime) {
            Some(Item::Episode {
                season: own,
                number,
            }) => {
                let last = self.count.map_or(u32::MAX, |count| self.before + count);
                own == season && (self.before + 1..=last).contains(&number)
            }
            _ => stated_seasons(title, &release).contains(&season),
        }
    }

    /// Whether this is where its show begins.
    pub fn is_first(&self) -> bool {
        self.season == Some(1) && self.before == 0
    }
}

/// Whether a release is of later seasons and holds nothing of the first, going
/// by the number it states or the name it has.
pub fn is_later(title: &str, seasons: &[Season]) -> bool {
    let release = Release::parse(title, Kind::Anime);
    let stated = stated_seasons(title, &release);
    let later = |name: &str| pack::season_named(name, seasons).is_some_and(|own| own.number > 1);
    match stated.is_empty() {
        true => {
            !release.aliases.is_empty() && release.aliases.iter().all(|alias| later(&alias.title))
        }
        false => !stated.contains(&1),
    }
}

/// Later seasons in folders of their own whose names lead away from the first.
fn renames(story: &Story, shelves: &[Shelf]) -> Vec<Rename> {
    let find = |id: i64| shelves.iter().find(|shelf| shelf.series.id == id);
    let title = |id: i64| find(id).map(|shelf| shelf.series.title.clone());
    let seasons = story.parts.iter().filter(|part| part.role == Role::Season);
    seasons
        .filter_map(|part| {
            let own = &find(part.series?)?.series;
            let first = title(story.home(part.line)?)?;
            if anilist_id(own) != Some(part.id) || story::beside(&own.title, &first) == own.title {
                return None;
            }
            let to = layout::clean_name(&story.folder_name(part, title))?;
            let taken = shelves.iter().any(|shelf| shelf.series.title == to);
            (!taken).then(|| Rename {
                series: own.id,
                from: own.title.clone(),
                to,
            })
        })
        .collect()
}

pub fn place_of(app: &App, id: u64) -> Result<Option<Place>> {
    let (stories, shelves) = tell(app)?;
    if let Some(place) = place_among(app, id, stories, &shelves)? {
        return Ok(Some(place));
    }
    // Nothing of its show is here, but which season it is can be told as well.
    let entries = entries(app)?;
    let Some(entry) = entries.get(&id) else {
        return Ok(None);
    };
    let alone = [Shelf {
        series: Series {
            id: 0,
            root_id: 0,
            kind: Kind::Anime,
            folder_uid: None,
            title: entry.title().to_owned(),
            meta: Some(entry.meta.clone()),
        },
        files: Vec::new(),
    }];
    let place = place_among(app, id, story::stories(&entries, &alone), &alone)?;
    // All of it is, so there is no part of a release to point at.
    Ok(place.map(|place| Place {
        wanted: Vec::new(),
        ..place
    }))
}

fn place_among(
    app: &App,
    id: u64,
    stories: Vec<Story>,
    shelves: &[Shelf],
) -> Result<Option<Place>> {
    for story in stories {
        let part = |part: &&Part| part.id == id && part.role == Role::Season;
        let Some(part) = story.parts.iter().find(part) else {
            continue;
        };
        let run = story.parts.iter().filter(|own| own.line == part.line);
        let first = run.clone().find(|own| own.role == Role::Season);
        // The folder of its show has the name people know it by.
        let named = story.home(part.line).and_then(|id| {
            let shelf = shelves.iter().find(|shelf| shelf.series.id == id)?;
            Some(shelf.series.title.clone())
        });
        let title = |id: i64| {
            let shelf = shelves.iter().find(|shelf| shelf.series.id == id);
            shelf.map(|shelf| shelf.series.title.clone())
        };
        let choices: Choices = app.store.setting(Choices::KEY)?.unwrap_or_default();
        let home = story.home(part.line).zip(named.clone());
        let last = run
            .clone()
            .filter(|own| own.id != id && own.role == Role::Season && !own.held.is_empty())
            .max_by_key(|own| (own.season, own.before));
        let held: BTreeSet<&String> = last
            .iter()
            .flat_map(|last| last.held.values().flatten())
            .collect();
        let files = shelves.iter().flat_map(|shelf| &shelf.files);
        let groups = files
            .filter(|file| held.contains(&file.uid))
            .filter_map(|file| file.group.clone());
        return Ok(Some(Place {
            into: home.filter(|_| choices.layout_of(story.key) == Layout::Seasons),
            group: propose::usual(groups),
            season: part.season,
            before: part.before,
            folder: layout::clean_name(&story.folder_name(part, title)),
            wanted: part.wanted.clone(),
            count: part.count,
            show: named
                .iter()
                .chain(first.iter().flat_map(|first| &first.titles))
                .cloned()
                .collect(),
        }));
    }
    Ok(None)
}

#[derive(Debug, Serialize)]
pub struct Collection {
    pub anilist: bool,
    pub numbering: bool,
    pub progress: Progress,
    pub choices: Choices,
    pub stories: Vec<Told>,
    /// Folders of films that have nothing to do with each other.
    pub boxes: Vec<Films>,
    /// Series without an entry, which nothing can be said about.
    pub unmatched: Vec<(i64, String)>,
    /// Series whose entry has not been looked up yet.
    pub pending: Vec<(i64, String)>,
    /// Series of one library matched with the same entry, so all but one of
    /// them may be wrong.
    pub shared: Vec<Vec<(i64, String)>>,
}

#[derive(Debug, Serialize)]
pub struct Films {
    series: i64,
    title: String,
    /// The films it is known of which they are, and how many there are.
    known: usize,
    all: usize,
    /// Whether they are among the moves of their show already.
    listed: bool,
}

pub fn collection(app: &App) -> Result<Collection> {
    let settings = app.settings()?;
    let choices: Choices = app.store.setting(Choices::KEY)?.unwrap_or_default();
    let (stories, shelves) = tell(app)?;
    let follows = app.store.follows()?;
    // What was begun and given up again leaves a name, which is no place yet.
    let mut bare = BTreeSet::new();
    let mut fetched: HashMap<i64, BTreeSet<Item>> = HashMap::new();
    for shelf in &shelves {
        let id = shelf.series.id;
        if app.store.is_bare(id)? {
            bare.insert(id);
        }
        let here: BTreeSet<&Item> = shelf.files.iter().filter_map(|f| f.item.as_ref()).collect();
        let mut all = app.store.library(id)?;
        all.retain(|item, _| !here.contains(item));
        fetched.insert(id, all.into_keys().collect());
    }
    let told: BTreeSet<i64> = stories
        .iter()
        .flat_map(|story| story.series.iter().copied())
        .collect();
    let known = entries(app)?;
    let boxes: Vec<Films> = boxes(&stories, &shelves, &follows)
        .iter()
        .map(|(shelf, story)| Films {
            series: shelf.series.id,
            title: shelf.series.title.clone(),
            known: arrange::unbox(shelf, &known, story.as_ref()).moves.len(),
            all: arrange::boxed(shelf).len(),
            listed: story
                .as_ref()
                .is_some_and(|story| choices.layout_of(story.key) == Layout::Entries),
        })
        .filter(|films| films.known > 0)
        .collect();
    let (pending, unmatched): (Vec<&Shelf>, Vec<&Shelf>) = shelves
        .iter()
        .filter(|shelf| !told.contains(&shelf.series.id))
        .filter(|shelf| boxes.iter().all(|films| films.series != shelf.series.id))
        .partition(|shelf| anilist_id(&shelf.series).is_some());
    let named = |shelves: Vec<&Shelf>| {
        let own = shelves.into_iter().map(|shelf| &shelf.series);
        own.map(|series| (series.id, series.title.clone()))
            .collect()
    };
    let (pending, unmatched) = (named(pending), named(unmatched));
    let mut matched: BTreeMap<(i64, u64), Vec<(i64, String)>> = BTreeMap::new();
    for shelf in shelves.iter().filter(|shelf| !shelf.files.is_empty()) {
        if let Some(entry) = anilist_id(&shelf.series) {
            let own = matched.entry((shelf.series.root_id, entry)).or_default();
            own.push((shelf.series.id, shelf.series.title.clone()));
        }
    }
    let shared = matched.into_values().filter(|own| own.len() > 1).collect();
    let stories = stories
        .into_iter()
        .map(|mut story| {
            let count = |layout| {
                arrange::plan(&story, &shelves, &follows, layout)
                    .moves
                    .len()
            };
            let layout = choices.layout_of(story.key);
            let (moves, by_seasons, by_entries) = (
                count(layout),
                count(Layout::Seasons),
                count(Layout::Entries),
            );
            let several: BTreeSet<&String> = story
                .parts
                .iter()
                .filter(|part| choices.several.contains(&part.id))
                .flat_map(|part| part.held.values().flatten())
                .collect();
            let twice = std::mem::take(&mut story.twice);
            let twice: Vec<Vec<String>> = twice
                .into_iter()
                .filter(|files| !files.iter().any(|file| several.contains(file)))
                .collect();
            story.twice = twice;
            let own = shelves
                .iter()
                .filter(|shelf| story.series.contains(&shelf.series.id));
            let files = || {
                let own = own.clone();
                own.flat_map(|shelf| shelf.files.iter().map(|file| (shelf.series.id, file)))
            };
            let leftovers: Vec<String> = files()
                .filter(|(_, file)| file.leftover)
                .map(|(_, file)| file.uid.clone())
                .collect();
            let named: BTreeSet<&String> = story
                .twice
                .iter()
                .flatten()
                .chain(&story.lost)
                .chain(&leftovers)
                .collect();
            let listed = files()
                .filter(|(_, file)| named.contains(&file.uid))
                .map(|(series, file)| (file.uid.clone(), list(series, file)))
                .collect();
            let into: HashMap<u64, i64> = story
                .parts
                .iter()
                .filter(|part| part.role == Role::Season)
                .filter_map(|part| {
                    let matched = |id: u64| {
                        let mut own = own.clone();
                        let shelf = own.find(|shelf| {
                            anilist_id(&shelf.series) == Some(id)
                                && !bare.contains(&shelf.series.id)
                        });
                        shelf.map(|shelf| shelf.series.id)
                    };
                    let home = part.series.or_else(|| matched(part.id));
                    let home = match layout {
                        // A season on its own gets a folder on its own.
                        Layout::Entries => home,
                        // The folder of the show may still be empty.
                        _ => home.or_else(|| story.home(part.line)).or_else(|| {
                            let run = story.parts.iter().filter(|own| own.line == part.line);
                            run.filter(|own| own.role == Role::Season)
                                .find_map(|own| matched(own.id))
                        }),
                    };
                    Some((part.id, home?))
                })
                .collect();
            let coming = story
                .parts
                .iter()
                .filter(|part| {
                    let Some(home) = into.get(&part.id) else {
                        return false;
                    };
                    let coming = &fetched[home];
                    // On its own, whatever comes is of it, however it is numbered.
                    let alone = own.clone().any(|shelf| {
                        shelf.series.id == *home
                            && shelf.files.is_empty()
                            && anilist_id(&shelf.series) == Some(part.id)
                    });
                    (alone && !coming.is_empty())
                        || part.wanted.iter().any(|item| coming.contains(item))
                })
                .map(|part| part.id)
                .collect();
            Told {
                coming,
                renames: match layout {
                    Layout::Entries => renames(&story, &shelves),
                    _ => Vec::new(),
                },
                unclear: is_unclear(&story),
                group: propose::usual(files().filter_map(|(_, file)| file.group.clone())),
                layout,
                moves,
                by_seasons,
                by_entries,
                leftovers,
                files: listed,
                into,
                story,
            }
        })
        .collect();
    Ok(Collection {
        anilist: settings.anilist,
        numbering: settings.numbering,
        progress: app.collecting.lock().clone(),
        choices,
        stories,
        boxes,
        unmatched,
        pending,
        shared,
    })
}

fn list(series: i64, file: &LibraryFile) -> Listed {
    Listed {
        series,
        folder: file.folder.clone(),
        name: file.name.clone(),
        size: file.size,
        group: file.group.clone(),
        height: file.height,
    }
}

/// A change to one of the choices.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", tag = "set")]
pub enum Choice {
    Layout {
        to: Layout,
    },
    /// `None` goes back to what all have.
    Own {
        key: u64,
        to: Option<Layout>,
    },
    Enough {
        entry: u64,
        on: bool,
    },
    Several {
        entry: u64,
        on: bool,
    },
}

pub fn choose(app: &App, choice: &Choice) -> Result<()> {
    let mut choices: Choices = app.store.setting(Choices::KEY)?.unwrap_or_default();
    let set = |all: &mut BTreeSet<u64>, entry: u64, on: bool| {
        if on {
            all.insert(entry);
        } else {
            all.remove(&entry);
        }
    };
    match choice {
        Choice::Layout { to } => choices.layout = Some(*to),
        Choice::Own { key, to: Some(to) } => {
            choices.own.insert(*key, *to);
        }
        Choice::Own { key, to: None } => {
            choices.own.remove(key);
        }
        Choice::Enough { entry, on } => set(&mut choices.enough, *entry, *on),
        Choice::Several { entry, on } => set(&mut choices.several, *entry, *on),
    }
    app.store.set_setting(Choices::KEY, &choices)?;
    Ok(())
}

fn plan_of(app: &App, key: u64) -> Result<(Story, Plan)> {
    let choices: Choices = app.store.setting(Choices::KEY)?.unwrap_or_default();
    let (stories, shelves) = tell(app)?;
    let story = stories
        .into_iter()
        .find(|story| story.key == key)
        .context("this show is no longer in the library")?;
    let layout = choices.layout_of(key);
    let plan = arrange::plan(&story, &shelves, &app.store.follows()?, layout);
    Ok((story, plan))
}

/// A move in words.
#[derive(Debug, PartialEq, Serialize)]
pub struct Step {
    pub uid: String,
    pub from: String,
    pub to: String,
}

/// What laying a show out would do, for a person to look at.
pub fn preview(app: &App, key: u64) -> Result<Vec<Step>> {
    in_words(app, &plan_of(app, key)?.1)
}

/// What giving each film of a box its own folder would do.
pub fn preview_films(app: &App, series: i64) -> Result<Vec<Step>> {
    in_words(app, &films(app, series)?.1)
}

fn films(app: &App, series: i64) -> Result<(i64, Plan)> {
    let (stories, shelves) = tell(app)?;
    let (shelf, story) = boxes(&stories, &shelves, &app.store.follows()?)
        .into_iter()
        .find(|(shelf, _)| shelf.series.id == series)
        .context("this folder is no longer a box of films")?;
    let plan = arrange::unbox(&shelf, &entries(app)?, story.as_ref());
    Ok((shelf.series.root_id, plan))
}

fn in_words(app: &App, plan: &Plan) -> Result<Vec<Step>> {
    let series: HashMap<i64, String> = app
        .store
        .all_series()?
        .into_iter()
        .map(|series| (series.id, series.title))
        .collect();
    let mut folders: HashMap<String, String> = HashMap::new();
    for id in plan.sources() {
        for file in app.store.files(id)? {
            folders.insert(file.uid, file.folder);
        }
    }
    let path = |parts: [&str; 3]| -> String {
        let parts = parts.into_iter().filter(|part| !part.is_empty());
        parts.collect::<Vec<_>>().join("/")
    };
    Ok(plan
        .moves
        .iter()
        .map(|step| {
            let into = match &step.into {
                Into::Series(id) => series.get(id).cloned().unwrap_or_default(),
                Into::New { title, .. } => layout::clean_name(title).unwrap_or_default(),
            };
            let season = step.season.map(layout::season_folder).unwrap_or_default();
            let name = step.rename.as_ref().unwrap_or(&step.name);
            let from = series.get(&step.from).cloned().unwrap_or_default();
            let folder = folders.get(&step.uid).cloned().unwrap_or_default();
            Step {
                uid: step.uid.clone(),
                from: path([&from, &folder, &step.name]),
                to: path([&into, &season, name]),
            }
        })
        .collect())
}

/// A plan that has been started. Kept until it is done, so that a restart in
/// the middle carries on.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Work {
    root_id: i64,
    plan: Plan,
    /// Folders that go when nothing is left in them, the innermost first.
    emptied: Vec<String>,
}

const WORK: &str = "arranging";

/// Carry out what a person has looked at. Returns the files that had to stay.
pub async fn arrange(app: &App, key: u64, seen: &[String]) -> Result<Vec<String>> {
    let (story, plan) = plan_of(app, key)?;
    begin(app, story.root_id, plan, seen).await
}

/// The same for a box of films.
pub async fn arrange_films(app: &App, series: i64, seen: &[String]) -> Result<Vec<String>> {
    let (root_id, plan) = films(app, series)?;
    begin(app, root_id, plan, seen).await
}

async fn begin(app: &App, root_id: i64, plan: Plan, seen: &[String]) -> Result<Vec<String>> {
    let own: BTreeSet<&String> = plan.moves.iter().map(|step| &step.uid).collect();
    if plan.is_empty() || own != seen.iter().collect() {
        bail!("the library has changed since; look at the list again");
    }
    let sources = plan.sources();
    let busy = app.store.open_jobs()?.into_iter().any(|job| {
        job.files
            .iter()
            .any(|file| sources.contains(&file.series_id) && file.state == FileState::Wanted)
    });
    if busy {
        bail!("a download for this show is under way; try again when it is filed");
    }
    let mut emptied: Vec<String> = Vec::new();
    let mut folders: Vec<String> = Vec::new();
    for id in sources {
        for file in app.store.files(id)? {
            if own.contains(&file.uid) && !emptied.contains(&file.parent_uid) {
                emptied.push(file.parent_uid);
            }
        }
        let series = app.store.series(id)?;
        folders.extend(series.and_then(|series| series.folder_uid));
    }
    emptied.retain(|uid| !folders.contains(uid));
    emptied.extend(folders);
    let work = Work {
        root_id,
        plan,
        emptied,
    };
    app.store.set_setting(WORK, &Some(&work))?;
    carry_out(app, &work).await
}

/// Finish what a restart or a lost connection cut short.
pub async fn resume(app: &App) -> Result<()> {
    if let Some(work) = app.store.setting::<Option<Work>>(WORK)?.flatten() {
        carry_out(app, &work).await?;
    }
    Ok(())
}

async fn carry_out(app: &App, work: &Work) -> Result<Vec<String>> {
    let root = app
        .store
        .root(work.root_id)?
        .context("the library folder is gone")?;
    let mut stayed = Vec::new();
    {
        let _folders = app.folders.lock().await;
        let _shelf = app.shelf.lock().await;
        let mut places: HashMap<String, (i64, String)> = HashMap::new();
        let mut targets: BTreeMap<String, (i64, Vec<&Move>)> = BTreeMap::new();
        for step in &work.plan.moves {
            let key = format!("{:?}", step.into);
            let (series, folder) = match places.get(&key) {
                Some(place) => place.clone(),
                None => {
                    let place = place(app, &root, &step.into).await?;
                    places.insert(key, place.clone());
                    place
                }
            };
            let key = format!("{folder}/{:?}", step.season);
            let parent = match (places.get(&key), step.season) {
                (Some((_, parent)), _) => parent.clone(),
                (None, None) => folder,
                (None, Some(season)) => {
                    let (made, _) =
                        tsukai_drive::season_folder(&*app.drive, &folder, season).await?;
                    places.insert(key, (series, made.clone()));
                    made
                }
            };
            targets
                .entry(parent)
                .or_insert_with(|| (series, Vec::new()))
                .1
                .push(step);
        }
        for (parent, (series, steps)) in targets {
            let there = app.drive.children(&parent).await?;
            let mut names: HashMap<String, String> = there
                .into_iter()
                .map(|entry| (entry.name, entry.uid))
                .collect();
            let mut go = Vec::new();
            let mut moved = Vec::new();
            for step in steps {
                let name = step.rename.as_ref().unwrap_or(&step.name);
                if names.get(name).is_some_and(|uid| *uid != step.uid) {
                    stayed.push(step.name.clone());
                    continue;
                }
                // An earlier try may have come this far, or somebody else.
                let Some(entry) = app.drive.entry(&step.uid).await? else {
                    continue;
                };
                if entry.name != *name {
                    app.drive.rename(&step.uid, name).await?;
                }
                if entry.parent.as_ref() != Some(&parent) {
                    go.push(step.uid.clone());
                }
                moved.push(step.uid.clone());
                names.insert(name.clone(), step.uid.clone());
            }
            if !go.is_empty() {
                app.drive.move_to(&go, &parent).await?;
            }
            app.store.refile(&moved, series)?;
        }
        for change in &work.plan.follows {
            let Some(follow) = app.store.follow(change.follow)? else {
                continue;
            };
            let (series, _) = place(app, &root, &change.into).await?;
            let rule = Rule {
                season: change.season,
                offset: change.offset,
                flat: change.flat,
                ..follow.rule
            };
            app.store.move_follow(follow.id, series, &rule)?;
        }
        for folder in &work.emptied {
            let gone = app.drive.entry(folder).await?.is_none();
            if !gone && *folder != root.uid && app.drive.children(folder).await?.is_empty() {
                app.drive.trash(std::slice::from_ref(folder)).await?;
            }
        }
        app.store.set_setting(WORK, &None::<Work>)?;
    }
    upkeep::scan(app, &root, true).await?;
    Ok(stayed)
}

/// The series files go to, which is added if need be.
pub fn settle(app: &App, root_id: i64, into: &Into) -> Result<Series> {
    let (entry, title) = match into {
        Into::Series(id) => return app.store.series(*id)?.context("a series is gone"),
        Into::New { entry, title } => (entry, title),
    };
    let known = app
        .store
        .all_series()?
        .into_iter()
        .find(|series| series.root_id == root_id && anilist_id(series) == Some(*entry));
    if let Some(series) = known {
        return Ok(series);
    }
    let title = layout::clean_name(title).context("an entry has no usable name")?;
    let meta = app.store.entries()?.remove(entry);
    let meta = meta.map(|known| known.entry.meta);
    let id = app
        .store
        .add_series(root_id, &title, meta.as_ref(), now())?;
    app.store.series(id)?.context("a series is gone")
}

/// The same with its folder in Drive, which is made if need be.
async fn place(app: &App, root: &tsukai_core::store::Root, into: &Into) -> Result<(i64, String)> {
    let series = settle(app, root.id, into)?;
    let title = series.title.clone();
    if let Some(folder) = series.folder_uid {
        return Ok((series.id, folder));
    }
    let there = app.drive.children(&root.uid).await?;
    let found = there
        .into_iter()
        .find(|entry| entry.folder && entry.name == title);
    let folder = match found {
        Some(found) => found.uid,
        None => app.drive.create_folder(&root.uid, &title).await?,
    };
    app.store.set_series_folder(series.id, &folder)?;
    Ok((series.id, folder))
}

#[cfg(test)]
#[path = "collection_tests.rs"]
mod tests;
