//! Finding something new on AniList: shelves, filters, a calendar and all
//! about one title. Only the shelf of recommendations tells AniList anything
//! about the library, and the library's titles are known to it by then.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tsukai_core::release::Kind;

use crate::anilist::{AniList, FIELDS, Found, Media, media_type};

const HOUR: Duration = Duration::from_secs(3600);
/// How many titles a page of results has.
const PAGE: u32 = 30;
/// How many titles a shelf has.
const SHELF: u32 = 20;

/// What to look for. Everything left out may be anything.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Wish {
    pub query: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i32>,
    pub season: Option<String>,
    pub format: Option<String>,
    pub status: Option<String>,
    /// Out of a hundred.
    pub score: Option<u32>,
    pub sort: Option<String>,
    pub page: Option<u32>,
}

#[derive(Debug, Serialize)]
pub struct Page {
    pub titles: Vec<Found>,
    pub more: bool,
}

/// An episode and when it airs.
#[derive(Debug, Serialize)]
pub struct Airs {
    pub at: i64,
    pub episode: u32,
    pub found: Found,
}

/// A title that belongs to another, and how: `SEQUEL`, `SOURCE` and the like.
#[derive(Debug, Serialize)]
pub struct Related {
    pub relation: String,
    pub kind: Kind,
    pub found: Found,
}

/// Everything a title's page shows.
#[derive(Debug, Serialize)]
pub struct About {
    pub found: Found,
    pub banner: Option<String>,
    pub trailer: Option<String>,
    pub studios: Vec<String>,
    /// Minutes for each episode.
    pub duration: Option<u32>,
    pub season: Option<String>,
    pub source: Option<String>,
    pub related: Vec<Related>,
    pub similar: Vec<Found>,
}

impl AniList {
    /// Several lists in one question: what is talked about now, this season,
    /// the next one, and the best there is.
    pub async fn shelves(
        &self,
        kind: Kind,
        this: (&str, i32),
        next: (&str, i32),
    ) -> Result<Vec<(&'static str, Vec<Found>)>> {
        let lists: Vec<(&'static str, String)> = match kind {
            Kind::Anime => {
                let of = |(season, year): (&str, i32)| {
                    format!(
                        "season: {season}, seasonYear: {year}, \
                         format_in: [TV, TV_SHORT, ONA], sort: POPULARITY_DESC"
                    )
                };
                vec![
                    ("trending", "sort: TRENDING_DESC".to_owned()),
                    ("season", of(this)),
                    ("next", of(next)),
                    ("best", "sort: SCORE_DESC".to_owned()),
                ]
            }
            Kind::Manga => vec![
                ("trending", "sort: TRENDING_DESC".to_owned()),
                (
                    "running",
                    "status: RELEASING, sort: POPULARITY_DESC".to_owned(),
                ),
                ("best", "sort: SCORE_DESC".to_owned()),
            ],
            Kind::Other => bail!("AniList knows anime and manga only"),
        };
        let mut query = String::from("query {");
        for (key, only) in &lists {
            query.push_str(&format!(
                " {key}: Page(perPage: {SHELF}) {{ media(type: {}, isAdult: false{}, {only}) \
                 {{ {FIELDS} }} }}",
                media_type(kind)?,
                country(kind),
            ));
        }
        query.push('}');
        let body = self.cached(query, json!({}), 6 * HOUR).await?;
        lists
            .into_iter()
            .map(|(key, _)| Ok((key, titles(&body["data"][key]["media"])?)))
            .collect()
    }

    pub async fn find(&self, kind: Kind, wish: &Wish) -> Result<Page> {
        let (query, variables) = question(kind, wish)?;
        let body = self.cached(query, variables, HOUR).await?;
        let page = &body["data"]["Page"];
        let mut titles = titles(&page["media"])?;
        // AniList lets some through that are just below.
        titles.retain(|found| found.score >= wish.score.filter(|score| *score > 0));
        Ok(Page {
            titles,
            more: page["pageInfo"]["hasNextPage"] == true,
        })
    }

