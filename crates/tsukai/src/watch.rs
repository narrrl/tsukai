//! Reading feeds and queueing what the follows want from them.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use serde::Serialize;
use tsukai_core::follow::{Match, Rule, Unit, VolumePolicy};
use tsukai_core::numbers::Numbers;
use tsukai_core::pack::Season;
use tsukai_core::plan::{self, Library, Pick, Plan, TorrentFile};
use tsukai_core::release::{Item, Kind, Release, version};
use tsukai_core::store::{Decision, EventKind, FileState, Follow, JobFile, Meta, Series};
use tsukai_engine::{FeedEntry, TorrentInfo, Within};

use crate::app::{App, now};
use crate::{pipeline, propose, upcoming};

/// Give up on a torrent whose file list cannot be had after this many polls.
const LOOKS: u32 = 5;
/// The longest a failing feed is left alone.
pub const MAX_BACKOFF: i64 = 6 * 3600;
/// How often the feeds of finished, complete series are read at most.
pub const QUIET: i64 = 6 * 3600;
/// How long after its last file a complete series may still be corrected.
const SETTLED: i64 = 14 * 86_400;

#[derive(Default)]
pub struct Feeds {
    states: Mutex<HashMap<String, FeedState>>,
    /// The same for the searches of shows nobody has released yet.
    searches: Mutex<HashMap<String, FeedState>>,
    /// Which shows the schedule was asked about, and when to ask again.
    schedule: Mutex<(BTreeSet<u64>, i64)>,
    /// One reading at a time: two would each queue what the other has not yet.
    reading: tokio::sync::Mutex<()>,
    /// Feeds to read now rather than at the next tick.
    pub due: tokio::sync::Notify,
    /// Failed inspections, by follow and release.
    failed: Mutex<HashMap<(i64, String), u32>>,
    /// How often everything was to be read again.
    woken: AtomicU64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct FeedState {
    pub read_at: Option<i64>,
    pub entries: usize,
    pub failures: u32,
    pub error: Option<String>,
    #[serde(skip)]
    pub next_at: i64,
}

impl Feeds {
    pub fn state(&self, url: &str) -> FeedState {
        self.states.lock().get(url).cloned().unwrap_or_default()
    }

    pub fn is_reading(&self) -> bool {
        self.reading.try_lock().is_err()
    }

    /// Read every feed again at the next chance.
    pub fn wake(&self) {
        self.woken.fetch_add(1, Ordering::Relaxed);
        for states in [&self.states, &self.searches] {
            for state in states.lock().values_mut() {
                state.next_at = 0;
            }
        }
    }

    pub fn keep_searches(&self, wanted: impl Fn(&str) -> bool) {
        self.searches.lock().retain(|url, _| wanted(url));
    }

    #[cfg(test)]
    pub fn searches_anything(&self) -> bool {
        !self.searches.lock().is_empty()
    }

    /// Whether it is time to ask when these shows begin.
    pub fn may_ask_schedule(&self, ids: &BTreeSet<u64>) -> bool {
        let mut last = self.schedule.lock();
        if last.0 == *ids && now() < last.1 {
            return false;
        }
        *last = (ids.clone(), now() + 3600);
        true
    }

