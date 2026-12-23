//! Folders of anything else: adding torrents by hand, and what is watched for
//! them.

use std::sync::Arc;

use anyhow::{Context, Result as Fallible, bail};
use axum::extract::{Path, Query, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tsukai_core::errand::{Errand, Place};
use tsukai_core::release::{Item, Kind};
use tsukai_core::store::{Find, FindState, Series, StoredErrand};

use super::api::{Goal, settle_series};
use super::{Failure, Web};
use crate::app::now;
use crate::errands::{self, Judged};
use crate::sites::{self, Site};

type Shared = State<Arc<Web>>;
type Answer<T> = Result<Json<T>, Failure>;

/// The most finds shown at once. All of them can still be taken together.
const SHOWN: usize = 2000;

pub(super) fn routes() -> Router<Arc<Web>> {
    Router::new()
        .route("/add", post(add))
        .route("/sites/find", post(find_site))
        .route("/errands", get(all).post(create))
        .route("/errands/preview", post(preview))
        .route("/errands/{id}", put(update).delete(remove))
        .route("/errands/{id}/finds", get(finds))
        .route("/errands/{id}/take", post(take))
        .route("/errands/{id}/stop", post(stop))
}

/// Only a library for anything else has any of this.
fn needs_other(series: &Series) -> Fallible<()> {
    if series.kind != Kind::Other {
        bail!("this is only for libraries of anything else");
    }
    Ok(())
}

/// The folder something is for, added when it is new.
fn settle(web: &Web, goal: &Goal) -> Result<i64, Failure> {
    let series = goal.series(web)?;
    needs_other(&series)?;
    match &goal.new {
        Some(new) if goal.series_id.is_none() => settle_series(web, new),
        _ => Ok(series.id),
    }
}

// By hand

#[derive(Deserialize)]
struct Add {
    #[serde(flatten)]
    goal: Goal,
    source: String,
    title: Option<String>,
    /// The files to take, by their index, or all of them.
    files: Option<Vec<usize>>,
}

#[derive(Serialize)]
struct Added {
    series: i64,
    title: String,
}

async fn add(State(web): Shared, Json(body): Json<Add>) -> Answer<Added> {
    needs_other(&body.goal.series(&web)?)?;
    let info = web.app.engine.inspect(&body.source).await?;
    let series = settle(&web, &body.goal)?;
    let mut files = errands::places(&web.app, series, &info)?;
    if let Some(chosen) = &body.files {
        files.retain(|(index, _)| chosen.contains(index));
    }
    if files.is_empty() {
        return Err(anyhow::anyhow!("choose at least one file").into());
    }
    let title = body.title.filter(|title| !title.trim().is_empty());
    let title = title.unwrap_or_else(|| info.name.clone());
    let (_, new) = errands::queue(&web.app, series, &body.source, &title, &info, files, None)?;
    if !new {
        return Err(anyhow::anyhow!("{title} is in the queue already").into());
    }
    Ok(Json(Added { series, title }))
}

/// What the library has at the place of each file, for the list of a torrent.
pub(super) fn listed(
    web: &Web,
    series: &Series,
    info: &tsukai_engine::TorrentInfo,
) -> Fallible<Vec<(usize, Item)>> {
    errands::places(&web.app, series.id, info)
}

// Watches

#[derive(Deserialize)]
struct Pasted {
    address: String,
}

async fn find_site(State(web): Shared, Json(body): Json<Pasted>) -> Answer<Site> {
    Ok(Json(sites::find(&web.app, &body.address).await?))
}

fn given(text: Option<String>) -> Option<String> {
    let text = text?.trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn is_address(address: &str) -> bool {
    url::Url::parse(address).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

/// Put a rule in order, or say what is wrong with it.
fn check(rule: Errand) -> Fallible<Errand> {
    let mut rule = Errand {
        words: rule.words.trim().to_owned(),
        pattern: given(rule.pattern),
        uploader: given(rule.uploader),
        ..rule
    };
    rule.excluded.retain(|word| !word.trim().is_empty());
    if rule.places.is_empty() {
        bail!("say which site to look at");
    }
    let mut seen: Vec<&str> = Vec::new();
    for Place { feed, pages } in &rule.places {
        if !is_address(feed) || !pages.iter().all(|pages| is_address(pages)) {
            bail!("{feed:?} is not an address");
        }
        if seen.contains(&feed.as_str()) {
            bail!("a site is there twice");
        }
        seen.push(feed);
    }
    if let Err(e) = rule.judge() {
        bail!("there is a mistake in the pattern: {e}");
    }
    // A whole site would fill Drive within days.
    let whole = |place: &Place| place.feed.contains("{query}");
    if !rule.is_choosy() && rule.places.iter().any(whole) {
        bail!("say what to look for: words, a pattern or an uploader");
    }
    if !rule.new && rule.past.is_none() {
        bail!("choose new releases, earlier ones or both");
    }
    if let Some(span) = &rule.past
        && let (Some(from), Some(until)) = (span.from, span.until)
        && from >= until
    {
        bail!("the time ends before it begins");
    }
    if let (Some(least), Some(most)) = (rule.min_size, rule.max_size)
        && least > most
    {
        bail!("the smallest size is above the largest");
    }
    Ok(rule)
}

#[derive(Serialize)]
struct Shown {
    #[serde(flatten)]
    errand: StoredErrand,
    /// The name of its folder.
    title: String,
    looking_back: bool,
    /// Finds and their size, by what became of them.
    found: (u64, u64),
    wanted: (u64, u64),
    queued: (u64, u64),
    passed: (u64, u64),
    failed: (u64, u64),
    read_at: Option<i64>,
    trouble: Option<String>,
}

#[derive(Deserialize)]
struct OfSeries {
    series: Option<i64>,
}

async fn all(State(web): Shared, Query(only): Query<OfSeries>) -> Answer<Vec<Shown>> {
    let store = &web.app.store;
    let mut out = Vec::new();
    for errand in store.errands()? {
        if only.series.is_some_and(|series| series != errand.series_id) {
            continue;
        }
        let count = |state| store.count_finds(errand.id, state);
        out.push(Shown {
            title: store
                .series(errand.series_id)?
                .map_or_else(String::new, |series| series.title),
            looking_back: errand.progress.is_looking_back(),
            found: count(FindState::Found)?,
            wanted: count(FindState::Wanted)?,
            queued: count(FindState::Queued)?,
            passed: count(FindState::Passed)?,
            failed: count(FindState::Failed)?,
            read_at: web.app.errands.read_at(&errand),
            trouble: web.app.errands.trouble(&errand),
            errand,
        });
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
struct Create {
    #[serde(flatten)]
    goal: Goal,
    rule: Errand,
}

/// Returns the folder it is for.
async fn create(State(web): Shared, Json(body): Json<Create>) -> Answer<i64> {
    let rule = check(body.rule)?;
    let series = settle(&web, &body.goal)?;
    web.app.store.add_errand(series, &rule, now())?;
    web.app.errands.wake();
    Ok(Json(series))
}

#[derive(Deserialize)]
struct Update {
    rule: Errand,
    enabled: bool,
}

async fn update(State(web): Shared, Path(id): Path<i64>, Json(body): Json<Update>) -> Answer<()> {
    let rule = check(body.rule)?;
    if !web
        .app
        .store
        .update_errand(id, &rule, body.enabled, now())?
    {
        return Err(Failure::missing());
    }
    web.app.errands.wake();
    Ok(Json(()))
}

/// Forget a watch. What it downloaded stays.
async fn remove(State(web): Shared, Path(id): Path<i64>) -> Answer<()> {
    web.app.store.remove_errand(id)?;
    Ok(Json(()))
}

#[derive(Deserialize)]
struct Try {
    rule: Errand,
}

async fn preview(State(web): Shared, Json(body): Json<Try>) -> Answer<Vec<Judged>> {
    let rule = check(Errand {
        // Which releases are wanted is no part of what fits.
        new: true,
        past: None,
        ..body.rule
    })?;
    Ok(Json(errands::preview(&web.app, &rule).await?))
}

#[derive(Deserialize)]
struct OfState {
    state: String,
}

async fn finds(
    State(web): Shared,
    Path(id): Path<i64>,
    Query(query): Query<OfState>,
) -> Answer<Vec<Find>> {
    let state = query.state.parse().ok().context("there is no such list")?;
    let mut finds = web.app.store.finds(id, state)?;
    finds.truncate(SHOWN);
    Ok(Json(finds))
}

#[derive(Deserialize)]
struct Choice {
    /// Take all that wait for an answer but these.
    #[serde(default)]
    except: Option<Vec<String>>,
    /// Take these, whatever became of them, and leave the others be.
    #[serde(default)]
    only: Vec<String>,
}

/// Returns how many are taken.
async fn take(State(web): Shared, Path(id): Path<i64>, Json(body): Json<Choice>) -> Answer<usize> {
    let store = &web.app.store;
    store.errand(id)?.ok_or_else(Failure::missing)?;
    let taken = match body.except {
        Some(except) => store.take_finds_except(id, &except)?,
        None => store.take_finds(id, &body.only)?,
    };
    web.app.errands.due.notify_one();
    Ok(Json(taken))
}

/// Leave out all that waits, for an answer or for its download.
async fn stop(State(web): Shared, Path(id): Path<i64>, Json(body): Json<OfState>) -> Answer<usize> {
    let state = body.state.parse().ok().context("there is no such list")?;
    if !matches!(state, FindState::Found | FindState::Wanted) {
        return Err(anyhow::anyhow!("nothing there waits").into());
    }
    Ok(Json(web.app.store.pass_finds(id, state)?))
}

#[cfg(test)]
mod tests {
    use tsukai_core::errand::Span;

    use super::*;

    fn rule() -> Errand {
        Errand {
            places: vec![Place {
                feed: "https://example.org/?q={query}".into(),
                pages: None,
            }],
            words: " harbor ".into(),
            uploader: Some(" ".into()),
            ..Errand::default()
        }
    }

    #[test]
    fn a_rule_is_put_in_order() {
        let rule = check(rule()).unwrap();
        assert_eq!((rule.words.as_str(), rule.uploader), ("harbor", None));
    }

    #[test]
    fn a_rule_that_cannot_work_is_refused() {
        let site = || rule().places.remove(0);
        let table = [
            Errand {
                words: String::new(),
                ..rule()
            },
            Errand {
                places: Vec::new(),
                ..rule()
            },
            Errand {
                places: vec![site(), site()],
                ..rule()
            },
            Errand {
                pattern: Some("(".into()),
                ..rule()
            },
            Errand {
                new: false,
                ..rule()
            },
            Errand {
                min_size: Some(2),
                max_size: Some(1),
                ..rule()
            },
            Errand {
                past: Some(Span {
                    from: Some(2),
                    until: Some(2),
                }),
                ..rule()
            },
            Errand {
                places: vec![Place {
                    feed: "file:///etc/passwd".into(),
                    pages: None,
                }],
                ..rule()
            },
        ];
        for (at, rule) in table.into_iter().enumerate() {
            assert!(check(rule).is_err(), "{at}");
        }
    }

    #[test]
    fn a_feed_of_ones_own_needs_no_words() {
        let own = Errand {
            places: vec![Place {
                feed: "https://example.org/mine.xml".into(),
                pages: None,
            }],
            words: String::new(),
            ..rule()
        };
        assert!(check(own).is_ok());
    }
}
