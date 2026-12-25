//! Openings and endings that episodes are played with and that are not there.
//!
//! An episode with ordered chapters names other files by their `SegmentUID`.
//! The player looks for them in the folder of the episode, so that is where
//! they are missing from. Which file links to what stands in its first bytes,
//! which are read once from Drive and kept.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{Context, Result, bail};
use serde::Serialize;
use tsukai_core::follow::Rule;
use tsukai_core::layout::{self, Place, Shelf};
use tsukai_core::matroska::{self, HEAD_BYTES, Head, MAX_CHAPTERS_BYTES, SegmentUid};
use tsukai_core::naming;
use tsukai_core::release::{Item, Kind};
use tsukai_core::store::{FileState, JobFile, KnownHead, LibraryFile, Series};
use tsukai_drive::is_signed_out;

use crate::app::App;
use crate::watch;

/// After this many files in a row that cannot be read, the trouble is not with
/// the files.
const PATIENCE: u32 = 5;

/// A release a file came from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Origin {
    pub source: String,
    pub title: String,
}

/// A file that would be right in another folder.
#[derive(Debug, Clone, Serialize)]
pub struct Near {
    pub uid: String,
    pub name: String,
    /// The series it lies in, and the folder there.
    pub series: String,
    pub folder: String,
}

/// An episode that lies apart from the files it is played with.
#[derive(Debug, Clone, Serialize)]
pub struct Stray {
    pub uid: String,
    pub name: String,
    /// The folder of its series that has all of them.
    pub to: String,
    #[serde(skip)]
    to_uid: String,
    /// Its subtitles, which go along.
    #[serde(skip)]
    subtitles: Vec<(String, String)>,
}

/// A folder whose episodes link to files that are not in it.
#[derive(Debug, Clone, Serialize)]
pub struct Gap {
    pub series: i64,
    pub title: String,
    pub folder: String,
    /// How many of its episodes are played with something left out.
    pub episodes: usize,
    /// Those that would be whole in another folder of the series.
    pub strays: Vec<Stray>,
    /// How many files the others lack that are nowhere in the library.
    pub gone: usize,
    /// How many of those files lie elsewhere and have to stay, because other
    /// episodes are played with them there.
    pub shared: usize,
    /// Those that lie elsewhere, where no episode needs them.
    pub near: Vec<Near>,
    /// Where the episodes came from, as far as that is known.
    pub origins: Vec<Origin>,
    #[serde(skip)]
    parent_uid: String,
    #[serde(skip)]
    lacking: BTreeSet<SegmentUid>,
    /// Those of them that moving its strays does not settle.
    #[serde(skip)]
    open: BTreeSet<SegmentUid>,
}

/// Read the heads of videos that have not been read yet.
pub async fn read(app: &App) -> Result<()> {
    app.store.forget_heads()?;
    let mut failed = 0;
    for file in app.store.unread_heads()? {
        match head_in_drive(app, &file).await {
            Ok((own, links)) => {
                failed = 0;
                app.store.put_head(&file.uid, file.size, own, &links)?;
            }
            Err(e) if is_signed_out(&e) => {
                app.tell_signed_out();
                return Ok(());
            }
            Err(e) => {
                // It is tried again in the next round.
                tracing::warn!("could not read the chapters of {}: {e:#}", file.name);
                failed += 1;
                if failed >= PATIENCE {
                    bail!("chapters cannot be read at the moment");
                }
            }
        }
    }
    Ok(())
}

async fn head_in_drive(
    app: &App,
    file: &LibraryFile,
) -> Result<(Option<SegmentUid>, Vec<SegmentUid>)> {
    let bytes = app.drive.read(&file.uid, 0, HEAD_BYTES).await?;
    let Some(head) = Head::parse(&bytes) else {
        return Ok((None, Vec::new()));
    };
    let own = match (head.segment_uid, head.info_at) {
        (None, Some(at)) => matroska::info_element_uid(&element(app, file, at).await?),
        (own, _) => own,
    };
    let links = match (head.linked, head.chapters_at) {
        (Some(links), _) => links,
        (None, Some(at)) => {
            let element = element(app, file, at).await?;
            matroska::chapters_element_links(&element, own).unwrap_or_default()
        }
        (None, None) => Vec::new(),
    };
    Ok((own, links))
}

/// An element that lies past the head. Empty when it is too large to be one.
async fn element(app: &App, file: &LibraryFile, at: u64) -> Result<Vec<u8>> {
    let start = app.drive.read(&file.uid, at, 12).await?;
    match matroska::element_len(&start) {
        Some(len) if len <= MAX_CHAPTERS_BYTES => app.drive.read(&file.uid, at, len).await,
        _ => Ok(Vec::new()),
    }
}