    pub fn schedule_failed(&self) {
        self.schedule.lock().1 = now() + 600;
    }
}

/// Up to a tenth earlier or later, so installations do not call in step.
pub fn jitter(seconds: i64) -> i64 {
    let mut byte = [0u8; 1];
    if getrandom::fill(&mut byte).is_err() {
        return seconds;
    }
    seconds + seconds * (i64::from(byte[0]) - 128) / 1280
}

/// What identifies a release in the list of those already looked into.
pub fn key(entry: &FeedEntry) -> &str {
    entry.info_hash.as_deref().unwrap_or(&entry.id)
}

/// Read a feed if it is time to. A failing one is left alone for longer each
/// time, up to `most`.
async fn read_due(
    app: &App,
    states: &Mutex<HashMap<String, FeedState>>,
    url: &str,
    every: i64,
    most: i64,
) -> Option<Vec<FeedEntry>> {
    let mut state = states.lock().get(url).cloned().unwrap_or_default();
    if state.next_at > now() {
        return None;
    }
    let woken = || app.feeds.woken.load(Ordering::Relaxed);
    let before = woken();
    app.browser.turn().await;
    let entries = match app.engine.feed(url).await {
        Ok(entries) => {
            // A follow changed while this was read is not served from it.
            let pause = if woken() == before { jitter(every) } else { 0 };
            state = FeedState {
                read_at: Some(now()),
                entries: entries.len(),
                next_at: now() + pause,
                ..FeedState::default()
            };
            Some(entries)
        }
        Err(e) => {
            let e = format!("{e:#}");
            tracing::warn!("a feed could not be read: {e}");
            state.failures += 1;
            state.next_at = now() + jitter((every << state.failures.min(6)).min(most));
            state.error = Some(e);
            None
        }
    };
    states.lock().insert(url.to_owned(), state);
    entries
}

/// The same for a search that belongs to no feed of a follow.
pub async fn search_due(app: &App, url: &str, every: i64, most: i64) -> Option<Vec<FeedEntry>> {
    read_due(app, &app.feeds.searches, url, every, most).await
}

/// Whether a series has ended and all its follow is about is here. Then only
/// corrections can come.
fn is_over(app: &App, series: &Series, rule: &Rule) -> Result<bool> {
    let finished = series
        .meta
        .as_ref()
        .is_some_and(|meta| meta.status.as_deref() == Some("FINISHED") && meta.count.is_some());
    if !finished {
        return Ok(false);
    }
    let items: Vec<Item> = app.store.library(series.id)?.into_keys().collect();
    // Beside another season, what ended may not be the one that is followed.
    let its_own = items.iter().all(|item| match item {
        Item::Episode { season, .. } => *season == rule.season.unwrap_or(1),
        _ => true,
    });
    Ok(its_own && !items.is_empty() && propose::missing(series, &items).is_empty())
}

/// Whether a follow has nothing left to do. Its feeds are not read any more,
/// and are again if the series turns out to go on.
pub fn is_done(app: &App, series: &Series, follow: &Follow) -> Result<bool> {
    let last = follow.found_at.unwrap_or(0).max(follow.created_at);
    Ok(
        follow.rule.waits.is_none()
            && now() - last > SETTLED
            && is_over(app, series, &follow.rule)?,
    )
}

/// Read the feeds that are due and queue what is wanted.
pub async fn poll(app: &App) -> Result<()> {
    let _reading = app.feeds.reading.lock().await;
    settle_questions(app)?;
    if let Err(e) = upcoming::choose(app).await {
        tracing::warn!("could not look for first releases: {e:#}");
    }
    let every = i64::from(app.settings()?.poll_minutes) * 60;
    let mut follows = Vec::new();
    let mut over = HashSet::new();
    for follow in app.store.follows()? {
        if !follow.enabled || follow.rule.waits.is_some() {
            continue;
        }
        if let Some(series) = app.store.series(follow.series_id)? {
            if is_done(app, &series, &follow)? {
                continue;
            }
            if is_over(app, &series, &follow.rule)? {
                over.insert(follow.id);
            }
        }
        follows.push(follow);
    }
    let mut urls: Vec<&String> = follows
        .iter()
        .flat_map(|follow| &follow.rule.feeds)
        .collect();
    urls.sort();
    urls.dedup();
    app.feeds.states.lock().retain(|url, _| urls.contains(&url));

    let mut looked = HashMap::new();
    for url in urls {
        let own = || follows.iter().filter(|own| own.rule.feeds.contains(url));
        let quiet = own().all(|follow| over.contains(&follow.id));
        let pace = if quiet { every.max(QUIET) } else { every };
        let states = &app.feeds.states;
        let Some(mut entries) = read_due(app, states, url, pace, MAX_BACKOFF).await else {
            continue;
        };
        // The newest first: a corrected release before the one it corrects.
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.published));
        for follow in own() {
            if let Err(e) = serve(app, follow, &entries, &mut looked).await {
                tracing::warn!(follow = follow.id, "could not serve a follow: {e:#}");
            }
        }
    }
    Ok(())
}

