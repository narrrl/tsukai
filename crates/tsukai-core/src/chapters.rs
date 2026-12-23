//! Volume and chapter numbers in manga file names.
//!
//! The number rules are Proton Read's (`read-core`), so that a chapter filed by
//! Tsukai is the same chapter in the reader. Keep the two in step.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::io::{Read, Seek};
use std::sync::LazyLock;

use regex::Regex;

static CHAPTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[^\pL\d])(?:chapter|ch|c)[ ._#-]*(\d{1,8}(?:\.\d{1,6})?[a-z]?)(?:$|[^\pL\d])",
    )
    .unwrap()
});
static VOLUME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^\pL\d])(?:volume|vol|v)[ ._#-]*(\d{1,6})(?:$|[^\pL\d])").unwrap()
});
static BARE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|[\s_#])(\d{1,8}(?:\.\d{1,6})?[a-z]?)$").unwrap());
static RANGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*[-–—]\s*(?:c(?:h(?:apter)?)?\s*)?\d").unwrap());

fn normalized(number: &str) -> String {
    let trimmed = number.trim_start_matches('0');
    if trimmed.is_empty() || !trimmed.starts_with(|c: char| c.is_ascii_digit()) {
        format!("0{trimmed}")
    } else {
        trimmed.to_owned()
    }
}

/// Order chapter numbers as a reader would: 9, 10, 10.5, 11.
pub fn natural(a: &str, b: &str) -> Ordering {
    let split = |s: &str| {
        let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
        let whole = s[..end].trim_start_matches('0').to_owned();
        (whole.len(), whole, s[end..].to_owned())
    };
    split(a).cmp(&split(b))
}

fn token(re: &Regex, name: &str) -> Option<String> {
    let found = re.captures(name)?.get(1)?;
    if RANGE.is_match(&name[found.end()..]) {
        return None;
    }
    Some(normalized(found.as_str()).to_ascii_lowercase())
}

/// The name before its extension and its bracketed release notes.
fn stem(file: &str) -> &str {
    let stem = match file.rsplit_once('.') {
        Some((stem, ext)) if is_book_extension(ext) => stem,
        _ => file,
    };
    stem.split(['(', '[']).next().unwrap_or_default().trim()
}

fn bare(file: &str) -> Option<(&str, String)> {
    let stem = stem(file);
    let found = BARE.captures(stem)?.get(1)?;
    if matches!(found.as_str().parse::<u32>(), Ok(1900..=2099)) {
        return None;
    }
    Some((
        stem[..found.start()].trim(),
        normalized(found.as_str()).to_ascii_lowercase(),
    ))
}

pub fn volume_number(name: &str) -> Option<u32> {
    token(&VOLUME, name)?.parse().ok()
}

pub fn chapter_number(name: &str) -> Option<String> {
    token(&CHAPTER, name).or_else(|| bare(name).map(|(_, number)| number))
}

/// The series a file belongs to: its name up to the volume or chapter number.
pub fn series_name(file: &str) -> String {
    let mut file = file.trim();
    while let Some((_, rest)) = file.strip_prefix('[').and_then(|s| s.split_once(']')) {
        file = rest.trim_start();
    }
    let stem = stem(file);
    let end = [&*VOLUME, &*CHAPTER]
        .iter()
        .filter_map(|re| Some(re.find(stem)?.start()))
        .chain(bare(file).map(|(prefix, _)| prefix.len()))
        .min()
        .unwrap_or(stem.len());
    let name = stem[..end]
        .replace('_', " ")
        .trim_matches(|c: char| c.is_whitespace() || "-–—.,#".contains(c))
        .to_owned();
    if name.is_empty() {
        stem.to_owned()
    } else {
        name
    }
}

fn is_book_extension(ext: &str) -> bool {
    ["cbz", "zip", "pdf"]
        .iter()
        .any(|known| ext.eq_ignore_ascii_case(known))
}

/// A file Proton Read can open, going by its name.
pub fn is_book_file(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| is_book_extension(ext))
}

/// What is inside a comic archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Book {
    /// Pages in a format the reader shows.
    pub pages: usize,
    /// Images in a format it does not, such as JPEG XL and AVIF.
    pub unreadable: usize,
    /// Chapters its page names mention. This is how a volume says which
    /// chapters it covers; many do not say.
    pub chapters: BTreeSet<String>,
}

/// Read an archive's directory, without unpacking anything.
pub fn inspect(reader: impl Read + Seek) -> Result<Book, zip::result::ZipError> {
    let archive = zip::ZipArchive::new(reader)?;
    let mut book = Book {
        pages: 0,
        unreadable: 0,
        chapters: BTreeSet::new(),
    };
    for name in archive.file_names() {
        let name = name?;
        if name.contains("__MACOSX") || name.split('/').any(|part| part.starts_with('.')) {
            continue;
        }
        let Some((stem, ext)) = name.rsplit_once('.') else {
            continue;
        };
        match ext.to_ascii_lowercase().as_str() {
            "png" | "jpg" | "jpeg" | "webp" => {
                book.pages += 1;
                book.chapters.extend(token(&CHAPTER, stem));
            }
            "jxl" | "avif" | "heic" | "heif" => book.unreadable += 1,
            _ => {}
        }
    }
    Ok(book)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    #[test]
    fn a_release_name_gives_its_chapter_volume_and_series() {
        let table = [
            (
                "Lighthouse Man 187 (2024) (Digital) (Maple).cbz",
                Some("187"),
                None,
                "Lighthouse Man",
            ),
            (
                "Glass Harbor 012.5 (2026) (Digital) (Oak).cbz",
                Some("12.5"),
                None,
                "Glass Harbor",
            ),
            (
                "The Patient Tamer v08 (2026) (Digital) (Oak).cbz",
                None,
                Some(8),
                "The Patient Tamer",
            ),
            (
                "[Group] Glass Harbor - c003.cbz",
                Some("3"),
                None,
                "Glass Harbor",
            ),
            (
                "100 Things to Do 001 (2026) (Digital) (Oak).cbz",
                Some("1"),
                None,
                "100 Things to Do",
            ),
            ("Glass Harbor (2026).cbz", None, None, "Glass Harbor"),
        ];
        for (name, chapter, volume, series) in table {
            assert_eq!(chapter_number(name).as_deref(), chapter, "{name}");
            assert_eq!(volume_number(name), volume, "{name}");
            assert_eq!(series_name(name), series, "{name}");
        }
    }

    #[test]
    fn chapters_sort_by_number() {
        let mut chapters = ["10", "9", "10.5", "100", "2"];
        chapters.sort_by(|a, b| natural(a, b));
        assert_eq!(chapters, ["2", "9", "10", "10.5", "100"]);
    }

    fn archive(names: &[&str]) -> Cursor<Vec<u8>> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for name in names {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"x").unwrap();
        }
        writer.finish().unwrap()
    }

    #[test]
    fn an_archive_says_what_it_covers_and_what_the_reader_cannot_show() {
        let book = inspect(archive(&[
            "Glass Harbor - c001 (v01) - p000.jpg",
            "Glass Harbor - c002 (v01) - p030.png",
            "__MACOSX/._p000.jpg",
            "ComicInfo.xml",
        ]))
        .unwrap();
        assert_eq!((book.pages, book.unreadable), (2, 0));
        assert_eq!(book.chapters.into_iter().collect::<Vec<_>>(), ["1", "2"]);

        let modern = inspect(archive(&["p1.jxl", "p2.avif"])).unwrap();
        assert_eq!((modern.pages, modern.unreadable), (0, 2));
        assert!(inspect(Cursor::new(b"not a zip".to_vec())).is_err());
    }
}
