//! Which of a group's versions a release is.
//!
//! A group may put the same episode out more than once: from the stream and
//! from the disc, with the original sound and with a dub beside it. Those are
//! different files that all count as one episode, and none corrects another.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Medium {
    /// Streamed or broadcast, which is what a title means that says nothing.
    Web,
    Dvd,
    Bluray,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Audio {
    Original,
    /// The original and at least one dub.
    Dual,
    Dub,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Codec {
    Avc,
    Hevc,
    Av1,
}

/// `None` is not known, or any will do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(default)]
pub struct Edition {
    pub medium: Option<Medium>,
    pub audio: Option<Audio>,
    pub codec: Option<Codec>,
}

impl Edition {
    /// What a name says in so many words. File names often leave this out.
    pub fn stated(name: &str) -> Self {
        let lower = name.to_lowercase();
        let words: Vec<&str> = lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .collect();
        let mut edition = Self::default();
        for (index, word) in words.iter().enumerate() {
            let next = words.get(index + 1).copied().unwrap_or_default();
            // `BD1080p` is one word to some groups.
            let bare = match word.strip_suffix('p') {
                Some(rest) if rest.ends_with(|c: char| c.is_ascii_digit()) => {
                    rest.trim_end_matches(|c: char| c.is_ascii_digit())
                }
                _ => word,
            };
            match (*word, next) {
                ("blu", "ray") => edition.medium = Some(Medium::Bluray),
                ("dual" | "multi", "audio" | "audios" | "jpn" | "jp")
                | ("dualaudio" | "multiaudio", _) => edition.audio = Some(Audio::Dual),
                ("dual" | "multi", next) if is_resolution(next) => {
                    edition.audio = Some(Audio::Dual);
                }
                ("eng" | "english", "dub" | "dubbed") | ("dubbed", _) => {
                    edition.audio = edition.audio.or(Some(Audio::Dub));
                }
                ("hevc" | "x265" | "h265", _) | ("h" | "x", "265") => {
                    edition.codec = Some(Codec::Hevc);
                }
                ("avc" | "x264" | "h264", _) | ("h" | "x", "264") => {
                    edition.codec = Some(Codec::Avc);
                }
                ("av1", _) => edition.codec = Some(Codec::Av1),
                ("web" | "webrip" | "webdl" | "hdtv" | "tvrip", _) => {
                    edition.medium = edition.medium.or(Some(Medium::Web));
                }
                _ => match bare {
                    "bd" | "jpbd" | "usbd" | "bdrip" | "brrip" | "bdremux" | "bdmv" | "bluray" => {
                        edition.medium = Some(Medium::Bluray);
                    }
                    "dvd" | "dvdrip" => {
                        edition.medium = edition.medium.or(Some(Medium::Dvd));
                    }
                    _ => {}
                },
            }
        }
        edition
    }

    /// What a release title says, or means by leaving it out: a disc or a dub
    /// is always worth a word.
    pub fn of(title: &str) -> Self {
        let stated = Self::stated(title);
        Self {
            medium: stated.medium.or(Some(Medium::Web)),
            audio: stated.audio.or(Some(Audio::Original)),
            ..stated
        }
    }

    /// Whether the two are known to be different versions.
    pub fn conflicts(&self, other: &Self) -> bool {
        fn differ<T: PartialEq>(a: Option<T>, b: Option<T>) -> bool {
            matches!((a, b), (Some(a), Some(b)) if a != b)
        }
        differ(self.medium, other.medium)
            || differ(self.audio, other.audio)
            || differ(self.codec, other.codec)
    }
}

fn is_resolution(word: &str) -> bool {
    word.strip_suffix('p').is_some_and(|lines| {
        (3..=4).contains(&lines.len()) && lines.bytes().all(|b| b.is_ascii_digit())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_says_which_version_it_is() {
        use Audio::*;
        use Codec::*;
        use Medium::*;
        for (title, medium, audio, codec) in [
            ("[Oak] Harbor - S01E02 [1080p]", Web, Original, None),
            (
                "[Oak] Harbor (Season 1) [BDRip] [1080p Dual Audio HEVC DDP] (Batch)",
                Bluray,
                Dual,
                Some(Hevc),
            ),
            (
                "[Oak] Harbor S01E17 [1080p] [Dual Audio HEVC WEBRip DDP]",
                Web,
                Dual,
                Some(Hevc),
            ),
            (
                "[Oak] Harbor [Dual Audio 10bit BD1080p][HEVC-x265]",
                Bluray,
                Dual,
                Some(Hevc),
            ),
            (
                "Harbor.S01.1080p.Blu-ray.Multi-Audio.AV1-Oak",
                Bluray,
                Dual,
                Some(Av1),
            ),
            (
                "Harbor - S01E24 - DUAL 1080p WEB H.264 -Oak.mkv",
                Web,
                Dual,
                Some(Avc),
            ),
            ("[Oak] Harbor (DVD 480p) [Multi-Subs]", Dvd, Original, None),
            ("[Oak] Harbor - 03 (English Dub) [720p]", Web, Dub, None),
        ] {
            let expected = Edition {
                medium: Some(medium),
                audio: Some(audio),
                codec,
            };
            assert_eq!(Edition::of(title), expected, "{title}");
        }
        assert_eq!(Edition::stated("S01E17-Harbor.mkv"), Edition::default());
    }

    #[test]
    fn only_what_both_sides_know_can_differ() {
        let disc = Edition::of("[Oak] Harbor [BD 1080p HEVC]");
        let web = Edition::of("[Oak] Harbor [1080p]");
        assert!(disc.conflicts(&web));
        assert!(!disc.conflicts(&Edition::stated("Harbor - 01.mkv")));
        assert!(!disc.conflicts(&Edition::default()));
    }
}
