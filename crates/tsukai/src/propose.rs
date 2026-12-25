//! Suggestions a person confirms: follows, groups and tidying up.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tsukai_core::edition::Edition;
use tsukai_core::follow::{Rule, Unit};
use tsukai_core::release::{Item, Kind, Release, stated_seasons};
use tsukai_core::store::{LibraryFile, Series};
use tsukai_core::{layout, plan};
use tsukai_engine::FeedEntry;

use crate::app::App;
use crate::config::Source;

/// A source's address with the words to search for in place.
pub fn search_address(template: &str, words: &str) -> String {
    let words: String = url::form_urlencoded::byte_serialize(words.as_bytes()).collect();
    template.replace("{query}", &words)
}

/// What appears most often, when it is most of them.
pub fn usual<T: Ord + Clone>(values: impl Iterator<Item = T>) -> Option<T> {
    let mut counts = BTreeMap::new();
    let mut total = 0;
    for value in values {
        *counts.entry(value).or_insert(0usize) += 1;
        total += 1;
    }
    let (value, count) = counts.into_iter().max_by_key(|(_, count)| *count)?;
    (count * 2 > total).then_some(value)
}

/// Every name a series is known to go by, its folder's first.
pub fn titles(series: &Series, files: &[LibraryFile]) -> Vec<String> {
    let mut titles = vec![series.title.clone()];
    if let Some(meta) = &series.meta {
        titles.extend(meta.titles.iter().cloned());
    }
    // The names its files go by, which are the ones its group uses.
    let run = files
        .iter()
        .filter(|file| !matches!(file.item, None | Some(Item::Extra(_))));
    for file in run {
        // A later season filed under a name of its own does not name the series.
        let later = matches!(file.item, Some(Item::Episode { season, .. }) if season > 1);
        for alias in Release::parse(&file.name, series.kind).aliases {
            if !later || alias.season.is_some() {
                titles.push(alias.title);
            }
        }
    }
    let mut seen = BTreeSet::new();
    titles
        .retain(|title| !title.trim().is_empty() && seen.insert(tsukai_core::release::fold(title)));
    titles.truncate(8);
    titles
}

/// The follow that would continue a series as it stands.
pub fn follow(series: &Series, files: &[LibraryFile], sources: &[Source]) -> Rule {
    let titles = titles(series, files);

    let last = files
        .iter()
        .filter_map(|file| match &file.item {
            Some(Item::Episode { season, .. }) => Some(*season),
            _ => None,
        })
        .max();
    let current: Vec<_> = files
        .iter()
        .filter(|file| match (&file.item, last) {
            (Some(Item::Episode { season, .. }), Some(last)) => *season == last,
            (item, _) => item.is_some(),
        })
        .collect();
    let foldered = files
        .iter()
        .any(|file| layout::season_of(file.folder.rsplit('/').next().unwrap_or("")).is_some());
    let group = usual(current.iter().filter_map(|file| file.group.clone()));
    let words = match &group {
        Some(group) => format!("{} {group}", titles[0]),
        None => titles[0].clone(),
    };
    let mut rule = Rule {
        kind: series.kind,
        height: usual(current.iter().filter_map(|file| file.height)),
        season: last.filter(|season| *season > 1 || foldered),
        // The folder of a later season alone, without one for the season in it.
        flat: !foldered && is_later_season_alone(files),
        from: current
            .iter()
            .filter_map(|file| match &file.item {
                Some(Item::Episode { number, .. }) => Some(number + 1),
                Some(Item::Chapter(number)) => {
                    number.split('.').next()?.parse::<u32>().ok().map(|n| n + 1)
                }
                _ => None,
            })
            .max(),
        feeds: sources
            .iter()
            .filter(|source| source.kind == series.kind)
            .map(|source| search_address(&source.url, &words))
            .collect(),
        group,
        titles,
        ..Rule::default()
    };
    let items: Vec<Item> = files.iter().filter_map(|file| file.item.clone()).collect();
    go_by_volume(&mut rule, &items);
    rule
}

/// Go on by volume where a manga has nothing but volumes. Which chapters they
/// hold nobody can tell, so following by chapter would bring those again.
pub fn go_by_volume(rule: &mut Rule, items: &[Item]) {
    let last = items.iter().filter_map(Item::volume).max();
    let loose = items.iter().any(|item| matches!(item, Item::Chapter(_)));
    if let (Kind::Manga, Some(last), false) = (rule.kind, last, loose) {
        rule.unit = Unit::Volumes;
        rule.from = Some(last + 1);
    }
}

