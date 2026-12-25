//! Running errands: looking at sites for a folder of anything else, and
//! downloading what fits.
//!
//! What fits is written down first, together with how far the reading got.
//! Downloads then start a few at a time from that list. So a look back over
//! years goes on after a restart, and nothing is taken twice.

use std::collections::{BTreeMap, HashMap};

use anyhow::Result;
use parking_lot::Mutex;
use serde::Serialize;
use tsukai_core::bundle;
use tsukai_core::errand::{Errand, Place, Progress, Span, Told, Trail};
use tsukai_core::follow::Rule;
use tsukai_core::plan::Pick;
use tsukai_core::release::{Item, Kind};
use tsukai_core::seeding::SeedPolicy;
use tsukai_core::store::{EventKind, Find, FindState, Job, JobState, StoredErrand};
use tsukai_engine::{FeedEntry, TorrentInfo};

use crate::app::{App, now};
use crate::discover::read_page;
use crate::sites::{feed_of, page_of};
use crate::watch::{self, FeedState, MAX_BACKOFF, jitter, key};

/// Pages of a look back read in one round, so that new entries and downloads
/// have their turn in between.
const PAGES: usize = 5;
/// Downloads of errands at a time.
const ACTIVE: usize = 3;
/// Give up on a torrent that cannot be read after this many tries.
const LOOKS: u32 = 5;

#[derive(Default)]
pub struct Errands {
    /// How reading went: feeds by their address, look backs by their errand.
    feeds: Mutex<HashMap<String, FeedState>>,
    trails: Mutex<HashMap<i64, FeedState>>,
    /// Something to do now rather than at the next tick.
    pub due: tokio::sync::Notify,
}

impl Errands {
    /// Look again at the next chance.
    pub fn wake(&self) {
        for state in self.feeds.lock().values_mut() {
            state.next_at = 0;
        }
        for state in self.trails.lock().values_mut() {
            state.next_at = 0;
        }
        self.due.notify_one();
    }

    /// What is wrong with the sites of an errand, if anything is.
    pub fn trouble(&self, errand: &StoredErrand) -> Option<String> {
        let feeds = self.feeds.lock();
        let places = errand.rule.places.iter();
        places
            .filter_map(|place| feeds.get(&feed_of(place, &errand.rule))?.error.clone())
            .next()
            .or_else(|| self.trails.lock().get(&errand.id)?.error.clone())
    }

    pub fn read_at(&self, errand: &StoredErrand) -> Option<i64> {
        let feeds = self.feeds.lock();
        let places = errand.rule.places.iter();
        places
            .filter_map(|place| feeds.get(&feed_of(place, &errand.rule))?.read_at)
            .max()
    }
}

/// Everything there is to do for the errands at the moment.
pub async fn round(app: &App) -> Result<()> {
    if app.store.errands()?.is_empty() {
        return Ok(());
    }
    look_for_new(app).await?;
    look_back(app).await?;
    tell_found(app)?;
    fetch(app).await
}

/// Note how a reading went. A failing site is left alone for longer each time.
fn after<K: std::hash::Hash + Eq>(
    states: &Mutex<HashMap<K, FeedState>>,
    id: K,
    every: i64,
    result: Result<Vec<FeedEntry>>,
) -> Option<Vec<FeedEntry>> {
    let mut states = states.lock();
    let state = states.entry(id).or_default();
    match result {
        Ok(entries) => {
            *state = FeedState {
                read_at: Some(now()),
                entries: entries.len(),
                next_at: now() + jitter(every),
                ..FeedState::default()
            };
            Some(entries)
        }
        Err(e) => {
            let e = format!("{e:#}");
            tracing::warn!("a site could not be read: {e}");
            state.failures += 1;
            let wait = every.max(60) << state.failures.min(6);
            state.next_at = now() + jitter(wait.min(MAX_BACKOFF));
            state.error = Some(e);
            None
        }
    }
}

fn is_due<K: std::hash::Hash + Eq>(states: &Mutex<HashMap<K, FeedState>>, id: &K) -> bool {
    states
        .lock()
        .get(id)
        .is_none_or(|state| state.next_at <= now())
}

// Reading

