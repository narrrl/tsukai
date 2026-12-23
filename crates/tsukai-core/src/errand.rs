//! An errand: what is fetched from a site for a folder of anything else.
//! The interface calls it a watch.

use std::collections::{BTreeMap, BTreeSet};

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use crate::seeding::SeedPolicy;

/// A site to look at. `{query}` stands for the words, `{user}` for who
/// uploaded it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    pub feed: String,
    /// Where earlier entries are, with `{page}` or `{offset}`. `None` for a
    /// site that shows no more than its feed.
    pub pages: Option<String>,
}

impl Place {
    /// Whether the site itself picks out one uploader.
    pub fn knows_uploaders(&self) -> bool {
        self.feed.contains("{user}")
    }
}

/// A stretch of time, in epoch seconds. An open end has no limit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Span {
    pub from: Option<i64>,
    pub until: Option<i64>,
}

impl Span {
    /// Whether a moment is in it. One nobody knows is only in all of time.
    pub fn holds(&self, at: Option<i64>) -> bool {
        match at {
            Some(at) => {
                self.from.is_none_or(|from| at >= from) && self.until.is_none_or(|until| at < until)
            }
            None => self.from.is_none() && self.until.is_none(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Errand {
    pub places: Vec<Place>,
    /// Every one of these is in the title.
    pub words: String,
    /// A regular expression that fits somewhere in the title.
    pub pattern: Option<String>,
    pub excluded: Vec<String>,
    pub uploader: Option<String>,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    /// Take what comes out from now on.
    pub new: bool,
    /// Look for what is out already.
    pub past: Option<Span>,
    pub seeding: Option<SeedPolicy>,
}

impl Default for Errand {
    fn default() -> Self {
        Self {
            places: Vec::new(),
            words: String::new(),
            pattern: None,
            excluded: Vec::new(),
            uploader: None,
            min_size: None,
            max_size: None,
            new: true,
            past: None,
            seeding: None,
        }
    }
}

/// What a site says about an entry.
#[derive(Debug, Clone, Copy, Default)]
pub struct Told<'a> {
    pub title: &'a str,
    pub size: Option<u64>,
    pub uploader: Option<&'a str>,
}

impl Errand {
    /// Make the rule ready for use. Fails when its pattern has a mistake.
    pub fn judge(&self) -> Result<Judge<'_>, regex::Error> {
        let pattern = self.pattern.as_deref().map(str::trim);
        Ok(Judge {
            errand: self,
            words: self.words.split_whitespace().map(lower).collect(),
            excluded: self
                .excluded
                .iter()
                .map(|word| lower(word.trim()))
                .filter(|word| !word.is_empty())
                .collect(),
            pattern: pattern
                .filter(|pattern| !pattern.is_empty())
                .map(|pattern| {
                    RegexBuilder::new(pattern)
                        .case_insensitive(true)
                        .size_limit(1 << 20)
                        .build()
                })
                .transpose()?,
        })
    }

    /// Whether anything narrows down what a site has.
    pub fn is_choosy(&self) -> bool {
        let given = |text: &Option<String>| text.as_ref().is_some_and(|text| !text.is_empty());
        !self.words.trim().is_empty() || given(&self.pattern) || given(&self.uploader)
    }

    pub fn fits_size(&self, size: u64) -> bool {
        self.min_size.is_none_or(|least| size >= least)
            && self.max_size.is_none_or(|most| size <= most)
    }
}

fn lower(text: &str) -> String {
    text.to_lowercase()
}

pub struct Judge<'a> {
    errand: &'a Errand,
    words: Vec<String>,
    excluded: Vec<String>,
    pattern: Option<Regex>,
}

impl Judge<'_> {
    /// Why an entry is not taken, or nothing when it is.
    pub fn refuses(&self, place: &Place, told: &Told<'_>) -> Option<&'static str> {
        let title = lower(told.title);
        if !self.words.iter().all(|word| title.contains(word)) {
            return Some("a word is missing");
        }
        if self.excluded.iter().any(|word| title.contains(word)) {
            return Some("an excluded word");
        }
        let pattern = self.pattern.as_ref();
        if pattern.is_some_and(|pattern| !pattern.is_match(told.title)) {
            return Some("the pattern does not fit");
        }
        if let Some(wanted) = &self.errand.uploader
            && !place.knows_uploaders()
        {
            match told.uploader {
                None => return Some("the site does not say who uploaded it"),
                Some(own) if lower(own) != lower(wanted) => return Some("another uploader"),
                Some(_) => {}
            }
        }
        if told.size.is_some_and(|size| !self.errand.fits_size(size)) {
            return Some("too small or too large");
        }
        None
    }
}

/// How far a look back has come at one site.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Trail {
    /// The feed of the place it is about.
    pub feed: String,
    pub span: Span,
    /// It makes up for a time Tsukai was off, so what it finds is taken like
    /// anything new.
    pub catching_up: bool,
    /// Pages read, and entries on them.
    pub pages: u32,
    pub entries: u32,
    /// The earliest entry seen.
    pub reached: Option<i64>,
    pub done: bool,
    /// The entries of the last page, and how often it came again.
    last: BTreeSet<String>,
    again: u8,
}

/// How often the same page comes before it is taken for the end. New uploads
/// push entries on, so once can be chance.
const AGAIN: u8 = 2;

impl Trail {
    pub fn new(feed: &str, span: Span, catching_up: bool) -> Self {
        Self {
            feed: feed.to_owned(),
            span,
            catching_up,
            ..Self::default()
        }
    }