/// Every folder with episodes that lack something they are played with.
pub fn gaps(app: &App) -> Result<Vec<Gap>> {
    let heads = app.store.heads()?;
    if heads.values().all(|head| head.links.is_empty()) {
        return Ok(Vec::new());
    }
    let all: Vec<Series> = app.store.all_series()?;
    let mut files: Vec<(&Series, LibraryFile, &KnownHead)> = Vec::new();
    for series in all.iter().filter(|series| series.kind == Kind::Anime) {
        for file in app.store.files(series.id)? {
            if let (Some(head), false) = (heads.get(&file.uid), file.leftover) {
                files.push((series, file, head));
            }
        }
    }
    let mut there: BTreeSet<(&str, SegmentUid)> = BTreeSet::new();
    let mut needed: BTreeSet<(&str, SegmentUid)> = BTreeSet::new();
    let mut holders: HashMap<SegmentUid, Vec<(&Series, &LibraryFile)>> = HashMap::new();
    for (series, file, head) in &files {
        needed.extend(head.links.iter().map(|uid| (&*file.parent_uid, *uid)));
        if let Some(own) = head.own {
            there.insert((&file.parent_uid, own));
            holders.entry(own).or_default().push((series, file));
        }
    }

    let mut gaps: BTreeMap<(i64, &str), Gap> = BTreeMap::new();
    let mut settled = Vec::new();
    for (series, file, head) in &files {
        let parent = file.parent_uid.as_str();
        let links = head.links.iter().copied();
        let lacking: Vec<SegmentUid> = links
            .filter(|uid| !there.contains(&(parent, *uid)))
            .collect();
        if lacking.is_empty() {
            continue;
        }
        let gap = gaps.entry((series.id, parent)).or_insert_with(|| Gap {
            series: series.id,
            title: series.title.clone(),
            folder: file.folder.clone(),
            episodes: 0,
            strays: Vec::new(),
            gone: 0,
            shared: 0,
            near: Vec::new(),
            origins: Vec::new(),
            parent_uid: parent.to_owned(),
            lacking: BTreeSet::new(),
            open: BTreeSet::new(),
        });
        gap.episodes += 1;
        gap.lacking.extend(&lacking);
        // Files that are in use elsewhere stay there, so the episode goes to
        // them. Not to a folder that has this episode already.
        let better = files.iter().find(|(other, one, _)| {
            let to = one.parent_uid.as_str();
            other.id == series.id
                && to != parent
                && head.links.iter().all(|uid| there.contains(&(to, *uid)))
                && lacking.iter().any(|uid| needed.contains(&(to, *uid)))
                && !files.iter().any(|(_, own, _)| {
                    own.parent_uid == to
                        && (own.name == file.name || (own.item.is_some() && own.item == file.item))
                })
        });
        match better {
            Some((_, one, _)) => {
                settled.extend(head.links.iter().map(|uid| (&*one.parent_uid, *uid)));
                gap.strays.push(Stray {
                    uid: file.uid.clone(),
                    name: file.name.clone(),
                    to: one.folder.clone(),
                    to_uid: one.parent_uid.clone(),
                    subtitles: subtitles(app, file, series)?,
                });
            }
            None => gap.open.extend(lacking),
        }
        if let Some((source, title)) = app.store.origin(&file.uid)? {
            let origin = Origin { source, title };
            if !gap.origins.contains(&origin) {
                gap.origins.push(origin);
            }
        }
    }
    let mut gaps: Vec<Gap> = gaps.into_values().collect();
    needed.extend(settled);
    // One file cannot be moved to two folders.
    let mut promised = BTreeSet::new();
    for gap in &mut gaps {
        let root = all.iter().find(|own| own.id == gap.series);
        let root = root.map(|own| own.root_id);
        for uid in &gap.open {
            let here: Vec<_> = holders
                .get(uid)
                .into_iter()
                .flatten()
                .filter(|(series, _)| Some(series.root_id) == root)
                .collect();
            let found = here.iter().find(|(_, file)| {
                !needed.contains(&(&*file.parent_uid, *uid))
                    && !promised.contains(&file.uid)
                    // An episode that others show a part of stays where it is.
                    && matches!(file.item, None | Some(Item::Extra(_)))
            });
            match found {
                Some((series, file)) => {
                    promised.insert(file.uid.clone());
                    gap.near.push(Near {
                        uid: file.uid.clone(),
                        name: file.name.clone(),
                        series: series.title.clone(),
                        folder: file.folder.clone(),
                    });
                }
                None if here.is_empty() => gap.gone += 1,
                None => gap.shared += 1,
            }
        }
    }
    gaps.sort_by(|a, b| (&a.title, &a.folder).cmp(&(&b.title, &b.folder)));
    Ok(gaps)
}

