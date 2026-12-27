//! What the interface can ask for. Every route here needs a login.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use anyhow::{Context, Result as Fallible, bail};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use chrono::Datelike as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tsukai_core::arrange::Into;
use tsukai_core::edition::Edition;
use tsukai_core::follow::Rule;
use tsukai_core::layout;
use tsukai_core::pack::{self, Pack, Part, Season};
use tsukai_core::plan::{Pick, TorrentFile};
use tsukai_core::release::{Item, Kind, Release, version};
use tsukai_core::store::{EventKind, FindState, Follow, JobState, Meta, Root, Series};
use tsukai_drive::{DISCLOSURE, Entry, LoginStep, Volume};
use tsukai_engine::TorrentInfo;
use zeroize::Zeroizing;

use super::explore::Saved;
use super::{Failure, Web, errands};
use crate::anilist::Found;
use crate::app::{free_space, now};
use crate::collection::{self, Choice, Collection, Coming, Home, Step};
use crate::config::{Settings, Source};
use crate::discover::{self, FoundSource, Latest, Offer, Review};
use crate::propose::{self, Change, Group};
use crate::watch::Verdict;
use crate::{openings, pipeline, upkeep, watch};

type Answer<T> = Result<Json<T>, Failure>;
type Shared = State<Arc<Web>>;

pub fn routes() -> Router<Arc<Web>> {
    Router::new()
        .route("/home", get(home))
        .route("/proton", get(proton))
        .route("/proton/login", post(proton_login))
        .route("/proton/answer", post(proton_answer))
        .route("/proton/logout", post(proton_logout))
        .route("/drive", get(browse))
        .route("/roots", get(roots).post(add_root))
        .route("/roots/{id}", delete(remove_root))
        .route("/roots/{id}/scan", post(scan_root))
        .route("/series", get(all_series))
        .route("/series/{id}", get(one_series).delete(remove_series))
        .route("/series/{id}/cover", get(cover))
        .route("/series/{id}/match", post(match_series))
        .route("/series/{id}/rename", post(rename_series))
        .route("/series/{id}/merge", post(merge_series))
        .route("/series/{id}/give-up", post(give_up))
        .route("/series/{id}/tidy", get(tidy))
        .route("/series/{id}/openings", post(fetch_openings))
        .route("/series/{id}/openings/bring", post(bring_openings))
        .route("/series/{id}/changes", post(change))
        .route("/series/{id}/proposal", get(proposal))
        .route("/follows", post(add_follow))
        .route("/follows/{id}", put(update_follow).delete(remove_follow))
        .route("/collection", get(collected))
        .route("/collection/refresh", post(refresh_collection))
        .route("/collection/choice", post(choose_layout))
        .route("/collection/films/{id}/steps", get(film_steps))
        .route("/collection/films/{id}/arrange", post(arrange_films))
        .route("/collection/{key}/steps", get(steps))
        .route("/collection/{key}/arrange", post(arrange))
        .route("/preview", post(preview))
        .route("/groups", get(groups))
        .route("/sources/find", post(find_source))
        .route("/sources", post(add_source))
        .route("/anilist", post(use_anilist))
        .route("/review", get(review).post(start_review))
        .route("/follow-all", post(follow_all))
        .route("/pause-all", post(pause_all))
        .route("/latest", get(latest))
        .route("/start", post(start))
        .route("/series/{id}/offers", get(offers))
        .route("/grab", post(grab))
        .route("/look", post(look))
        .route("/take", post(take))
        .route("/titles", get(titles))
        .route("/titles/{id}", get(title))
        .route("/titles/{id}/groups", post(entry_groups))
        .route("/jobs", get(jobs))
        .route("/jobs/cancel", post(cancel_all))
        .route("/jobs/{id}/retry", post(retry))
        .route("/jobs/{id}/cancel", post(cancel))
        .route("/decisions/{id}", post(decide))
        .route("/decisions/{id}/covers", post(covers))
        .route("/poll", post(poll))
        .route("/settings", get(settings).put(save_settings))
        .route("/settings/mail", post(try_mail))
        .route("/backup", get(backup))
}

// Home

async fn home(State(web): Shared) -> Answer<Value> {
    let store = &web.app.store;
    let engine = web.app.engine.status().await;
    let series = store.all_series()?;
    let mut upcoming: Vec<_> = series
        .iter()
        .filter_map(|series| {
            let (number, at) = series.meta.as_ref()?.next?;
            (at > now()).then(|| {
                json!({ "series": series.id, "title": series.title, "number": number, "at": at })
            })
        })
        .collect();
    // A season that goes into the folder of its show has no series yet.
    for follow in store.follows()?.iter().filter(|follow| follow.enabled) {
        if let Some(waiting) = follow.rule.waits.as_ref().filter(|own| own.within)
            && let Some(at) = waiting.airs.filter(|at| *at > now())
        {
            let title = &waiting.title;
            upcoming
                .push(json!({ "series": follow.series_id, "title": title, "number": 1, "at": at }));
        }
    }
    upcoming.sort_by_key(|entry| entry["at"].as_i64());
    upcoming.truncate(12);
    let feeds: Vec<_> = {
        let mut urls: Vec<_> = store
            .follows()?
            .into_iter()
            .filter(|follow| follow.enabled)
            .flat_map(|follow| follow.rule.feeds)
            .collect();
        urls.sort();
        urls.dedup();
        urls.into_iter()
            .map(|url| json!({ "url": url, "state": web.app.feeds.state(&url) }))
            .collect()
    };
    // Look backs that wait for a choice.
    let mut looked_back = Vec::new();
    for errand in store.errands()? {
        let (count, bytes) = store.count_finds(errand.id, FindState::Found)?;
        if count > 0
            && !errand.progress.is_looking_back()
            && let Some(own) = store.series(errand.series_id)?
        {
            looked_back.push(
                json!({ "series": own.id, "title": own.title, "count": count, "bytes": bytes }),
            );
        }
    }
    let health = web.app.health.lock().clone();
    Ok(Json(json!({
        "events": store.events(40)?,
        "dropped": dropped(&web)?,
        "decisions": store.open_decisions()?,
        "open_jobs": store.open_jobs()?.len(),
        "series": series.len(),
        "upcoming": upcoming,
        "feeds": feeds,
        "reading": web.app.feeds.is_reading(),
        "roots": store.roots()?.len(),
        "sources": web.app.settings()?.sources.len(),
        "looked_back": looked_back,
        "openings": openings::gaps(&web.app)?,
        "unread": store.unread_heads()?.len(),
        "followed": store.follows()?.iter().filter(|follow| follow.enabled).count(),
        "engine": engine.as_ref().ok(),
        "engine_error": engine.as_ref().err().map(|e| format!("{e:#}")),
        "proton": web.account.username(),
        "free_bytes": free_space(&web.app.downloads).ok(),
        "mail_error": health.mail_error,
        "scan_errors": health.scan_errors.values().collect::<Vec<_>>(),
    })))
}

