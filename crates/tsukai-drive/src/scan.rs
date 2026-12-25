//! From a folder tree to series.

use std::collections::HashMap;

use tsukai_core::layout;
use tsukai_core::release::{Item, Kind, Release};
use tsukai_core::store::{LibraryFile, ScannedSeries};
use tsukai_core::{chapters, naming};

use crate::Entry;

/// Read the tree under `root`. Each folder directly in it is a series; files
/// lying beside them belong to none and are left out.
pub fn read_series(root: &str, kind: Kind, entries: &[Entry]) -> Vec<ScannedSeries> {
    let by_uid: HashMap<&str, &Entry> = entries.iter().map(|e| (e.uid.as_str(), e)).collect();
    let mut found: Vec<ScannedSeries> = Vec::new();
    let mut place: HashMap<&str, usize> = HashMap::new();
    for entry in entries {
        if entry.folder && entry.parent.as_deref() == Some(root) {
            place.insert(&entry.uid, found.len());
            found.push(ScannedSeries {
                folder_uid: entry.uid.clone(),
                title: entry.name.clone(),
                files: Vec::new(),
            });
        }
    }
    for entry in entries.iter().filter(|entry| !entry.folder) {
        let Some(parent_uid) = &entry.parent else {
            continue;
        };
        // Up to the series, noting the folders on the way.
        let mut above = Vec::new();
        let mut at = parent_uid.as_str();
        let series = loop {
            if let Some(index) = place.get(at) {
                break Some(*index);
            }
            // Deeper than any library, or a loop.
            let Some(folder) = by_uid.get(at).filter(|_| above.len() < 16) else {
                break None;
            };
            above.push(folder.name.as_str());
            match &folder.parent {
                Some(parent) => at = parent,
                None => break None,
            }
        };
        let Some(series) = series else { continue };
        above.reverse();
        found[series]
            .files
            .push(read_file(kind, parent_uid, &above, entry));
    }
    found
}

fn read_file(kind: Kind, parent_uid: &str, above: &[&str], entry: &Entry) -> LibraryFile {
    if kind == Kind::Other {
        let folder = above.join("/");
        let path = match folder.as_str() {
            "" => entry.name.clone(),
            folder => format!("{folder}/{}", entry.name),
        };
        return LibraryFile {
            uid: entry.uid.clone(),
            parent_uid: parent_uid.to_owned(),
            folder,
            name: entry.name.clone(),
            size: entry.size,
            item: Some(Item::File(path)),
            group: None,
            height: None,
            version: 1,
            leftover: false,
        };
    }
    let season = above.iter().rev().find_map(|name| layout::season_of(name));
    let leftover = layout::is_leftover(&entry.name);
    let aside = kind == Kind::Anime
        && (layout::is_half(&entry.name) || above.iter().any(|name| layout::is_extras(name)));
    let release = Release::parse(&entry.name, kind);
    LibraryFile {
        uid: entry.uid.clone(),
        parent_uid: parent_uid.to_owned(),
        folder: above.join("/"),
        name: entry.name.clone(),
        size: entry.size,
        item: (!leftover)
            .then(|| match aside {
                // `OVA/Harbor - 01.mkv` is not episode one.
                true => layout::extra(&entry.name),
                false => layout::reads_as(kind, season, &entry.name),
            })
            .flatten(),
        group: release.group,
        height: release.height,
        version: release.version,
        leftover,
    }
}

/// Whether a file is one this kind of library takes in at all.
pub(crate) fn belongs(kind: Kind, name: &str) -> bool {
    match kind {
        Kind::Anime => naming::is_video_file(name) || naming::is_subtitle_file(name),
        Kind::Manga => chapters::is_book_file(name),
        Kind::Other => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(uid: &str, parent: &str, name: &str, folder: bool) -> Entry {
        Entry {
            uid: uid.into(),
            parent: Some(parent.into()),
            name: name.into(),
            folder,
            size: 10,
        }
    }

    #[test]
    fn a_tree_becomes_series_with_their_episodes() {
        let entries = [
            entry("root", "top", "anime", true),
            entry("a", "root", "Harbor", true),
            entry("a3", "a", "Season 03", true),
            entry("f1", "a3", "[Oak] Harbor - S03E12 [1080p].mkv", false),
            entry("f2", "a", ".[Oak] Harbor - S03E13.mkv.51EoBz", false),
            entry("b", "root", "Empty", true),
            entry("f3", "root", "loose.mkv", false),
        ];
        let found = read_series("root", Kind::Anime, &entries);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].title, "Harbor");
        let [episode, leftover] = found[0].files.as_slice() else {
            panic!("{:?}", found[0].files);
        };
        assert_eq!(
            episode.item,
            Some(Item::Episode {
                season: 3,
                number: 12
            })
        );
        assert_eq!(
            (episode.folder.as_str(), episode.height),
            ("Season 03", Some(1080))
        );
        assert_eq!(episode.group.as_deref(), Some("Oak"));
        assert!(leftover.leftover && leftover.item.is_none());
        assert!(found[1].files.is_empty());
    }

    #[test]
    fn a_half_episode_is_an_extra() {
        let entries = [
            entry("a", "root", "Harbor", true),
            entry("f1", "a", "[Oak] Harbor - 07.5 [1080p].mkv", false),
        ];
        let found = read_series("root", Kind::Anime, &entries);
        let extra = Item::Extra("[Oak] Harbor - 07.5 [1080p]".into());
        assert_eq!(found[0].files[0].item, Some(extra));
    }
}
