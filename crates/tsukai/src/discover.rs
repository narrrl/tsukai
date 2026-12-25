//! Finding something to follow or take: what the sources offer, and which
//! series of the library could go on.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use serde::Serialize;
use tsukai_core::edition::Edition;
use tsukai_core::follow::{Match, Rule, Unit};
use tsukai_core::numbers::Numbers;
use tsukai_core::release::{Item, Kind, Release, fold, stated_seasons};
use tsukai_core::store::Series;
use tsukai_core::story::{Part, Role, Story};
use tsukai_core::{layout, pack};
use tsukai_engine::FeedEntry;

use crate::app::{App, now};
use crate::collection::{self, Place};
use crate::config::Source;
use crate::propose::{self, search_address};
use crate::watch;

/// How long a search answer is shown again without asking the site.
const FRESH: Duration = Duration::from_secs(300);
/// Between two requests, so a long list of series does not press a site.
const SPACING: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 1 });

/// Feeds by address, and when they were read.
type Answers = HashMap<String, (Instant, Arc<Vec<FeedEntry>>)>;

#[derive(Default)]
pub struct Browser {
    answers: Mutex<Answers>,
    turn: tokio::sync::Mutex<Option<Instant>>,
    review: Mutex<Review>,
}

impl Browser {
    /// Wait until the sites may be asked again.
    pub async fn turn(&self) {
        let mut last = self.turn.lock().await;
        if let Some(last) = *last {
            tokio::time::sleep_until((last + SPACING).into()).await;
        }
        *last = Some(Instant::now());
    }

    pub fn review(&self) -> Review {
        self.review.lock().clone()
    }
}

/// Read a feed, or give the answer of a moment ago again.
pub async fn read(app: &App, url: &str) -> Result<Arc<Vec<FeedEntry>>> {
    recall(app, url, app.engine.feed(url)).await
}

/// The same for a page that may be a list instead of a feed.
pub async fn read_page(app: &App, url: &str, later: bool) -> Result<Arc<Vec<FeedEntry>>> {
    recall(app, &format!("page {url}"), app.engine.listing(url, later)).await
}

async fn recall(
    app: &App,
    url: &str,
    ask: impl Future<Output = Result<Vec<FeedEntry>>>,
) -> Result<Arc<Vec<FeedEntry>>> {
    let kept = |answers: &Answers| {
        answers
            .get(url)
            .filter(|(at, _)| at.elapsed() < FRESH)
            .map(|(_, entries)| entries.clone())
    };
    if let Some(entries) = kept(&app.browser.answers.lock()) {
        return Ok(entries);
    }
    app.browser.turn().await;
    let entries = Arc::new(ask.await?);
    let mut answers = app.browser.answers.lock();
    answers.retain(|_, (at, _)| at.elapsed() < FRESH);
    answers.insert(url.to_owned(), (Instant::now(), entries.clone()));
    Ok(entries)
}

fn sources(app: &App, kind: Kind) -> Result<Vec<Source>> {
    let mut sources = app.settings()?.sources;
    sources.retain(|source| source.kind == kind);
    if sources.is_empty() {
        bail!("add a source for {} under Settings first", kind.as_str());
    }
    Ok(sources)
}

/// Ask every source of a kind. One that fails is passed over as long as
/// another answers.
pub async fn search(app: &App, kind: Kind, words: &str) -> Result<Vec<FeedEntry>> {
    let mut entries: Vec<FeedEntry> = Vec::new();
    let mut failure = None;
    let mut answered = false;
    for source in sources(app, kind)? {
        match read(app, &search_address(&source.url, words)).await {
            Ok(found) => {
                answered = true;
                for entry in found.iter() {
                    if !entries.iter().any(|own| own.source == entry.source) {
                        entries.push(entry.clone());
                    }
                }
            }
            Err(e) => failure = Some(e.context(format!("{} does not answer", source.name))),
        }
    }
    match failure {
        Some(e) if !answered => Err(e),
        _ => Ok(entries),
    }
}