/// Series whose downloads all went to the trash after they had arrived. That
/// they came is no news any more.
fn dropped(web: &Web) -> Fallible<BTreeSet<i64>> {
    let mut arrived: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    for job in web.app.store.recent_jobs(100)? {
        for file in job.files {
            if let Some(uid) = file.node_uid {
                arrived.entry(file.series_id).or_default().push(uid);
            }
        }
    }
    let mut dropped = BTreeSet::new();
    for (series, uids) in arrived {
        let files = web.app.store.files(series)?;
        if !files.iter().any(|file| uids.contains(&file.uid)) {
            dropped.insert(series);
        }
    }
    Ok(dropped)
}

/// Read every feed now. A long list takes a while, so nobody waits for it.
async fn poll(State(web): Shared) -> Answer<()> {
    web.app.feeds.wake();
    web.app.feeds.due.notify_one();
    Ok(Json(()))
}

#[derive(Deserialize)]
struct Decided {
    answer: String,
}

async fn decide(State(web): Shared, Path(id): Path<i64>, Json(body): Json<Decided>) -> Answer<()> {
    watch::decide(&web.app, id, &body.answer).await?;
    Ok(Json(()))
}

#[derive(Deserialize)]
struct Asked {
    volume: Item,
}

async fn covers(
    State(web): Shared,
    Path(id): Path<i64>,
    Json(body): Json<Asked>,
) -> Answer<watch::Covers> {
    Ok(Json(watch::covers(&web.app, id, &body.volume).await?))
}

// Proton

async fn proton(State(web): Shared) -> Answer<Value> {
    let username = web.account.username();
    let quota = match username {
        Some(_) => web.app.drive.quota().await.ok(),
        None => None,
    };
    Ok(Json(json!({
        // Read again: asking for the quota may have found the session over.
        "username": web.account.username(),
        "quota": quota,
        "disclosure": DISCLOSURE,
    })))
}

#[derive(Deserialize)]
struct ProtonLogin {
    username: String,
    password: Zeroizing<String>,
}

fn signed_in(web: &Web, step: LoginStep) -> Json<LoginStep> {
    if step == LoginStep::Done {
        web.app.health.lock().signed_out_told = false;
        web.app.hurry();
    }
    Json(step)
}

async fn proton_login(State(web): Shared, Json(body): Json<ProtonLogin>) -> Answer<LoginStep> {
    let step = web.account.sign_in(&body.username, body.password).await?;
    Ok(signed_in(&web, step))
}

#[derive(Deserialize)]
struct ProtonAnswer {
    answer: Zeroizing<String>,
}

async fn proton_answer(State(web): Shared, Json(body): Json<ProtonAnswer>) -> Answer<LoginStep> {
    let step = web.account.answer(body.answer).await?;
    Ok(signed_in(&web, step))
}

async fn proton_logout(State(web): Shared) -> Answer<()> {
    web.account.sign_out().await?;
    Ok(Json(()))
}

#[derive(Deserialize)]
struct Browse {
    folder: Option<String>,
}

#[derive(Serialize)]
struct Folders {
    volumes: Vec<Volume>,
    folders: Vec<Entry>,
}

/// Folders to choose a library from.
async fn browse(State(web): Shared, Query(query): Query<Browse>) -> Answer<Folders> {
    Ok(Json(match query.folder {
        None => Folders {
            volumes: web.app.drive.volumes().await?,
            folders: Vec::new(),
        },
        Some(uid) => {
            let mut folders = web.app.drive.children(&uid).await?;
            folders.retain(|entry| entry.folder);
            folders.sort_by_key(|entry| entry.name.to_lowercase());
            Folders {
                volumes: Vec::new(),
                folders,
            }
        }
    }))
}

// Libraries

async fn roots(State(web): Shared) -> Answer<Vec<Root>> {
    Ok(Json(web.app.store.roots()?))
}

#[derive(Deserialize)]
struct NewRoot {
    uid: String,
    kind: Kind,
}

async fn add_root(State(web): Shared, Json(body): Json<NewRoot>) -> Answer<i64> {
    let folder = web
        .app
        .drive
        .entry(&body.uid)
        .await?
        .filter(|entry| entry.folder)
        .context("there is no such folder in your Drive")?;
    let id = web
        .app
        .store
        .add_root(&folder.uid, &folder.name, body.kind)?;
    let app = web.app.clone();
    let root = app.store.root(id)?.ok_or_else(Failure::missing)?;
    // A large library takes a while; the page shows it once it is there.
    tokio::spawn(async move {
        if let Err(e) = upkeep::scan(&app, &root, true).await {
            tracing::warn!("could not scan {}: {e:#}", root.name);
        } else if let Err(e) = collection::describe(&app).await {
            tracing::warn!("the library could not be looked up: {e:#}");
        }
    });
    Ok(Json(id))
}

/// Forget a library here. Nothing changes in Drive.
async fn remove_root(State(web): Shared, Path(id): Path<i64>) -> Answer<()> {
    let app = &web.app;
    let (root, series) = app.store.remove_root(id)?.ok_or_else(Failure::missing)?;
    let text = format!(
        "The library {} was removed here, with {series} series. Drive keeps its files.",
        root.name
    );
    app.note(EventKind::Info, None, &text);
    app.health.lock().scan_errors.remove(&id);
    // What was on its way there is given up.
    app.cancelled.notify_waiters();
    app.hurry();
    Ok(Json(()))
}

async fn scan_root(State(web): Shared, Path(id): Path<i64>) -> Answer<()> {
    let root = web.app.store.root(id)?.ok_or_else(Failure::missing)?;
    upkeep::scan(&web.app, &root, true).await?;
    Ok(Json(()))
}

// Series

fn series(web: &Web, id: i64) -> Result<Series, Failure> {
    web.app.store.series(id)?.ok_or_else(Failure::missing)
}

async fn all_series(State(web): Shared) -> Answer<Vec<Value>> {
    let store = &web.app.store;
    let follows = store.follows()?;
    let missing = collection::missing(&web.app)?;
    let mut out = Vec::new();
    for series in store.all_series()? {
        let files = store.files(series.id)?;
        let items: Vec<Item> = files.iter().filter_map(|file| file.item.clone()).collect();
        let follow = follows.iter().find(|follow| follow.series_id == series.id);
        out.push(json!({
            "id": series.id,
            "root_id": series.root_id,
            "kind": series.kind,
            "title": series.title,
            // What else it goes by, for finding it.
            "names": series.meta.as_ref().map_or(&[][..], |meta| &meta.titles),
            "count": items.len(),
            "last": items.iter().max(),
            "missing": match missing.get(&series.id) {
                Some(missing) => missing.len(),
                None => propose::missing(&series, &items).len(),
            },
            "bytes": files.iter().map(|file| file.size).sum::<u64>(),
            "strays": files.iter().filter(|file| file.leftover).count(),
            "status": series.meta.as_ref().and_then(|meta| meta.status.clone()),
            "next": series.meta.as_ref().and_then(|meta| meta.next).filter(|next| next.1 > now()),
            "followed": follow.is_some(),
            "group": follow.and_then(|follow| follow.rule.group.clone()),
            "following": follow.is_some_and(|follow| follow.enabled),
            "standing": follow.map(|follow| standing(&web, &series, follow)).transpose()?,
            "cover": store.cover(series.id)?.is_some(),
        }));
    }
    Ok(Json(out))
}

