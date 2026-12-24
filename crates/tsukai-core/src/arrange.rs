//! Which files would move for a library to be laid out one way throughout.
//!
//! Nothing here moves anything. A plan is shown to a person, and only what they
//! saw is carried out.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::follow::Rule;
use crate::layout::{self, Shelf as Folder};
use crate::naming;
use crate::release::{Item, Kind};
use crate::store::{Follow, LibraryFile};
use crate::story::{Entry, Part, Role, Shelf, Story};

/// How the seasons of a show are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    #[default]
    AsIs,
    /// One folder for a show, with a folder for each season in it.
    Seasons,
    /// A folder for each entry: every season, film and special on its own.
    Entries,
}

/// A series folder things go to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Into {
    Series(i64),
    /// A folder that is made for an entry.
    New {
        entry: u64,
        title: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Move {
    pub uid: String,
    pub name: String,
    pub from: i64,
    pub into: Into,
    /// The season folder in it, or the series folder itself.
    pub season: Option<u32>,
    /// A new name, where the old one would be read as something else there.
    pub rename: Option<String>,
}

/// A follow that goes along with its season.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rehome {
    pub follow: i64,
    pub into: Into,
    pub season: Option<u32>,
    pub offset: Option<u32>,
    pub flat: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub moves: Vec<Move>,
    pub follows: Vec<Rehome>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.moves.is_empty()
    }

    /// The series files are taken from.
    pub fn sources(&self) -> Vec<i64> {
        let mut own: Vec<i64> = self.moves.iter().map(|step| step.from).collect();
        own.sort_unstable();
        own.dedup();
        own
    }
}

pub fn plan(story: &Story, shelves: &[Shelf], follows: &[Follow], layout: Layout) -> Plan {
    let shelves: HashMap<i64, &Shelf> = shelves
        .iter()
        .filter(|shelf| story.series.contains(&shelf.series.id))
        .map(|shelf| (shelf.series.id, shelf))
        .collect();
    let mut plan = Plan::default();
    match layout {
        Layout::AsIs => return plan,
        Layout::Seasons => {
            for part in story.parts.iter().filter(|part| part.role == Role::Season) {
                by_season(story, part, &shelves, &mut plan);
            }
        }
        Layout::Entries => {
            by_entry(story, &shelves, &mut plan);
            bring_strays(story, &shelves, &mut plan);
        }
    }
    bring_subtitles(&shelves, &mut plan);
    move_follows(story, &shelves, follows, layout, &mut plan);
    plan
}

/// The films of a folder that is nothing but a box for them, each with its
/// name. Empty for any other folder.
pub fn boxed(shelf: &Shelf) -> Vec<(&LibraryFile, String)> {
    let videos: Vec<&LibraryFile> = shelf
        .files
        .iter()
        .filter(|file| !file.leftover && naming::is_video_file(&file.name))
        .filter(|file| !file.folder.rsplit('/').any(layout::is_extras))
        .collect();
    if videos.len() < 2 || videos.iter().any(|file| file.item != Some(Item::Film)) {
        return Vec::new();
    }
    let alone = |folder: &str| {
        let beside = videos.iter().filter(|file| file.folder == folder);
        !folder.is_empty() && beside.count() == 1
    };
    let named = videos.iter().map(|file| {
        let folder = file.folder.rsplit('/').next().unwrap_or_default();
        let name = if alone(&file.folder) {
            folder
        } else {
            &file.name
        };
        (*file, naming::parse(name).title)
    });
    named.filter(|(_, name)| !name.is_empty()).collect()
}