/// Give a rule what it needs to notice a wrong episode number. AniList is only
/// asked when the library and the group's other releases leave a doubt.
pub async fn learn(
    app: &App,
    series_id: Option<i64>,
    rule: &mut Rule,
    entries: &[FeedEntry],
) -> Result<()> {
    let Some(season) = rule.season.filter(|_| rule.kind == Kind::Anime) else {
        rule.numbers = Numbers::default();
        return Ok(());
    };
    let library = match series_id {
        Some(id) => app.store.library(id)?,
        None => Library::new(),
    };
    let mut numbers = Numbers::of(season, library.keys());
    numbers.out = entries
        .iter()
        .filter_map(|entry| rule.stated(&entry.title))
        .collect();
    if numbers.out.iter().any(|number| numbers.doubts(*number)) {
        let series = series_id.map(|id| app.store.series(id)).transpose()?;
        let meta = series.flatten().and_then(|series| series.meta);
        numbers.learn(season, &around(app, meta.as_ref(), season).await?);
    }
    rule.numbers = numbers;
    Ok(())
}

/// The same for the files of one release: a batch of season seven may run from
/// 139 to 159.
async fn learn_within(
    app: &App,
    series_id: i64,
    rule: &mut Rule,
    title: &str,
    info: &TorrentInfo,
) -> Result<()> {
    let Some(season) = rule.season.filter(|_| rule.kind == Kind::Anime) else {
        return Ok(());
    };
    let within = rule.stated_within(title, &info.files);
    rule.numbers.out.extend(&within);
    if rule.numbers.count.is_none() && within.iter().any(|number| rule.numbers.doubts(*number)) {
        let meta = app.store.series(series_id)?.and_then(|series| series.meta);
        rule.numbers
            .learn(season, &around(app, meta.as_ref(), season).await?);
    }
    Ok(())
}

/// The seasons of a show with `season` among them. The folder of a later season
/// is matched with that one, so the ones before it are looked up as well.
async fn around(app: &App, meta: Option<&Meta>, season: u32) -> Result<Vec<Season>> {
    let found = seasons(app, meta).await?;
    match meta.and_then(|meta| meta.anilist_id) {
        Some(id) if found.iter().all(|known| known.number != season) => {
            crate::collection::seasons(app, id)
        }
        _ => Ok(found),
    }
}

/// What AniList knows of a show's seasons. Nothing when it is off or away.
pub async fn seasons(app: &App, meta: Option<&Meta>) -> Result<Vec<Season>> {
    let Some(id) = meta.and_then(|meta| meta.anilist_id) else {
        return Ok(Vec::new());
    };
    if !app.settings()?.anilist {
        return Ok(Vec::new());
    }
    Ok(app.anilist.seasons(id).await.unwrap_or_else(|e| {
        tracing::warn!("the seasons could not be looked up: {e:#}");
        Vec::new()
    }))
}

/// Whether a follow is still as it was looked up. Reading a torrent can take a
/// minute, and its owner may have changed or stopped it meanwhile. What a new
/// rule wants is found when the feed is read next.
fn stands(app: &App, known: &Follow) -> Result<bool> {
    let now = app.store.follow(known.id)?;
    Ok(now.is_some_and(|now| now.is_as(known)))
}

