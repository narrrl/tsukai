//! Putting one finished file in its place.
//!
//! Every step looks before it acts, so filing a file again after a crash finds
//! what the first try did and carries on from there.

use std::path::Path;

use anyhow::{Context, Result, bail};
use tsukai_core::layout::{self, Place, Shelf};
use tsukai_core::release::Kind;

use crate::scan::belongs;
use crate::{Drive, Entry};

pub struct Filing<'a> {
    pub kind: Kind,
    /// The library folder.
    pub root: &'a str,
    pub series_folder: Option<&'a str>,
    pub series_title: &'a str,
    pub place: &'a Place,
    pub from: &'a Path,
    /// The file of an earlier version, which gets this one as a revision.
    pub corrects: Option<&'a str>,
}

/// The folders a file goes to.
#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    pub series_folder: String,
    /// The folder below the series, such as `Season 03`, or nothing.
    pub folder: String,
    /// The id of the folder the file lies in.
    pub parent: String,
}

/// Another file has the name. Which one to keep is not ours to say.
#[derive(Debug, thiserror::Error)]
#[error("{0} is already in Drive with other content")]
pub struct Conflict(pub String);

/// Find the folders for a file, and make those that are missing.
pub async fn prepare(drive: &dyn Drive, filing: &Filing<'_>) -> Result<Spot> {
    let name = &filing.place.name;
    if !belongs(filing.kind, name) {
        bail!("{name} is not a file for this library");
    }
    let series_folder = series_folder(drive, filing).await?;
    let (parent, folder) = match &filing.place.shelf {
        Shelf::Series => (series_folder.clone(), String::new()),
        Shelf::Season(season) => season_folder(drive, &series_folder, *season).await?,
        Shelf::Extras => extras_folder(drive, &series_folder).await?,
        Shelf::Within(folders) => folders_within(drive, &series_folder, folders).await?,
    };
    Ok(Spot {
        series_folder,
        folder,
        parent,
    })
}

/// Bring the file to its folder, which can take hours.
pub async fn file(drive: &dyn Drive, filing: &Filing<'_>, spot: &Spot) -> Result<Entry> {
    let name = &filing.place.name;
    let size = std::fs::metadata(filing.from)
        .with_context(|| format!("{} is missing", filing.from.display()))?
        .len();
    let there = drive.children(&spot.parent).await?;
    let namesake = match there.into_iter().find(|entry| entry.name == *name) {
        // Its true size says whether it is this very file.
        Some(same) if !same.folder => drive.entry(&same.uid).await?,
        other => other,
    };
    let entry = match (namesake, filing.corrects) {
        (Some(same), _) if !same.folder && same.size == size => same.clone(),
        (Some(same), Some(old)) if same.uid == old => {
            drive.revise(old, filing.from).await?;
            Entry {
                size,
                ..same.clone()
            }
        }
        (Some(_), _) => return Err(Conflict(name.clone()).into()),
        (None, old) => {
            let old = match old {
                Some(uid) => drive.entry(uid).await?,
                None => None,
            };
            match old {
                Some(old) => {
                    drive.revise(&old.uid, filing.from).await?;
                    drive.rename(&old.uid, name).await?;
                    Entry {
                        name: name.clone(),
                        size,
                        ..old
                    }
                }
                // Nothing to correct any more: file it like any other.
                None => Entry {
                    uid: drive.upload(&spot.parent, name, filing.from).await?,
                    parent: Some(spot.parent.clone()),
                    name: name.clone(),
                    folder: false,
                    size,
                },
            }
        }
    };
    Ok(entry)
}

async fn series_folder(drive: &dyn Drive, filing: &Filing<'_>) -> Result<String> {
    if let Some(uid) = filing.series_folder
        && drive.entry(uid).await?.is_some_and(|entry| entry.folder)
    {
        return Ok(uid.to_owned());
    }
    // Made by an earlier try, or by hand in the meantime.
    let there = drive.children(filing.root).await?;
    if let Some(found) = there
        .iter()
        .find(|entry| entry.folder && entry.name == filing.series_title)
    {
        return Ok(found.uid.clone());
    }
    let name = layout::clean_name(filing.series_title).context("the series has no usable name")?;
    if let Some(found) = there
        .iter()
        .find(|entry| entry.folder && layout::same_series(&entry.name, &name))
    {
        return Ok(found.uid.clone());
    }
    drive.create_folder(filing.root, &name).await
}

/// The folder that stands for a season, whatever it is called, made if need be.
/// Returns its id and its name.
pub async fn season_folder(
    drive: &dyn Drive,
    series: &str,
    season: u32,
) -> Result<(String, String)> {
    let found = drive
        .children(series)
        .await?
        .into_iter()
        .find(|entry| entry.folder && layout::season_of(&entry.name) == Some(season));
    if let Some(found) = found {
        return Ok((found.uid, found.name));
    }
    let name = layout::season_folder(season);
    Ok((drive.create_folder(series, &name).await?, name))
}

