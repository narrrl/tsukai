//! Shows that are followed before anybody has released them. Once the first
//! episode is due, the groups of the preset are watched closely; the first good
//! release makes an ordinary follow of it, with that group and version only.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail};
use tsukai_core::edition::Codec;
use tsukai_core::follow::{Match, Rule};
use tsukai_core::pack;
use tsukai_core::release::{Item, Kind, Release};
use tsukai_core::store::{EventKind, Follow};
use tsukai_core::waiting::{Preset, Rank, Stage, Waiting};
use tsukai_engine::FeedEntry;

use crate::app::{App, now};
use crate::collection;
use crate::pipeline::spoken;
use crate::propose::search_address;
use crate::watch;

/// How often the groups are looked at while a first episode is due.
const CLOSELY: i64 = 5 * 60;
const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
/// After this long a show is looked for as rarely as one that is over.
const TIRED: i64 = 14 * DAY;
/// A failing site is asked again after this long at the latest. An hour more
/// is long on the evening everybody waits for.
const PATIENCE: i64 = 30 * 60;

/// Look for a first release of everything that is due.
pub async fn choose(app: &App) -> Result<()> {
    let mut open = Vec::new();
    for follow in learn(app).await? {
        if let Some(waiting) = &follow.rule.waits
            && waiting.stage(now()) == Stage::Open
        {
            open.push((follow.clone(), waiting.clone()));
        }
    }
    let settings = app.settings()?;
    let every = i64::from(settings.poll_minutes) * 60;

    // The latest of a group is asked for once for all shows, and often. What a
    // show has under its names is asked for as often as any feed.
    let mut paces: BTreeMap<String, i64> = BTreeMap::new();
    let mut wanted = Vec::new();
    for (follow, waiting) in &open {
        let age = now() - waiting.airs.unwrap_or(follow.created_at);
        let (often, seldom) = match age {
            ..DAY => (CLOSELY.min(every), every),
            DAY..TIRED => (every, every),
            _ => (every.max(watch::QUIET), every.max(watch::QUIET)),
        };
        let mut urls = BTreeSet::new();
        for source in settings.sources.iter().filter(|s| s.kind == Kind::Anime) {
            let groups = waiting.preset.groups.iter().map(|group| (group, often));
            let names = names(follow, waiting);
            for (words, pace) in groups.chain(names.iter().map(|name| (name, seldom))) {
                let url = search_address(&source.url, words);
                let known = paces.entry(url.clone()).or_insert(pace);
                *known = pace.min(*known);
                urls.insert(url);
            }
        }
        wanted.push(urls);
    }
    app.feeds.keep_searches(|url| paces.contains_key(url));
    let mut read: BTreeMap<&String, Vec<FeedEntry>> = BTreeMap::new();
    for (url, pace) in &paces {
        if let Some(entries) = watch::search_due(app, url, *pace, PATIENCE).await {
            read.insert(url, entries);
        }
    }

    for ((follow, waiting), urls) in open.iter().zip(&wanted) {
        let mut entries: Vec<FeedEntry> = Vec::new();
        for entry in urls.iter().filter_map(|url| read.get(url)).flatten() {
            if !entries.iter().any(|own| own.source == entry.source) {
                entries.push(entry.clone());
            }
        }
        if !urls.iter().any(|url| read.contains_key(url)) {
            continue;
        }
        if let Err(e) = settle(app, follow, waiting, &entries).await {
            tracing::warn!(
                follow = follow.id,
                "could not look for a first release: {e:#}"
            );
        }
    }
    Ok(())
}

/// Every follow that waits, with what the schedule says today.
async fn learn(app: &App) -> Result<Vec<Follow>> {
    let mut follows = app.store.follows()?;
    follows.retain(|follow| follow.enabled && follow.rule.waits.is_some());
    let entry = |follow: &Follow| follow.rule.waits.as_ref().map(|waiting| waiting.entry);
    let ids: BTreeSet<u64> = follows.iter().filter_map(entry).collect();
    if ids.is_empty() || !app.settings()?.anilist || !app.feeds.may_ask_schedule(&ids) {
        return Ok(follows);
    }
    let ids: Vec<u64> = ids.into_iter().collect();
    let found = match app.anilist.schedule(&ids).await {
        Ok(found) => found,
        Err(e) => {
            app.feeds.schedule_failed();
            tracing::warn!("the schedule could not be looked up: {e:#}");
            return Ok(follows);
        }
    };
    let mut changed = BTreeSet::new();
    for follow in &mut follows {
        let known = follow.clone();
        let Some(waiting) = &mut follow.rule.waits else {
            continue;
        };
        let own = |meta: &&tsukai_core::store::Meta| meta.anilist_id == Some(waiting.entry);
        let Some(meta) = found.iter().map(|found| &found.meta).find(own) else {
            continue;
        };
        let before = waiting.clone();
        waiting.learn(meta.next, is_out(meta.status.as_deref()));
        if *waiting != before && !app.store.learn_follow(&known, &follow.rule)? {
            changed.insert(follow.id);
        }
    }
    // Changed by its owner while the schedule was looked up: the next round
    // has it as it is now.
    follows.retain(|follow| !changed.contains(&follow.id));
    Ok(follows)
}