async fn serve(
    app: &App,
    follow: &Follow,
    entries: &[FeedEntry],
    looked: &mut HashMap<String, TorrentInfo>,
) -> Result<()> {
    let known = follow;
    let mut follow = follow.clone();
    learn(app, Some(follow.series_id), &mut follow.rule, entries).await?;
    let follow = &follow;
    let mut library = app.store.library(follow.series_id)?;
    for entry in entries {
        if follow.rule.is_older(entry.published) {
            continue;
        }
        let promised = follow.rule.judge(&entry.title);
        let worth = match &promised {
            Match::No(_) => false,
            Match::One(item) => could_want(&follow.rule, item, &entry.title, &library),
            Match::Look => true,
        };
        if !worth || app.store.has_seen(follow.id, key(entry))? {
            continue;
        }
        let info = match looked.get(key(entry)) {
            Some(info) => info.clone(),
            None => match app.engine.inspect(&entry.source).await {
                Ok(info) => {
                    looked.insert(key(entry).to_owned(), info.clone());
                    info
                }
                Err(_) if !stands(app, known)? => return Ok(()),
                Err(e) => {
                    let attempt = (follow.id, key(entry).to_owned());
                    let failures = {
                        let mut failed = app.feeds.failed.lock();
                        let count = failed.entry(attempt.clone()).or_default();
                        *count += 1;
                        *count
                    };
                    tracing::warn!("could not look into {:?}: {e:#}", entry.title);
                    if failures >= LOOKS {
                        app.feeds.failed.lock().remove(&attempt);
                        app.store.mark_seen(follow.id, key(entry), now())?;
                        app.tell(
                            EventKind::Info,
                            Some(follow.series_id),
                            &format!("Skipped {}: its torrent could not be read.", entry.title),
                        );
                    }
                    continue;
                }
            },
        };
        let attempt = (follow.id, key(entry).to_owned());
        app.feeds.failed.lock().remove(&attempt);
        let mut rule = follow.rule.clone();
        learn_within(app, follow.series_id, &mut rule, &entry.title, &info).await?;
        if !stands(app, known)? {
            return Ok(());
        }
        let mut plan = plan::select(&rule, &entry.title, &info.files, &library);
        // What the owner cancelled only comes back when it is asked for by hand.
        let given_up = app.store.given_up(follow.id, &info.info_hash)?;
        plan.picks.retain(|pick| !given_up.contains(&pick.index));
        plan.volumes.retain(|pick| !given_up.contains(&pick.index));
        let found = !plan.is_empty();
        take(app, follow, entry, &info, plan)?;
        app.store.mark_seen(follow.id, key(entry), now())?;
        if found {
            app.store.follow_found(follow.id, now())?;
            library = app.store.library(follow.series_id)?;
        }
    }
    Ok(())
}

/// Whether looking into a single release could lead to anything.
fn could_want(rule: &Rule, item: &Item, title: &str, library: &Library) -> bool {
    let edition = Release::parse(title, rule.kind).edition;
    library
        .get(item)
        .is_none_or(|own| own.is_corrected_by(rule, version(title, rule.kind), &edition))
}

fn take(
    app: &App,
    follow: &Follow,
    entry: &FeedEntry,
    info: &TorrentInfo,
    plan: Plan,
) -> Result<()> {
    if !plan.picks.is_empty() {
        queue(
            app,
            follow.series_id,
            Some(follow.id),
            &follow.rule,
            &entry.source,
            &entry.title,
            info,
            &plan.picks,
            follow.rule.volumes == VolumePolicy::Replace,
        )?;
    }
    let asked: HashSet<String> = app
        .store
        .asked(follow.series_id)?
        .iter()
        .flat_map(|known| {
            let volumes = volumes_of(&known.question).into_iter();
            volumes
                .map(|(volume, _)| volume.to_string())
                .chain([known.subject.clone()])
        })
        .collect();
    let new: Vec<&Pick> = plan
        .volumes
        .iter()
        .filter(|volume| !asked.contains(&volume.item.to_string()))
        .collect();
    if let (Some(low), Some(high)) = (plan.unsure.first(), plan.unsure.last()) {
        ask_where_to_go_on(app, follow, entry, low, high)?;
    }
    let Some(first) = new.first() else {
        return Ok(());
    };
    let volumes: Vec<_> = new
        .iter()
        .map(|volume| serde_json::json!({ "volume": volume.item, "index": volume.index }))
        .collect();
    let question = serde_json::json!({
        "volumes": volumes,
        "title": entry.title,
        "source": entry.source,
        "follow": follow.id,
    });
    let subject = first.item.to_string();
    if app
        .store
        .ask(follow.series_id, &subject, &question, now())?
    {
        let text = match new.len() {
            1 => "Should it replace the chapters it covers?".to_owned(),
            many => format!("Should its {many} volumes replace the chapters they cover?"),
        };
        app.tell(
            EventKind::Question,
            Some(follow.series_id),
            &format!("{} is out. {text}", entry.title),
        );
    }
    Ok(())
}

