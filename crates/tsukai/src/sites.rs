//! From an address a person pastes to a site an errand can look at.

use anyhow::{Context, Result, bail};
use serde::Serialize;
use tsukai_core::errand::{Errand, Place};
use tsukai_engine::FeedEntry;
use url::form_urlencoded::byte_serialize;

use crate::app::App;
use crate::discover::{self, read_page};
use crate::watch::key;

/// What an API gives at once, and what is asked of it.
const LIMIT: u32 = 100;
/// Names sites have for the words of a search.
const WORDS: &[&str] = &["q", "query", "search", "term", "keyword", "keywords"];

/// What was found at an address.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Site {
    pub place: Place,
    /// Words and uploader the address already named.
    pub words: String,
    pub uploader: Option<String>,
    /// The latest titles there, so a person sees it is the right place.
    pub titles: Vec<String>,
}

fn encode(text: &str) -> String {
    byte_serialize(text.as_bytes()).collect()
}

fn fill(template: &str, errand: &Errand) -> String {
    let uploader = errand.uploader.as_deref().map(str::trim);
    let template = match uploader.filter(|user| !user.is_empty()) {
        Some(user) => template.replace("{user}", &encode(user)),
        // Without one it is not asked about: an empty name may be nobody.
        None => template.replace("&u={user}", ""),
    };
    let words: Vec<&str> = errand.words.split_whitespace().collect();
    template.replace("{query}", &encode(&words.join(" ")))
}

/// Where the latest entries for an errand are.
pub fn feed_of(place: &Place, errand: &Errand) -> String {
    fill(&place.feed, errand)
}

/// The next page of a look back, after `pages` with `entries` on them.
/// `None` when the site shows only its feed.
pub fn page_of(place: &Place, errand: &Errand, pages: u32, entries: u32) -> Option<String> {
    let template = fill(place.pages.as_ref()?, errand);
    Some(
        template
            .replace("{page}", &(pages + 1).to_string())
            .replace("{offset}", &entries.to_string()),
    )
}

/// What an address says, taken apart.
struct Pasted {
    url: url::Url,
    given: Vec<(String, String)>,
}

impl Pasted {
    fn read(address: &str) -> Result<Self> {
        let address = address.trim();
        let address = match address.contains("://") {
            true => address.to_owned(),
            false => format!("https://{address}"),
        };
        let url = url::Url::parse(&address).context("this is not an address")?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            bail!("this is not the address of a site");
        }
        let given = url.query_pairs().into_owned().collect();
        Ok(Self { url, given })
    }

    fn value(&self, name: &str) -> Option<&str> {
        let mut given = self.given.iter();
        let found = given.find(|(key, value)| key == name && !value.is_empty())?;
        Some(&found.1)
    }

    fn origin(&self) -> String {
        self.url.origin().ascii_serialization()
    }

    fn path(&self) -> &str {
        self.url.path().trim_end_matches('/')
    }

    fn words(&self) -> String {
        let words = WORDS.iter().find_map(|name| self.value(name));
        words
            .filter(|words| *words != "{query}")
            .unwrap_or_default()
            .to_owned()
    }

    fn uploader(&self) -> Option<String> {
        let user = self.value("u").map(str::to_owned).or_else(|| {
            let user = self.path().strip_prefix("/user/")?.split('/').next()?;
            url::form_urlencoded::parse(format!("u={}", user.replace('+', "%2B")).as_bytes())
                .next()
                .map(|(_, user)| user.into_owned())
        });
        user.filter(|user| !user.is_empty() && user != "{user}")
    }

    /// The address again with other values: `None` takes one out.
    fn with(&self, change: impl Fn(&str, &str) -> Option<String>, more: &str) -> String {
        let mut pairs: Vec<String> = self
            .given
            .iter()
            .filter_map(|(key, value)| Some(format!("{}={}", encode(key), change(key, value)?)))
            .collect();
        if !more.is_empty() {
            pairs.push(more.to_owned());
        }
        let question = if pairs.is_empty() { "" } else { "?" };
        format!(
            "{}{}{question}{}",
            self.origin(),
            self.url.path(),
            pairs.join("&")
        )
    }

    /// Its own address, with the words to search for left open.
    fn own(&self, page: &str) -> String {
        let change = |key: &str, value: &str| match key {
            _ if WORDS.contains(&key) => Some("{query}".to_owned()),
            "p" | "page" if value.parse::<u32>().is_ok() => None,
            _ => Some(encode(value)),
        };
        self.with(change, page)
    }
}

/// Whether an address is the feed of the usual program. Other sites answer it
/// with their front page, which is something else.
fn is_usual(feed: &str) -> bool {
    feed.contains("/?page=rss&")
}