async fn look_for_new(app: &App) -> Result<()> {
    let every = i64::from(app.settings()?.poll_minutes) * 60;
    // Two errands may look at the same address.
    let mut wanted: BTreeMap<String, Vec<(i64, Place)>> = BTreeMap::new();
    for errand in app.store.errands()? {
        if errand.enabled && errand.rule.new {
            for place in &errand.rule.places {
                let address = feed_of(place, &errand.rule);
                let for_it = wanted.entry(address).or_default();
                for_it.push((errand.id, place.clone()));
            }
        }
    }
    let feeds = &app.errands.feeds;
    feeds.lock().retain(|url, _| wanted.contains_key(url));
    for (url, by) in wanted {
        if !is_due(feeds, &url) {
            continue;
        }
        app.browser.turn().await;
        let read = app.engine.listing(&url, false).await;
        let Some(entries) = after(feeds, url, every, read) else {
            continue;
        };
        for (id, place) in by {
            // As it is now: an earlier address may have changed how far it is.
            let errand = app.store.errand(id)?;
            if let Some(mut errand) = errand.filter(|own| own.rule.places.contains(&place)) {
                let finds = pick_new(&mut errand, &place, &entries)?;
                app.store.note_finds(&errand, &finds, now())?;
            }
        }
    }
    Ok(())
}

fn to_find(errand: i64, entry: &FeedEntry, past: bool, state: FindState) -> Find {
    Find {
        errand_id: errand,
        release: key(entry).to_owned(),
        title: entry.title.clone(),
        source: entry.source.clone(),
        size: entry.size,
        published: entry.published,
        past,
        state,
        attempts: 0,
        error: None,
    }
}

fn told(entry: &FeedEntry) -> Told<'_> {
    Told {
        title: &entry.title,
        size: entry.size,
        uploader: entry.uploader.as_deref(),
    }
}

/// What came out since the errand began. When the feed begins later than the
/// last reading ended, the pages in between are read as well.
fn pick_new(errand: &mut StoredErrand, place: &Place, entries: &[FeedEntry]) -> Result<Vec<Find>> {
    let first = !errand.progress.known.contains(&place.feed);
    let dates = || entries.iter().filter_map(|entry| entry.published);
    let mark = errand.progress.marks.get(&place.feed).copied();
    if let (Some(mark), Some(oldest), Some(_)) = (mark, dates().min(), &place.pages)
        && oldest > mark
    {
        let missed = Span {
            from: Some(mark.max(errand.created_at)),
            until: Some(oldest),
        };
        let trail = Trail::new(&place.feed, missed, true);
        errand.progress.trails.push(trail);
    }
    let newest = dates().filter(|at| *at <= now()).max();
    let newest = newest.or(mark).unwrap_or(errand.created_at);
    let feed = place.feed.clone();
    errand.progress.known.insert(feed.clone());
    errand
        .progress
        .marks
        .insert(feed, newest.max(mark.unwrap_or_default()));

    let judge = errand.rule.judge()?;
    let fitting = entries
        .iter()
        .filter(|entry| judge.refuses(place, &told(entry)).is_none());
    let all_of_time = errand.rule.past.is_some_and(|span| span.holds(None));
    Ok(fitting
        .filter_map(|entry| {
            let (past, state) = match entry.published {
                Some(at) if at >= errand.created_at => (false, FindState::Wanted),
                Some(_) => return None,
                None if !first => (false, FindState::Wanted),
                // Nobody knows how old it is, but it was there before.
                None if all_of_time => (true, FindState::Found),
                None => (true, FindState::Passed),
            };
            Some(to_find(errand.id, entry, past, state))
        })
        .collect())
}

async fn look_back(app: &App) -> Result<()> {
    for errand in app.store.errands()? {
        for _ in 0..PAGES {
            let Some(errand) = app.store.errand(errand.id)? else {
                break;
            };
            let due = is_due(&app.errands.trails, &errand.id);
            if !due || !errand.enabled || !errand.progress.is_looking_back() {
                break;
            }
            if !turn_page(app, errand).await? {
                break;
            }
        }
    }
    Ok(())
}

