//! How television guides number an entry's episodes, from ani.zip. Release
//! groups mostly go by them, and AniList does not know them. Off until it is
//! turned on: asking tells ani.zip which shows are in the library.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use tsukai_core::story::Aired;

const ENDPOINT: &str = "https://api.ani.zip/mappings";
/// A service run by volunteers: one question at a time, and not many of them.
pub const SPACING: Duration = Duration::from_millis(400);

pub struct AniZip {
    http: reqwest::Client,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Answer {
    episodes: HashMap<String, Episode>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Episode {
    season_number: Option<u32>,
    episode_number: Option<u32>,
    absolute_episode_number: Option<u32>,
}

impl AniZip {
    pub fn new() -> Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .user_agent(concat!("tsukai/", env!("CARGO_PKG_VERSION")))
                .timeout(Duration::from_secs(20))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
        })
    }

    /// Nothing for an entry it does not have.
    pub async fn of(&self, id: u64) -> Result<Vec<Aired>> {
        let answer = self
            .http
            .get(ENDPOINT)
            .query(&[("anilist_id", id)])
            .send()
            .await
            .map_err(reqwest::Error::without_url)
            .context("ani.zip cannot be reached")?;
        if answer.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        if !answer.status().is_success() {
            bail!("ani.zip answered {}", answer.status());
        }
        let answer: Answer = answer.json().await.context("ani.zip changed its answer")?;
        Ok(read(&answer))
    }
}

/// The run from the first episode on. Specials are listed apart, as `S1`.
fn read(answer: &Answer) -> Vec<Aired> {
    (1u32..)
        .map_while(|number| {
            let episode = answer.episodes.get(&number.to_string())?;
            Some(Aired {
                season: episode.season_number.filter(|season| *season > 0)?,
                number: episode.episode_number?,
                through: episode.absolute_episode_number,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_run_is_read_and_specials_are_not() {
        let answer: Answer = serde_json::from_value(serde_json::json!({ "episodes": {
            "1": { "seasonNumber": 17, "episodeNumber": 14, "absoluteEpisodeNumber": 380, "title": {} },
            "2": { "seasonNumber": 17, "episodeNumber": 15 },
            "S1": { "seasonNumber": 0, "episodeNumber": 4 },
            "4": { "seasonNumber": 17, "episodeNumber": 17 }
        }, "mappings": {} }))
        .unwrap();
        let aired = |number, through| Aired {
            season: 17,
            number,
            through,
        };
        assert_eq!(read(&answer), [aired(14, Some(380)), aired(15, None)]);
        assert!(read(&Answer::default()).is_empty());
    }
}