/// Search for a name as it stands and other words. Some sites look for every
/// word by itself and for parts of words too, so that a name of short words
/// finds nearly everything. Not all of them know phrases.
async fn search_phrase(app: &App, kind: Kind, name: &str, rest: &str) -> Result<Vec<FeedEntry>> {
    let name = name.replace('"', " ");
    let name = name.trim();
    if name.contains(' ') {
        let found = search(app, kind, format!("\"{name}\" {rest}").trim()).await?;
        if !found.is_empty() {
            return Ok(found);
        }
    }
    search(app, kind, format!("{name} {rest}").trim()).await
}

/// Everything the sources have of one AniList entry: what goes by its own name,
/// and what goes by the name of its show and the number of the season.
///
/// A source answers with its newest releases only. While a second season is
/// coming out, that is nothing but the second, so the first is asked for by its
/// number as well, and what is of later seasons is left out.
pub async fn search_entry(app: &App, id: u64, names: &[String]) -> Result<Vec<FeedEntry>> {
    // The entries around it tell which season it is.
    if app.settings()?.anilist
        && let Err(e) = collection::gather(app, BTreeSet::from([id])).await
    {
        tracing::warn!("what is around a title could not be looked up: {e:#}");
    }
    let mut found = Vec::new();
    for name in names.iter().take(3) {
        found = search(app, Kind::Anime, name).await?;
        if !found.is_empty() {
            break;
        }
    }
    if let Some(place) = collection::place_of(app, id)? {
        for (name, rest) in place.searches() {
            for entry in search_phrase(app, Kind::Anime, &name, &rest).await? {
                let new = !found.iter().any(|own| own.source == entry.source);
                if new && place.is_in(&entry.title) {
                    found.push(entry);
                }
            }
        }
        if place.is_first() {
            let seasons = collection::seasons(app, id)?;
            found.retain(|entry| !collection::is_later(&entry.title, &seasons));
        }
    }
    Ok(found)
}

// Sources

/// Where a site's search feed could be, the likeliest first.
///
/// People paste what is in their address bar. Most sites run one of a few
/// programs, and each program has its feed in the same place everywhere.
fn feed_addresses(address: &str, kind: Kind) -> Result<Vec<String>> {
    let address = address.trim();
    let address = if address.contains("://") {
        address.to_owned()
    } else {
        format!("https://{address}")
    };
    if address.contains("{query}") {
        return Ok(vec![address]);
    }
    let url = url::Url::parse(&address).context("this is not an address")?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        bail!("this is not the address of a site");
    }
    let origin = url.origin().ascii_serialization();
    let given: Vec<(String, String)> = url.query_pairs().into_owned().collect();
    let encode =
        |text: &str| -> String { url::form_urlencoded::byte_serialize(text.as_bytes()).collect() };
    let value = |name: &str| {
        given
            .iter()
            .find(|(key, value)| key == name && !value.is_empty())
            .map(|(_, value)| encode(value))
    };
    let mut out = Vec::new();

    let path = url.path().trim_end_matches('/');
    if path.ends_with("/api") || value("apikey").is_some() {
        let category = match kind {
            Kind::Anime => "5070",
            Kind::Manga => "7000",
            Kind::Other => bail!("a watch has addresses of its own"),
        };
        let category = value("cat").unwrap_or_else(|| category.into());
        let key = value("apikey").map_or(String::new(), |key| format!("&apikey={key}"));
        out.push(format!(
            "{origin}{path}?t=search&cat={category}{key}&q={{query}}"
        ));
    }

    // The address itself, with the words that were searched for taken out.
    const WORDS: &[&str] = &["q", "query", "search", "term", "keyword", "keywords"];
    let own = given
        .iter()
        .any(|(key, _)| WORDS.contains(&key.as_str()))
        .then(|| {
            let pairs: Vec<String> = given
                .iter()
                .map(|(key, value)| match WORDS.contains(&key.as_str()) {
                    true => format!("{}={{query}}", encode(key)),
                    false => format!("{}={}", encode(key), encode(value)),
                })
                .collect();
            format!("{origin}{}?{}", url.path(), pairs.join("&"))
        });
    out.extend(own);

    let category = value("c").unwrap_or_else(|| {
        match kind {
            Kind::Anime => "1_2",
            Kind::Manga => "3_1",
            Kind::Other => "0_0",
        }
        .into()
    });
    let user = value("u").or_else(|| {
        let user = path.strip_prefix("/user/")?.split('/').next()?;
        (!user.is_empty()).then(|| user.to_owned())
    });
    let user = user.map_or(String::new(), |user| format!("&u={user}"));
    let filter = value("f").unwrap_or_else(|| "0".into());
    out.push(format!(
        "{origin}/?page=rss&c={category}&f={filter}{user}&q={{query}}"
    ));
    out.push(format!("{origin}/rss?q={{query}}"));
    out.dedup();
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FoundSource {
    pub source: Source,
    /// The latest titles there, so a person sees it is the right place.
    pub titles: Vec<String>,
}