/// How a follow is getting on: waiting, active, done or paused.
fn standing(web: &Web, series: &Series, follow: &Follow) -> Fallible<&'static str> {
    Ok(match () {
        () if !follow.enabled => "paused",
        () if follow.rule.waits.is_some() => "waiting",
        () if watch::is_done(&web.app, series, follow)? => "done",
        () => "active",
    })
}

async fn one_series(State(web): Shared, Path(id): Path<i64>) -> Answer<Value> {
    let store = &web.app.store;
    let series = series(&web, id)?;
    let files = store.files(id)?;
    let items: Vec<Item> = files.iter().filter_map(|file| file.item.clone()).collect();
    let follows: Vec<_> = store
        .follows()?
        .into_iter()
        .filter(|follow| follow.series_id == id)
        .map(|follow| {
            let standing = standing(&web, &series, &follow)?;
            let mut out = serde_json::to_value(&follow)?;
            out["standing"] = json!(standing);
            Ok(out)
        })
        .collect::<Fallible<_>>()?;
    let jobs: Vec<_> = store
        .open_jobs()?
        .into_iter()
        .filter(|job| job.files.iter().any(|file| file.series_id == id))
        .collect();
    Ok(Json(json!({
        "missing": match collection::missing(&web.app)?.remove(&id) {
            Some(missing) => missing,
            None => propose::missing(&series, &items),
        },
        "openings": openings::gaps(&web.app)?
            .into_iter()
            .filter(|gap| gap.series == id)
            .collect::<Vec<_>>(),
        "cover": store.cover(id)?.is_some(),
        "series": series,
        "files": files,
        "follows": follows,
        "jobs": jobs,
    })))
}

#[derive(Clone, Deserialize)]
pub(super) struct NewSeries {
    pub root_id: i64,
    pub title: String,
    pub meta: Option<Meta>,
}

/// Add a series that has no folder yet. The first file filed makes it. One of
/// which nothing ever came is taken up again.
pub(super) fn settle_series(web: &Web, new: &NewSeries) -> Result<i64, Failure> {
    let title = layout::clean_name(&new.title).context("this cannot be a folder name")?;
    let store = &web.app.store;
    let entry = |meta: Option<&Meta>| meta.and_then(|meta| meta.anilist_id);
    let wanted = entry(new.meta.as_ref());
    let all = store.all_series()?;
    let here = || all.iter().filter(|series| series.root_id == new.root_id);
    // A folder for anything else takes whatever is put into it.
    let root = store.root(new.root_id)?.ok_or_else(Failure::missing)?;
    if root.kind == Kind::Other {
        let lower = title.to_lowercase();
        let known = here().find(|series| series.title.to_lowercase() == lower);
        return Ok(match known {
            Some(known) => known.id,
            None => store.add_series(new.root_id, &title, None, now())?,
        });
    }
    let named = here().find(|series| layout::same_series(&series.title, &title));
    if let Some(named) = named
        && !store.is_bare(named.id)?
    {
        return Err(anyhow::anyhow!("{title} is in the library already").into());
    }
    let mut again = named.map(|series| series.id);
    for series in here().filter(|series| wanted.is_some() && entry(series.meta.as_ref()) == wanted)
    {
        if again.is_none() && store.is_bare(series.id)? {
            again = Some(series.id);
        }
    }
    let Some(id) = again else {
        return Ok(store.add_series(new.root_id, &title, new.meta.as_ref(), now())?);
    };
    store.set_series_title(id, &title)?;
    store.set_meta(id, new.meta.as_ref())?;
    Ok(id)
}

pub(super) async fn fetch_cover(web: &Web, id: i64, meta: Option<&Meta>) -> Result<(), Failure> {
    if let Some(address) = meta.and_then(|meta| meta.cover.as_ref())
        && let Ok((kind, bytes)) = web.app.anilist.cover(address).await
    {
        web.app.store.set_cover(id, &kind, &bytes)?;
    }
    Ok(())
}

/// Forget a series that never got a folder. One in Drive would only come back
/// with the next scan; its files are put in the trash one by one or by hand.
async fn remove_series(State(web): Shared, Path(id): Path<i64>) -> Answer<()> {
    let series = series(&web, id)?;
    if series.folder_uid.is_some() {
        return Err(anyhow::anyhow!("this series has a folder in Drive").into());
    }
    let open = web.app.store.open_jobs()?;
    if open
        .iter()
        .any(|job| job.files.iter().any(|file| file.series_id == id))
    {
        return Err(anyhow::anyhow!("cancel its downloads first").into());
    }
    web.app.store.remove_series(id)?;
    Ok(Json(()))
}

#[derive(Deserialize)]
struct GiveUp {
    /// How many files the page showed.
    files: usize,
}

async fn give_up(State(web): Shared, Path(id): Path<i64>, Json(body): Json<GiveUp>) -> Answer<()> {
    let series = series(&web, id)?;
    propose::give_up(&web.app, &series, body.files).await?;
    let text = format!(
        "{} was given up. Its folder is in Drive’s trash.",
        series.title
    );
    web.app.note(EventKind::Info, None, &text);
    Ok(Json(()))
}