/// The folder for what is not part of the run, made if need be.
async fn extras_folder(drive: &dyn Drive, series: &str) -> Result<(String, String)> {
    let there = drive.children(series).await?;
    let found = there
        .into_iter()
        .find(|entry| entry.folder && entry.name.eq_ignore_ascii_case(layout::EXTRAS));
    if let Some(found) = found {
        return Ok((found.uid, found.name));
    }
    let uid = drive.create_folder(series, layout::EXTRAS).await?;
    Ok((uid, layout::EXTRAS.to_owned()))
}

/// The folders of a path, one inside the other, made where they are missing.
async fn folders_within(drive: &dyn Drive, top: &str, path: &str) -> Result<(String, String)> {
    let mut at = top.to_owned();
    for name in path.split('/') {
        let there = drive.children(&at).await?;
        at = match there.iter().find(|entry| entry.name == name) {
            Some(found) if found.folder => found.uid.clone(),
            Some(_) => return Err(Conflict(name.to_owned()).into()),
            None => drive.create_folder(&at, name).await?,
        };
    }
    Ok((at, path.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeDrive;

    struct Case {
        drive: FakeDrive,
        dir: tempfile::TempDir,
    }

    impl Case {
        fn new() -> Self {
            Self {
                drive: FakeDrive::new(),
                dir: tempfile::tempdir().unwrap(),
            }
        }

        async fn file(
            &self,
            name: &str,
            body: &str,
            corrects: Option<&str>,
        ) -> Result<(Spot, Entry)> {
            let from = self.dir.path().join("download");
            std::fs::write(&from, body).unwrap();
            let place = Place {
                shelf: Shelf::Season(3),
                name: name.into(),
            };
            let filing = Filing {
                kind: Kind::Anime,
                root: FakeDrive::ROOT,
                series_folder: None,
                series_title: "Harbor",
                place: &place,
                from: &from,
                corrects,
            };
            let spot = prepare(&self.drive, &filing).await?;
            let entry = file(&self.drive, &filing, &spot).await?;
            Ok((spot, entry))
        }
    }

    #[tokio::test]
    async fn filing_twice_uploads_once() {
        let case = Case::new();
        let first = case.file("Harbor - 12.mkv", "one", None).await.unwrap();
        let again = case.file("Harbor - 12.mkv", "one", None).await.unwrap();
        assert_eq!(first, again);
        assert_eq!(case.drive.uploads(), 1);
        assert_eq!(
            case.drive.paths(),
            [
                "Harbor/",
                "Harbor/Season 03/",
                "Harbor/Season 03/Harbor - 12.mkv"
            ]
        );
    }

    #[tokio::test]
    async fn folders_that_are_there_are_used() {
        let case = Case::new();
        let series = case
            .drive
            .create_folder(FakeDrive::ROOT, "harbor!")
            .await
            .unwrap();
        let season = case.drive.create_folder(&series, "S3").await.unwrap();
        let filed = case.file("Harbor - 12.mkv", "one", None).await.unwrap();
        assert_eq!(filed.0.series_folder, series);
        assert_eq!(filed.0.folder, "S3");
        assert_eq!(filed.1.parent.as_deref(), Some(season.as_str()));
    }

    #[tokio::test]
    async fn a_corrected_release_keeps_the_file_id() {
        let case = Case::new();
        let first = case.file("Harbor - 12.mkv", "one", None).await.unwrap();
        let uid = first.1.uid.clone();
        // Stopped between the revision and the rename.
        case.drive.fail_next("rename");
        let corrected = case.file("Harbor - 12v2.mkv", "two!", Some(&uid));
        assert!(corrected.await.is_err());
        let done = case
            .file("Harbor - 12v2.mkv", "two!", Some(&uid))
            .await
            .unwrap();
        assert_eq!(done.1.uid, uid);
        assert_eq!(
            case.drive.paths().last().unwrap(),
            "Harbor/Season 03/Harbor - 12v2.mkv"
        );
        assert_eq!(case.drive.content(&uid), b"two!");
        // And once more, now that it is all done.
        let again = case.file("Harbor - 12v2.mkv", "two!", Some(&uid)).await;
        assert_eq!(again.unwrap().1.uid, uid);
    }

    #[tokio::test]
    async fn a_file_of_the_same_name_is_never_replaced() {
        let case = Case::new();
        let first = case.file("Harbor - 12.mkv", "one", None).await.unwrap();
        let error = case
            .file("Harbor - 12.mkv", "other", None)
            .await
            .unwrap_err();
        assert!(error.is::<Conflict>());
        assert_eq!(case.drive.content(&first.1.uid), b"one");
    }

    #[tokio::test]
    async fn only_files_of_the_library_are_taken() {
        let case = Case::new();
        for name in ["setup.exe", "readme.txt", "Harbor 001.cbz"] {
            assert!(case.file(name, "x", None).await.is_err(), "{name}");
        }
        assert!(case.drive.paths().is_empty());
    }
}
