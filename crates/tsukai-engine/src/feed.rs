//! RSS, with the extra fields torrent sites put in it.

use anyhow::{Context, Result, bail};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::FeedEntry;

/// Read a feed. Entries without a title or a torrent are left out.
pub fn parse(xml: &str) -> Result<Vec<FeedEntry>> {
    let mut reader = Reader::from_str(xml);
    let mut entries = Vec::new();
    let mut entry: Option<Draft> = None;
    let mut field = String::new();
    let mut text = String::new();
    let mut is_feed = false;

    loop {
        match reader.read_event().context("the feed is not valid XML")? {
            Event::Start(tag) => {
                let name = local_name(&tag);
                is_feed |= matches!(name.as_str(), "rss" | "rdf");
                if name == "item" {
                    entry = Some(Draft::default());
                }
                if let Some(entry) = &mut entry {
                    entry.attributes(&name, &tag);
                }
                field = name;
                text.clear();
            }
            Event::Empty(tag) => {
                if let Some(entry) = &mut entry {
                    entry.attributes(&local_name(&tag), &tag);
                }
            }
            Event::Text(part) => text.push_str(&part),
            Event::CData(part) => text.push_str(&part),
            // `&amp;` and `&#39;` arrive as events of their own.
            Event::GeneralRef(part) => {
                if let Some(char) = part.resolve_char_ref()? {
                    text.push(char);
                } else {
                    let name: &str = &part;
                    match quick_xml::escape::resolve_predefined_entity(name) {
                        Some(known) => text.push_str(known),
                        None => {
                            text.push('&');
                            text.push_str(name);
                            text.push(';');
                        }
                    }
                }
            }
            Event::End(tag) => {
                let name = tag.local_name().as_ref().to_lowercase();
                if name == "item" {
                    entries.extend(entry.take().and_then(Draft::finish));
                } else if name == field
                    && let Some(entry) = &mut entry
                {
                    entry.set(&name, text.trim());
                }
                field.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !is_feed {
        bail!("this address does not answer with an RSS feed");
    }
    Ok(entries)
}

fn local_name(tag: &BytesStart<'_>) -> String {
    tag.local_name().as_ref().to_lowercase()
}

#[derive(Default)]
struct Draft {
    entry: FeedEntry,
    link: Option<String>,
    enclosure: Option<String>,
    magnet: Option<String>,
}

impl Draft {
    fn attributes(&mut self, name: &str, tag: &BytesStart<'_>) {
        let get = |key: &str| {
            tag.attributes()
                .flatten()
                .find(|attribute| attribute.key.local_name().as_ref() == key)
                .and_then(|attribute| {
                    quick_xml::escape::unescape(&attribute.value)
                        .ok()
                        .map(|value| value.into_owned())
                })
        };
        match name {
            "enclosure" => {
                self.enclosure = get("url");
                self.entry.size = self
                    .entry
                    .size
                    .or_else(|| get("length")?.parse().ok().filter(|size| *size > 0));
            }
            // Torznab: `<torznab:attr name="seeders" value="12"/>`.
            "attr" => {
                if let (Some(name), Some(value)) = (get("name"), get("value")) {
                    self.set(&name.to_lowercase(), &value);
                }
            }
            _ => {}
        }
    }

    fn set(&mut self, name: &str, value: &str) {
        if value.is_empty() {
            return;
        }
        let entry = &mut self.entry;
        match name {
            "title" => entry.title = value.to_owned(),
            "link" => self.link = Some(value.to_owned()),
            "guid" => {
                entry.id = value.to_owned();
                if value.starts_with("http") {
                    entry.page = Some(value.to_owned());
                }
            }
            "comments" if value.starts_with("http") => {
                entry.page.get_or_insert_with(|| value.to_owned());
            }
            "pubdate" => {
                entry.published = chrono::DateTime::parse_from_rfc2822(value)
                    .ok()
                    .map(|at| at.timestamp());
            }
            "seeders" => entry.seeders = value.parse().ok(),
            "infohash" | "info_hash" => entry.info_hash = Some(value.to_lowercase()),
            "magneturi" | "magneturl" => self.magnet = Some(value.to_owned()),
            // Plain RSS writes `name@host (Name)` or just a name there.
            "author" | "creator" | "poster" => entry.uploader = Some(value.to_owned()),
            "trusted" => entry.trusted = value.eq_ignore_ascii_case("yes"),
            "size" | "contentlength" => entry.size = parse_size(value).or(entry.size),
            _ => {}
        }
    }

    fn finish(self) -> Option<FeedEntry> {
        let mut entry = self.entry;
        entry.source = self.enclosure.or(self.magnet).or(self.link)?;
        if entry.id.is_empty() {
            entry.id = entry.source.clone();
        }
        (!entry.title.is_empty()).then_some(entry)
    }
}

/// `2.2 GiB`, `700 MB`, or plain bytes.
pub(crate) fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim();
    let end = text
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(text.len());
    let number: f64 = text[..end].parse().ok()?;
    let factor = match text[end..].trim().to_lowercase().as_str() {
        "" | "b" | "bytes" => 1.0,
        "kib" => 1024.0,
        "mib" => 1024.0 * 1024.0,
        "gib" => 1024.0 * 1024.0 * 1024.0,
        "tib" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        "kb" => 1e3,
        "mb" => 1e6,
        "gb" => 1e9,
        "tb" => 1e12,
        _ => return None,
    };
    Some((number * factor) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_feed_gives_its_extra_fields() {
        let xml = r#"<rss xmlns:x="https://example.org/xmlns" version="2.0"><channel>
            <title>Site - &#34;Harbor&#34;</title><link>https://example.org/</link>
            <item>
              <title>[Oak] Harbor &amp; Sea - S03E12 [1080p] | It&#39;s a Harbor - 60</title>
              <link>https://example.org/download/1.torrent</link>
              <guid isPermaLink="true">https://example.org/view/1</guid>
              <pubDate>Sun, 20 Dec 2026 19:44:35 -0000</pubDate>
              <x:seeders>933</x:seeders>
              <x:infoHash>FBABBEF732DF283BBA85B9425FC89AC456830A9E</x:infoHash>
              <dc:creator>Rowan</dc:creator><x:size>2.2 GiB</x:size><x:trusted>Yes</x:trusted>
              <description><![CDATA[<a href="x">link</a> title]]></description>
            </item>
            <item><title>No torrent</title></item>
          </channel></rss>"#;
        let entries = parse(xml).unwrap();
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(
            entry.title,
            "[Oak] Harbor & Sea - S03E12 [1080p] | It's a Harbor - 60"
        );
        assert_eq!(entry.source, "https://example.org/download/1.torrent");
        assert_eq!(entry.id, "https://example.org/view/1");
        assert_eq!(entry.published, Some(1_797_795_875));
        assert_eq!(entry.seeders, Some(933));
        assert_eq!(entry.uploader.as_deref(), Some("Rowan"));
        assert_eq!(entry.size, Some(2_362_232_012));
        assert_eq!(
            entry.info_hash.as_deref(),
            Some("fbabbef732df283bba85b9425fc89ac456830a9e")
        );
        assert!(entry.trusted);
    }

    #[test]
    fn a_torznab_feed_prefers_its_enclosure() {
        let xml = r#"<rss><channel><item><title>Harbor 012</title><guid>abc</guid>
            <link>https://example.org/page</link>
            <enclosure url="https://example.org/dl?a=1&amp;b=2" length="500" type="application/x-bittorrent"/>
            <torznab:attr name="seeders" value="7"/><torznab:attr name="infohash" value="AB"/>
            </item></channel></rss>"#;
        let entry = &parse(xml).unwrap()[0];
        assert_eq!(entry.source, "https://example.org/dl?a=1&b=2");
        assert_eq!((entry.size, entry.seeders), (Some(500), Some(7)));
        assert_eq!(entry.info_hash.as_deref(), Some("ab"));
    }

    #[test]
    fn a_page_that_is_no_feed_is_an_error() {
        assert!(parse("<html><body>Checking your browser</body></html>").is_err());
        assert!(parse("<rss><channel></channel></rss>").unwrap().is_empty());
    }
}