    /// The episodes that air between two moments, the earliest first.
    pub async fn airing(&self, from: i64, to: i64) -> Result<Vec<Airs>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Slot {
            episode: u32,
            airing_at: i64,
            media: Value,
        }
        let query = format!(
            "query ($from: Int, $to: Int, $page: Int) {{ Page(page: $page, perPage: 50) {{ \
             pageInfo {{ hasNextPage }} \
             airingSchedules(airingAt_greater: $from, airingAt_lesser: $to, sort: TIME) {{ \
             episode airingAt media {{ {FIELDS} isAdult }} }} }} }}"
        );
        let mut out = Vec::new();
        // A day has fewer than this many pages.
        for page in 1..=3 {
            let variables = json!({ "from": from - 1, "to": to, "page": page });
            let body = self.cached(query.clone(), variables, 3 * HOUR).await?;
            let slots: Vec<Slot> = read(&body["data"]["Page"]["airingSchedules"])?;
            for slot in slots {
                if slot.media["isAdult"] == true {
                    continue;
                }
                if let Some(found) = read::<Media>(&slot.media)?.found() {
                    out.push(Airs {
                        at: slot.airing_at,
                        episode: slot.episode,
                        found,
                    });
                }
            }
            if body["data"]["Page"]["pageInfo"]["hasNextPage"] != true {
                break;
            }
        }
        Ok(out)
    }

    pub async fn about(&self, kind: Kind, id: u64) -> Result<About> {
        let query = format!(
            "query ($id: Int, $type: MediaType) {{ Media(id: $id, type: $type) {{ {FIELDS} \
             bannerImage trailer {{ id site }} duration season seasonYear source \
             studios(isMain: true) {{ nodes {{ name }} }} \
             relations {{ edges {{ relationType(version: 2) node {{ type {FIELDS} }} }} }} \
             recommendations(sort: RATING_DESC, perPage: 12) {{ nodes {{ \
             mediaRecommendation {{ type {FIELDS} }} }} }} }} }}"
        );
        let variables = json!({ "id": id, "type": media_type(kind)? });
        let body = self.cached(query, variables, 6 * HOUR).await?;
        about(&body["data"]["Media"], kind)
    }

    /// What people who like these titles recommend, for each of them.
    pub async fn liked(&self, kind: Kind, ids: &[u64]) -> Result<Vec<(u64, Vec<Found>)>> {
        let query = format!(
            "query ($ids: [Int], $type: MediaType) {{ Page(perPage: 10) {{ \
             media(id_in: $ids, type: $type) {{ id \
             recommendations(sort: RATING_DESC, perPage: {SHELF}) {{ nodes {{ \
             mediaRecommendation {{ type {FIELDS} }} }} }} }} }} }}"
        );
        let variables = json!({ "ids": ids, "type": media_type(kind)? });
        let body = self.cached(query, variables, 24 * HOUR).await?;
        let media = body["data"]["Page"]["media"].as_array();
        let of = |media: &Value| {
            let id = media["id"].as_u64()?;
            Some(similar(media, kind).map(|found| (id, found)))
        };
        media.into_iter().flatten().filter_map(of).collect()
    }

    /// What is known of some titles today.
    pub async fn several(&self, kind: Kind, ids: &[u64]) -> Result<Vec<Found>> {
        self.titles(kind, ids, 12 * HOUR).await
    }

    /// The same, as fresh as it has to be on the day a show begins.
    pub async fn schedule(&self, ids: &[u64]) -> Result<Vec<Found>> {
        self.titles(Kind::Anime, ids, HOUR / 2).await
    }

    async fn titles(&self, kind: Kind, ids: &[u64], age: Duration) -> Result<Vec<Found>> {
        let query = format!(
            "query ($ids: [Int], $type: MediaType) {{ Page(perPage: 50) {{ \
             media(id_in: $ids, type: $type) {{ {FIELDS} }} }} }}"
        );
        let mut out = Vec::new();
        for ids in ids.chunks(50) {
            let variables = json!({ "ids": ids, "type": media_type(kind)? });
            let body = self.cached(query.clone(), variables, age).await?;
            out.extend(titles(&body["data"]["Page"]["media"])?);
        }
        Ok(out)
    }
}

fn read<T: DeserializeOwned>(value: &Value) -> Result<T> {
    T::deserialize(value).context("AniList changed its answer")
}

fn titles(media: &Value) -> Result<Vec<Found>> {
    let media: Vec<Media> = read(media)?;
    Ok(media.into_iter().filter_map(Media::found).collect())
}