/// A folder for each film of a box, as far as it is known which one it is:
/// by its place in a show, or else by its name.
pub fn unbox(shelf: &Shelf, entries: &HashMap<u64, Entry>, story: Option<&Story>) -> Plan {
    let mut plan = Plan::default();
    for (file, name) in boxed(shelf) {
        let own = |entry: &&Entry| {
            let mut titles = entry.meta.titles.iter();
            !entry.is_season() && titles.any(|title| layout::same_series(title, &name))
        };
        let placed = story.and_then(|story| {
            let (part, _) = story.place_of(&file.uid)?;
            Some((part.id, part.titled_like(&story.title).to_owned()))
        });
        let known = placed.or_else(|| {
            // The best known of a name has the lowest number.
            let entry = entries.values().filter(own).min_by_key(|entry| entry.id)?;
            Some((entry.id, name.clone()))
        });
        if let Some((entry, title)) = known {
            plan.moves.push(Move {
                uid: file.uid.clone(),
                name: file.name.clone(),
                from: shelf.series.id,
                into: Into::New { entry, title },
                season: None,
                rename: None,
            });
        }
    }
    bring_subtitles(&HashMap::from([(shelf.series.id, shelf)]), &mut plan);
    plan
}

/// The files of a part that lie in a series, with their numbers.
fn files<'a>(
    part: &'a Part,
    shelves: &'a HashMap<i64, &'a Shelf>,
) -> impl Iterator<Item = (i64, u32, &'a LibraryFile)> {
    let wanted: HashSet<&str> = part.held.values().flatten().map(String::as_str).collect();
    let mut own: HashMap<&str, (i64, &LibraryFile)> = HashMap::new();
    for shelf in shelves.values() {
        let files = shelf.files.iter();
        let files = files.filter(|file| wanted.contains(file.uid.as_str()));
        own.extend(files.map(|file| (file.uid.as_str(), (shelf.series.id, file))));
    }
    part.held
        .iter()
        .flat_map(|(number, uids)| uids.iter().map(move |uid| (*number, uid)))
        .filter_map(move |(number, uid)| {
            let (series, file) = own.get(uid.as_str())?;
            Some((*series, number, *file))
        })
}

fn has_season_folders(shelf: &Shelf) -> bool {
    shelf.files.iter().any(|file| {
        file.folder
            .split('/')
            .any(|name| layout::season_of(name).is_some())
    })
}

fn by_season(story: &Story, part: &Part, shelves: &HashMap<i64, &Shelf>, plan: &mut Plan) {
    let (Some(home), Some(season)) = (story.home(part.line), part.season) else {
        return;
    };
    let seasons = story
        .parts
        .iter()
        .filter(|other| other.line == part.line && other.role == Role::Season)
        .filter(|other| !other.held.is_empty() && other.season != part.season);
    let foldered = has_season_folders(shelves[&home]) || seasons.count() > 0;
    for (from, number, file) in files(part, shelves) {
        let loose = file.folder.is_empty();
        // One file may be two episodes.
        if plan.moves.iter().any(|step| step.uid == file.uid) {
            continue;
        }
        if from == home && !(loose && foldered) {
            continue;
        }
        // A file that says which season it is keeps saying so.
        let item = match (&file.item, part.numbers.get(&number)) {
            (Some(own @ Item::Episode { season: its, .. }), _) if *its == season => own,
            (_, Some(item)) => item,
            _ => continue,
        };
        let Item::Episode { season, .. } = *item else {
            continue;
        };
        let rule = Rule {
            kind: Kind::Anime,
            season: Some(season),
            group: file.group.clone(),
            ..Rule::default()
        };
        let title = &shelves[&home].series.title;
        let Some(place) = layout::place(&rule, title, item, &file.name) else {
            continue;
        };
        plan.moves.push(Move {
            uid: file.uid.clone(),
            name: file.name.clone(),
            from,
            into: Into::Series(home),
            season: match place.shelf {
                Folder::Season(season) if foldered || from != home => Some(season),
                _ => None,
            },
            rename: (place.name != file.name).then_some(place.name),
        });
    }
}

