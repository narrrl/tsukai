//! The pages for finding something new, and the list of what to watch later.

use std::collections::HashSet;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tsukai_core::release::Kind;

use super::api::{Known, known, needs_anilist, season_at};
use super::{Failure, Web};
use crate::anilist::Found;
use crate::app::now;
use crate::explore::{About, Wish};

type Shared = State<Arc<Web>>;
type Answer<T> = Result<Json<T>, Failure>;

pub(super) fn routes() -> Router<Arc<Web>> {
    Router::new()
        .route("/explore/{kind}", get(shelves))
        .route("/explore/{kind}/find", get(find))
        .route("/explore/{kind}/{id}", get(about))
        .route("/airing", get(airing))
        .route("/saved", get(saved).post(save))
        .route("/saved/remove", post(forget))
}

#[derive(Serialize)]
struct Shelf {
    /// What is on it, or whose recommendations: `because Harbor`.
    key: String,
    titles: Vec<Known>,
}

async fn shelves(State(web): Shared, Path(kind): Path<Kind>) -> Answer<Vec<Shelf>> {
    needs_anilist(&web)?;
    let today = chrono::Utc::now().date_naive();
    let anilist = &web.app.anilist;
    let lists = anilist
        .shelves(kind, season_at(today, 0), season_at(today, 1))
        .await?;
    let mut out = Vec::new();
    for (key, found) in lists {
        out.push(Shelf {
            key: key.to_owned(),
            titles: known(&web, kind, found)?,
        });
    }

    // Three of the library's titles, others each day.
    let own = web.app.store.all_series()?;
    let held: Vec<(u64, &str)> = own
        .iter()
        .filter(|series| series.kind == kind)
        .filter_map(|series| Some((series.meta.as_ref()?.anilist_id?, &*series.title)))
        .collect();
    let picked = of_the_day(&first_of_each(&held), now() / 86_400);
    if !picked.is_empty() {
        let ids: Vec<u64> = picked.iter().map(|(id, _)| *id).collect();
        match anilist.liked(kind, &ids).await {
            Ok(mut liked) => {
                let mut seen = HashSet::new();
                for (id, title) in picked {
                    let Some(at) = liked.iter().position(|(of, _)| *of == id) else {
                        continue;
                    };
                    let mut titles = known(&web, kind, liked.swap_remove(at).1)?;
                    titles.retain(|one| {
                        one.series.is_none() && seen.insert(one.found.meta.anilist_id)
                    });
                    if titles.len() > 3 {
                        out.insert(
                            1_usize.min(out.len()),
                            Shelf {
                                key: format!("because {title}"),
                                titles,
                            },
                        );
                    }
                }
            }
            // The other shelves are worth showing without it.
            Err(e) => tracing::warn!("no recommendations: {e:#}"),
        }
    }
    Ok(Json(out))
}

/// One season is enough to speak for a show: `Harbor` stands for `Harbor
/// Season 2` and `Harbor: Last Light` too.
fn first_of_each<'a>(all: &[(u64, &'a str)]) -> Vec<(u64, &'a str)> {
    let goes_on = |title: &str, other: &str| {
        title
            .strip_prefix(other)
            .is_some_and(|rest| rest.starts_with(|next: char| !next.is_alphanumeric()))
    };
    all.iter()
        .filter(|(_, title)| !all.iter().any(|(_, other)| goes_on(title, other)))
        .copied()
        .collect()
}

/// Three of several, moving on by three each day.
fn of_the_day<T: Copy>(all: &[T], day: i64) -> Vec<T> {
    if all.len() <= 3 {
        return all.to_vec();
    }
    let start = (day.unsigned_abs() as usize).wrapping_mul(3) % all.len();
    all.iter().cycle().skip(start).take(3).copied().collect()
}

#[derive(Serialize)]
struct Page {
    titles: Vec<Known>,
    more: bool,
}

async fn find(
    State(web): Shared,
    Path(kind): Path<Kind>,
    Query(wish): Query<Wish>,
) -> Answer<Page> {
    needs_anilist(&web)?;
    let page = web.app.anilist.find(kind, &wish).await?;
    Ok(Json(Page {
        titles: known(&web, kind, page.titles)?,
        more: page.more,
    }))
}

#[derive(Serialize)]
struct Related {
    relation: String,
    kind: Kind,
    #[serde(flatten)]
    title: Known,
}

#[derive(Serialize)]
struct Told {
    kind: Kind,
    #[serde(flatten)]
    title: Known,
    banner: Option<String>,
    trailer: Option<String>,
    studios: Vec<String>,
    duration: Option<u32>,
    aired: Option<String>,
    source: Option<String>,
    related: Vec<Related>,
    similar: Vec<Known>,
}

async fn about(State(web): Shared, Path((kind, id)): Path<(Kind, u64)>) -> Answer<Told> {
    needs_anilist(&web)?;
    let About {
        found,
        banner,
        trailer,
        studios,
        duration,
        season,
        source,
        related,
        similar,
    } = web.app.anilist.about(kind, id).await?;
    let mut others = Vec::new();
    for one in related {
        for title in known(&web, one.kind, vec![one.found])? {
            others.push(Related {
                relation: one.relation.clone(),
                kind: one.kind,
                title,
            });
        }
    }
    let title = known(&web, kind, vec![found])?
        .pop()
        .ok_or_else(Failure::missing)?;
    Ok(Json(Told {
        kind,
        title,
        banner,
        trailer,
        studios,
        duration,
        aired: season,
        source,
        related: others,
        similar: known(&web, kind, similar)?,
    }))
}