pub fn is_out(status: Option<&str>) -> bool {
    matches!(status, Some("RELEASING" | "FINISHED"))
}

/// What to search for besides the groups. Of names that begin alike the
/// shortest finds the others too, and no source knows a name in kana.
fn names(follow: &Follow, waiting: &Waiting) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let own = follow.rule.titles.iter().take(3);
    for name in waiting.show.iter().take(3).chain(own) {
        let readable = name.chars().any(|c| c.is_ascii_alphabetic());
        let known = names.iter().any(|own| {
            own.eq_ignore_ascii_case(name) || pack::is_sequel(name, std::slice::from_ref(own))
        });
        if readable && !known {
            names.push(name.clone());
        }
    }
    names.truncate(4);
    names
}

/// A release that could be the first, and the rule it fits.
struct Candidate<'a> {
    entry: &'a FeedEntry,
    release: Release,
    item: Item,
    rule: Rule,
    /// Nothing when it is by another group or in another version.
    rank: Option<Rank>,
}

async fn candidates<'a>(
    app: &App,
    follow: &Follow,
    waiting: &Waiting,
    entries: &'a [FeedEntry],
) -> Result<Vec<Candidate<'a>>> {
    let mut ways = waiting.ways(&follow.rule);
    for way in &mut ways {
        // Only what is new counts, or an old show would vouch for a number.
        let new: Vec<FeedEntry> = entries
            .iter()
            .filter(|entry| !way.is_older(entry.published))
            .cloned()
            .collect();
        watch::learn(app, Some(follow.series_id), way, &new).await?;
    }
    let mut out = Vec::new();
    for entry in entries {
        let fits = ways.iter().find_map(|way| {
            if way.is_older(entry.published) {
                return None;
            }
            match way.judge(&entry.title) {
                Match::One(item) => Some((way, item)),
                _ => None,
            }
        });
        let Some((way, item)) = fits else {
            continue;
        };
        // A rule for the first name counts from one, whatever its season has.
        let number = match &item {
            Item::Episode { number, .. } => {
                number + waiting.before - (way.from.unwrap_or(1).saturating_sub(1))
            }
            _ => continue,
        };
        if !waiting.can_be_out(number, now()) {
            continue;
        }
        let release = Release::parse(&entry.title, Kind::Anime);
        out.push(Candidate {
            rank: waiting.preset.rank(&release),
            rule: way.clone(),
            entry,
            release,
            item,
        });
    }
    Ok(out)
}

/// Follow whoever is first, or say after a day that nobody on the list is.
async fn settle(
    app: &App,
    follow: &Follow,
    waiting: &Waiting,
    entries: &[FeedEntry],
) -> Result<()> {
    let found = candidates(app, follow, waiting, entries).await?;
    let best = found
        .iter()
        .filter_map(|one| Some((one.rank?, one)))
        .min_by_key(|(rank, one)| (*rank, std::cmp::Reverse(one.release.version)));
    if let Some((rank, first)) = best {
        let since = first.entry.published.or(waiting.airs).unwrap_or_default();
        let patience = i64::from(waiting.preset.wait_hours) * HOUR;
        // Somebody higher up may still come.
        if rank.0 == 0 || now() - since >= patience {
            return begin(app, follow, waiting, first, &found);
        }
        return Ok(());
    }
    let due = waiting.airs.unwrap_or(follow.created_at) + DAY;
    if waiting.told || now() < due {
        return Ok(());
    }
    let mut rule = follow.rule.clone();
    rule.waits = Some(Waiting {
        told: true,
        ..waiting.clone()
    });
    if !app.store.learn_follow(follow, &rule)? {
        return Ok(());
    }
    app.tell(
        EventKind::Late,
        Some(follow.series_id),
        &nobody(waiting, &found),
    );
    Ok(())
}