fn by_entry(story: &Story, shelves: &HashMap<i64, &Shelf>, plan: &mut Plan) {
    // A folder stands for the entry it is matched with, or for the first one
    // it has files of.
    let mut homes: HashMap<u64, i64> = HashMap::new();
    let mut taken: Vec<i64> = Vec::new();
    for id in &story.series {
        let own = shelves
            .get(id)
            .and_then(|shelf| shelf.series.meta.as_ref()?.anilist_id);
        if let Some(entry) = own.filter(|entry| !homes.contains_key(entry)) {
            homes.insert(entry, *id);
            taken.push(*id);
        }
    }
    for part in story.parts.iter().filter(|part| !part.held.is_empty()) {
        if homes.contains_key(&part.id) {
            continue;
        }
        // A box of several films stands for none of them.
        let whole = |id: &i64| {
            let others = story.parts.iter().filter(|other| other.id != part.id);
            others
                .flat_map(|other| files(other, shelves))
                .all(|(from, ..)| from != *id)
        };
        if let Some(id) = part.series.filter(|id| !taken.contains(id) && whole(id)) {
            homes.insert(part.id, id);
            taken.push(id);
        }
    }
    let places = story.places();
    // The folders whose files are all of one entry.
    let whole: HashSet<i64> = shelves
        .values()
        .filter(|shelf| {
            let own = shelf
                .files
                .iter()
                .filter_map(|file| places.get(file.uid.as_str()));
            own.collect::<HashSet<_>>().len() == 1
        })
        .map(|shelf| shelf.series.id)
        .collect();
    let mut done: HashSet<&str> = HashSet::new();
    for part in &story.parts {
        let into = match homes.get(&part.id) {
            Some(id) => Into::Series(*id),
            None => Into::New {
                entry: part.id,
                title: story.folder_name(part, |id| {
                    shelves.get(&id).map(|shelf| shelf.series.title.clone())
                }),
            },
        };
        for (from, number, file) in files(part, shelves) {
            // A folder that is one later season needs none for it inside.
            let nested = part.role == Role::Season
                && whole.contains(&from)
                && layout::season_of(&file.folder).is_some_and(|season| season > 1);
            // A film taken for an extra of itself.
            let hidden =
                part.role != Role::Season && file.folder.rsplit('/').any(layout::is_extras);
            let stays = into == Into::Series(from);
            if !done.insert(&file.uid) || (stays && !nested && !hidden) {
                continue;
            }
            // Another cut of a film, in a folder of its own.
            let cut = !stays && part.role != Role::Season && homes.contains_key(&part.id);
            if cut && whole.contains(&from) {
                continue;
            }
            // `[Oak] Harbor - 05` in `Season 02` says less once it leaves it,
            // and a season that television does not know says nothing alone.
            let says = layout::reads_as(Kind::Anime, None, &file.name);
            let aired = part.aired.get(number as usize - 1);
            let aired = aired.map(|own| Item::Episode {
                season: own.season,
                number: own.number,
            });
            let unknown = matches!(says, Some(Item::Episode { season, .. })
                if part.aired.iter().all(|own| own.season != season));
            let item = aired
                .as_ref()
                .filter(|_| unknown && part.role == Role::Season)
                .or(part.numbers.get(&number));
            let rename = match item {
                Some(item @ Item::Episode { season, .. })
                    if *season > 1
                        && says.as_ref() != Some(item)
                        && (unknown || says != file.item) =>
                {
                    let rule = Rule {
                        season: Some(*season),
                        flat: true,
                        group: file.group.clone(),
                        ..Rule::default()
                    };
                    let from = &shelves[&from].series.title;
                    layout::place(&rule, from, item, &file.name)
                        .map(|place| place.name)
                        .filter(|name| *name != file.name)
                }
                _ => None,
            };
            plan.moves.push(Move {
                uid: file.uid.clone(),
                name: file.name.clone(),
                from,
                into: into.clone(),
                season: None,
                rename,
            });
        }
    }
}