/// Whether a series is one later season and nothing else, as where each season
/// has a series folder of its own.
pub fn is_later_season_alone(files: &[LibraryFile]) -> bool {
    let seasons: BTreeSet<u32> = files
        .iter()
        .filter_map(|file| match file.item {
            Some(Item::Episode { season, .. }) => Some(season),
            _ => None,
        })
        .collect();
    seasons.len() == 1 && !seasons.contains(&1)
}

/// Whether what comes next lies in the series' folder without one for its
/// season. In a new series that depends on how the library is laid out.
pub fn is_season_alone(files: &[LibraryFile], coming: &BTreeSet<u32>, by_entry: bool) -> bool {
    match files.is_empty() {
        true => by_entry && coming.len() == 1,
        false => is_later_season_alone(files),
    }
}

/// The numbers missing in between, by season for anime.
pub fn missing(series: &Series, items: &[Item]) -> Vec<Item> {
    let known = series.meta.as_ref().and_then(|meta| {
        // A count that is still growing says nothing about what is missing.
        meta.count
            .filter(|_| meta.status.as_deref() == Some("FINISHED"))
    });
    match series.kind {
        Kind::Anime => {
            let mut seasons: Vec<u32> = items
                .iter()
                .filter_map(|item| match item {
                    Item::Episode { season, .. } => Some(*season),
                    _ => None,
                })
                .collect();
            seasons.sort_unstable();
            seasons.dedup();
            // AniList counts one season, so it only helps when there is one.
            let known = known.filter(|_| seasons.len() == 1);
            seasons
                .iter()
                .flat_map(|season| {
                    let have = items.iter().filter_map(|item| match item {
                        Item::Episode {
                            season: own,
                            number,
                        } if own == season => Some(*number),
                        _ => None,
                    });
                    plan::gaps(have, known)
                        .into_iter()
                        .map(|number| Item::Episode {
                            season: *season,
                            number,
                        })
                })
                .collect()
        }
        Kind::Manga => {
            // A volume covers chapters nobody can name, so with volumes around
            // a gap between chapters means nothing. One between volumes does.
            let volumes: Vec<u32> = items.iter().filter_map(Item::volume).collect();
            if !volumes.is_empty() {
                let gaps = plan::gaps(volumes, None).into_iter();
                return gaps.map(Item::Volume).collect();
            }
            let have = items.iter().filter_map(|item| match item {
                Item::Chapter(number) => number.split('.').next()?.parse().ok(),
                _ => None,
            });
            plan::gaps(have, known)
                .into_iter()
                .map(|number| Item::Chapter(number.to_string()))
                .collect()
        }
        Kind::Other => Vec::new(),
    }
}

/// The episode, chapter or volume a title states, going by its own numbering.
pub fn stated_item(title: &str, release: &Release, kind: Kind) -> Option<Item> {
    if release.batch {
        return None;
    }
    match kind {
        Kind::Anime => release.aliases.iter().find_map(|alias| {
            Some(Item::Episode {
                season: alias.season.unwrap_or(1),
                number: alias.episode?,
            })
        }),
        Kind::Manga => layout::reads_as(kind, None, &format!("{title}.cbz")),
        Kind::Other => None,
    }
}

/// How well one group covers a series.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Group {
    pub name: String,
    pub items: Vec<Item>,
    /// Releases holding several at once, the largest first.
    pub batches: Vec<Batch>,
    /// The same episodes from the stream or the disc, with a dub or without:
    /// one of them is chosen. The one covering most comes first.
    pub versions: Vec<Version>,
    pub seeders: u32,
    pub latest: Option<i64>,
    /// A recent title, to judge the style by.
    pub example: String,
    /// The names it releases the series under.
    pub names: BTreeSet<String>,
}

/// One way a group puts a series out.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Version {
    pub edition: Edition,
    pub height: Option<u32>,
    pub items: Vec<Item>,
    pub batches: Vec<Batch>,
    pub seeders: u32,
    pub latest: Option<i64>,
}

impl Version {
    fn absorb(&mut self, other: Self) {
        for item in other.items {
            if !self.items.contains(&item) {
                self.items.push(item);
            }
        }
        self.batches.extend(other.batches);
        self.seeders = self.seeders.max(other.seeders);
        self.latest = self.latest.max(other.latest);
    }
}