/// Turn a pasted address into a source by trying where its feed could be.
pub async fn find_source(app: &App, address: &str, kind: Kind) -> Result<FoundSource> {
    let mut failure = None;
    for url in feed_addresses(address, kind)? {
        match read(app, &search_address(&url, "")).await {
            Ok(entries) if !entries.is_empty() => {
                let name = url::Url::parse(&url.replace("{query}", ""))
                    .ok()
                    .and_then(|url| Some(url.host_str()?.trim_start_matches("www.").to_owned()))
                    .unwrap_or_else(|| "Source".into());
                return Ok(FoundSource {
                    titles: entries.iter().take(3).map(|e| e.title.clone()).collect(),
                    source: Source { name, kind, url },
                });
            }
            Ok(_) => {}
            Err(e) => failure = Some(e),
        }
    }
    let hint = "no search feed was found there. If the site has one, paste its address with \
                {query} where the words go";
    match failure {
        Some(e) => Err(e.context(hint)),
        None => bail!(hint),
    }
}

// Releases

/// A release a person can take.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Offer {
    pub title: String,
    pub source: String,
    pub published: Option<i64>,
    pub size: Option<u64>,
    pub seeders: Option<u32>,
    pub group: Option<String>,
    pub height: Option<u32>,
    pub edition: Edition,
    /// `None` when only its files tell.
    pub item: Option<Item>,
    pub batch: bool,
    /// The seasons it says it holds, which may be nothing.
    pub seasons: Vec<u32>,
    pub owned: bool,
}

/// Releases of a series: under its own names, or for the words given.
pub async fn offers(app: &App, series: &Series, words: Option<&str>) -> Result<Vec<Offer>> {
    let files = app.store.files(series.id)?;
    let titles = propose::titles(series, &files);
    let story = match series.kind {
        Kind::Anime => collection::story_of(app, series.id)?,
        Kind::Manga | Kind::Other => None,
    };
    let entries = match words {
        Some(words) => search(app, series.kind, words).await?,
        None => releases(app, series, &titles, story.as_ref()).await?,
    };
    let library = app.store.library(series.id)?;
    // Its other seasons may be in folders of their own.
    let elsewhere: BTreeSet<Item> = story
        .iter()
        .flat_map(|story| &story.parts)
        .filter(|part| part.role == Role::Season)
        .flat_map(|part| part.held.keys().filter_map(|number| part.item(*number)))
        .collect();
    let known = numbers(app, series, &titles, &entries).await?;
    let mut offers: Vec<Offer> = entries
        .into_iter()
        .filter_map(|entry| {
            let release = Release::parse(&entry.title, series.kind);
            if release.unreadable {
                return None;
            }
            // Under the name of a season, episode one is the first of that.
            let called = release
                .aliases
                .iter()
                .filter(|_| !release.batch)
                .find_map(|alias| {
                    let story = story.as_ref()?;
                    story.episode_called(&alias.title, alias.season, alias.episode?)
                });
            let placed = called.and_then(|(part, number)| {
                Some((part.item(number)?, part.held.contains_key(&number)))
            });
            // `Harbor Dawn - 01` is not episode one of Harbor.
            let sequel = series.kind == Kind::Anime
                && release
                    .aliases
                    .iter()
                    .all(|alias| alias.season.is_none() && pack::is_sequel(&alias.title, &titles));
            let item = propose::stated_item(&entry.title, &release, series.kind)
                .filter(|_| !sequel)
                .and_then(|item| match item {
                    Item::Episode { season, number } => {
                        let own = known.get(&(release.group.clone(), season));
                        let number = own.map_or(Some(number), |own| own.settle(number))?;
                        Some(Item::Episode { season, number })
                    }
                    item => Some(item),
                });
            let (item, held) = match placed {
                Some((item, held)) => (Some(item), held),
                None => (item, false),
            };
            Some(Offer {
                owned: held
                    || item
                        .as_ref()
                        .is_some_and(|item| library.contains_key(item) || elsewhere.contains(item)),
                item,
                seasons: stated_seasons(&entry.title, &release),
                batch: release.batch,
                group: release.group,
                height: release.height,
                edition: release.edition,
                title: entry.title,
                source: entry.source,
                published: entry.published,
                size: entry.size,
                seeders: entry.seeders,
            })
        })
        .collect();
    offers.sort_by_key(|offer| std::cmp::Reverse(offer.published));
    Ok(offers)
}