    /// Note a page that was read: the ids on it and when each came out.
    /// `more` is whether the site has any others.
    pub fn read(&mut self, page: &[(String, Option<i64>)], more: bool) {
        let ids: BTreeSet<String> = page.iter().map(|(id, _)| id.clone()).collect();
        self.again = if ids == self.last { self.again + 1 } else { 0 };
        self.pages += 1;
        if self.again == 0 {
            self.entries += page.len() as u32;
        }
        let dates = || page.iter().filter_map(|(_, at)| *at);
        self.reached = self.reached.into_iter().chain(dates()).min();
        let latest = dates().max();
        let past = matches!((self.span.from, latest), (Some(from), Some(at)) if at < from);
        self.done = !more || ids.is_empty() || past || self.again >= AGAIN;
        self.last = if self.done { BTreeSet::new() } else { ids };
    }

    /// Whether the site ended before the time that was asked for.
    pub fn fell_short(&self) -> bool {
        self.done
            && matches!((self.span.from, self.reached), (Some(from), Some(at)) if at > from + 86_400)
    }
}

/// What an errand has done so far.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Progress {
    /// The latest entry seen, by feed.
    pub marks: BTreeMap<String, i64>,
    /// Feeds read since the rule was made. What had no date in the first
    /// reading was there before.
    pub known: BTreeSet<String>,
    pub trails: Vec<Trail>,
    /// Its owner knows what the look back found.
    pub told: bool,
}

impl Progress {
    /// Where an errand begins, or begins again once its rule has changed.
    pub fn begin(errand: &Errand, before: Option<&Progress>) -> Self {
        let places = errand.places.iter();
        let trails = errand.past.iter().flat_map(|span| {
            let places = places.clone();
            places.map(|place| Trail::new(&place.feed, *span, false))
        });
        let kept = |feed: &String| errand.places.iter().any(|place| place.feed == *feed);
        Self {
            marks: before.map_or(BTreeMap::new(), |before| {
                let marks = before.marks.iter().filter(|(feed, _)| kept(feed));
                marks.map(|(feed, at)| (feed.clone(), *at)).collect()
            }),
            known: BTreeSet::new(),
            trails: trails.collect(),
            told: false,
        }
    }

    pub fn is_looking_back(&self) -> bool {
        self.trails.iter().any(|trail| !trail.done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(title: &str) -> Told<'_> {
        Told {
            title,
            ..Told::default()
        }
    }

    #[test]
    fn everything_that_is_asked_for_has_to_fit() {
        let errand = Errand {
            words: "harbor  Tools".into(),
            pattern: Some(r"v\d+\.\d+$".into()),
            excluded: vec!["beta".into(), " ".into()],
            max_size: Some(100),
            ..Errand::default()
        };
        let judge = errand.judge().unwrap();
        let site = Place::default();
        let table = [
            ("Tools of the HARBOR v1.2", None),
            ("Harbor v1.2", Some("a word is missing")),
            ("Harbor Tools V1.2 ", Some("the pattern does not fit")),
            ("Harbor Tools Beta v1.2", Some("an excluded word")),
        ];
        for (title, why) in table {
            assert_eq!(judge.refuses(&site, &told(title)), why, "{title}");
        }
        let large = Told {
            size: Some(101),
            ..told("Harbor Tools v1.2")
        };
        assert_eq!(judge.refuses(&site, &large), Some("too small or too large"));
        let bad = Errand {
            pattern: Some("(".into()),
            ..Errand::default()
        };
        assert!(bad.judge().is_err());
    }

    #[test]
    fn an_uploader_is_known_by_the_site_or_by_its_entries() {
        let errand = Errand {
            uploader: Some("Rowan".into()),
            ..Errand::default()
        };
        let judge = errand.judge().unwrap();
        let picks = Place {
            feed: "https://example.org/?u={user}".into(),
            pages: None,
        };
        let plain = Place::default();
        let by = |uploader| Told {
            uploader,
            ..told("Harbor")
        };
        assert_eq!(judge.refuses(&picks, &by(None)), None);
        assert_eq!(judge.refuses(&plain, &by(Some("rowan"))), None);
        assert!(judge.refuses(&plain, &by(Some("Elm"))).is_some());
        assert!(judge.refuses(&plain, &by(None)).is_some());
    }

    fn page(entries: &[(&str, i64)]) -> Vec<(String, Option<i64>)> {
        let entries = entries.iter();
        entries.map(|(id, at)| ((*id).into(), Some(*at))).collect()
    }

    #[test]
    fn a_look_back_ends_where_it_was_asked_to() {
        let span = Span {
            from: Some(500_000),
            until: None,
        };
        let mut trail = Trail::new("f", span, false);
        trail.read(&page(&[("c", 700_000), ("b", 499_000)]), true);
        // One old entry may have been bumped; a page of them may not.
        assert!(!trail.done);
        trail.read(&page(&[("a", 400_000)]), true);
        assert!(trail.done && !trail.fell_short());
    }

    #[test]
    fn a_page_that_keeps_coming_is_the_last() {
        let span = Span {
            from: Some(1),
            until: None,
        };
        let mut trail = Trail::new("f", span, false);
        trail.read(&page(&[("b", 900_000)]), true);
        trail.read(&page(&[("a", 800_000)]), true);
        trail.read(&page(&[("a", 800_000)]), true);
        assert!(!trail.done, "new uploads may have pushed it on");
        trail.read(&page(&[("a", 800_000)]), true);
        assert!(trail.done && trail.fell_short());
        assert_eq!((trail.entries, trail.reached), (2, Some(800_000)));
    }

    #[test]
    fn a_day_nobody_knows_is_only_in_all_of_time() {
        assert!(Span::default().holds(None));
        let since = Span {
            from: Some(5),
            until: Some(9),
        };
        assert!(!since.holds(None));
        assert_eq!(
            [4, 5, 8, 9].map(|at| since.holds(Some(at))),
            [false, true, true, false]
        );
    }
}