/// Order a group's versions. One whose title leaves out the codec or the
/// resolution joins the only version it can be.
fn sort_versions(mut found: Vec<Version>) -> Vec<Version> {
    let mut at = 0;
    while at < found.len() {
        let own = &found[at];
        let vague = own.height.is_none() || own.edition.codec.is_none();
        let mut fits = found.iter().enumerate().filter(|(index, other)| {
            let says_more = (own.height.is_none() || own.height == other.height)
                && (own.edition.codec.is_none() || own.edition.codec == other.edition.codec);
            *index != at && says_more && !own.edition.conflicts(&other.edition)
        });
        match (vague, fits.next(), fits.next()) {
            (true, Some((into, _)), None) => {
                let own = found.remove(at);
                found[if into > at { into - 1 } else { into }].absorb(own);
                at = 0;
            }
            _ => at += 1,
        }
    }
    let count = |version: &Version| version.items.len() + version.batches.len();
    let most = found.iter().map(count).max().unwrap_or(0);
    for version in &mut found {
        version.items.sort();
        version
            .batches
            .sort_by_key(|batch| std::cmp::Reverse(batch.size));
    }
    // An episode more or less does not outweigh the better picture.
    found.sort_by_key(|version| {
        let covers = count(version) * 10 >= most * 9;
        std::cmp::Reverse((covers, version.height, count(version), version.latest))
    });
    found
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Batch {
    pub title: String,
    pub source: String,
    pub size: Option<u64>,
    pub seeders: Option<u32>,
    /// The seasons it says it holds, which may be nothing.
    pub seasons: Vec<u32>,
}

/// Compare the groups in search results, the best covered first.
pub fn groups(entries: &[FeedEntry], kind: Kind) -> Vec<Group> {
    let mut found: BTreeMap<String, Group> = BTreeMap::new();
    for entry in entries {
        let release = Release::parse(&entry.title, kind);
        let Some(name) = release.group.as_deref().filter(|_| !release.unreadable) else {
            continue;
        };
        // `Oak, Elm` have made this one together, so each of them has it.
        for name in name.split(',').map(|name| name.trim().to_owned()) {
            let group = found.entry(name.to_lowercase()).or_insert_with(|| Group {
                name,
                items: Vec::new(),
                batches: Vec::new(),
                versions: Vec::new(),
                seeders: 0,
                latest: None,
                example: entry.title.clone(),
                names: BTreeSet::new(),
            });
            group.names.extend(
                release
                    .aliases
                    .iter()
                    .map(|alias| alias.title.trim().to_owned())
                    .filter(|title| !title.is_empty()),
            );
            group.seeders = group.seeders.max(entry.seeders.unwrap_or(0));
            if entry.published > group.latest {
                group.latest = entry.published;
                group.example = entry.title.clone();
            }
            let mut one = Version {
                edition: release.edition,
                height: release.height,
                seeders: entry.seeders.unwrap_or(0),
                latest: entry.published,
                ..Version::default()
            };
            if release.batch {
                let batch = Batch {
                    title: entry.title.clone(),
                    source: entry.source.clone(),
                    size: entry.size,
                    seeders: entry.seeders,
                    seasons: stated_seasons(&entry.title, &release),
                };
                group.batches.push(batch.clone());
                one.batches.push(batch);
            } else if let Some(item) = stated_item(&entry.title, &release, kind) {
                if !group.items.contains(&item) {
                    group.items.push(item.clone());
                }
                one.items.push(item);
            }
            let known = group
                .versions
                .iter_mut()
                .find(|own| own.edition == one.edition && own.height == one.height);
            match known {
                Some(own) => own.absorb(one),
                None => group.versions.push(one),
            }
        }
    }
    let mut groups: Vec<_> = found.into_values().collect();
    for group in &mut groups {
        group.items.sort();
        group.versions = sort_versions(std::mem::take(&mut group.versions));
        group
            .batches
            .sort_by_key(|batch| std::cmp::Reverse(batch.size));
    }
    groups.sort_by_key(|group| {
        std::cmp::Reverse((group.items.len() + group.batches.len(), group.latest))
    });
    groups
}

/// One change to a file in the library. The trash is the worst of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "do")]
pub enum Change {
    Trash {
        uid: String,
        name: String,
    },
    /// Into the folder of a season.
    Move {
        uid: String,
        name: String,
        season: u32,
    },
    Rename {
        uid: String,
        name: String,
        to: String,
    },
}

impl Change {
    fn uid(&self) -> &str {
        match self {
            Self::Trash { uid, .. } | Self::Move { uid, .. } | Self::Rename { uid, .. } => uid,
        }
    }
}

/// What would tidy a series up: leftovers of broken copies go, and loose
/// episodes join their season when the others have a folder for it.
pub fn tidy(kind: Kind, files: &[LibraryFile]) -> Vec<Change> {
    let seasons: BTreeSet<u32> = files
        .iter()
        .filter_map(|file| layout::season_of(&file.folder))
        .collect();
    files
        .iter()
        .filter_map(|file| {
            if file.leftover {
                return Some(Change::Trash {
                    uid: file.uid.clone(),
                    name: file.name.clone(),
                });
            }
            // A subtitle goes where its video goes.
            let item = file.item.as_ref().or_else(|| {
                files
                    .iter()
                    .filter(|video| video.folder == file.folder && video.item.is_some())
                    .find(|video| {
                        let stem = video.name.rsplit_once('.').map_or("", |(stem, _)| stem);
                        !stem.is_empty()
                            && file
                                .name
                                .strip_prefix(stem)
                                .is_some_and(|rest| rest.starts_with('.'))
                    })?
                    .item
                    .as_ref()
            });
            match item {
                Some(Item::Episode { season, .. })
                    if kind == Kind::Anime
                        && file.folder.is_empty()
                        && seasons.contains(season) =>
                {
                    Some(Change::Move {
                        uid: file.uid.clone(),
                        name: file.name.clone(),
                        season: *season,
                    })
                }
                _ => None,
            }
        })
        .collect()
}

/// Carry out changes a person has looked at.
pub async fn apply(app: &App, series: &Series, changes: &[Change]) -> Result<()> {
    let files = app.store.files(series.id)?;
    // Only files of this series, whatever the request says.
    for change in changes {
        if !files.iter().any(|file| file.uid == change.uid()) {
            bail!("a file is no longer in this series; scan the library again");
        }
        if let Change::Rename { to, .. } = change
            && layout::clean_name(to).as_deref() != Some(to.as_str())
        {
            bail!("{to:?} cannot be a file name");
        }
    }
    let root = app
        .store
        .root(series.root_id)?
        .context("the library folder is gone")?;
    {
        let _shelf = app.shelf.lock().await;
        let trash: Vec<String> = changes
            .iter()
            .filter(|change| matches!(change, Change::Trash { .. }))
            .map(|change| change.uid().to_owned())
            .collect();
        if !trash.is_empty() {
            app.drive.trash(&trash).await?;
        }
        for change in changes {
            match change {
                Change::Trash { .. } => {}
                Change::Rename { uid, to, .. } => app.drive.rename(uid, to).await?,
                Change::Move { uid, season, .. } => {
                    let folder = series
                        .folder_uid
                        .as_deref()
                        .context("the series has no folder")?;
                    let (to, _) = tsukai_drive::season_folder(&*app.drive, folder, *season).await?;
                    app.drive.move_to(std::slice::from_ref(uid), &to).await?;
                }
            }
        }
    }
    crate::upkeep::scan(app, &root, true).await
}

/// Move everything of `from` into `into`, then its empty folder to the trash.
pub async fn merge(app: &App, from: &Series, into: &Series) -> Result<()> {
    if from.id == into.id || from.root_id != into.root_id {
        bail!("only two series of the same library can be merged");
    }
    if from.kind == Kind::Other {
        bail!("these folders are put together in Drive");
    }
    let (Some(source), Some(target)) = (&from.folder_uid, &into.folder_uid) else {
        bail!("both series need a folder in Drive");
    };
    let root = app
        .store
        .root(from.root_id)?
        .context("the library folder is gone")?;
    {
        let _folders = app.folders.lock().await;
        let _shelf = app.shelf.lock().await;
        for entry in app.drive.children(source).await? {
            match layout::season_of(&entry.name).filter(|_| entry.folder) {
                Some(season) => {
                    let (to, _) = tsukai_drive::season_folder(&*app.drive, target, season).await?;
                    let inside: Vec<String> = app
                        .drive
                        .children(&entry.uid)
                        .await?
                        .into_iter()
                        .map(|entry| entry.uid)
                        .collect();
                    if !inside.is_empty() {
                        app.drive.move_to(&inside, &to).await?;
                    }
                }
                None => {
                    app.drive
                        .move_to(std::slice::from_ref(&entry.uid), target)
                        .await?;
                }
            }
        }
        // Look again: only a folder with nothing in it goes.
        let mut empty = true;
        for entry in app.drive.children(source).await? {
            empty &= entry.folder && app.drive.children(&entry.uid).await?.is_empty();
        }
        if !empty {
            bail!("not everything could be moved; nothing was put in the trash");
        }
        app.drive.trash(std::slice::from_ref(source)).await?;
    }
    crate::upkeep::scan(app, &root, true).await
}

/// Give a series up altogether: it is followed no more, its downloads end, its
/// folder goes to Drive's trash, and it leaves the library. `seen` is how many
/// files somebody was told about.
pub async fn give_up(app: &App, series: &Series, seen: usize) -> Result<()> {
    if series.kind == Kind::Other {
        bail!("these folders are removed in Drive");
    }
    if app.store.files(series.id)?.len() != seen {
        bail!("its files have changed meanwhile; look at them again");
    }
    let mut own = Vec::new();
    for job in app.store.open_jobs()? {
        let mut files = job.files.iter();
        if !files.any(|file| file.series_id == series.id) {
            continue;
        }
        if job.files.iter().any(|file| file.series_id != series.id) {
            bail!(
                "{:?} is on its way for other series as well; cancel it in the queue first",
                job.title
            );
        }
        own.push(job.id);
    }
    // Nothing new may come once its folder is gone.
    for follow in app.store.follows()? {
        if follow.series_id == series.id {
            app.store.remove_follow(follow.id)?;
        }
    }
    for id in own {
        crate::pipeline::cancel(app, id).await?;
    }
    let _folders = app.folders.lock().await;
    let _shelf = app.shelf.lock().await;
    // As it is now: a download may have made its folder a moment ago.
    let Some(series) = app.store.series(series.id)? else {
        return Ok(());
    };
    if let Some(folder) = &series.folder_uid
        && app.drive.entry(folder).await?.is_some()
    {
        app.drive.trash(std::slice::from_ref(folder)).await?;
    }
    app.store.remove_series(series.id)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(uid: &str, folder: &str, name: &str) -> LibraryFile {
        let release = Release::parse(name, Kind::Anime);
        let leftover = layout::is_leftover(name);
        LibraryFile {
            uid: uid.into(),
            parent_uid: "p".into(),
            folder: folder.into(),
            name: name.into(),
            size: 1,
            item: (!leftover)
                .then(|| layout::reads_as(Kind::Anime, layout::season_of(folder), name))
                .flatten(),
            group: release.group,
            height: release.height,
            version: 1,
            leftover,
        }
    }

    fn series() -> Series {
        Series {
            id: 1,
            root_id: 1,
            kind: Kind::Anime,
            folder_uid: Some("f".into()),
            title: "Harbor".into(),
            meta: None,
        }
    }

    #[test]
    fn a_follow_carries_on_where_the_library_ends() {
        let files = [
            file("a", "Season 01", "[Elm] Harbor - S01E24 [720p].mkv"),
            file("b", "Season 02", "[Oak] Harbor - S02E01 [1080p].mkv"),
            file("c", "Season 02", "[Oak] Harbor - S02E02 [1080p].mkv"),
        ];
        let sources = [Source {
            name: "Site".into(),
            kind: Kind::Anime,
            url: "https://example.org/?q={query}&c=1".into(),
        }];
        let rule = follow(&series(), &files, &sources);
        assert_eq!(rule.group.as_deref(), Some("Oak"));
        assert_eq!(
            (rule.season, rule.height, rule.from),
            (Some(2), Some(1080), Some(3))
        );
        assert_eq!(rule.titles, ["Harbor"]);
        assert_eq!(rule.feeds, ["https://example.org/?q=Harbor+Oak&c=1"]);
    }

    #[test]
    fn groups_are_compared_by_what_they_cover() {
        let entry = |title: &str, published, seeders| FeedEntry {
            title: title.into(),
            published: Some(published),
            seeders: Some(seeders),
            ..FeedEntry::default()
        };
        let found = groups(
            &[
                entry("[Elm] Harbor - S03E12 [720p]", 5, 900),
                entry("[Oak] Harbor - S03E11 [1080p]", 3, 10),
                entry("[Oak] Harbor - S03E12 [1080p]", 4, 20),
                entry("Harbor 12 without a group", 4, 20),
            ],
            Kind::Anime,
        );
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].name.as_str(), found[0].items.len()), ("Oak", 2));
        assert_eq!((found[0].seeders, found[0].latest), (20, Some(4)));
    }

    #[test]
    fn what_two_groups_made_together_counts_for_both() {
        let entry = |title: &str| FeedEntry {
            title: title.into(),
            source: title.into(),
            ..FeedEntry::default()
        };
        let found = groups(
            &[
                entry("Harbor v01-09 (2026) (Digital) (Oak, Elm)"),
                entry("Harbor v10 (2026) (Digital) (Oak) (f2)"),
            ],
            Kind::Manga,
        );
        let names: Vec<_> = found.iter().map(|group| group.name.as_str()).collect();
        assert_eq!(names, ["Oak", "Elm"]);
        assert_eq!((found[0].items.len(), found[0].batches.len()), (1, 1));
    }

    #[test]
    fn a_group_is_told_apart_by_its_versions() {
        let entry = |title: &str, published| FeedEntry {
            title: title.into(),
            source: title.into(),
            published: Some(published),
            ..FeedEntry::default()
        };
        let found = groups(
            &[
                entry(
                    "[Oak] Harbor (Season 1) [BDRip] [1080p Dual Audio HEVC] (Batch)",
                    9,
                ),
                entry(
                    "[Oak] Harbor (Season 1) [1080p] [Dual Audio HEVC WEBRip] (Batch)",
                    5,
                ),
                entry("[Oak] Harbor S01E02 [1080p] [Dual Audio WEBRip]", 4),
                entry("[Oak] Harbor S01E01 [1080p] [Dual Audio HEVC WEBRip]", 3),
                entry("[Oak] Harbor S01E02 [1080p][HEVC]", 2),
            ],
            Kind::Anime,
        );
        let versions = &found[0].versions;
        let counts: Vec<_> = versions
            .iter()
            .map(|one| (one.items.len(), one.batches.len()))
            .collect();
        assert_eq!(counts, [(2, 1), (0, 1), (1, 0)], "{versions:#?}");
        assert!(versions[0].edition.codec.is_some());
        assert!(versions[0].edition.conflicts(&versions[1].edition));
    }

    #[test]
    fn tidying_touches_only_what_is_out_of_place() {
        let files = [
            file("a", "Season 01", "[Oak] Harbor - S01E01.mkv"),
            file("b", "", "[Oak] Harbor - S01E02.mkv"),
            file("s", "", "[Oak] Harbor - S01E02.en.ass"),
            file("c", "", "[Oak] Harbor - S02E01.mkv"),
            file("d", "", ".[Oak] Harbor - S01E03.mkv.51EoBz"),
        ];
        let changes = tidy(Kind::Anime, &files);
        assert_eq!(changes.len(), 3);
        assert!(matches!(&changes[1], Change::Move { uid, season: 1, .. } if uid == "s"));
        assert!(matches!(&changes[0], Change::Move { uid, season: 1, .. } if uid == "b"));
        assert!(matches!(&changes[2], Change::Trash { uid, .. } if uid == "d"));
    }

    #[test]
    fn a_new_season_lies_as_the_library_does() {
        let (one, two) = (BTreeSet::from([4]), BTreeSet::from([1, 2]));
        assert!(is_season_alone(&[], &one, true));
        assert!(!is_season_alone(&[], &one, false));
        assert!(!is_season_alone(&[], &two, true));
    }

    #[test]
    fn a_volume_missing_in_between_is_reported() {
        let manga = Series {
            kind: Kind::Manga,
            ..series()
        };
        let have = [1, 2, 4].map(Item::Volume);
        assert_eq!(missing(&manga, &have), [Item::Volume(3)]);
        // Between chapters a gap means nothing then: a volume may hold them.
        let loose = [
            Item::Volume(1),
            Item::Chapter("9".into()),
            Item::Chapter("12".into()),
        ];
        assert!(missing(&manga, &loose).is_empty());
    }
}