/// Volumes are here and chapters are out, and nobody can tell which of them
/// the volumes hold.
fn ask_where_to_go_on(
    app: &App,
    follow: &Follow,
    entry: &FeedEntry,
    low: &Item,
    high: &Item,
) -> Result<()> {
    let title = app
        .store
        .series(follow.series_id)?
        .map_or_else(|| entry.title.clone(), |series| series.title);
    let question = serde_json::json!({
        "title": title,
        "release": entry.title,
        "low": low,
        "high": high,
        "follow": follow.id,
        "first": true,
    });
    if app
        .store
        .ask(follow.series_id, "first chapter", &question, now())?
    {
        app.tell(
            EventKind::Question,
            Some(follow.series_id),
            &format!(
                "{title}: which chapter comes after your volumes? Single chapters are out as well, \
                 and none are taken until you say so, because your volumes may hold them."
            ),
        );
    }
    Ok(())
}

/// The volumes a question is about, and their places in the torrent.
fn volumes_of(question: &serde_json::Value) -> Vec<(Item, usize)> {
    let one = |of: &serde_json::Value| {
        let volume = of["volume"].as_str()?.parse().ok()?;
        Some((volume, of["index"].as_u64()? as usize))
    };
    match question["volumes"].as_array() {
        Some(volumes) => volumes.iter().filter_map(one).collect(),
        // How it was kept when each volume was a question of its own.
        None => one(question).into_iter().collect(),
    }
}

/// The chapters a question is about, by the ids of their files.
fn chapters_of(question: &serde_json::Value) -> Option<Vec<String>> {
    let chapters = question["chapters"].as_array()?.iter();
    Some(
        chapters
            .filter_map(|own| Some(own["uid"].as_str()?.to_owned()))
            .collect(),
    )
}

/// Take back what need not be answered any more: the follow is gone or decides
/// it by itself now, or the files came or went another way.
pub fn settle_questions(app: &App) -> Result<()> {
    let follows = app.store.follows()?;
    for open in app.store.open_decisions()? {
        let stands = match chapters_of(&open.question) {
            Some(uids) => {
                let files = app.store.files(open.series_id)?;
                files.iter().any(|file| uids.contains(&file.uid))
            }
            None if open.question["first"] == true => {
                let library = app.store.library(open.series_id)?;
                let loose = library.keys().any(|own| matches!(own, Item::Chapter(_)));
                !loose
                    && follows.iter().any(|follow| {
                        Some(follow.id) == open.question["follow"].as_i64()
                            && follow.rule.unit == Unit::Chapters
                            && follow.rule.from.is_none()
                    })
            }
            None => {
                let asks = follows.iter().any(|follow| {
                    Some(follow.id) == open.question["follow"].as_i64()
                        && follow.rule.unit == Unit::Chapters
                        && follow.rule.volumes == VolumePolicy::Ask
                });
                let library = app.store.library(open.series_id)?;
                let volumes = volumes_of(&open.question);
                asks && volumes.iter().any(|(own, _)| !library.contains_key(own))
            }
        };
        if !stands {
            app.store.forget_question(open.id)?;
        }
    }
    Ok(())
}

/// Queue chosen files of a torrent, with their subtitles.
#[allow(clippy::too_many_arguments)]
pub fn queue(
    app: &App,
    series_id: i64,
    follow_id: Option<i64>,
    rule: &Rule,
    source: &str,
    title: &str,
    info: &TorrentInfo,
    picks: &[Pick],
    replace_chapters: bool,
) -> Result<(i64, bool)> {
    let files = wanted(series_id, follow_id, rule, info, picks, replace_chapters)?;
    enqueue(app, source, title, info, &files)
}