/// An answer this long may have been cut off. Sites give 50 to 100 releases,
/// the newest first.
const CUT_OFF: usize = if cfg!(test) { 2 } else { 50 };

/// What the sources have under the names of a series. Where newer releases may
/// have pushed out its own, it is looked for by season as well.
async fn releases(
    app: &App,
    series: &Series,
    titles: &[String],
    story: Option<&Story>,
) -> Result<Vec<FeedEntry>> {
    let mut found: Vec<FeedEntry> = Vec::new();
    let mut cut_off = false;
    for title in titles.iter().take(4) {
        found = search(app, series.kind, title).await?;
        cut_off |= found.len() >= CUT_OFF;
        found.retain(|entry| is_titled(&entry.title, series.kind, titles));
        if !found.is_empty() {
            break;
        }
    }
    if !found.is_empty() && !cut_off {
        return Ok(found);
    }
    let own = series.meta.as_ref().and_then(|meta| meta.anilist_id);
    let mut parts: Vec<&Part> = story
        .iter()
        .flat_map(|story| &story.parts)
        .filter(|part| part.role == Role::Season)
        .filter(|part| part.series == Some(series.id) || Some(part.id) == own)
        .collect();
    // Those that lack something first; each costs a few searches.
    parts.sort_by_key(|part| part.wanted.is_empty());
    let mut searches: Vec<(String, String, Option<Place>)> = Vec::new();
    if cut_off && let Some(title) = titles.first() {
        searches.push((title.clone(), String::new(), None));
    }
    for part in parts.into_iter().take(2) {
        let Some(place) = collection::place_of(app, part.id)? else {
            continue;
        };
        for (name, rest) in place.searches() {
            searches.push((name, rest, Some(place.clone())));
        }
    }
    for (name, rest, place) in searches {
        let more = match search_phrase(app, series.kind, &name, &rest).await {
            Ok(more) => more,
            // What was found is worth showing.
            Err(e) if !found.is_empty() => {
                tracing::warn!("a search for {name:?} failed: {e:#}");
                break;
            }
            Err(e) => return Err(e),
        };
        for entry in more {
            let new = !found.iter().any(|own| own.source == entry.source);
            let named = is_titled(&entry.title, series.kind, titles);
            if new && (named || place.as_ref().is_some_and(|own| own.is_in(&entry.title))) {
                found.push(entry);
            }
        }
    }
    Ok(found)
}

/// What is known of the numbers of every group's seasons.
async fn numbers(
    app: &App,
    series: &Series,
    titles: &[String],
    entries: &[FeedEntry],
) -> Result<HashMap<(Option<String>, u32), Numbers>> {
    let mut known = HashMap::new();
    if series.kind != Kind::Anime {
        return Ok(known);
    }
    for entry in entries {
        let release = Release::parse(&entry.title, series.kind);
        let Some(Item::Episode { season, .. }) =
            propose::stated_item(&entry.title, &release, series.kind)
        else {
            continue;
        };
        let key = (release.group, season);
        if known.contains_key(&key) {
            continue;
        }
        let mut rule = Rule {
            titles: titles.to_vec(),
            group: key.0.clone(),
            season: Some(season),
            ..Rule::default()
        };
        watch::learn(app, Some(series.id), &mut rule, entries).await?;
        known.insert(key, rule.numbers);
    }
    Ok(known)
}

fn is_titled(title: &str, kind: Kind, titles: &[String]) -> bool {
    Release::parse(title, kind).aliases.iter().any(|alias| {
        titles
            .iter()
            .any(|own| layout::same_series(own, &alias.title))
    })
}

