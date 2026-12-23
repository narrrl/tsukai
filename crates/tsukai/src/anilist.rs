//! Titles, covers and air dates from AniList. Off until it is turned on,
//! because looking a title up tells AniList what is in the library.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::Mutex;
use tsukai_core::layout::same_series;
use tsukai_core::pack::Season;
use tsukai_core::release::Kind;
use tsukai_core::store::Meta;
use tsukai_core::story::{Entry, Link, Relation, count_seasons, is_season};

const ENDPOINT: &str = "https://graphql.anilist.co";
/// AniList allows ninety requests a minute, and thirty when it is struggling.
const SPACING: Duration = Duration::from_millis(2100);
const MAX_COVER: usize = 4 * 1024 * 1024;

const FIELDS: &str = "id title { romaji english native } synonyms description(asHtml: false) \
    startDate { year } episodes chapters status format coverImage { large } \
    nextAiringEpisode { episode airingAt }";

/// What follows an entry, for walking from season to season.
const SEQUELS: &str = "relations { edges { relationType(version: 2) \
    node { id type format startDate { year month day } } } }";
/// How many entries AniList gives at once.
pub const BATCH: usize = 50;
/// No show has more entries in a row.
const MAX_ENTRIES: usize = 24;

/// Lists by kind and season, and when they were fetched.
type Lists = HashMap<(Kind, String), (Instant, Vec<Found>)>;

pub struct AniList {
    http: reqwest::Client,
    next: Mutex<Instant>,
    /// What is coming out, which is the same for hours.
    current: parking_lot::Mutex<Lists>,
    /// Seasons by the entry they start from.
    seasons: parking_lot::Mutex<HashMap<u64, (Instant, Vec<Season>)>>,
}

/// A title as search results show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub title: String,
    pub format: Option<String>,
    pub meta: Meta,
}