/// Queue files of a torrent, which may be for several series.
pub fn enqueue(
    app: &App,
    source: &str,
    title: &str,
    info: &TorrentInfo,
    files: &[JobFile],
) -> Result<(i64, bool)> {
    let queued = app
        .store
        .queue(&info.info_hash, source, title, files, now())?;
    app.nudge.notify_one();
    Ok(queued)
}

/// The chosen files with their subtitles, as they are queued.
pub fn wanted(
    series_id: i64,
    follow_id: Option<i64>,
    rule: &Rule,
    info: &TorrentInfo,
    picks: &[Pick],
    replace_chapters: bool,
) -> Result<Vec<JobFile>> {
    let find = |index: usize| -> Result<&TorrentFile> {
        info.files
            .iter()
            .find(|file| file.index == index)
            .context("the torrent has no such file")
    };
    let mut files = Vec::new();
    for pick in picks {
        let file = find(pick.index)?;
        let row = |file: &TorrentFile, companion: bool| JobFile {
            index: file.index,
            series_id,
            follow_id,
            path: file.path.clone(),
            size: file.size,
            item: pick.item.clone(),
            version: pick.version,
            companion,
            replace_chapters: replace_chapters && matches!(pick.item, Item::Volume(_)),
            rule: rule.clone(),
            state: FileState::Wanted,
            node_uid: None,
            error: None,
        };
        files.push(row(file, false));
        // Anything else is taken as it is, subtitles and all.
        if rule.kind == Kind::Other {
            continue;
        }
        for index in plan::companions(&info.files, file) {
            files.push(row(find(index)?, true));
        }
    }
    Ok(files)
}

/// Take chapters from the one that was named, or volumes only.
fn go_on_from(app: &App, decision: &Decision, answer: &str) -> Result<()> {
    let id = decision.question["follow"].as_i64();
    let follow = id.map(|id| app.store.follow(id)).transpose()?.flatten();
    let mut follow = follow.context("the follow this came from is gone")?;
    match answer {
        "volumes" => follow.rule.unit = Unit::Volumes,
        number => {
            let from = number.parse().ok().context("the answer is a chapter")?;
            follow.rule.from = Some(from);
        }
    }
    app.store.answer(decision.id, answer)?;
    // What was left out until now is looked at again.
    app.store
        .update_follow(follow.id, &follow.rule, follow.enabled)?;
    app.feeds.wake();
    app.feeds.due.notify_one();
    Ok(())
}

/// The answers a question about a volume takes.
pub async fn decide(app: &App, id: i64, answer: &str) -> Result<()> {
    let decision = app
        .store
        .decision(id)?
        .context("this has been answered already")?;
    if decision.question["first"] == true {
        return go_on_from(app, &decision, answer);
    }
    if !["replace", "keep", "ignore"].contains(&answer) {
        bail!("the answer is replace, keep or ignore");
    }
    if let Some(uids) = chapters_of(&decision.question) {
        if answer == "replace" {
            let files = app.store.files(decision.series_id)?;
            let still: Vec<String> = files
                .into_iter()
                .map(|file| file.uid)
                .filter(|uid| uids.contains(uid))
                .collect();
            pipeline::discard(app, &still).await?;
        }
    } else if answer != "ignore" {
        let text = |key: &str| {
            decision.question[key]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        let (source, title) = (text("source"), text("title"));
        let follow = decision.question["follow"].as_i64();
        let rule = match follow.map(|id| app.store.follow(id)).transpose()?.flatten() {
            Some(follow) => follow.rule,
            None => bail!("the follow this came from is gone"),
        };
        let info = app.engine.inspect(&source).await?;
        let library = app.store.library(decision.series_id)?;
        let picks: Vec<Pick> = volumes_of(&decision.question)
            .into_iter()
            .filter(|(item, _)| !library.contains_key(item))
            .map(|(item, index)| Pick {
                index,
                item,
                version: version(&title, rule.kind),
                corrects: false,
            })
            .collect();
        let replace = answer == "replace";
        queue(
            app,
            decision.series_id,
            follow,
            &rule,
            &source,
            &title,
            &info,
            &picks,
            replace,
        )?;
    }
    app.store.answer(id, answer)?;
    Ok(())
}

/// What a volume holds, as far as its page names tell.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Covers {
    /// Empty when it does not say.
    pub chapters: Vec<Item>,
    /// Those of them that are in the library by themselves.
    pub here: Vec<Item>,
}