/// What lies in a season's folder without being one of its episodes, such as an
/// episode 0, goes along when the season leaves it.
fn bring_strays(story: &Story, shelves: &HashMap<i64, &Shelf>, plan: &mut Plan) {
    let places = story.places();
    let mut more = Vec::new();
    for shelf in shelves.values() {
        let strays = shelf.files.iter().filter(|file| {
            !file.leftover
                && !file.folder.is_empty()
                // Extras are of the show, whichever film lay among them.
                && !file.folder.rsplit('/').any(layout::is_extras)
                && naming::is_video_file(&file.name)
                && !story.lost.contains(&file.uid)
                && !places.contains_key(file.uid.as_str())
        });
        for file in strays {
            let beside = |other: &&LibraryFile| other.folder == file.folder;
            let mut left: Vec<(&Option<Item>, &Move)> = Vec::new();
            let mut all = true;
            for other in shelf.files.iter().filter(beside) {
                match plan.moves.iter().find(|step| step.uid == other.uid) {
                    Some(step) => left.push((&other.item, step)),
                    None => all &= !places.contains_key(other.uid.as_str()),
                }
            }
            left.sort_by_key(|(item, _)| *item);
            let Some((_, first)) = left.first().filter(|_| all) else {
                continue;
            };
            let opens = matches!(file.item, Some(Item::Episode { number: 0, .. }));
            if opens || left.iter().all(|(_, step)| step.into == first.into) {
                more.push(Move {
                    uid: file.uid.clone(),
                    name: file.name.clone(),
                    rename: None,
                    ..(*first).clone()
                });
            }
        }
    }
    more.sort_by(|a, b| a.name.cmp(&b.name));
    plan.moves.extend(more);
}

/// A subtitle goes where its video goes, under the same name.
fn bring_subtitles(shelves: &HashMap<i64, &Shelf>, plan: &mut Plan) {
    let stem = |name: &str| name.rsplit_once('.').map(|(stem, _)| stem.to_owned());
    let mut more = Vec::new();
    for step in &plan.moves {
        let Some(shelf) = shelves.get(&step.from) else {
            continue;
        };
        let (Some(video), Some(own)) = (
            shelf.files.iter().find(|file| file.uid == step.uid),
            stem(&step.name),
        ) else {
            continue;
        };
        for file in &shelf.files {
            let beside = file.item.is_none() && !file.leftover && file.folder == video.folder;
            let Some(rest) = file
                .name
                .strip_prefix(&own)
                .filter(|rest| beside && rest.starts_with('.'))
            else {
                continue;
            };
            let rename = step.rename.as_deref().and_then(stem);
            more.push(Move {
                uid: file.uid.clone(),
                name: file.name.clone(),
                rename: rename.map(|stem| format!("{stem}{rest}")),
                ..step.clone()
            });
        }
    }
    plan.moves.extend(more);
}

/// A follow goes along when its season does. Where that cannot be done
/// faithfully, the season stays as well.
fn move_follows(
    story: &Story,
    shelves: &HashMap<i64, &Shelf>,
    follows: &[Follow],
    layout: Layout,
    plan: &mut Plan,
) {
    for follow in follows {
        let Some(shelf) = shelves.get(&follow.series_id) else {
            continue;
        };
        let matched = shelf.series.meta.as_ref().and_then(|meta| meta.anilist_id);
        let part = match follow.rule.season {
            // The last to begin is the one still being followed.
            Some(season) => story
                .parts
                .iter()
                .filter(|part| part.role == Role::Season && part.season == Some(season))
                .rfind(|part| part.series == Some(follow.series_id)),
            None => story.parts.iter().find(|part| Some(part.id) == matched),
        };
        let Some(part) = part else { continue };
        let uids: Vec<&String> = part.held.values().flatten().collect();
        let mut into: BTreeMap<String, Into> = BTreeMap::new();
        for step in plan.moves.iter().filter(|step| uids.contains(&&step.uid)) {
            into.insert(format!("{:?}", step.into), step.into.clone());
        }
        let Some(into) = into.into_values().next() else {
            continue;
        };
        let stays = into == Into::Series(follow.series_id);
        if stays && (layout != Layout::Entries || follow.rule.flat) {
            continue;
        }
        let home = match (layout, follow.rule.season, part.season) {
            (Layout::Entries, season, _) => Some((season, follow.rule.offset, true)),
            (_, Some(season), Some(its)) if season == its => {
                Some((Some(season), follow.rule.offset, false))
            }
            // Its releases state no season, so the follow has to.
            (_, None, Some(season)) if part.before == 0 => Some((Some(season), Some(0), false)),
            _ => None,
        };
        match home {
            Some((season, offset, flat)) => plan.follows.push(Rehome {
                follow: follow.id,
                into,
                season,
                offset,
                flat,
            }),
            None => plan.moves.retain(|step| !uids.contains(&&step.uid)),
        }
    }
}