/// A series as the newest releases show it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Latest {
    pub title: String,
    pub groups: BTreeSet<String>,
    pub items: BTreeSet<Item>,
    pub published: Option<i64>,
    /// Its page here, when the library has it.
    pub series: Option<i64>,
}

/// What came out last, by series.
pub async fn latest(app: &App, kind: Kind) -> Result<Vec<Latest>> {
    let mut entries = search(app, kind, "").await?;
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.published));
    let own = app.store.all_series()?;
    Ok(by_series(&entries, kind, &own))
}

fn by_series(entries: &[FeedEntry], kind: Kind, own: &[Series]) -> Vec<Latest> {
    let mut found: Vec<(BTreeSet<String>, Latest)> = Vec::new();
    for entry in entries {
        let release = Release::parse(&entry.title, kind);
        let names: BTreeSet<String> = release
            .aliases
            .iter()
            .map(|alias| fold(&alias.title))
            .filter(|name| !name.is_empty())
            .collect();
        let Some(first) = release.aliases.iter().find(|a| !a.title.trim().is_empty()) else {
            continue;
        };
        if release.unreadable {
            continue;
        }
        let at = match found
            .iter()
            .position(|(known, _)| !known.is_disjoint(&names))
        {
            Some(at) => at,
            None => {
                found.push((
                    BTreeSet::new(),
                    Latest {
                        title: first.title.trim().to_owned(),
                        groups: BTreeSet::new(),
                        items: BTreeSet::new(),
                        published: entry.published,
                        series: None,
                    },
                ));
                found.len() - 1
            }
        };
        let (known, latest) = &mut found[at];
        known.extend(names);
        latest
            .items
            .extend(propose::stated_item(&entry.title, &release, kind));
        latest.groups.extend(release.group);
    }
    found
        .into_iter()
        .map(|(names, mut latest)| {
            latest.series = own
                .iter()
                .filter(|series| series.kind == kind)
                .find(|series| {
                    let meta = series.meta.iter().flat_map(|meta| &meta.titles);
                    std::iter::once(&series.title)
                        .chain(meta)
                        .any(|title| names.contains(&fold(title)))
                })
                .map(|series| series.id);
            latest
        })
        .collect()
}

// Going on with what is there

/// Point a rule at a search that finds its group's releases, under whichever
/// of its names that is. Leaves it alone when none does.
pub async fn settle_feeds(app: &App, rule: &mut Rule) -> Result<Vec<FeedEntry>> {
    let sources = sources(app, rule.kind)?;
    // Season and number aside: an old release proves the search as well.
    let probe = Rule {
        titles: rule.titles.clone(),
        group: rule.group.clone(),
        kind: rule.kind,
        ..Rule::default()
    };
    let by = rule.group.clone().unwrap_or_default();
    for title in rule.titles.clone().iter().take(4) {
        let words = format!("{title} {by}").trim().to_owned();
        let entries = search(app, rule.kind, &words).await?;
        let ours = entries.iter().any(|entry| {
            !matches!(
                probe.judge(&entry.title),
                Match::No("another series" | "another group")
            )
        });
        if ours {
            rule.feeds = sources
                .iter()
                .map(|source| search_address(&source.url, &words))
                .collect();
            return Ok(entries);
        }
    }
    Ok(Vec::new())
}

/// Whether the library's series could be followed, and what that would bring.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Review {
    pub running: bool,
    pub done: usize,
    pub total: usize,
    pub at: Option<i64>,
    pub error: Option<String>,
    pub found: Vec<Suggestion>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Suggestion {
    pub series: i64,
    pub title: String,
    pub cover: bool,
    pub group: String,
    pub last: Option<Item>,
    /// More episodes are announced.
    pub airing: bool,
    /// Out, and after what the library has.
    pub new: Vec<Item>,
    /// Out, and missing in between.
    pub gaps: Vec<Item>,
    /// How large each of these is, as far as its source says.
    pub sizes: BTreeMap<Item, u64>,
    pub rule: Rule,
}