/// Look into a volume a question is about before anything is downloaded.
pub async fn covers(app: &App, id: i64, volume: &Item) -> Result<Covers> {
    let decision = app
        .store
        .decision(id)?
        .context("this has been answered already")?;
    let (_, file) = volumes_of(&decision.question)
        .into_iter()
        .find(|(own, _)| own == volume)
        .context("the question is not about this volume")?;
    let source = decision.question["source"]
        .as_str()
        .context("the question does not say where it is")?
        .to_owned();
    let info_hash = app.engine.inspect(&source).await?.info_hash;
    let within = Within {
        source,
        info_hash,
        file,
    };
    let book = app.engine.peek(&within).await?;
    let mut numbers: Vec<String> = book.chapters.into_keys().collect();
    numbers.sort_by(|a, b| tsukai_core::chapters::natural(a, b));
    let chapters: Vec<Item> = numbers.into_iter().map(Item::Chapter).collect();
    let library = app.store.library(decision.series_id)?;
    let here = chapters
        .iter()
        .filter(|chapter| library.contains_key(chapter))
        .cloned()
        .collect();
    Ok(Covers { chapters, here })
}

/// One line of a rule tried out against its feeds.
#[derive(Debug, Clone, Serialize)]
pub struct Verdict {
    pub title: String,
    pub source: String,
    pub published: Option<i64>,
    pub size: Option<u64>,
    pub seeders: Option<u32>,
    /// Why not, when it would not be taken.
    pub refused: Option<String>,
    pub item: Option<Item>,
    /// The library has it, or it is on its way.
    pub owned: bool,
    /// Only the file list will tell, so it is read when the time comes.
    pub look: bool,
}

/// What a rule would do with what its feeds hold now. Queues nothing.
pub async fn preview(app: &App, series_id: Option<i64>, rule: &Rule) -> Result<Vec<Verdict>> {
    let library = match series_id {
        Some(id) => app.store.library(id)?,
        None => Library::new(),
    };
    let mut entries = Vec::new();
    for url in &rule.feeds {
        entries.extend(crate::discover::read(app, url).await?.iter().cloned());
    }
    let mut rule = rule.clone();
    learn(app, series_id, &mut rule, &entries).await?;
    Ok(verdicts(&rule, &entries, &library))
}

/// Judge releases by their titles, the newest first.
pub fn verdicts(rule: &Rule, entries: &[FeedEntry], library: &Library) -> Vec<Verdict> {
    let mut verdicts: Vec<Verdict> = entries
        .iter()
        .cloned()
        .map(|entry| {
            let (refused, item) = match rule.judge(&entry.title) {
                _ if rule.is_older(entry.published) => {
                    (Some("from before this show began".to_owned()), None)
                }
                Match::No(why) => (Some(why.to_owned()), None),
                Match::One(item) => (None, Some(item)),
                Match::Look => (None, None),
            };
            Verdict {
                owned: item
                    .as_ref()
                    .is_some_and(|item| !could_want(rule, item, &entry.title, library)),
                look: refused.is_none() && item.is_none(),
                title: entry.title,
                source: entry.source,
                published: entry.published,
                size: entry.size,
                seeders: entry.seeders,
                refused,
                item,
            }
        })
        .collect();
    verdicts.sort_by_key(|verdict| std::cmp::Reverse(verdict.published));
    verdicts
}
