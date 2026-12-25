//! Following a show from its first episode, before anybody has released it.

use std::sync::Arc;

use anyhow::Context;
use axum::extract::{Path, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tsukai_core::follow::Rule;
use tsukai_core::release::Kind;
use tsukai_core::waiting::{Preset, Waiting};

use super::api::{NewSeries, fetch_cover, look_around, needs_anilist, settle_series};
use super::{Failure, Web};
use crate::anilist::Found;
use crate::app::now;
use crate::config::Settings;
use crate::{collection, upcoming};

type Shared = State<Arc<Web>>;
type Answer<T> = Result<Json<T>, Failure>;

pub(super) fn routes() -> Router<Arc<Web>> {
    Router::new().route("/upcoming/{id}", get(prospect).post(follow))
}

/// What following it would mean, to be changed before it is done.
#[derive(Serialize)]
struct Prospect {
    folder: String,
    season: Option<u32>,
    /// The series of its show, when it goes in there.
    into: Option<(i64, String)>,
    /// The group of the season before, which is asked for first.
    known: Option<String>,
    preset: Preset,
    /// The series that waits for it already.
    waiting: Option<i64>,
}

fn already(web: &Web, id: u64) -> anyhow::Result<Option<i64>> {
    let follows = web.app.store.follows()?.into_iter();
    let mut own = follows.filter(|follow| {
        let waits = follow.rule.waits.as_ref();
        waits.is_some_and(|waiting| waiting.entry == id)
    });
    Ok(own.next().map(|follow| follow.series_id))
}

async fn find(web: &Web, id: u64) -> anyhow::Result<Found> {
    let found = web.app.anilist.schedule(&[id]).await?;
    found
        .into_iter()
        .next()
        .context("AniList has no such title")
}

async fn prospect(State(web): Shared, Path(id): Path<u64>) -> Answer<Prospect> {
    needs_anilist(&web)?;
    let found = find(&web, id).await?;
    let stand = upcoming::stand(&web.app, id).await?;
    let mut preset = web.app.settings()?.first;
    if let Some(known) = &stand.group {
        preset
            .groups
            .retain(|group| !group.eq_ignore_ascii_case(known));
        preset.groups.insert(0, known.clone());
    }
    Ok(Json(Prospect {
        folder: stand.folder.unwrap_or(found.title),
        season: stand.season,
        into: stand.into,
        known: stand.group,
        preset,
        waiting: already(&web, id)?,
    }))
}

#[derive(Deserialize)]
struct Start {
    root_id: i64,
    folder: String,
    preset: Preset,
}

async fn follow(
    State(web): Shared,
    Path(id): Path<u64>,
    Json(mut body): Json<Start>,
) -> Answer<i64> {
    needs_anilist(&web)?;
    for group in &mut body.preset.groups {
        *group = group.trim().to_owned();
    }
    body.preset.groups.retain(|group| !group.is_empty());
    upcoming::check(&body.preset)?;
    let settings = web.app.settings()?;
    if settings.sources.iter().all(|own| own.kind != Kind::Anime) {
        return Err(anyhow::anyhow!("add a source for anime under Settings first").into());
    }
    let root = web.app.store.root(body.root_id)?;
    if root.ok_or_else(Failure::missing)?.kind != Kind::Anime {
        return Err(anyhow::anyhow!("only anime can be followed before it is out").into());
    }
    if already(&web, id)?.is_some() {
        return Err(anyhow::anyhow!("this is followed already").into());
    }
    let found = find(&web, id).await?;
    let stand = upcoming::stand(&web.app, id).await?;
    let mut waiting = Waiting {
        preset: body.preset,
        entry: id,
        title: found.title.clone(),
        show: stand.show,
        season: stand.season,
        before: stand.before,
        offset: stand.offset,
        within: stand.into.is_some(),
        ..Waiting::default()
    };
    let status = found.meta.status.as_deref();
    waiting.learn(found.meta.next, upcoming::is_out(status));
    let mut titles = found.meta.titles.clone();
    titles.truncate(8);
    let rule = Rule {
        titles,
        flat: stand.into.is_none() && collection::is_by_entry(&web.app)?,
        waits: Some(waiting.clone()),
        ..Rule::default()
    };
    // Who they trust need not be said again for the next show.
    if settings.first.groups.is_empty() {
        let settings = Settings {
            first: waiting.preset,
            ..settings
        };
        web.app.store.set_setting(Settings::KEY, &settings)?;
    }
    let series = match stand.into {
        Some((series, _)) => series,
        None => {
            let new = NewSeries {
                root_id: body.root_id,
                title: body.folder,
                meta: Some(found.meta),
            };
            let series = settle_series(&web, &new)?;
            // Nothing came of an earlier try, and this one takes its place.
            for follow in web.app.store.follows()? {
                if follow.series_id == series {
                    web.app.store.remove_follow(follow.id)?;
                }
            }
            fetch_cover(&web, series, new.meta.as_ref()).await?;
            look_around(&web);
            series
        }
    };
    web.app.store.add_follow(series, &rule, now())?;
    web.app.feeds.due.notify_one();
    Ok(Json(series))
}