/// Start looking through the library, unless that is under way.
pub fn start_review(app: &Arc<App>) {
    {
        let mut review = app.browser.review.lock();
        if review.running {
            return;
        }
        *review = Review {
            running: true,
            ..Review::default()
        };
    }
    let app = app.clone();
    tokio::spawn(async move {
        let result = review(&app).await;
        let mut review = app.browser.review.lock();
        review.running = false;
        review.at = Some(now());
        review.error = result.err().map(|e| format!("{e:#}"));
    });
}

async fn review(app: &App) -> Result<()> {
    let followed: BTreeSet<i64> = app.store.follows()?.iter().map(|f| f.series_id).collect();
    let mut waiting = Vec::new();
    for series in app.store.all_series()? {
        if series.kind == Kind::Other || followed.contains(&series.id) {
            continue;
        }
        let files = app.store.files(series.id)?;
        let items: Vec<Item> = files.iter().filter_map(|file| file.item.clone()).collect();
        let meta = series.meta.as_ref();
        let status = meta.and_then(|meta| meta.status.clone());
        let over = status.as_deref() == Some("FINISHED");
        if over && propose::missing(&series, &items).is_empty() {
            continue;
        }
        let rule = propose::follow(&series, &files, &[]);
        if rule.group.is_none() {
            continue;
        }
        waiting.push((status.as_deref() != Some("RELEASING"), series, rule, items));
    }
    // What is still coming out first.
    waiting.sort_by_key(|(quiet, series, ..)| (*quiet, series.title.to_lowercase()));
    app.browser.review.lock().total = waiting.len();
    let mut failures = 0;
    for (quiet, series, rule, items) in waiting {
        match suggest(app, &series, rule, &items, !quiet).await {
            Ok(suggestion) => {
                failures = 0;
                app.browser.review.lock().found.extend(suggestion);
            }
            Err(e) => {
                failures += 1;
                // A site that is down stays down for the rest of the list.
                if failures == 3 {
                    return Err(e);
                }
            }
        }
        app.browser.review.lock().done += 1;
    }
    Ok(())
}

async fn suggest(
    app: &App,
    series: &Series,
    mut rule: Rule,
    items: &[Item],
    airing: bool,
) -> Result<Option<Suggestion>> {
    let Some(group) = rule.group.clone() else {
        return Ok(None);
    };
    let entries = settle_feeds(app, &mut rule).await?;
    if entries.is_empty() {
        return Ok(None);
    }
    watch::learn(app, Some(series.id), &mut rule, &entries).await?;
    let library = app.store.library(series.id)?;
    let wanted = |rule: &Rule| -> Vec<Item> {
        let found: BTreeSet<Item> = watch::verdicts(rule, &entries, &library)
            .into_iter()
            .filter(|verdict| verdict.refused.is_none() && !verdict.owned)
            .filter_map(|verdict| verdict.item)
            .filter(|item| !library.contains_key(item))
            .collect();
        found.into_iter().collect()
    };
    let mut sizes = BTreeMap::new();
    let mut measure = |rule: &Rule, items: &[Item]| {
        for verdict in watch::verdicts(rule, &entries, &library) {
            if let (Some(item), Some(size)) = (verdict.item, verdict.size)
                && items.contains(&item)
            {
                sizes.entry(item).or_insert(size);
            }
        }
    };
    let mut new = wanted(&rule);
    let mut gaps = wanted(&Rule {
        from: None,
        ..rule.clone()
    });
    gaps.retain(|item| !new.contains(item));
    let any = Rule {
        from: None,
        ..rule.clone()
    };
    measure(&any, &[new.as_slice(), gaps.as_slice()].concat());
    if new.is_empty() && rule.kind == Kind::Anime {
        // The group may be on with the next season already.
        let mut next = Rule {
            season: Some(rule.season.unwrap_or(1) + 1),
            from: None,
            ..rule.clone()
        };
        watch::learn(app, Some(series.id), &mut next, &entries).await?;
        let found = wanted(&next);
        if !found.is_empty() {
            measure(&next, &found);
            (new, rule) = (found, next);
            gaps.clear();
        }
    }
    if new.is_empty() && gaps.is_empty() && !airing {
        return Ok(None);
    }
    Ok(Some(Suggestion {
        series: series.id,
        title: series.title.clone(),
        cover: app.store.cover(series.id)?.is_some(),
        group,
        last: items.iter().max().cloned(),
        airing,
        new,
        gaps,
        sizes,
        rule,
    }))
}