/// Make an ordinary follow of it. From here on, nothing remembers that there
/// was a choice: after a crash the new rule simply reads its feeds.
fn begin(
    app: &App,
    follow: &Follow,
    waiting: &Waiting,
    first: &Candidate,
    all: &[Candidate],
) -> Result<()> {
    let group = first.release.group.clone().context("it names no group")?;
    let mut rule = first.rule.clone();
    // The name it goes by comes first: its other releases are found under it.
    let by = |one: &&Candidate| one.release.is_by(&group);
    let called: Vec<String> = all
        .iter()
        .filter(by)
        .flat_map(|one| &one.release.aliases)
        .map(|alias| alias.title.clone())
        .filter(|name| {
            let own = std::slice::from_ref(name);
            rule.titles
                .iter()
                .any(|title| tsukai_core::layout::same_series(title, &own[0]))
        })
        .collect();
    let name = called.first().or(rule.titles.first()).cloned();
    let name = name.context("it has no name")?;
    let mut titles = vec![name.clone()];
    for title in rule.titles {
        if !titles.contains(&title) {
            titles.push(title);
        }
    }
    titles.truncate(8);
    rule.titles = titles;
    rule.group = Some(group.clone());
    rule.height = first.release.height;
    rule.edition = first.release.edition;
    // Under the shortest name that finds it: how a group writes the season may
    // change along the way.
    let wide = rule
        .titles
        .iter()
        .filter(|title| pack::is_sequel(&name, std::slice::from_ref(*title)))
        .min_by_key(|title| title.len());
    let words = format!("{} {group}", wide.unwrap_or(&name));
    rule.feeds = app
        .settings()?
        .sources
        .iter()
        .filter(|source| source.kind == Kind::Anime)
        .map(|source| search_address(&source.url, &words))
        .collect();
    if !app.store.learn_follow(follow, &rule)? {
        return Ok(());
    }
    app.tell(
        EventKind::Info,
        Some(follow.series_id),
        &format!(
            "Following {} with {group}: {}. {} is out.",
            waiting.title,
            version(&first.release),
            spoken(&first.item),
        ),
    );
    Ok(())
}

fn version(release: &Release) -> String {
    let codec = release.edition.codec.map(called);
    let height = release.height.map(|height| format!("{height}p"));
    let parts: Vec<String> = height.into_iter().chain(codec.map(str::to_owned)).collect();
    match parts.is_empty() {
        true => "version not stated".into(),
        false => parts.join(" "),
    }
}

fn called(codec: Codec) -> &'static str {
    match codec {
        Codec::Avc => "H.264",
        Codec::Hevc => "HEVC",
        Codec::Av1 => "AV1",
    }
}

fn nobody(waiting: &Waiting, found: &[Candidate]) -> String {
    let mut others: Vec<String> = Vec::new();
    for one in found {
        let Some(group) = &one.release.group else {
            continue;
        };
        let text = format!("{group} ({})", version(&one.release));
        if !others.contains(&text) {
            others.push(text);
        }
    }
    others.truncate(6);
    let mut vague = found.iter().filter(|one| {
        let listed = |group: &String| one.release.is_by_any_name(group);
        one.release.edition.codec.is_none() && waiting.preset.groups.iter().any(listed)
    });
    let hint = match vague.next().and_then(|one| one.release.group.as_ref()) {
        Some(group) if !waiting.preset.codecs.is_empty() => format!(
            " {group} is on your list, but names no codec, and you asked for certain ones. \
             Choose none to take it."
        ),
        _ => String::new(),
    };
    let list = waiting.preset.groups.join(", ");
    let title = &waiting.title;
    match others.is_empty() {
        true => format!("{title} has begun, and nobody has released it yet. The search goes on."),
        false => format!(
            "{title} has begun, and there is nothing you want from {list}. Others have it: \
             {}. None of them is taken; choose one on its page, or the search goes on.{hint}",
            others.join(", ")
        ),
    }
}

/// Where a title stands in its show, whether or not the library has any of it.
#[derive(Debug, Default)]
pub struct Stand {
    pub show: Vec<String>,
    pub season: Option<u32>,
    pub before: u32,
    pub offset: Option<u32>,
    pub folder: Option<String>,
    /// The series of the show it goes into, when seasons share a folder.
    pub into: Option<(i64, String)>,
    /// Who the seasons before it are from.
    pub group: Option<String>,
}

pub async fn stand(app: &App, id: u64) -> Result<Stand> {
    collection::gather(app, BTreeSet::from([id])).await?;
    let mut stand = Stand::default();
    let seasons = collection::seasons(app, id)?;
    let titles = collection::titles_of(app, id)?;
    let own = seasons.iter().find(|season| season.titles == titles);
    if let Some(own) = own {
        stand.season = Some(own.number);
        stand.before = own.before;
        stand.offset = seasons
            .iter()
            .filter(|season| season.number < own.number)
            .map(|season| season.count)
            .sum();
        if own.number > 1 || own.before > 0 {
            stand.show = seasons[0].titles.clone();
        }
    }
    if let Some(place) = collection::place_of(app, id)? {
        for name in &place.show {
            if !stand.show.is_empty() && !stand.show.contains(name) {
                stand.show.push(name.clone());
            }
        }
        stand.folder = place.folder;
        stand.into = place.into;
        stand.group = place.group;
    }
    // One of the show's looser names may be this season's own.
    stand.show.retain(|name| !titles.contains(name));
    Ok(stand)
}

/// Whether a preset can find anything.
pub fn check(preset: &Preset) -> Result<()> {
    if preset.groups.iter().all(|group| group.trim().is_empty()) {
        bail!("name at least one group");
    }
    if preset.wait_hours > 24 * 14 {
        bail!("a release waits two weeks at most");
    }
    Ok(())
}