fn country(kind: Kind) -> &'static str {
    match kind {
        Kind::Anime => "",
        Kind::Manga => ", countryOfOrigin: JP",
        Kind::Other => "",
    }
}

fn kind_of(media: &Value) -> Option<Kind> {
    match media["type"].as_str()? {
        "ANIME" => Some(Kind::Anime),
        "MANGA" => Some(Kind::Manga),
        _ => None,
    }
}

fn similar(media: &Value, kind: Kind) -> Result<Vec<Found>> {
    let nodes = media["recommendations"]["nodes"].as_array();
    let mut out = Vec::new();
    for node in nodes.into_iter().flatten() {
        // Gone, or an anime recommended to the readers of a manga.
        let media = &node["mediaRecommendation"];
        if kind_of(media) == Some(kind) {
            out.extend(read::<Media>(media)?.found());
        }
    }
    Ok(out)
}

fn about(media: &Value, kind: Kind) -> Result<About> {
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let found = read::<Media>(media)?
        .found()
        .context("AniList has no such title")?;
    let mut related = Vec::new();
    for edge in media["relations"]["edges"].as_array().into_iter().flatten() {
        let node = &edge["node"];
        let (Some(relation), Some(kind)) = (text(&edge["relationType"]), kind_of(node)) else {
            continue;
        };
        // Novels are filed as manga, and nothing here can read them.
        if node["format"] == "NOVEL" || relation == "CHARACTER" {
            continue;
        }
        if let Some(found) = read::<Media>(node)?.found() {
            related.push(Related {
                relation,
                kind,
                found,
            });
        }
    }
    Ok(About {
        found,
        banner: text(&media["bannerImage"]),
        trailer: trailer(&media["trailer"]),
        studios: media["studios"]["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|studio| text(&studio["name"]))
            .collect(),
        duration: media["duration"].as_u64().map(|minutes| minutes as u32),
        season: text(&media["season"])
            .zip(media["seasonYear"].as_i64())
            .map(|(season, year)| format!("{season} {year}")),
        source: text(&media["source"]),
        related,
        similar: similar(media, kind)?,
    })
}

/// The page of a trailer. Only ever on the two sites AniList names.
fn trailer(value: &Value) -> Option<String> {
    // Some were pasted there with a blank at the end.
    let id = value["id"].as_str()?.trim();
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
    {
        return None;
    }
    match value["site"].as_str()? {
        "youtube" => Some(format!("https://www.youtube.com/watch?v={id}")),
        "dailymotion" => Some(format!("https://www.dailymotion.com/video/{id}")),
        _ => None,
    }
}

/// The question for a wish. AniList takes an empty filter for one that wants
/// nothing there, so only what was asked for is in it.
fn question(kind: Kind, wish: &Wish) -> Result<(String, Value)> {
    let mut declared = vec!["$page: Int".to_owned()];
    let mut filters = Vec::new();
    let mut variables = json!({ "page": wish.page.unwrap_or(1).clamp(1, 100) });
    let mut add = |name: &str, of: &str, filter: &str, value: Value| {
        declared.push(format!("${name}: {of}"));
        filters.push(format!("{filter}: ${name}"));
        variables[name] = value;
    };
    let given = |text: &Option<String>| {
        let text = text.as_deref().map(str::trim)?;
        (!text.is_empty()).then(|| text.to_owned())
    };
    /// Words of AniList's own, of which there are only a few.
    fn word(text: &str) -> Result<()> {
        if !text
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte == b'_')
        {
            bail!("{text} is not something to filter by");
        }
        Ok(())
    }
    let query = given(&wish.query);
    if let Some(query) = &query {
        add("query", "String", "search", json!(query));
    }
    if let Some(genre) = given(&wish.genre) {
        add("genre", "String", "genre", json!(genre));
    }
    if let Some(format) = given(&wish.format) {
        word(&format)?;
        add("format", "MediaFormat", "format", json!(format));
    }
    if let Some(status) = given(&wish.status) {
        word(&status)?;
        add("status", "MediaStatus", "status", json!(status));
    }
    if let Some(score) = wish.score.filter(|score| *score > 0) {
        add("score", "Int", "averageScore_greater", json!(score - 1));
    }
    match (kind, wish.year) {
        (Kind::Anime, Some(year)) => add("year", "Int", "seasonYear", json!(year)),
        (Kind::Manga, Some(year)) => {
            // Manga have no season, only a day they began.
            add(
                "after",
                "FuzzyDateInt",
                "startDate_greater",
                json!(year * 10_000),
            );
            add(
                "before",
                "FuzzyDateInt",
                "startDate_lesser",
                json!((year + 1) * 10_000),
            );
        }
        (Kind::Other, _) | (_, None) => {}
    }
    if let (Kind::Anime, Some(season)) = (kind, given(&wish.season)) {
        word(&season)?;
        add("season", "MediaSeason", "season", json!(season));
    }
    let sort = match given(&wish.sort) {
        Some(sort) => {
            word(&sort)?;
            sort
        }
        None if query.is_some() => "SEARCH_MATCH".to_owned(),
        None => "POPULARITY_DESC".to_owned(),
    };
    add("sort", "[MediaSort]", "sort", json!([sort]));
    let query = format!(
        "query ({}) {{ Page(page: $page, perPage: {PAGE}) {{ pageInfo {{ hasNextPage }} \
         media(type: {}, isAdult: false{}, {}) {{ {FIELDS} }} }} }}",
        declared.join(", "),
        media_type(kind)?,
        country(kind),
        filters.join(", "),
    );
    Ok((query, variables))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_holds_only_what_was_asked_for() {
        let wish = Wish {
            genre: Some("Mystery".into()),
            query: Some("  ".into()),
            score: Some(75),
            year: Some(2026),
            ..Wish::default()
        };
        let (query, variables) = question(Kind::Anime, &wish).unwrap();
        assert_eq!(
            variables,
            json!({ "page": 1, "genre": "Mystery", "score": 74, "year": 2026,
                "sort": ["POPULARITY_DESC"] })
        );
        assert!(query.contains("seasonYear: $year"));
        assert!(!query.contains("search:"));

        let (query, variables) = question(Kind::Manga, &wish).unwrap();
        assert_eq!(variables["after"], 20_260_000);
        assert!(query.contains("countryOfOrigin: JP"));

        let odd = Wish {
            status: Some("RELEASING) { id }".into()),
            ..Wish::default()
        };
        assert!(question(Kind::Anime, &odd).is_err());
    }

    #[test]
    fn a_title_comes_with_what_belongs_to_it() {
        let node = |id: u64, kind: &str, format: &str| json!({ "id": id, "type": kind, "format": format, "title": { "romaji": format!("Harbor {id}") } });
        let about = about(
            &json!({
                "id": 1, "title": { "english": "Harbor" }, "episodes": 12, "averageScore": 81,
                "genres": ["Mystery"], "bannerImage": "https://s4.anilist.co/b.jpg",
                "trailer": { "id": "abc-1_D\t", "site": "youtube" },
                "season": "WINTER", "seasonYear": 2027,
                "studios": { "nodes": [{ "name": "Studio Pier" }] },
                "relations": { "edges": [
                    { "relationType": "SEQUEL", "node": node(2, "ANIME", "TV") },
                    { "relationType": "SOURCE", "node": node(3, "MANGA", "MANGA") },
                    { "relationType": "SOURCE", "node": node(4, "MANGA", "NOVEL") },
                ] },
                "recommendations": { "nodes": [
                    { "mediaRecommendation": node(5, "ANIME", "TV") },
                    { "mediaRecommendation": null },
                    { "mediaRecommendation": node(6, "MANGA", "MANGA") },
                ] },
            }),
            Kind::Anime,
        )
        .unwrap();
        assert_eq!(about.found.score, Some(81));
        assert_eq!(about.season.as_deref(), Some("WINTER 2027"));
        assert_eq!(
            about.trailer.as_deref(),
            Some("https://www.youtube.com/watch?v=abc-1_D")
        );
        let related: Vec<_> = about
            .related
            .iter()
            .map(|one| (&*one.relation, one.kind, one.found.meta.anilist_id))
            .collect();
        assert_eq!(
            related,
            [
                ("SEQUEL", Kind::Anime, Some(2)),
                ("SOURCE", Kind::Manga, Some(3))
            ]
        );
        assert_eq!(about.similar.len(), 1);
        assert_eq!(trailer(&json!({ "id": "a\"b", "site": "youtube" })), None);
        assert_eq!(trailer(&json!({ "id": "a", "site": "elsewhere" })), None);
    }
}