/// Read one more page of a look back. Returns whether to go on.
async fn turn_page(app: &App, mut errand: StoredErrand) -> Result<bool> {
    let trails = &errand.progress.trails;
    let Some(at) = trails.iter().position(|trail| !trail.done) else {
        return Ok(false);
    };
    let mut trail = trails[at].clone();
    let rule = &errand.rule;
    let place = rule.places.iter().find(|place| place.feed == trail.feed);
    let mut finds = Vec::new();
    if let Some(place) = place {
        let page = page_of(place, rule, trail.pages, trail.entries);
        let more = page.is_some();
        let address = page.unwrap_or_else(|| feed_of(place, rule));
        app.browser.turn().await;
        let read = app.engine.listing(&address, trail.pages > 0).await;
        let Some(entries) = after(&app.errands.trails, errand.id, 0, read) else {
            return Ok(false);
        };
        let judge = rule.judge()?;
        for entry in &entries {
            if !trail.span.holds(entry.published) || judge.refuses(place, &told(entry)).is_some() {
                continue;
            }
            let new = rule.new && entry.published.is_some_and(|at| at >= errand.created_at);
            finds.push(match new || trail.catching_up {
                true => to_find(errand.id, entry, false, FindState::Wanted),
                false => to_find(errand.id, entry, true, FindState::Found),
            });
        }
        let page: Vec<_> = entries
            .iter()
            .map(|entry| (key(entry).to_owned(), entry.published))
            .collect();
        trail.read(&page, more);
    } else {
        trail.done = true;
    }
    if trail.done && trail.catching_up {
        errand.progress.trails.remove(at);
    } else {
        errand.progress.trails[at] = trail;
    }
    Ok(app.store.note_finds(&errand, &finds, now())?)
}

/// Say it once when a look back is through.
fn tell_found(app: &App) -> Result<()> {
    for mut errand in app.store.errands()? {
        let Progress { trails, told, .. } = &errand.progress;
        let mut own = trails.iter().filter(|trail| !trail.catching_up).peekable();
        if *told || own.peek().is_none() || own.any(|trail| !trail.done) {
            continue;
        }
        let series = app.store.series(errand.series_id)?;
        let title = series.map_or_else(String::new, |series| series.title);
        let (count, bytes) = app.store.count_finds(errand.id, FindState::Found)?;
        if count > 0 {
            let releases = if count == 1 { "release" } else { "releases" };
            let size = match bytes {
                0 => String::new(),
                _ => format!(", {:.1} GB", bytes as f64 / 1e9),
            };
            app.tell(
                EventKind::Question,
                Some(errand.series_id),
                &format!(
                    "{title}: the look back found {count} {releases}{size}. Nothing is \
                     downloaded until you choose."
                ),
            );
        } else {
            app.tell(
                EventKind::Info,
                Some(errand.series_id),
                &format!("{title}: the look back found nothing that fits."),
            );
        }
        errand.progress.told = true;
        app.store.note_finds(&errand, &[], now())?;
    }
    Ok(())
}

// Downloading

/// Whether a job of anything else is still busy. One nobody shares does not
/// keep the others waiting.
fn is_active(job: &Job) -> bool {
    let busy = [JobState::Queued, JobState::Downloading, JobState::Uploading];
    busy.contains(&job.state)
        && !job.unshared_told
        && job.files.iter().any(|file| file.rule.kind == Kind::Other)
}

/// Start downloads until enough of them run.
async fn fetch(app: &App) -> Result<()> {
    loop {
        let Some(find) = app.store.next_find(now())? else {
            return Ok(());
        };
        let jobs = app.store.open_jobs()?;
        if jobs.iter().filter(|job| is_active(job)).count() >= ACTIVE {
            return Ok(());
        }
        // Without the VPN no torrent can be read, which is not its fault.
        if !app.engine.status().await.is_ok_and(|status| status.ready) {
            return Ok(());
        }
        match begin(app, &find).await {
            Ok(Some(state)) => app.store.set_find(&find, state)?,
            Ok(None) => {}
            Err(e) => {
                let text = format!("{e:#}");
                tracing::warn!("could not look into {:?}: {text}", find.title);
                let gives_up = find.attempts + 1 >= LOOKS;
                let state = match gives_up {
                    true => FindState::Failed,
                    false => FindState::Wanted,
                };
                let wait = 300i64 << find.attempts.min(6);
                app.store.find_failed(&find, state, &text, now() + wait)?;
            }
        }
    }
}

/// Queue one find. Done again after a crash it finds its job and leaves it.
/// Nothing comes of one that was stopped while its torrent was looked up.
async fn begin(app: &App, find: &Find) -> Result<Option<FindState>> {
    let info = app.engine.inspect(&find.source).await?;
    let Some(errand) = app.store.errand_wanting(find)? else {
        return Ok(None);
    };
    if let Some(job) = app.store.job_of(&info.info_hash)?
        && (!find.past || job.state != JobState::Cancelled)
    {
        // Between the two steps below, or taken by hand.
        if find.past {
            app.store.hush_job(job.id)?;
        }
        return Ok(Some(FindState::Queued));
    }
    let files = places(app, errand.series_id, &info)?;
    let size = size_of(&info, &files);
    if files.is_empty() || !errand.rule.fits_size(size) {
        return Ok(Some(FindState::Passed));
    }
    if is_here(app, errand.series_id, &info, &files)? {
        return Ok(Some(FindState::Queued));
    }
    let (job, _) = queue(
        app,
        errand.series_id,
        &find.source,
        &find.title,
        &info,
        files,
        errand.rule.seeding,
    )?;
    if find.past {
        app.store.hush_job(job)?;
    }
    Ok(Some(FindState::Queued))
}