/// Follow series the way the review found works, or as their files suggest.
/// Returns how many are followed now, and the ones no group is known for.
pub async fn follow_all(app: &App, ids: &[i64], gaps: bool) -> Result<(usize, Vec<String>)> {
    let review = app.browser.review();
    let followed: BTreeSet<i64> = app.store.follows()?.iter().map(|f| f.series_id).collect();
    let (mut done, mut left) = (0, Vec::new());
    for id in ids {
        if followed.contains(id) {
            continue;
        }
        let Some(series) = app.store.series(*id)? else {
            continue;
        };
        let checked = review.found.iter().find(|found| found.series == *id);
        let files = app.store.files(*id)?;
        let own: Vec<Item> = files.iter().filter_map(|file| file.item.clone()).collect();
        let mut rule = match checked {
            Some(found) => found.rule.clone(),
            None => {
                let mut rule = propose::follow(&series, &files, &sources(app, series.kind)?);
                if rule.group.is_some() {
                    settle_feeds(app, &mut rule).await?;
                }
                rule
            }
        };
        if rule.group.is_none() {
            left.push(series.title);
            continue;
        }
        if gaps {
            // Only what was announced. Without a first one, a batch would
            // bring everything the group ever made of it.
            let lacks = match checked {
                Some(found) => found.gaps.clone(),
                None => propose::missing(&series, &own),
            };
            rule.also = lacks
                .iter()
                .filter_map(|item| match item {
                    Item::Episode { season, number } => {
                        (*season == rule.season.unwrap_or(1)).then_some(*number)
                    }
                    Item::Volume(number) => (rule.unit == Unit::Volumes).then_some(*number),
                    _ => item.chapter(),
                })
                .collect();
        }
        app.store.add_follow(*id, &rule, now())?;
        done += 1;
    }
    app.browser
        .review
        .lock()
        .found
        .retain(|found| !ids.contains(&found.series));
    app.feeds.wake();
    app.feeds.due.notify_one();
    Ok((done, left))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pasted_address_leads_to_its_feed() {
        let first = |address: &str, kind| feed_addresses(address, kind).unwrap().remove(0);
        for (address, feed) in [
            (
                "example.org",
                "https://example.org/?page=rss&c=1_2&f=0&q={query}",
            ),
            (
                "https://example.org/user/Oak",
                "https://example.org/?page=rss&c=1_2&f=0&u=Oak&q={query}",
            ),
            (
                "https://example.org/feed?q=harbor&sort=new",
                "https://example.org/feed?q={query}&sort=new",
            ),
            (
                "https://example.org/find?q={query}",
                "https://example.org/find?q={query}",
            ),
            (
                "https://example.org/9/api?apikey=k%26y",
                "https://example.org/9/api?t=search&cat=5070&apikey=k%26y&q={query}",
            ),
        ] {
            assert_eq!(first(address, Kind::Anime), feed);
        }
        let all = feed_addresses("https://example.org/?f=2&c=3_0&q=x", Kind::Manga).unwrap();
        assert!(all.contains(&"https://example.org/?page=rss&c=3_0&f=2&q={query}".to_owned()));
        assert!(feed_addresses("file:///etc/passwd", Kind::Anime).is_err());
        assert!(feed_addresses("", Kind::Anime).is_err());
    }

    #[test]
    fn the_newest_releases_are_gathered_by_series() {
        let entry = |title: &str| FeedEntry {
            title: title.into(),
            ..FeedEntry::default()
        };
        let own = [Series {
            id: 7,
            root_id: 1,
            kind: Kind::Anime,
            folder_uid: None,
            title: "Glass Harbor".into(),
            meta: None,
        }];
        let found = by_series(
            &[
                entry("[Oak] Minato no Akari (Glass Harbor) - S01E11 [1080p]"),
                entry("[Elm] Paper Lanterns - 03 [720p]"),
                entry("[Elm] Minato no Akari - 11 [720p]"),
            ],
            Kind::Anime,
            &own,
        );
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].series, Some(7));
        assert_eq!(found[0].groups.len(), 2);
        assert_eq!(found[0].items.len(), 1);
        assert_eq!(found[1].series, None);
    }
}