/// The likeliest ways to read a site, the best first: its feed, and where its
/// earlier entries could be. Most sites run one of a few programs.
fn guesses(pasted: &Pasted) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    let origin = pasted.origin();
    if pasted.path().ends_with("/api") || pasted.value("apikey").is_some() {
        let mut feed = format!("{origin}{}?t=search", pasted.path());
        for name in ["cat", "apikey"] {
            if let Some(value) = pasted.value(name) {
                feed.push_str(&format!("&{name}={}", encode(value)));
            }
        }
        feed.push_str("&q={query}");
        let pages = format!("{feed}&limit={LIMIT}&offset={{offset}}");
        out.push((feed, vec![pages]));
    }
    // A feed of its own, unless it is one of the usual program's.
    let plain = pasted.path().is_empty() || pasted.path().starts_with("/user/");
    if !plain {
        let feed = pasted.own("");
        let pages = ["page={page}", "p={page}"].map(|page| pasted.own(page));
        out.push((feed, pages.into()));
    }
    let category = encode(pasted.value("c").unwrap_or("0_0"));
    let filter = encode(pasted.value("f").unwrap_or("0"));
    let search = format!("c={category}&f={filter}&u={{user}}&q={{query}}");
    out.push((
        format!("{origin}/?page=rss&{search}"),
        vec![format!("{origin}/?{search}&p={{page}}")],
    ));
    if plain {
        let feed = pasted.own("");
        let pages = ["page={page}", "p={page}"].map(|page| pasted.own(page));
        out.push((feed, pages.into()));
        out.push((format!("{origin}/rss?q={{query}}"), Vec::new()));
    }
    out
}

fn ids(entries: &[FeedEntry]) -> Vec<&str> {
    entries.iter().map(key).collect()
}

/// The first of some addresses that has a second page unlike its first.
async fn paged(app: &App, guesses: &[String], feed: &str) -> Option<String> {
    // The whole site, since what was searched for may fit on one page.
    let all = Errand::default();
    for template in guesses {
        let place = Place {
            feed: feed.to_owned(),
            pages: Some(template.clone()),
        };
        let at = |pages, entries| page_of(&place, &all, pages, entries).unwrap_or_default();
        let Ok(first) = read_page(app, &at(0, 0), false).await else {
            continue;
        };
        if first.is_empty() {
            continue;
        }
        let second = read_page(app, &at(1, first.len() as u32), true).await;
        if let Ok(second) = second
            && !second.is_empty()
            && ids(&first) != ids(&second)
        {
            return Some(template.clone());
        }
    }
    None
}

/// Turn a pasted address into a site by trying how it could be read.
pub async fn find(app: &App, address: &str) -> Result<Site> {
    let pasted = Pasted::read(address)?;
    let mut failure = None;
    for (feed, pages) in guesses(&pasted) {
        let all = Errand::default();
        let place = Place { feed, pages: None };
        let address = feed_of(&place, &all);
        let read = match is_usual(&address) {
            true => discover::read(app, &address).await,
            false => read_page(app, &address, false).await,
        };
        let entries = match read {
            Ok(entries) if !entries.is_empty() => entries,
            Ok(_) => continue,
            Err(e) => {
                failure.get_or_insert(e);
                continue;
            }
        };
        return Ok(Site {
            titles: entries.iter().take(3).map(|e| e.title.clone()).collect(),
            words: pasted.words(),
            uploader: pasted.uploader(),
            place: Place {
                pages: paged(app, &pages, &place.feed).await,
                ..place
            },
        });
    }
    let hint = "no feed and no list of torrents was found there. If the site has a feed, paste \
                its address";
    match failure {
        Some(e) => Err(e.context(hint)),
        None => bail!(hint),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(address: &str) -> (String, Vec<String>) {
        guesses(&Pasted::read(address).unwrap()).remove(0)
    }

    #[test]
    fn the_front_page_of_a_site_is_enough() {
        let (feed, pages) = first("example.org");
        assert_eq!(
            feed,
            "https://example.org/?page=rss&c=0_0&f=0&u={user}&q={query}"
        );
        assert_eq!(
            pages,
            ["https://example.org/?c=0_0&f=0&u={user}&q={query}&p={page}"]
        );
        let place = Place {
            feed,
            pages: Some(pages[0].clone()),
        };
        let mut errand = Errand {
            words: " harbor  tools&more ".into(),
            ..Errand::default()
        };
        assert_eq!(
            feed_of(&place, &errand),
            "https://example.org/?page=rss&c=0_0&f=0&q=harbor+tools%26more"
        );
        errand.uploader = Some("Rowan Oak".into());
        assert_eq!(
            page_of(&place, &errand, 2, 150).unwrap(),
            "https://example.org/?c=0_0&f=0&u=Rowan+Oak&q=harbor+tools%26more&p=3"
        );
    }

    #[test]
    fn what_an_address_says_already_is_kept() {
        for address in [
            "https://example.org/user/Rowan%20Oak?c=6_1&f=2&q=harbor+tools&p=4",
            "https://example.org/?c=6_1&f=2&q=harbor+tools&u=Rowan+Oak&p=4",
        ] {
            let pasted = Pasted::read(address).unwrap();
            assert_eq!(pasted.words(), "harbor tools");
            assert_eq!(pasted.uploader().as_deref(), Some("Rowan Oak"));
            let (feed, _) = first(address);
            assert_eq!(
                feed,
                "https://example.org/?page=rss&c=6_1&f=2&u={user}&q={query}"
            );
        }
    }

    #[test]
    fn other_programs_are_read_their_own_way() {
        let (feed, pages) = first("http://example.org:9117/api?apikey=k&t=search&q=x");
        assert_eq!(
            feed,
            "http://example.org:9117/api?t=search&apikey=k&q={query}"
        );
        assert!(pages[0].ends_with("&limit=100&offset={offset}"));
        let (feed, pages) = first("https://example.org/feeds/new.xml?cat=3&page=2");
        assert_eq!(feed, "https://example.org/feeds/new.xml?cat=3");
        assert_eq!(
            pages[0],
            "https://example.org/feeds/new.xml?cat=3&page={page}"
        );
        assert!(Pasted::read("file:///etc/passwd").is_err());
        assert!(Pasted::read("").is_err());
    }
}