/// The subtitles that lie beside a video under its name.
fn subtitles(app: &App, video: &LibraryFile, series: &Series) -> Result<Vec<(String, String)>> {
    let stem = video
        .name
        .rsplit_once('.')
        .map_or(&*video.name, |(stem, _)| stem);
    let files = app.store.files(series.id)?.into_iter();
    Ok(files
        .filter(|file| file.parent_uid == video.parent_uid && naming::is_subtitle_file(&file.name))
        .filter(|file| {
            let rest = file.name.strip_prefix(stem);
            rest.is_some_and(|rest| rest.starts_with('.'))
        })
        .map(|file| (file.uid, file.name))
        .collect())
}

/// Bring the episodes of a series together with the openings and endings they
/// are played with, whichever of the two has to move. Tells how many openings,
/// endings and episodes were moved.
pub async fn bring(app: &App, series: &Series) -> Result<usize> {
    let root = app
        .store
        .root(series.root_id)?
        .context("the library folder is gone")?;
    let mut moved = 0;
    let mut taken = Vec::new();
    {
        let _folders = app.folders.lock().await;
        let _shelf = app.shelf.lock().await;
        for gap in gaps(app)?.iter().filter(|gap| gap.series == series.id) {
            let there = app.drive.children(&gap.parent_uid).await?;
            for file in &gap.near {
                // Drive takes no second file of one name.
                if there.iter().any(|own| own.name == file.name) {
                    taken.push(file.name.clone());
                    continue;
                }
                let uids = std::slice::from_ref(&file.uid);
                app.drive.move_to(uids, &gap.parent_uid).await?;
                moved += 1;
            }
            for stray in &gap.strays {
                let there = app.drive.children(&stray.to_uid).await?;
                let free = |name: &str| !there.iter().any(|own| own.name == name);
                if !free(&stray.name) {
                    taken.push(stray.name.clone());
                    continue;
                }
                let mut uids = vec![stray.uid.clone()];
                for (uid, name) in &stray.subtitles {
                    if free(name) {
                        uids.push(uid.clone());
                    }
                }
                app.drive.move_to(&uids, &stray.to_uid).await?;
                moved += 1;
            }
        }
    }
    if moved > 0 {
        crate::upkeep::scan(app, &root, true).await?;
    }
    if !taken.is_empty() {
        bail!(
            "{moved} moved; the folder has another file called {}",
            taken.join(", ")
        );
    }
    Ok(moved)
}

/// Download the openings and endings of a release for the episodes of a series
/// that lack theirs. Which of them fit is known once they are here. Tells how
/// many are on their way.
pub async fn fetch(app: &App, series: &Series, source: &str, title: &str) -> Result<usize> {
    if !gaps(app)?.iter().any(|gap| gap.series == series.id) {
        bail!("no episode of it lacks an opening or ending");
    }
    let info = app.engine.inspect(source).await?;
    let rule = Rule {
        kind: Kind::Anime,
        ..Rule::default()
    };
    let files: Vec<JobFile> = info
        .files
        .iter()
        .filter(|file| layout::is_credits(file.name()))
        .map(|file| JobFile {
            index: file.index,
            series_id: series.id,
            follow_id: None,
            path: file.path.clone(),
            size: file.size,
            item: asked_for(file.name()),
            version: 1,
            companion: true,
            replace_chapters: false,
            rule: rule.clone(),
            state: FileState::Wanted,
            node_uid: None,
            error: None,
        })
        .collect();
    if files.is_empty() {
        bail!("this release has no openings or endings in files of their own");
    }
    let title = match title.trim() {
        "" => &info.name,
        title => title,
    };
    let (_, added) = watch::enqueue(app, source, title, &info, &files)?;
    if !added {
        bail!("the openings and endings of this release were fetched before");
    }
    Ok(files.len())
}

/// What stands for an opening that was asked for by itself. One that comes with
/// its episode carries the item of that episode.
fn asked_for(name: &str) -> Item {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    Item::Extra(stem.to_owned())
}

/// Whether a file was asked for by [`fetch`].
pub fn is_asked_for(file: &JobFile) -> bool {
    let name = file.path.rsplit('/').next().unwrap_or(&file.path);
    file.companion && file.item == asked_for(name)
}

/// Where an episode of the library lacks this segment: its series, and the
/// place for a file called `name` beside it.
pub fn place_for(app: &App, uid: SegmentUid, name: &str) -> Result<Option<(i64, Place)>> {
    let gap = gaps(app)?
        .into_iter()
        .find(|gap| gap.lacking.contains(&uid));
    Ok(gap.and_then(|gap| {
        let shelf = match gap.folder.as_str() {
            "" => Shelf::Series,
            folder => Shelf::Within(folder.to_owned()),
        };
        let name = layout::clean_name(name)?;
        Some((gap.series, Place { shelf, name }))
    }))
}