/// A browser keeps it but asks each time whether it is still the one: a series
/// can be matched anew, and the number of one that is gone is given out again.
async fn cover(
    State(web): Shared,
    Path(id): Path<i64>,
    asked: HeaderMap,
) -> Result<Response, Failure> {
    let (kind, bytes) = web.app.store.cover(id)?.ok_or_else(Failure::missing)?;
    let hash = Sha256::digest(&bytes);
    let tag: String = hash[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let tag = format!("\"{tag}\"");
    let known = asked.get(header::IF_NONE_MATCH);
    let known = known.and_then(|known| known.to_str().ok());
    // A proxy that packs answers marks the tag as a weak one.
    let same = known.is_some_and(|known| {
        known
            .split(',')
            .any(|one| one.trim().trim_start_matches("W/") == tag)
    });
    let headers = [
        (header::CONTENT_TYPE, kind),
        (header::CACHE_CONTROL, "private, no-cache".to_owned()),
        (header::ETAG, tag),
    ];
    Ok(match same {
        true => (StatusCode::NOT_MODIFIED, headers).into_response(),
        false => (headers, bytes).into_response(),
    })
}

/// Look up what is around a series that was just added or matched, so that the
/// collection need not wait for the next scan to place it.
pub(super) fn look_around(web: &Web) {
    let app = web.app.clone();
    tokio::spawn(async move {
        if let Err(e) = collection::refresh(&app).await {
            tracing::warn!("{e:#}");
        }
    });
}

#[derive(Deserialize)]
struct Chosen {
    /// `None` for a series AniList does not have.
    anilist_id: Option<u64>,
}

async fn match_series(
    State(web): Shared,
    Path(id): Path<i64>,
    Json(body): Json<Chosen>,
) -> Answer<()> {
    let series = series(&web, id)?;
    let Some(anilist_id) = body.anilist_id else {
        web.app.store.set_meta(id, Some(&Meta::default()))?;
        return Ok(Json(()));
    };
    let found = web.app.anilist.by_id(anilist_id, series.kind).await?;
    web.app.store.set_meta(id, Some(&found.meta))?;
    if let Some(address) = &found.meta.cover {
        let (kind, bytes) = web.app.anilist.cover(address).await?;
        web.app.store.set_cover(id, &kind, &bytes)?;
    }
    look_around(&web);
    Ok(Json(()))
}

#[derive(Deserialize)]
struct NewName {
    title: String,
}

async fn rename_series(
    State(web): Shared,
    Path(id): Path<i64>,
    Json(body): Json<NewName>,
) -> Answer<()> {
    let series = series(&web, id)?;
    let title = layout::clean_name(&body.title).context("this cannot be a folder name")?;
    if let Some(folder) = &series.folder_uid {
        let _shelf = web.app.shelf.lock().await;
        web.app.drive.rename(folder, &title).await?;
    }
    web.app.store.set_series_title(id, &title)?;
    Ok(Json(()))
}

#[derive(Deserialize)]
struct Merge {
    into: i64,
}

async fn merge_series(
    State(web): Shared,
    Path(id): Path<i64>,
    Json(body): Json<Merge>,
) -> Answer<()> {
    propose::merge(&web.app, &series(&web, id)?, &series(&web, body.into)?).await?;
    Ok(Json(()))
}

async fn tidy(State(web): Shared, Path(id): Path<i64>) -> Answer<Vec<Change>> {
    let series = series(&web, id)?;
    if series.kind == Kind::Other {
        return Ok(Json(Vec::new()));
    }
    Ok(Json(propose::tidy(series.kind, &web.app.store.files(id)?)))
}

async fn change(
    State(web): Shared,
    Path(id): Path<i64>,
    Json(changes): Json<Vec<Change>>,
) -> Answer<()> {
    propose::apply(&web.app, &series(&web, id)?, &changes).await?;
    Ok(Json(()))
}

/// A release to take openings and endings from.
#[derive(Deserialize)]
struct Origin {
    source: String,
    #[serde(default)]
    title: String,
}

async fn fetch_openings(
    State(web): Shared,
    Path(id): Path<i64>,
    Json(body): Json<Origin>,
) -> Answer<usize> {
    let series = series(&web, id)?;
    Ok(Json(
        openings::fetch(&web.app, &series, &body.source, &body.title).await?,
    ))
}

/// Move those that lie elsewhere beside their episodes.
async fn bring_openings(State(web): Shared, Path(id): Path<i64>) -> Answer<usize> {
    let series = series(&web, id)?;
    Ok(Json(openings::bring(&web.app, &series).await?))
}

// The collection as a whole

async fn collected(State(web): Shared) -> Answer<Collection> {
    Ok(Json(collection::collection(&web.app)?))
}

/// Look everything up again. The page asks how far it is.
async fn refresh_collection(State(web): Shared) -> Answer<()> {
    needs_anilist(&web)?;
    let app = web.app.clone();
    tokio::spawn(async move {
        if let Err(e) = collection::describe(&app).await {
            tracing::warn!("{e:#}");
        }
    });
    Ok(Json(()))
}

async fn choose_layout(State(web): Shared, Json(body): Json<Choice>) -> Answer<()> {
    collection::choose(&web.app, &body)?;
    Ok(Json(()))
}

async fn steps(State(web): Shared, Path(key): Path<u64>) -> Answer<Vec<Step>> {
    Ok(Json(collection::preview(&web.app, key)?))
}

async fn film_steps(State(web): Shared, Path(id): Path<i64>) -> Answer<Vec<Step>> {
    Ok(Json(collection::preview_films(&web.app, id)?))
}

async fn arrange_films(
    State(web): Shared,
    Path(id): Path<i64>,
    Json(seen): Json<Vec<String>>,
) -> Answer<Vec<String>> {
    Ok(Json(collection::arrange_films(&web.app, id, &seen).await?))
}

/// The files of the list that was shown. Returns the ones that had to stay.
async fn arrange(
    State(web): Shared,
    Path(key): Path<u64>,
    Json(seen): Json<Vec<String>>,
) -> Answer<Vec<String>> {
    Ok(Json(collection::arrange(&web.app, key, &seen).await?))
}

// Follows

async fn proposal(State(web): Shared, Path(id): Path<i64>) -> Answer<Rule> {
    let series = series(&web, id)?;
    let sources = web.app.settings()?.sources;
    let mut rule = propose::follow(&series, &web.app.store.files(id)?, &sources);
    // What is still on its way counts as well.
    let items: Vec<Item> = web.app.store.library(id)?.into_keys().collect();
    propose::go_by_volume(&mut rule, &items);
    if !rule.feeds.is_empty()
        && let Err(e) = discover::settle_feeds(&web.app, &mut rule).await
    {
        // The guess stands; the preview will tell what is wrong.
        tracing::warn!("could not try the search of a proposal: {e:#}");
    }
    Ok(Json(rule))
}

fn check(rule: &Rule) -> Fallible<()> {
    if let Some(waiting) = &rule.waits {
        crate::upcoming::check(&waiting.preset)?;
    }
    if rule.titles.iter().all(|title| title.trim().is_empty()) && rule.packs.is_empty() {
        bail!("a follow needs a title to look for");
    }
    for feed in &rule.feeds {
        let address =
            url::Url::parse(feed).with_context(|| format!("{feed:?} is not an address"))?;
        if !matches!(address.scheme(), "http" | "https") {
            bail!("feeds are read over http or https");
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct NewFollow {
    series_id: i64,
    rule: Rule,
}

async fn add_follow(State(web): Shared, Json(body): Json<NewFollow>) -> Answer<i64> {
    check(&body.rule)?;
    let series = series(&web, body.series_id)?;
    if series.kind == Kind::Other {
        return Err(anyhow::anyhow!("this folder takes watches instead").into());
    }
    let rule = Rule {
        kind: series.kind,
        ..body.rule
    };
    let id = web.app.store.add_follow(series.id, &rule, now())?;
    web.app.feeds.wake();
    web.app.feeds.due.notify_one();
    Ok(Json(id))
}

#[derive(Deserialize)]
struct ChangedFollow {
    /// Left out when it is only switched on or off: the page may show a rule
    /// that has changed since.
    rule: Option<Rule>,
    enabled: bool,
}

async fn update_follow(
    State(web): Shared,
    Path(id): Path<i64>,
    Json(body): Json<ChangedFollow>,
) -> Answer<()> {
    let store = &web.app.store;
    let known = match &body.rule {
        Some(rule) => {
            check(rule)?;
            store.update_follow(id, rule, body.enabled)?
        }
        None => store.switch_follow(id, body.enabled)?,
    };
    if !known {
        return Err(Failure::missing());
    }
    watch::settle_questions(&web.app)?;
    web.app.feeds.wake();
    Ok(Json(()))
}

async fn remove_follow(State(web): Shared, Path(id): Path<i64>) -> Answer<()> {
    web.app.store.remove_follow(id)?;
    watch::settle_questions(&web.app)?;
    Ok(Json(()))
}

#[derive(Deserialize)]
struct Tried {
    series_id: Option<i64>,
    rule: Rule,
}

async fn preview(State(web): Shared, Json(body): Json<Tried>) -> Answer<Vec<Verdict>> {
    check(&body.rule)?;
    Ok(Json(
        watch::preview(&web.app, body.series_id, &body.rule).await?,
    ))
}

#[derive(Deserialize)]
struct Search {
    query: String,
    kind: Kind,
}

/// Search the sources and compare who releases a title.
async fn groups(State(web): Shared, Query(search): Query<Search>) -> Answer<Vec<Group>> {
    let entries = discover::search(&web.app, search.kind, &search.query).await?;
    Ok(Json(propose::groups(&entries, search.kind)))
}

/// The same for one entry of AniList, by the names it goes by.
async fn entry_groups(
    State(web): Shared,
    Path(id): Path<u64>,
    Json(names): Json<Vec<String>>,
) -> Answer<Vec<Group>> {
    let entries = discover::search_entry(&web.app, id, &names).await?;
    Ok(Json(propose::groups(&entries, Kind::Anime)))
}

// One release, by hand

/// Where files of a release go: to a series there is, or to a new one, which is
/// only added once something is taken for it.
#[derive(Deserialize)]
pub(super) struct Goal {
    pub series_id: Option<i64>,
    pub new: Option<NewSeries>,
}

impl Goal {
    /// The series as it is, or as it would be.
    pub fn series(&self, web: &Web) -> Result<Series, Failure> {
        if let Some(id) = self.series_id {
            return series(web, id);
        }
        let new = self.new.as_ref().context("say which series it is for")?;
        let root = web.app.store.root(new.root_id)?;
        let kind = root.ok_or_else(Failure::missing)?.kind;
        // Its name may be that of a folder there is.
        if kind == Kind::Other
            && let Some(title) = layout::clean_name(&new.title)
        {
            let lower = title.to_lowercase();
            let mut all = web.app.store.all_series()?.into_iter();
            let known = all.find(|series| {
                series.root_id == new.root_id && series.title.to_lowercase() == lower
            });
            if let Some(known) = known {
                return Ok(known);
            }
        }
        Ok(Series {
            id: 0,
            root_id: new.root_id,
            kind,
            folder_uid: None,
            title: new.title.clone(),
            meta: new.meta.clone(),
        })
    }
}

#[derive(Deserialize)]
struct Look {
    #[serde(flatten)]
    goal: Goal,
    source: String,
    title: Option<String>,
}

#[derive(Serialize)]
struct Looked {
    title: String,
    info_hash: String,
    files: Vec<LookedFile>,
    /// What the files are of, for giving a part another season.
    parts: Vec<Part>,
    /// Everything the library has or has on its way.
    owned: Vec<Item>,
}

#[derive(Serialize)]
struct LookedFile {
    path: String,
    size: u64,
    /// The folder it goes to, when that is not the one of the series.
    folder: Option<String>,
    /// Whether it is in that folder already.
    here: bool,
    /// The AniList entry it is of, when that is of another show. Then nobody
    /// has to say which season it is.
    of: Option<u64>,
    #[serde(flatten)]
    entry: pack::Entry,
}

/// Tell the files of a release apart, with the help of AniList when they go by
/// the names of different seasons.
async fn read_pack(
    web: &Web,
    series: &Series,
    title: &str,
    files: &[TorrentFile],
) -> Fallible<Pack> {
    let mut own = vec![series.title.clone()];
    own.extend(series.meta.iter().flat_map(|meta| meta.titles.clone()));
    let read = |seasons: &[Season]| pack::read(series.kind, files, title, &own, seasons);
    let unclear = |pack: &Pack| pack.entries.iter().filter(|e| e.item.is_none()).count();
    let mut best = read(&[]);
    if unclear(&best) == 0 {
        return Ok(best);
    }
    // Most shows of the library were looked up before.
    if let Some(id) = series.meta.as_ref().and_then(|meta| meta.anilist_id) {
        if web.app.settings()?.anilist
            && let Err(e) = collection::gather(&web.app, BTreeSet::from([id])).await
        {
            tracing::warn!("the seasons around {:?} are not known: {e:#}", series.title);
        }
        let known = collection::seasons(&web.app, id)?;
        if !known.is_empty() {
            best = read(&known);
        }
        if unclear(&best) == 0 {
            return Ok(best);
        }
    }
    // This only knows what comes after the entry, so it may well tell less.
    let after = read(&watch::seasons(&web.app, series.meta.as_ref()).await?);
    Ok(match unclear(&after) < unclear(&best) {
        true => after,
        false => best,
    })
}

/// A torrent of anything else, taken as it is.
fn whole(files: Vec<(usize, Item)>) -> Pack {
    Pack {
        parts: vec![Part {
            name: String::new(),
            sort: pack::Sort::Files,
            season: None,
        }],
        entries: files
            .into_iter()
            .map(|(index, item)| pack::Entry {
                index,
                part: 0,
                number: None,
                item: Some(item),
            })
            .collect(),
    }
}

async fn look(State(web): Shared, Json(body): Json<Look>) -> Answer<Looked> {
    let series = body.goal.series(&web)?;
    let info = web.app.engine.inspect(&body.source).await?;
    let title = body.title.unwrap_or_else(|| info.name.clone());
    let mut pack = match series.kind {
        Kind::Other => whole(errands::listed(&web, &series, &info)?),
        _ => read_pack(&web, &series, &title, &info.files).await?,
    };
    let of = collection::tell_apart(&web.app, &series, &mut pack, &info.files).await?;
    let items: Vec<Wanted> = pack
        .entries
        .iter()
        .filter_map(|entry| {
            Some(Wanted {
                index: entry.index,
                item: entry.item.clone()?,
                of: of.get(&entry.index).copied(),
            })
        })
        .collect();
    let homes = homes(&web, &series, &info, &items).await?;
    // A season may lie in another folder of the same show.
    let around = collection::held_around(&web.app, series.id)?;
    let mut files = Vec::new();
    for entry in pack.entries {
        let Some(file) = info.files.iter().find(|file| file.index == entry.index) else {
            continue;
        };
        let home = homes.get(&entry.index);
        let (folder, here) = match home.map(|home| (&home.into, &home.item)) {
            Some((Into::Series(id), item)) if *id != series.id => (
                web.app.store.series(*id)?.map(|there| there.title),
                web.app.store.library(*id)?.contains_key(item),
            ),
            Some((Into::New { title, .. }, _)) => (Some(title.clone()), false),
            _ => (
                None,
                !of.contains_key(&entry.index)
                    && entry
                        .item
                        .as_ref()
                        .is_some_and(|item| around.contains(item)),
            ),
        };
        files.push(LookedFile {
            path: file.path.clone(),
            size: file.size,
            folder,
            here,
            of: of.get(&entry.index).copied(),
            entry,
        });
    }
    Ok(Json(Looked {
        title,
        info_hash: info.info_hash,
        files,
        parts: pack.parts,
        owned: web.app.store.library(series.id)?.into_keys().collect(),
    }))
}

/// Where files of a torrent go when that is not the series they are for.
async fn homes(
    web: &Web,
    series: &Series,
    info: &TorrentInfo,
    items: &[Wanted],
) -> Result<HashMap<usize, Home>, Failure> {
    let files: Vec<Coming> = items
        .iter()
        .filter_map(|chosen| {
            let file = info.files.iter().find(|file| file.index == chosen.index)?;
            Some(Coming {
                index: chosen.index,
                name: file.name().to_owned(),
                item: chosen.item.clone(),
                entry: chosen.of,
            })
        })
        .collect();
    Ok(collection::homes(&web.app, series, &files).await?)
}

#[derive(Deserialize)]
struct Take {
    #[serde(flatten)]
    goal: Goal,
    source: String,
    title: String,
    files: Vec<Wanted>,
}

/// A file of a release, and what it is.
#[derive(Deserialize)]
struct Wanted {
    index: usize,
    item: Item,
    /// The AniList entry it is of, when that is of another show.
    of: Option<u64>,
}

/// Queue the chosen files and tell which series they are for.
async fn take(State(web): Shared, Json(body): Json<Take>) -> Answer<i64> {
    let mut series = body.goal.series(&web)?;
    if series.kind == Kind::Other {
        return Err(anyhow::anyhow!("files are added to this folder as they are").into());
    }
    let info = web.app.engine.inspect(&body.source).await?;
    let mut picks: Vec<Pick> = Vec::new();
    for (at, taken) in body.files.iter().enumerate() {
        let file = info
            .files
            .iter()
            .find(|file| file.index == taken.index)
            .context("the torrent has no such file")?;
        let mut before = body.files[..at].iter();
        if before.any(|own| (own.of, &own.item) == (taken.of, &taken.item)) {
            let what = crate::pipeline::spoken(&taken.item);
            return Err(anyhow::anyhow!("two files are chosen as {what}").into());
        }
        picks.push(Pick {
            index: taken.index,
            item: taken.item.clone(),
            version: version(file.name(), series.kind).max(version(&body.title, series.kind)),
            corrects: false,
        });
    }
    if picks.is_empty() {
        return Err(anyhow::anyhow!("choose at least one file").into());
    }
    let mut homes = homes(&web, &series, &info, &body.files).await?;
    let new = body.goal.new.filter(|_| body.goal.series_id.is_none());
    // Not added when all of it turns out to be of something else.
    let stays = picks.iter().any(|pick| {
        let home = homes.get(&pick.index).map(|home| &home.into);
        home.is_none_or(|into| *into == Into::Series(series.id))
    });
    if let Some(new) = new.as_ref().filter(|_| stays) {
        let id = settle_series(&web, new)?;
        for home in homes.values_mut() {
            if home.into == Into::Series(series.id) {
                home.into = Into::Series(id);
            }
        }
        series.id = id;
    }
    let first = queue_picks(
        &web,
        &series,
        &body.source,
        &body.title,
        &info,
        &picks,
        &homes,
    )?;
    if let Some(new) = &new
        && stays
    {
        fetch_cover(&web, series.id, new.meta.as_ref()).await?;
    }
    if new.is_some() || !homes.is_empty() {
        look_around(&web);
    }
    Ok(Json(if stays { series.id } else { first }))
}

/// Queue files for `series`, or for the ones they belong to. Tells which series
/// the first of them is for.
fn queue_picks(
    web: &Web,
    series: &Series,
    source: &str,
    title: &str,
    info: &TorrentInfo,
    picks: &[Pick],
    homes: &HashMap<usize, Home>,
) -> Result<i64, Failure> {
    let store = &web.app.store;
    let mut parts: Vec<(Series, bool, Vec<Pick>)> = Vec::new();
    for pick in picks {
        let mut pick = pick.clone();
        let (own, apart) = match homes.get(&pick.index) {
            Some(home) => {
                pick.item.clone_from(&home.item);
                (
                    collection::settle(&web.app, series.root_id, &home.into)?,
                    true,
                )
            }
            None => (series.clone(), false),
        };
        match parts.iter_mut().find(|(known, ..)| known.id == own.id) {
            Some((_, all, picks)) => {
                *all &= apart;
                picks.push(pick);
            }
            None => parts.push((own, apart, vec![pick])),
        }
    }
    let by_entry = collection::is_by_entry(&web.app)?;
    let mut wanted = Vec::new();
    for (series, apart, picks) in &parts {
        let seasons: BTreeSet<u32> = picks
            .iter()
            .filter_map(|pick| match pick.item {
                Item::Episode { season, .. } => Some(season),
                _ => None,
            })
            .collect();
        let files = store.files(series.id)?;
        let foldered = files
            .iter()
            .any(|file| layout::season_of(&file.folder).is_some());
        let alone = *apart || propose::is_season_alone(&files, &seasons, by_entry);
        let rule = Rule {
            kind: series.kind,
            titles: vec![series.title.clone()],
            group: Release::parse(title, series.kind).group,
            season: seasons
                .last()
                .copied()
                .filter(|season| *season > 1 || foldered),
            flat: !foldered && alone,
            ..Rule::default()
        };
        wanted.extend(watch::wanted(series.id, None, &rule, info, picks, false)?);
    }
    let (_, new) = watch::enqueue(&web.app, source, title, info, &wanted)?;
    if !new {
        return Err(anyhow::anyhow!("these files are in the queue already").into());
    }
    Ok(parts.first().map_or(series.id, |(series, ..)| series.id))
}

#[derive(Deserialize)]
struct Grab {
    series_id: i64,
    source: String,
    title: String,
    /// What the offer was shown as, when it holds one thing.
    item: Option<Item>,
}

/// Take whatever a release has that the library lacks.
async fn grab(State(web): Shared, Json(body): Json<Grab>) -> Answer<usize> {
    let series = series(&web, body.series_id)?;
    let info = web.app.engine.inspect(&body.source).await?;
    let library = web.app.store.library(series.id)?;
    let mut pack = read_pack(&web, &series, &body.title, &info.files).await?;
    let of = collection::tell_apart(&web.app, &series, &mut pack, &info.files).await?;
    // The offer may have put a wrong number right.
    if let ([entry], Some(_)) = (&mut pack.entries[..], &body.item) {
        entry.item.clone_from(&body.item);
    }
    if pack.entries.is_empty() {
        return Err(anyhow::anyhow!("no file in it is an episode, chapter or volume").into());
    }
    let mut picks: Vec<Pick> = Vec::new();
    let mut items: Vec<Wanted> = Vec::new();
    for entry in pack.entries {
        let Some(item) = entry.item else {
            let name = &pack.parts[entry.part].name;
            return Err(anyhow::anyhow!("which season {name} is has to be said first").into());
        };
        let other = of.get(&entry.index).copied();
        let twice = |own: &Wanted| (own.of, &own.item) == (other, &item);
        if (other.is_none() && library.contains_key(&item)) || items.iter().any(twice) {
            continue;
        }
        items.push(Wanted {
            index: entry.index,
            item: item.clone(),
            of: other,
        });
        let file = info.files.iter().find(|file| file.index == entry.index);
        picks.push(Pick {
            index: entry.index,
            item,
            version: file
                .map_or(1, |file| version(file.name(), series.kind))
                .max(version(&body.title, series.kind)),
            corrects: false,
        });
    }
    let homes = homes(&web, &series, &info, &items).await?;
    for (index, home) in &homes {
        if let Into::Series(id) = home.into
            && id != series.id
            && web.app.store.library(id)?.contains_key(&home.item)
        {
            picks.retain(|pick| pick.index != *index);
        }
    }
    if picks.is_empty() {
        return Err(anyhow::anyhow!("all of it is in the library or on its way already").into());
    }
    queue_picks(
        &web,
        &series,
        &body.source,
        &body.title,
        &info,
        &picks,
        &homes,
    )?;
    if !homes.is_empty() {
        look_around(&web);
    }
    Ok(Json(picks.len()))
}

/// A title on AniList, and its page here when the library has it.
#[derive(Serialize)]
pub(super) struct Known {
    #[serde(flatten)]
    pub found: Found,
    pub series: Option<i64>,
    /// Whether it is on the list for later.
    pub saved: bool,
}

pub(super) fn known(web: &Web, kind: Kind, found: Vec<Found>) -> Fallible<Vec<Known>> {
    let own = web.app.store.all_series()?;
    let saved: BTreeSet<u64> = Saved::all(web)?
        .iter()
        .filter(|one| one.kind == kind)
        .filter_map(|one| one.found.meta.anilist_id)
        .collect();
    // A later season often lies in the folder of the first.
    let held = match kind {
        Kind::Anime => collection::held(&web.app)?,
        _ => HashMap::new(),
    };
    let within = |meta: &Meta| held.get(&meta.anilist_id?).copied();
    Ok(found
        .into_iter()
        .map(|found| Known {
            series: find_series(&own, kind, &found.meta).or_else(|| within(&found.meta)),
            saved: found.meta.anilist_id.is_some_and(|id| saved.contains(&id)),
            found,
        })
        .collect())
}

/// The series an entry is, by its id, or by name where the id is not known.
/// A manga often has the name of its anime, and is no less missing for it.
fn find_series(own: &[Series], kind: Kind, meta: &Meta) -> Option<i64> {
    let own = || own.iter().filter(|series| series.kind == kind);
    let entry = |series: &Series| series.meta.as_ref().and_then(|meta| meta.anilist_id);
    let titled = |series: &&Series| {
        let mut titles = meta.titles.iter();
        (entry(series).is_none() || meta.anilist_id.is_none())
            && titles.any(|title| layout::same_series(title, &series.title))
    };
    own()
        .find(|series| meta.anilist_id.is_some() && entry(series) == meta.anilist_id)
        .or_else(|| own().find(titled))
        .map(|series| series.id)
}

pub(super) fn needs_anilist(web: &Web) -> Fallible<()> {
    if !web.app.settings()?.anilist {
        bail!("AniList is turned off under Settings");
    }
    Ok(())
}

async fn titles(State(web): Shared, Query(search): Query<Search>) -> Answer<Vec<Known>> {
    needs_anilist(&web)?;
    let found = web.app.anilist.search(&search.query, search.kind).await?;
    Ok(Json(known(&web, search.kind, found)?))
}

#[derive(Serialize)]
struct Placed {
    #[serde(flatten)]
    found: Found,
    #[serde(flatten)]
    place: Option<collection::Place>,
}

/// One entry, to start it from the collection.
async fn title(State(web): Shared, Path(id): Path<u64>) -> Answer<Placed> {
    needs_anilist(&web)?;
    let (around, found) = tokio::join!(
        collection::gather(&web.app, BTreeSet::from([id])),
        web.app.anilist.by_id(id, Kind::Anime),
    );
    if let Err(e) = around {
        tracing::warn!("what is around a title could not be looked up: {e:#}");
    }
    Ok(Json(Placed {
        found: found?,
        place: collection::place_of(&web.app, id)?,
    }))
}

/// The broadcast season `ahead` of a day, and its year.
pub(super) fn season_at(day: chrono::NaiveDate, ahead: i32) -> (&'static str, i32) {
    let count = day.year() * 4 + day.month0() as i32 / 3 + ahead;
    let season = ["WINTER", "SPRING", "SUMMER", "FALL"][count.rem_euclid(4) as usize];
    (season, count.div_euclid(4))
}

// Finding and following

#[derive(Deserialize)]
struct Pasted {
    address: String,
    kind: Kind,
}

async fn find_source(State(web): Shared, Json(body): Json<Pasted>) -> Answer<FoundSource> {
    Ok(Json(
        discover::find_source(&web.app, &body.address, body.kind).await?,
    ))
}

/// Add one source, leaving the other settings as they are.
async fn add_source(State(web): Shared, Json(source): Json<Source>) -> Answer<()> {
    web.app.change_settings(|settings| {
        settings.sources.push(source);
        settings.check()
    })?;
    Ok(Json(()))
}

async fn use_anilist(State(web): Shared) -> Answer<()> {
    web.app.change_settings(|settings| {
        settings.anilist = true;
        Ok(())
    })?;
    describe(&web);
    Ok(Json(()))
}

/// Look up the library now rather than after the next scan.
fn describe(web: &Web) {
    let app = web.app.clone();
    tokio::spawn(async move {
        if let Err(e) = collection::describe(&app).await {
            tracing::warn!("the library could not be looked up: {e:#}");
        }
    });
}

async fn review(State(web): Shared) -> Json<Review> {
    Json(web.app.browser.review())
}

async fn start_review(State(web): Shared) -> Json<Review> {
    discover::start_review(&web.app);
    Json(web.app.browser.review())
}

#[derive(Deserialize)]
struct FollowAll {
    series: Vec<i64>,
    /// Take what is missing in between as well.
    #[serde(default)]
    gaps: bool,
}

async fn follow_all(State(web): Shared, Json(body): Json<FollowAll>) -> Answer<Value> {
    let (followed, left) = discover::follow_all(&web.app, &body.series, body.gaps).await?;
    Ok(Json(json!({ "followed": followed, "left": left })))
}

#[derive(Deserialize)]
struct PauseAll {
    series: Vec<i64>,
    enabled: bool,
}

async fn pause_all(State(web): Shared, Json(body): Json<PauseAll>) -> Answer<()> {
    let store = &web.app.store;
    for follow in store.follows()? {
        if body.series.contains(&follow.series_id) {
            store.switch_follow(follow.id, body.enabled)?;
        }
    }
    web.app.feeds.wake();
    Ok(Json(()))
}

#[derive(Deserialize)]
struct OfKind {
    kind: Kind,
}

async fn latest(State(web): Shared, Query(query): Query<OfKind>) -> Answer<Vec<Latest>> {
    Ok(Json(discover::latest(&web.app, query.kind).await?))
}

#[derive(Deserialize)]
struct Words {
    query: Option<String>,
}

async fn offers(
    State(web): Shared,
    Path(id): Path<i64>,
    Query(words): Query<Words>,
) -> Answer<Vec<Offer>> {
    let words = words.query.as_deref().map(str::trim);
    let words = words.filter(|words| !words.is_empty());
    Ok(Json(
        discover::offers(&web.app, &series(&web, id)?, words).await?,
    ))
}

#[derive(Deserialize)]
struct Start {
    root_id: i64,
    title: String,
    meta: Option<Meta>,
    group: String,
    height: Option<u32>,
    /// Which of the group's versions.
    #[serde(default)]
    edition: Edition,
    season: Option<u32>,
    /// The first episode or chapter to take, or everything there is.
    from: Option<u32>,
    /// The names the group uses.
    names: Vec<String>,
}

/// Add a series and follow a group for it, in one go.
async fn start(State(web): Shared, Json(body): Json<Start>) -> Answer<i64> {
    let kind = web
        .app
        .store
        .root(body.root_id)?
        .ok_or_else(Failure::missing)?
        .kind;
    if kind == Kind::Other {
        return Err(anyhow::anyhow!("this library takes watches instead").into());
    }
    // A later season goes by a name of its own, and is not this follow's.
    let seasons = match body.names.len() {
        0 | 1 => Vec::new(),
        _ => watch::seasons(&web.app, body.meta.as_ref()).await?,
    };
    let later =
        |name: &str| pack::season_named(name, &seasons).is_some_and(|season| season.number > 1);
    // The group's names come first: they are what its releases are found under.
    let known = body.meta.iter().flat_map(|meta| meta.titles.clone());
    let mut titles: Vec<String> = Vec::new();
    for title in body
        .names
        .into_iter()
        .filter(|name| !later(name))
        .chain([body.title.clone()])
        .chain(known)
    {
        let title = title.trim();
        if !title.is_empty() && !titles.iter().any(|own| layout::same_series(own, title)) {
            titles.push(title.to_owned());
        }
    }
    titles.truncate(8);
    let mut rule = Rule {
        kind,
        titles,
        group: Some(body.group),
        height: body.height.filter(|_| kind == Kind::Anime),
        edition: match kind {
            Kind::Anime => body.edition,
            Kind::Manga | Kind::Other => Edition::default(),
        },
        season: body
            .season
            .filter(|season| kind == Kind::Anime && *season > 1),
        flat: collection::is_by_entry(&web.app)?,
        from: body.from,
        ..Rule::default()
    };
    // Before the series is added, so a site that is down leaves nothing behind.
    discover::settle_feeds(&web.app, &mut rule).await?;
    if rule.feeds.is_empty() {
        return Err(anyhow::anyhow!("no release of this group was found by its names").into());
    }
    let new = NewSeries {
        root_id: body.root_id,
        title: body.title,
        meta: body.meta,
    };
    let id = settle_series(&web, &new)?;
    // Nothing came of an earlier try, and this one takes its place.
    for follow in web.app.store.follows()? {
        if follow.series_id == id {
            web.app.store.remove_follow(follow.id)?;
        }
    }
    web.app.store.add_follow(id, &rule, now())?;
    web.app.feeds.due.notify_one();
    fetch_cover(&web, id, new.meta.as_ref()).await?;
    look_around(&web);
    Ok(Json(id))
}

// Queue

async fn jobs(State(web): Shared) -> Answer<Value> {
    let torrents = web.app.engine.torrents().await.unwrap_or_default();
    let mut jobs = web.app.store.recent_jobs(100)?;
    for job in &mut jobs {
        // Asked for every few seconds, and of these only the title is shown.
        if matches!(job.state, JobState::Cleaned | JobState::Cancelled) {
            job.files.clear();
        }
    }
    let files = jobs.iter().flat_map(|job| &job.files);
    let shown: BTreeSet<i64> = files.map(|file| file.series_id).collect();
    let series = web.app.store.all_series()?.into_iter();
    let titles: BTreeMap<i64, String> = series
        .filter(|own| shown.contains(&own.id))
        .map(|own| (own.id, own.title))
        .collect();
    let uploading = *web.app.uploading.lock();
    let upload = uploading
        .map(|(job, index)| json!({ "job": job, "index": index, "sent": web.app.drive.sent() }));
    Ok(Json(json!({
        "upload": upload,
        "jobs": jobs,
        "torrents": torrents,
        "titles": titles,
    })))
}

async fn retry(State(web): Shared, Path(id): Path<i64>) -> Answer<()> {
    web.app.store.retry_job(id, now())?;
    web.app.hurry();
    Ok(Json(()))
}

async fn cancel(State(web): Shared, Path(id): Path<i64>) -> Answer<()> {
    pipeline::cancel(&web.app, id).await?;
    Ok(Json(()))
}

#[derive(Deserialize)]
struct Cancelled {
    ids: Vec<i64>,
    unfollow: bool,
}

async fn cancel_all(State(web): Shared, Json(body): Json<Cancelled>) -> Answer<()> {
    pipeline::cancel_all(&web.app, &body.ids, body.unfollow).await?;
    Ok(Json(()))
}

// Settings

async fn settings(State(web): Shared) -> Answer<Value> {
    Ok(Json(json!({
        "settings": web.app.settings()?,
        "mail": web.mailer.is_some(),
        "version": env!("CARGO_PKG_VERSION"),
        "in_drive": crate::backup::InDrive::read(&web.app)?.last,
    })))
}

async fn save_settings(State(web): Shared, Json(settings): Json<Settings>) -> Answer<()> {
    settings.check()?;
    let before = web.app.settings()?;
    let asks_more =
        settings.anilist && (!before.anilist || settings.numbering && !before.numbering);
    let copies = settings.drive_backup && !before.drive_backup;
    web.app.change_settings(|own| {
        *own = settings;
        Ok(())
    })?;
    if asks_more {
        describe(&web);
    }
    if copies {
        let app = web.app.clone();
        tokio::spawn(async move {
            let today = chrono::Utc::now().date_naive();
            if let Err(e) = crate::backup::weekly(&app, today).await {
                tracing::warn!("no copy could be put into Drive: {e:#}");
            }
        });
    }
    Ok(Json(()))
}

/// The database as it is now, to be kept on another machine.
async fn backup(State(web): Shared) -> Result<Response, Failure> {
    let app = web.app.clone();
    let bytes = tokio::task::spawn_blocking(move || crate::backup::fresh(&app)).await??;
    let name = format!("tsukai-{}.db", chrono::Utc::now().date_naive());
    let headers = [
        (header::CONTENT_TYPE, "application/vnd.sqlite3".to_owned()),
        (header::CACHE_CONTROL, "no-store".to_owned()),
        (
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{name}\""),
        ),
    ];
    Ok((headers, bytes).into_response())
}

async fn try_mail(State(web): Shared) -> Answer<()> {
    let mailer = web
        .mailer
        .as_ref()
        .context("there is no [mail] section in tsukai.toml")?;
    mailer
        .send(
            "Tsukai can send mail",
            "This is the test you asked for.".into(),
        )
        .await?;
    Ok(Json(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manga_is_not_here_because_its_anime_is() {
        let series = |id, kind, entry| Series {
            id,
            root_id: 1,
            kind,
            folder_uid: None,
            title: "Harbor".into(),
            meta: Some(Meta {
                anilist_id: entry,
                ..Meta::default()
            }),
        };
        let own = [
            series(1, Kind::Anime, Some(10)),
            series(2, Kind::Anime, None),
        ];
        let found = |entry| Meta {
            anilist_id: Some(entry),
            titles: vec!["Harbor".into()],
            ..Meta::default()
        };
        assert_eq!(find_series(&own, Kind::Manga, &found(20)), None);
        assert_eq!(find_series(&own, Kind::Anime, &found(10)), Some(1));
        // One without an entry may be any of its name; one with another is not.
        assert_eq!(find_series(&own, Kind::Anime, &found(30)), Some(2));
        assert_eq!(find_series(&own[..1], Kind::Anime, &found(30)), None);
    }

    #[test]
    fn seasons_run_over_the_turn_of_the_year() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 22).unwrap();
        assert_eq!(season_at(day, 0), ("FALL", 2026));
        assert_eq!(season_at(day, 1), ("WINTER", 2027));
        assert_eq!(season_at(day, -3), ("WINTER", 2026));
    }
}
