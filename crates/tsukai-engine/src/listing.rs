//! A site's own list of torrents, for what its feed does not reach back to.
//!
//! Such pages are tables with one torrent to a row. Nothing else is assumed:
//! a row with a torrent in it is an entry, and what else it says is found by
//! how it looks.

use std::sync::LazyLock;

use anyhow::{Context, Result};
use regex::Regex;
use url::Url;

use crate::FeedEntry;
use crate::feed::parse_size;

static ROW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<tr[\s>](.*?)</tr\s*>").unwrap());
static LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<a\s[^>]*?href\s*=\s*["']([^"']+)["'][^>]*>(.*?)</a\s*>"#).unwrap()
});
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<[^>]*>").unwrap());
static CELL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<td([^>]*)>(.*?)</td\s*>").unwrap());
static HASH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)xt=urn:btih:([0-9a-f]{40})(?:&|$)").unwrap());
static SIZE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\d+(?:\.\d+)?\s*(?:bytes|b|[kmgt]i?b)$").unwrap());
static STAMP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)data-timestamp\s*=\s*["']?(\d{9,11})\b"#).unwrap());
static DAY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d{4}-\d\d-\d\d)(?:[ T](\d\d:\d\d)(?::\d\d)?.*)?$").unwrap());

/// Read a page. Rows without a torrent are left out, and a page without any
/// is empty.
pub fn parse(page: &str, address: &str) -> Result<Vec<FeedEntry>> {
    let base = Url::parse(address).context("this is not a valid address")?;
    Ok(ROW
        .captures_iter(page)
        .filter_map(|row| entry(row.get(1)?.as_str(), &base))
        .collect())
}

fn text(html: &str) -> String {
    let bare = TAG.replace_all(html, " ");
    let read = quick_xml::escape::unescape(&bare).map_or(bare.to_string(), |text| text.into());
    read.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn entry(row: &str, base: &Url) -> Option<FeedEntry> {
    let (mut magnet, mut file) = (None, None);
    let mut named: Option<(String, String)> = None;
    for link in LINK.captures_iter(row) {
        let address = link[1].replace("&amp;", "&");
        if address.starts_with("magnet:") {
            magnet.get_or_insert(address);
            continue;
        }
        let Ok(address) = base.join(&address) else {
            continue;
        };
        if address.path().ends_with(".torrent") {
            file.get_or_insert(address.to_string());
            continue;
        }
        // The name is the longest text that leads to a page of its own. A
        // category or a number of comments is shorter.
        let name = text(&link[2]);
        let longest = named.as_ref().map_or(0, |(name, _)| name.chars().count());
        if address.fragment().is_none() && name.chars().count() > longest {
            named = Some((name, address.to_string()));
        }
    }
    let (title, page) = named?;
    let info_hash = magnet
        .as_deref()
        .and_then(|magnet| Some(HASH.captures(magnet)?[1].to_lowercase()));

    let (mut size, mut published, mut seeders) = (None, None, None);
    for cell in CELL.captures_iter(row) {
        let value = text(&cell[2]);
        if size.is_none() && SIZE.is_match(&value) {
            size = parse_size(&value);
        } else if published.is_none()
            && let Some(at) = date(&cell[1], &value)
        {
            published = Some(at);
        } else if (size.is_some() || published.is_some()) && seeders.is_none() {
            // Seeders are the first number behind size and date everywhere.
            seeders = value.parse().ok();
        }
    }
    Some(FeedEntry {
        title,
        source: file.or(magnet)?,
        id: page.clone(),
        page: Some(page),
        published,
        size,
        seeders,
        info_hash,
        ..FeedEntry::default()
    })
}

fn date(attributes: &str, value: &str) -> Option<i64> {
    if let Some(stamp) = STAMP.captures(attributes) {
        return stamp[1].parse().ok();
    }
    let found = DAY.captures(value)?;
    let time = found.get(2).map_or("00:00", |time| time.as_str());
    chrono::NaiveDateTime::parse_from_str(&format!("{} {time}", &found[1]), "%Y-%m-%d %H:%M")
        .ok()
        .map(|at| at.and_utc().timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r##"<table><thead><tr><th><a href="/?s=size">Size, and a long heading</a></th></tr></thead>
      <tbody>
      <tr class="default">
        <td><a href="/?c=6_1" title="Software"><img src="/6_1.png" alt="Software"></a></td>
        <td colspan="2"><a href="/view/7#comments" class="comments" title="12 comments"><i></i>12</a>
          <a href="/view/7" title="x">Harbor &amp; Tools v1.2 [Linux]</a></td>
        <td><a href="/download/7.torrent"><i></i></a>
          <a href="magnet:?xt=urn:btih:FBABBEF732DF283BBA85B9425FC89AC456830A9E&amp;dn=Harbor"><i></i></a></td>
        <td>2.2 GiB</td><td data-timestamp="1797795875">2026-12-20 19:44</td>
        <td>933</td><td>4</td><td>1200</td>
      </tr>
      <tr><td><a href="/view/6">Harbor Tools v1.1</a></td>
        <td><a href="magnet:?xt=urn:btih:abc">get</a></td><td>2026-12-19 08:30</td><td>5</td></tr>
      <tr><td><a href="/view/5">A row without a torrent</a></td></tr>
      </tbody></table>"##;

    #[test]
    fn each_row_with_a_torrent_is_an_entry() {
        let entries = parse(PAGE, "https://example.org/?q=harbor&p=2").unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[0],
            FeedEntry {
                title: "Harbor & Tools v1.2 [Linux]".into(),
                source: "https://example.org/download/7.torrent".into(),
                id: "https://example.org/view/7".into(),
                page: Some("https://example.org/view/7".into()),
                published: Some(1_797_795_875),
                size: Some(2_362_232_012),
                seeders: Some(933),
                info_hash: Some("fbabbef732df283bba85b9425fc89ac456830a9e".into()),
                ..FeedEntry::default()
            }
        );
        let plain = &entries[1];
        assert_eq!(plain.source, "magnet:?xt=urn:btih:abc");
        assert_eq!(plain.published, Some(1_797_669_000));
        assert_eq!((plain.size, plain.seeders), (None, Some(5)));
        assert_eq!(plain.info_hash, None);
    }

    #[test]
    fn a_page_without_any_is_empty() {
        let none = "<html><h3>No results found</h3></html>";
        assert!(parse(none, "https://example.org/").unwrap().is_empty());
    }
}
