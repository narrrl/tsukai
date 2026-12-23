//! Where the files of a torrent go in a library for anything else: into a
//! folder named after the torrent, in the order they have there.

use std::collections::BTreeSet;

use crate::layout::clean_name;
use crate::plan::TorrentFile;
use crate::release::Item;

/// Whether a file only fills up the space between two others.
fn is_padding(path: &str) -> bool {
    path.starts_with(".pad/") || path.contains("_____padding_file")
}

/// The place of each file worth having, by its index in the torrent.
///
/// `taken` tells whether another torrent has a name already; this one then
/// goes beside it with the start of its hash. An empty file is left out: Drive
/// takes none.
pub fn read(
    name: &str,
    info_hash: &str,
    files: &[TorrentFile],
    taken: impl Fn(&str) -> bool,
) -> Vec<(usize, Item)> {
    let mark = &info_hash[..info_hash.len().min(8)];
    let marked = |name: &str| match name.rsplit_once('.') {
        Some((stem, ext)) if files.len() == 1 => format!("{stem} [{mark}].{ext}"),
        _ => format!("{name} [{mark}]"),
    };
    let free = |name: String| match taken(&name) {
        true => clean_name(&marked(&name)).unwrap_or(name),
        false => name,
    };
    if let [only] = files
        && !only.path.contains('/')
    {
        let name = clean_name(&only.path).unwrap_or_else(|| mark.to_owned());
        let keep = only.size > 0;
        return Vec::from_iter(keep.then(|| (only.index, Item::File(free(name)))));
    }
    // A name with a slash in it is no path.
    let top = clean_name(&name.replace(['/', '\\'], "-")).unwrap_or_else(|| mark.to_owned());
    let top = free(top);
    let mut used = BTreeSet::new();
    files
        .iter()
        .filter(|file| file.size > 0 && !is_padding(&file.path))
        .map(|file| {
            let parts: Vec<String> = file.path.split('/').filter_map(clean_name).collect();
            let (last, folders) = match parts.split_last() {
                Some((last, folders)) => (last.clone(), folders.to_vec()),
                None => (file.index.to_string(), Vec::new()),
            };
            let place = |last: &str| {
                let folders = folders.iter().map(String::as_str);
                let all: Vec<&str> = std::iter::once(top.as_str())
                    .chain(folders)
                    .chain([last])
                    .collect();
                all.join("/")
            };
            let mut path = place(&last);
            // Cleaning may have made two names one.
            if !used.insert(path.clone()) {
                let other = format!("{} {last}", file.index);
                path = place(&clean_name(&other).unwrap_or(other));
                used.insert(path.clone());
            }
            (file.index, Item::File(path))
        })
        .collect()
}

/// The topmost name of a file's place: its torrent's folder, or itself.
pub fn top(item: &Item) -> Option<&str> {
    match item {
        Item::File(path) => path.split('/').next(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(paths: &[(&str, u64)]) -> Vec<TorrentFile> {
        paths
            .iter()
            .enumerate()
            .map(|(index, (path, size))| TorrentFile {
                index,
                path: (*path).into(),
                size: *size,
            })
            .collect()
    }

    fn places(name: &str, paths: &[(&str, u64)], taken: &[&str]) -> Vec<(usize, String)> {
        read(name, "0123456789abcdef", &files(paths), |name| {
            taken.contains(&name)
        })
        .into_iter()
        .map(|(index, item)| {
            assert_eq!(item.to_string().parse::<Item>().unwrap(), item);
            (index, item.to_string())
        })
        .collect()
    }

    #[test]
    fn a_torrent_keeps_its_folders_and_loses_its_filling() {
        let found = places(
            "Harbor Tools",
            &[
                ("read me.txt", 5),
                ("disc 1/a.bin", 5),
                (".pad/123", 5),
                ("_____padding_file_0_", 5),
                ("empty.nfo", 0),
            ],
            &[],
        );
        assert_eq!(
            found,
            [
                (0, "/Harbor Tools/read me.txt".to_owned()),
                (1, "/Harbor Tools/disc 1/a.bin".to_owned()),
            ]
        );
    }

    #[test]
    fn one_file_needs_no_folder() {
        assert_eq!(places("x", &[("a.iso", 5)], &[]), [(0, "/a.iso".into())]);
        assert_eq!(
            places("x", &[("a.iso", 5)], &["a.iso"]),
            [(0, "/a [01234567].iso".into())]
        );
        assert_eq!(places("x", &[("a.iso", 0)], &[]), []);
    }

    #[test]
    fn a_name_in_use_is_told_apart() {
        let found = places("Harbor", &[("a", 5), ("b", 5)], &["Harbor"]);
        assert_eq!(found[0].1, "/Harbor [01234567]/a");
    }

    #[test]
    fn no_name_leads_out_or_covers_another() {
        let found = places(
            "../../etc",
            &[("../../passwd", 5), ("..", 5), ("a\u{7}b", 5), ("ab", 5)],
            &[],
        );
        let paths: Vec<&str> = found.iter().map(|(_, path)| path.as_str()).collect();
        assert_eq!(paths[0], "/-..-etc/passwd");
        assert_eq!(paths[1], "/-..-etc/1");
        assert_eq!(paths[2..], ["/-..-etc/ab", "/-..-etc/3 ab"]);
    }
}