#[derive(Deserialize)]
struct Span {
    from: i64,
    to: i64,
}

#[derive(Serialize)]
struct Slot {
    at: i64,
    episode: u32,
    #[serde(flatten)]
    title: Known,
}

/// What airs on one day, which begins where the viewer is.
async fn airing(State(web): Shared, Query(span): Query<Span>) -> Answer<Vec<Slot>> {
    needs_anilist(&web)?;
    let from = span.from.clamp(now() - 30 * 86_400, now() + 60 * 86_400);
    let to = span.to.clamp(from, from + 86_400);
    let slots = web.app.anilist.airing(from, to).await?;
    let when: Vec<(i64, u32)> = slots.iter().map(|slot| (slot.at, slot.episode)).collect();
    let titles = slots.into_iter().map(|slot| slot.found).collect();
    Ok(Json(
        known(&web, Kind::Anime, titles)?
            .into_iter()
            .zip(when)
            .map(|(title, (at, episode))| Slot { at, episode, title })
            .collect(),
    ))
}

/// A title to come back to.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Saved {
    pub kind: Kind,
    pub at: i64,
    #[serde(flatten)]
    pub found: Found,
}

impl Saved {
    const KEY: &str = "saved";
    const MOST: usize = 500;

    pub fn all(web: &Web) -> anyhow::Result<Vec<Self>> {
        Ok(web.app.store.setting(Self::KEY)?.unwrap_or_default())
    }

    fn is(&self, kind: Kind, id: u64) -> bool {
        self.kind == kind && self.found.meta.anilist_id == Some(id)
    }
}

#[derive(Serialize)]
struct Later {
    kind: Kind,
    at: i64,
    #[serde(flatten)]
    title: Known,
}

/// The list, the latest first, with what is known of each today.
async fn saved(State(web): Shared) -> Answer<Vec<Later>> {
    let mut all = Saved::all(&web)?;
    if web.app.settings()?.anilist {
        for kind in [Kind::Anime, Kind::Manga] {
            let ids: Vec<u64> = all
                .iter()
                .filter(|one| one.kind == kind)
                .filter_map(|one| one.found.meta.anilist_id)
                .collect();
            if ids.is_empty() {
                continue;
            }
            match web.app.anilist.several(kind, &ids).await {
                Ok(fresh) => {
                    for found in fresh {
                        let id = found.meta.anilist_id.unwrap_or_default();
                        if let Some(own) = all.iter_mut().find(|own| own.is(kind, id)) {
                            own.found = found;
                        }
                    }
                }
                Err(e) => tracing::warn!("the list shows what was known before: {e:#}"),
            }
        }
    }
    let mut out = Vec::new();
    for one in all.into_iter().rev() {
        for title in known(&web, one.kind, vec![one.found])? {
            out.push(Later {
                kind: one.kind,
                at: one.at,
                title,
            });
        }
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
struct Save {
    kind: Kind,
    #[serde(flatten)]
    found: Found,
}

async fn save(State(web): Shared, Json(body): Json<Save>) -> Answer<()> {
    let id = body.found.meta.anilist_id.ok_or_else(Failure::missing)?;
    let mut all = Saved::all(&web)?;
    if !all.iter().any(|one| one.is(body.kind, id)) {
        if all.len() >= Saved::MOST {
            return Err(anyhow::anyhow!("the list is full").into());
        }
        all.push(Saved {
            kind: body.kind,
            at: now(),
            found: body.found,
        });
        web.app.store.set_setting(Saved::KEY, &all)?;
    }
    Ok(Json(()))
}

#[derive(Deserialize)]
struct Which {
    kind: Kind,
    id: u64,
}

async fn forget(State(web): Shared, Json(which): Json<Which>) -> Answer<()> {
    let mut all = Saved::all(&web)?;
    all.retain(|one| !one.is(which.kind, which.id));
    web.app.store.set_setting(Saved::KEY, &all)?;
    Ok(Json(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_show_is_asked_about_once() {
        let all = [
            (1, "Harbor Season 2"),
            (2, "Harbor"),
            (3, "Harbor: Last Light"),
            (4, "Harborside"),
            (5, "Lanterns 2nd Season"),
        ];
        let kept: Vec<u64> = first_of_each(&all).iter().map(|(id, _)| *id).collect();
        assert_eq!(kept, [2, 4, 5]);
    }

    #[test]
    fn every_title_has_its_day() {
        let all = [1, 2, 3, 4, 5, 6, 7];
        assert_eq!(of_the_day(&all, 0), [1, 2, 3]);
        assert_eq!(of_the_day(&all, 1), [4, 5, 6]);
        assert_eq!(of_the_day(&all, 2), [7, 1, 2]);
        let seen: HashSet<i32> = (0..7).flat_map(|day| of_the_day(&all, day)).collect();
        assert_eq!(seen.len(), 7);
        assert_eq!(of_the_day(&all[..2], 9), [1, 2]);
        assert!(of_the_day::<i32>(&[], 9).is_empty());
    }
}