fn size_of(info: &TorrentInfo, files: &[(usize, Item)]) -> u64 {
    let chosen: std::collections::HashSet<usize> = files.iter().map(|(index, _)| *index).collect();
    let files = info.files.iter();
    files
        .filter(|file| chosen.contains(&file.index))
        .map(|file| file.size)
        .sum()
}

/// Whether a folder has every one of these files, going by name and size.
fn is_here(app: &App, series_id: i64, info: &TorrentInfo, files: &[(usize, Item)]) -> Result<bool> {
    let known = app.store.files(series_id)?;
    let known: HashMap<&Item, u64> = known
        .iter()
        .filter_map(|file| Some((file.item.as_ref()?, file.size)))
        .collect();
    let sizes: HashMap<usize, u64> = info.files.iter().map(|f| (f.index, f.size)).collect();
    Ok(files
        .iter()
        .all(|(index, item)| known.contains_key(item) && known.get(item) == sizes.get(index)))
}

/// Where the files of a torrent go in a folder. `series_id` may be of a folder
/// that is yet to be added.
pub fn places(app: &App, series_id: i64, info: &TorrentInfo) -> Result<Vec<(usize, Item)>> {
    let read = |taken: &dyn Fn(&str) -> bool| {
        bundle::read(&info.name, &info.info_hash, &info.files, taken)
    };
    // More of a torrent goes where the rest of it is.
    let job = app.store.job_of(&info.info_hash)?;
    let own = job.iter().flat_map(|job| &job.files);
    let mut own = own.filter(|file| file.series_id == series_id);
    if let Some(top) = own.find_map(|file| bundle::top(&file.item)) {
        return Ok(read(&|name| name != top));
    }
    let plain = read(&|_| false);
    if is_here(app, series_id, info, &plain)? {
        return Ok(plain);
    }
    let library = app.store.library(series_id)?;
    let tops: std::collections::BTreeSet<&str> = library.keys().filter_map(bundle::top).collect();
    Ok(read(&|name| tops.contains(name)))
}

/// Queue files of a torrent for a folder. Returns the job, and whether any of
/// it was new.
pub fn queue(
    app: &App,
    series_id: i64,
    source: &str,
    title: &str,
    info: &TorrentInfo,
    files: Vec<(usize, Item)>,
    seeding: Option<SeedPolicy>,
) -> Result<(i64, bool)> {
    let rule = Rule {
        kind: Kind::Other,
        seeding,
        ..Rule::default()
    };
    let picks: Vec<Pick> = files
        .into_iter()
        .map(|(index, item)| Pick {
            index,
            item,
            version: 1,
            corrects: false,
        })
        .collect();
    watch::queue(
        app, series_id, None, &rule, source, title, info, &picks, false,
    )
}

// Trying out

/// What a rule makes of one entry.
#[derive(Debug, Clone, Serialize)]
pub struct Judged {
    pub title: String,
    pub published: Option<i64>,
    pub size: Option<u64>,
    pub refused: Option<&'static str>,
}

/// What an errand would make of what its sites show now. Queues nothing.
pub async fn preview(app: &App, rule: &Errand) -> Result<Vec<Judged>> {
    let judge = rule.judge()?;
    let mut out: Vec<(String, Judged)> = Vec::new();
    for place in &rule.places {
        for entry in read_page(app, &feed_of(place, rule), false).await?.iter() {
            if out.iter().any(|(known, _)| known == key(entry)) {
                continue;
            }
            let judged = Judged {
                title: entry.title.clone(),
                published: entry.published,
                size: entry.size,
                refused: judge.refuses(place, &told(entry)),
            };
            out.push((key(entry).to_owned(), judged));
        }
    }
    out.sort_by_key(|(_, judged)| std::cmp::Reverse(judged.published));
    Ok(out.into_iter().map(|(_, judged)| judged).collect())
}