impl AniList {
    pub fn new() -> Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .user_agent(concat!("tsukai/", env!("CARGO_PKG_VERSION")))
                .timeout(Duration::from_secs(20))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            next: Mutex::new(Instant::now()),
            current: parking_lot::Mutex::default(),
            seasons: parking_lot::Mutex::default(),
        })
    }

    async fn ask(&self, query: String, variables: serde_json::Value) -> Result<serde_json::Value> {
        // Held over the wait, so callers queue up behind one another.
        let mut next = self.next.lock().await;
        tokio::time::sleep_until((*next).into()).await;
        let answer = self
            .http
            .post(ENDPOINT)
            .json(&json!({ "query": query, "variables": variables }))
            .send()
            .await
            .map_err(reqwest::Error::without_url)
            .context("AniList cannot be reached")?;
        let wait = answer
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok()?.parse().ok())
            .map_or(SPACING, |seconds: u64| {
                Duration::from_secs(seconds.min(300))
            });
        *next = Instant::now() + wait;
        drop(next);
        if !answer.status().is_success() {
            bail!("AniList answered {}", answer.status());
        }
        Ok(answer.json().await?)
    }

    pub async fn search(&self, words: &str, kind: Kind) -> Result<Vec<Found>> {
        let query = format!(
            "query ($search: String, $type: MediaType) {{ Page(perPage: 10) {{ \
             media(search: $search, type: $type, sort: SEARCH_MATCH) {{ {FIELDS} }} }} }}"
        );
        let body = self
            .ask(query, json!({ "search": words, "type": media_type(kind) }))
            .await?;
        let media = body["data"]["Page"]["media"].clone();
        let media: Vec<Media> =
            serde_json::from_value(media).context("AniList changed its answer")?;
        Ok(media.into_iter().filter_map(Media::found).collect())
    }

    /// The best known of a season, such as `WINTER` of a year, or the manga most
    /// talked about. Tells AniList nothing about the library.
    pub async fn current(&self, kind: Kind, season: &str, year: i32) -> Result<Vec<Found>> {
        let key = (kind, format!("{season} {year}"));
        if let Some((at, found)) = self.current.lock().get(&key)
            && at.elapsed() < Duration::from_secs(6 * 3600)
        {
            return Ok(found.clone());
        }
        let (which, variables) = match kind {
            Kind::Anime => (
                "query ($season: MediaSeason, $year: Int) { Page(perPage: 50) { \
                 media(season: $season, seasonYear: $year, type: ANIME, \
                 format_in: [TV, TV_SHORT, ONA], isAdult: false, sort: POPULARITY_DESC)",
                json!({ "season": season, "year": year }),
            ),
            Kind::Manga => (
                "query { Page(perPage: 50) { media(status: RELEASING, type: MANGA, \
                 countryOfOrigin: JP, isAdult: false, sort: TRENDING_DESC)",
                json!({}),
            ),
        };
        let body = self
            .ask(format!("{which} {{ {FIELDS} }} }} }}"), variables)
            .await?;
        let media: Vec<Media> = serde_json::from_value(body["data"]["Page"]["media"].clone())
            .context("AniList changed its answer")?;
        let found: Vec<Found> = media.into_iter().filter_map(Media::found).collect();
        self.current
            .lock()
            .insert(key, (Instant::now(), found.clone()));
        Ok(found)
    }

    pub async fn by_id(&self, id: u64, kind: Kind) -> Result<Found> {
        let query = format!(
            "query ($id: Int, $type: MediaType) {{ Media(id: $id, type: $type) {{ {FIELDS} }} }}"
        );
        let body = self
            .ask(query, json!({ "id": id, "type": media_type(kind) }))
            .await?;
        serde_json::from_value::<Media>(body["data"]["Media"].clone())
            .ok()
            .and_then(Media::found)
            .context("AniList has no such title")
    }

    /// Entries with their links, up to `BATCH` of them. Ones that are gone are
    /// left out.
    pub async fn entries(&self, ids: &[u64]) -> Result<Vec<Entry>> {
        let query = format!(
            "query ($ids: [Int]) {{ Page(perPage: {BATCH}) {{ \
             media(id_in: $ids, type: ANIME) {{ {FIELDS} {SEQUELS} }} }} }}"
        );
        let mut body = self.ask(query, json!({ "ids": ids })).await?;
        let media: Vec<Media> = serde_json::from_value(body["data"]["Page"]["media"].take())
            .context("AniList changed its answer")?;
        Ok(media.into_iter().filter_map(Media::entry).collect())
    }

    /// The seasons of a show from an entry on, which AniList files one by one
    /// and links as sequels.
    pub async fn seasons(&self, first: u64) -> Result<Vec<Season>> {
        if let Some((at, found)) = self.seasons.lock().get(&first)
            && at.elapsed() < Duration::from_secs(24 * 3600)
        {
            return Ok(found.clone());
        }
        let query =
            format!("query ($id: Int) {{ Media(id: $id, type: ANIME) {{ {FIELDS} {SEQUELS} }} }}");
        let mut entries: Vec<Media> = Vec::new();
        let mut next = Some(first);
        while let Some(id) = next.take_if(|_| entries.len() < MAX_ENTRIES) {
            let mut body = self.ask(query.clone(), json!({ "id": id })).await?;
            let media: Media = serde_json::from_value(body["data"]["Media"].take())
                .context("AniList changed its answer")?;
            next = media
                .sequel()
                .filter(|id| *id != first && entries.iter().all(|entry| entry.id != *id));
            entries.push(media);
        }
        let found = number(entries);
        self.seasons
            .lock()
            .insert(first, (Instant::now(), found.clone()));
        Ok(found)
    }

    /// The best match for a folder name, or nothing when none is certain.
    pub async fn identify(&self, title: &str, kind: Kind) -> Result<Option<Found>> {
        Ok(self
            .search(title, kind)
            .await?
            .into_iter()
            .find(|found| found.meta.titles.iter().any(|own| same_series(own, title))))
    }

    pub async fn cover(&self, address: &str) -> Result<(String, Vec<u8>)> {
        // Only ever from AniList's own image host.
        if !address.starts_with("https://s4.anilist.co/") {
            bail!("the cover is not on AniList");
        }
        let mut answer = self.http.get(address).send().await?.error_for_status()?;
        let media_type = match answer.headers().get("content-type").map(|v| v.as_bytes()) {
            Some(b"image/png") => "image/png",
            Some(b"image/jpeg") => "image/jpeg",
            Some(b"image/webp") => "image/webp",
            _ => bail!("the cover is not an image"),
        };
        let mut bytes = Vec::new();
        while let Some(chunk) = answer.chunk().await? {
            if bytes.len() + chunk.len() > MAX_COVER {
                bail!("the cover is too large");
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((media_type.to_owned(), bytes))
    }
}

fn media_type(kind: Kind) -> &'static str {
    match kind {
        Kind::Anime => "ANIME",
        Kind::Manga => "MANGA",
    }
}

/// Give entries in the order they follow each other their season numbers.
fn number(entries: Vec<Media>) -> Vec<Season> {
    let metas: Vec<Meta> = entries
        .into_iter()
        .filter(|entry| is_season(entry.format.as_deref()))
        .filter_map(|entry| Some(entry.found()?.meta))
        .collect();
    let numbers = count_seasons(
        metas
            .iter()
            .map(|meta| (meta.titles.as_slice(), meta.count)),
    );
    metas
        .iter()
        .zip(numbers)
        .map(|(meta, (number, before))| Season {
            number,
            before,
            count: meta.count,
            titles: meta.titles.clone(),
        })
        .collect()
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Media {
    id: u64,
    title: Title,
    synonyms: Vec<String>,
    description: Option<String>,
    start_date: Option<Date>,
    episodes: Option<u32>,
    chapters: Option<u32>,
    status: Option<String>,
    format: Option<String>,
    cover_image: Option<Cover>,
    next_airing_episode: Option<Airing>,
    relations: Relations,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Relations {
    edges: Vec<Edge>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Edge {
    relation_type: Option<String>,
    node: Node,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    id: u64,
    r#type: Option<String>,
    format: Option<String>,
    start_date: Option<Date>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Title {
    romaji: Option<String>,
    english: Option<String>,
    native: Option<String>,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(default)]
struct Date {
    year: Option<u32>,
    month: Option<u32>,
    day: Option<u32>,
}

#[derive(Deserialize)]
struct Cover {
    large: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Airing {
    episode: u32,
    airing_at: i64,
}

impl Media {
    /// The entry the story goes on in: a season rather than a film, and the
    /// earliest of several.
    fn sequel(&self) -> Option<u64> {
        self.relations
            .edges
            .iter()
            .filter(|edge| edge.relation_type.as_deref() == Some("SEQUEL"))
            .map(|edge| &edge.node)
            .filter(|node| node.r#type.as_deref() == Some("ANIME"))
            .min_by_key(|node| {
                let date = node.start_date.unwrap_or_default();
                let year = date.year.unwrap_or(u32::MAX);
                (
                    !is_season(node.format.as_deref()),
                    year,
                    date.month,
                    date.day,
                )
            })
            .map(|node| node.id)
    }

    fn entry(self) -> Option<Entry> {
        let start = self.start_date.unwrap_or_default();
        let links = self.relations.edges.iter().filter_map(|edge| {
            let relation = match edge.relation_type.as_deref()? {
                "PREQUEL" => Relation::Prequel,
                "SEQUEL" => Relation::Sequel,
                "PARENT" => Relation::Parent,
                "SIDE_STORY" => Relation::SideStory,
                _ => return None,
            };
            (edge.node.r#type.as_deref() == Some("ANIME")).then_some(Link {
                relation,
                id: edge.node.id,
            })
        });
        let links = links.collect();
        let id = self.id;
        let found = self.found()?;
        Some(Entry {
            id,
            format: found.format,
            meta: found.meta,
            // Without a day it is taken for the last to come out that year.
            start: start
                .year
                .map(|year| (year, start.month.unwrap_or(12), start.day.unwrap_or(31))),
            links,
            numbering: Vec::new(),
        })
    }

    fn found(self) -> Option<Found> {
        let mut titles: Vec<String> = Vec::new();
        for title in [self.title.english, self.title.romaji, self.title.native]
            .into_iter()
            .flatten()
            .chain(self.synonyms)
        {
            let title = title.trim().to_owned();
            if !title.is_empty() && !titles.contains(&title) {
                titles.push(title);
            }
        }
        Some(Found {
            title: titles.first()?.clone(),
            format: self.format,
            meta: Meta {
                anilist_id: Some(self.id),
                titles,
                description: plain(&self.description.unwrap_or_default()),
                count: self.episodes.or(self.chapters),
                status: self.status,
                year: self.start_date.and_then(|date| date.year),
                cover: self.cover_image.and_then(|cover| cover.large),
                next: self
                    .next_airing_episode
                    .map(|airing| (airing.episode, airing.airing_at)),
            },
        })
    }
}

/// AniList leaves tags in its plain descriptions.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut tag = false;
    for char in text.chars() {
        match char {
            '<' => {
                tag = true;
                out.push(' ');
            }
            '>' if tag => tag = false,
            _ if !tag => out.push(char),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_with_gaps_is_read() {
        let media: Media = serde_json::from_value(json!({
            "id": 7,
            "title": { "romaji": "Minato", "english": null, "native": "港" },
            "synonyms": ["Harbor", "Minato"],
            "description": "A <b>story</b><br>by the sea",
            "startDate": { "year": 2026 },
            "nextAiringEpisode": { "episode": 13, "airingAt": 1_800_000_000 }
        }))
        .unwrap();
        let found = media.found().unwrap();
        assert_eq!(found.title, "Minato");
        assert_eq!(found.meta.titles, ["Minato", "港", "Harbor"]);
        assert_eq!(found.meta.description, "A story by the sea");
        assert_eq!(found.meta.next, Some((13, 1_800_000_000)));
        assert!(Media::default().found().is_none());
    }

    #[test]
    fn entries_become_numbered_seasons() {
        let entry = |id: u64, title: &str, format: &str, episodes: u32| -> Media {
            serde_json::from_value(json!({
                "id": id, "title": { "romaji": title }, "format": format, "episodes": episodes
            }))
            .unwrap()
        };
        let seasons = number(vec![
            entry(1, "Harbor", "TV", 25),
            entry(2, "Harbor: The Movie", "MOVIE", 1),
            entry(3, "Harbor NEW", "TV", 12),
            entry(4, "Harbor Season 3", "TV", 12),
            entry(5, "Harbor Season 3 Part 2", "TV", 10),
            entry(6, "Harbor Final", "ONA", 16),
        ]);
        let found: Vec<_> = seasons
            .iter()
            .map(|season| (&*season.titles[0], season.number, season.before))
            .collect();
        assert_eq!(
            found,
            [
                ("Harbor", 1, 0),
                ("Harbor NEW", 2, 0),
                ("Harbor Season 3", 3, 0),
                ("Harbor Season 3 Part 2", 3, 12),
                ("Harbor Final", 4, 0),
            ]
        );
    }

    #[test]
    fn the_sequel_is_the_next_season_and_not_a_film() {
        let node = |id: u64, kind: &str, format: &str, year: u32| {
            json!({ "relationType": "SEQUEL", "node":
                { "id": id, "type": kind, "format": format, "startDate": { "year": year } } })
        };
        let media: Media = serde_json::from_value(json!({ "id": 1, "relations": { "edges": [
            node(2, "MANGA", "MANGA", 2010),
            node(3, "ANIME", "MOVIE", 2011),
            node(4, "ANIME", "TV", 2015),
            node(5, "ANIME", "TV", 2013),
        ] } }))
        .unwrap();
        assert_eq!(media.sequel(), Some(5));
        let entry = Media {
            title: Title {
                romaji: Some("Harbor".into()),
                ..Title::default()
            },
            start_date: Some(Date {
                year: Some(2010),
                ..Date::default()
            }),
            ..media
        }
        .entry()
        .unwrap();
        assert_eq!(entry.start, Some((2010, 12, 31)));
        let linked: Vec<u64> = entry.links.iter().map(|link| link.id).collect();
        assert_eq!(linked, [3, 4, 5]);
        assert_eq!(Media::default().sequel(), None);
    }
}
