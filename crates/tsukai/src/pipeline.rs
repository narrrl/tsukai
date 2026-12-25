//! Taking each torrent from the queue to its place in Drive.
//!
//! The state in the database is written before the work it names. After a
//! crash the same state is worked on again, and every step looks at what is
//! there before it acts.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use tsukai_core::chapters;
use tsukai_core::edition::Edition;
use tsukai_core::layout::{self, Place};
use tsukai_core::matroska::{self, SegmentUid};
use tsukai_core::naming;
use tsukai_core::plan::Owned;
use tsukai_core::release::{Item, Kind, Release};
use tsukai_core::seeding::{self, Seed};
use tsukai_core::store::{EventKind, FileState, Job, JobFile, JobState, LibraryFile, Series};
use tsukai_drive::{Conflict, Filing, is_signed_out};
use tsukai_engine::{AddTorrent, TorrentStatus, torrent_folder};

use crate::app::{App, disk_size, free_space, now};
use crate::{openings, watch};

/// How often a step is tried before a person is asked to look.
const ATTEMPTS: u32 = 8;
/// How long nothing at all may arrive before nobody is said to share it.
const UNSHARED: i64 = 3600;

/// Bring what has been downloaded to Drive, one file after the other.
pub async fn upload_finished(app: &App) -> Result<()> {
    let mut done = BTreeSet::new();
    while let Some(job) = next_upload(app, &done)? {
        match upload(app, &job).await {
            Ok(true) => {
                done.insert(job.id);
            }
            // It goes on once the smaller one is through.
            Ok(false) => {}
            Err(e) => {
                done.insert(job.id);
                failed(app, &job, &e)?;
            }
        }
    }
    Ok(())
}

/// The bytes of a download that are not in Drive yet.
fn left_to_upload(job: &Job) -> u64 {
    let left = job.files.iter();
    left.filter(|file| file.state == FileState::Wanted)
        .map(|file| file.size)
        .sum()
}

/// What is uploaded next: the one with the least left to do, so that an episode
/// never waits for hours behind a whole show.
fn next_upload(app: &App, done: &BTreeSet<i64>) -> Result<Option<Job>> {
    let open = app.store.open_jobs()?.into_iter();
    // Without files it has no library any more, and is given up elsewhere.
    let ready = open.filter(|job| {
        job.state == JobState::Uploading
            && !job.files.is_empty()
            && job.retry_at <= now()
            && !done.contains(&job.id)
    });
    Ok(ready.min_by_key(|job| (left_to_upload(job), job.id)))
}

/// Whether another download is to go up before the rest of this one.
fn makes_way(app: &App, id: i64) -> Result<bool> {
    let Some(own) = app.store.job(id)? else {
        return Ok(false);
    };
    let left = left_to_upload(&own);
    let next = next_upload(app, &BTreeSet::from([id]))?;
    Ok(left > 0 && next.is_some_and(|other| left_to_upload(&other) < left / 2))
}

/// Move every open job on as far as it goes, but for the uploads.
pub async fn advance(app: &App) -> Result<()> {
    let jobs = app.store.open_jobs()?;
    if jobs.is_empty() {
        return Ok(());
    }
    // While the engine is away, everything here has to wait.
    let torrents: Option<HashMap<String, TorrentStatus>> = match app.engine.torrents().await {
        Ok(torrents) => Some(
            torrents
                .into_iter()
                .map(|torrent| (torrent.info_hash.clone(), torrent))
                .collect(),
        ),
        Err(e) => {
            tracing::debug!("the engine does not answer: {e:#}");
            None
        }
    };
    for job in jobs {
        // As it is now: the ones before may have taken a while.
        let Some(job) = app.store.job(job.id)? else {
            continue;
        };
        if job.retry_at > now() {
            continue;
        }
        let status = torrents.as_ref().and_then(|all| all.get(&job.info_hash));
        let result = match (job.state, &torrents) {
            (JobState::Seeding, _) => Ok(()),
            // Its library was removed, so there is nowhere to put it.
            (_, Some(_)) if job.files.is_empty() => cancel(app, job.id).await,
            (JobState::Queued, Some(all)) => start(app, &job, status, all).await,
            (JobState::Downloading, Some(_)) => check(app, &job, status).await,
            _ => Ok(()),
        };
        if let Err(e) = result {
            failed(app, &job, &e)?;
        }
    }
    if let Some(torrents) = torrents {
        tell_unshared(app, &torrents).await?;
        clean(app, &torrents).await?;
    }
    Ok(())
}

/// Say it once when nothing of a download arrives, in one mail for a series.
async fn tell_unshared(app: &App, torrents: &HashMap<String, TorrentStatus>) -> Result<()> {
    let mut quiet: BTreeMap<i64, Vec<Job>> = BTreeMap::new();
    for job in app.store.open_jobs()? {
        let waits = job.state == JobState::Downloading
            && !job.unshared_told
            && now() - job.updated_at >= UNSHARED;
        let nothing = torrents
            .get(&job.info_hash)
            .is_some_and(|status| !status.finished && status.done == 0 && status.down_speed == 0);
        if job.quiet && waits && nothing {
            // The queue shows it; old torrents are often dead.
            app.store.job_unshared_told(job.id)?;
        } else if let Some(series) = series_of(&job).filter(|_| waits && nothing) {
            quiet.entry(series).or_default().push(job);
        }
    }
    // Without the VPN nothing arrives either, and that is told by itself.
    if quiet.is_empty() || !app.engine.status().await?.ready {
        return Ok(());
    }
    for (id, jobs) in quiet {
        let title = app.store.series(id)?.map_or(String::new(), |own| own.title);
        let what = match &jobs[..] {
            [job] => job.title.clone(),
            _ => format!("{} downloads", jobs.len()),
        };
        app.tell(
            EventKind::Held,
            Some(id),
            &format!(
                "{title}: nobody seems to share {what}. Nothing has arrived in an hour. \
                 It goes on by itself when somebody does; another release may be quicker."
            ),
        );
        for job in jobs {
            app.store.job_unshared_told(job.id)?;
        }
    }
    Ok(())
}

fn failed(app: &App, job: &Job, error: &anyhow::Error) -> Result<()> {
    if is_signed_out(error) {
        // Nothing is wrong with the job, so it costs it no attempt.
        app.tell_signed_out();
        return Ok(());
    }
    if app
        .store
        .job(job.id)?
        .is_none_or(|own| own.state != job.state || own.files.is_empty())
    {
        // Cancelled in the middle of it, which takes its files away.
        tracing::debug!(job = job.id, "was given up: {error:#}");
        return Ok(());
    }
    let text = format!("{error:#}");
    tracing::warn!(job = job.id, "{}: {text}", job.title);
    let attempt = job.attempts + 1;
    if attempt >= ATTEMPTS {
        app.store.hold_job(job.id, &text, now())?;
        app.tell(
            EventKind::Held,
            series_of(job),
            &format!("{} is stuck: {text}", job.title),
        );
    } else {
        // One minute, two, four, up to an hour.
        let wait = (60i64 << (attempt - 1)).min(3600);
        app.store.job_failed(job.id, &text, now() + wait, now())?;
    }
    Ok(())
}

fn series_of(job: &Job) -> Option<i64> {
    job.files.first().map(|file| file.series_id)
}

/// What the other downloads still need on the disk. One nobody shares may
/// never come and is not waited for.
pub(crate) fn still_coming(
    jobs: &[Job],
    torrents: &HashMap<String, TorrentStatus>,
    except: i64,
) -> u64 {
    jobs.iter()
        .filter(|job| job.id != except && job.state == JobState::Downloading)
        .map(|job| {
            let done = torrents.get(&job.info_hash).map_or(0, |status| status.done);
            let size: u64 = job.files.iter().map(|file| file.size).sum();
            match done {
                0 if job.unshared_told => 0,
                done => size.saturating_sub(done),
            }
        })
        .sum()
}

async fn start(
    app: &App,
    job: &Job,
    status: Option<&TorrentStatus>,
    torrents: &HashMap<String, TorrentStatus>,
) -> Result<()> {
    // A torrent still being shared keeps the files it has. One that was cleaned
    // up is only asked for what is missing.
    let files: Vec<&JobFile> = job
        .files
        .iter()
        .filter(|file| status.is_some() || file.state != FileState::Filed)
        .collect();
    if files.iter().all(|file| file.state == FileState::Filed) {
        app.store
            .step_job(job.id, job.state, JobState::Seeding, now())?;
        return Ok(());
    }
    let coming: u64 = files
        .iter()
        .filter(|file| file.state != FileState::Filed)
        .map(|file| file.size)
        .sum();
    let min_free = app.settings()?.min_free_bytes;
    // With less than `min_free` in all, it is the setting that needs a look.
    let room = disk_size(&app.downloads)?.saturating_sub(min_free);
    if room > 0 && coming > room {
        let why = "it is larger than the disk for downloads has room for";
        app.store.hold_job(job.id, why, now())?;
        let text = format!("{} is not downloaded: {why}.", job.title);
        app.tell(EventKind::Held, series_of(job), &text);
        return Ok(());
    }
    // As it is now: others may have been started a moment ago.
    let others = still_coming(&app.store.open_jobs()?, torrents, job.id);
    let needed = coming.saturating_add(others).saturating_add(min_free);
    if free_space(&app.downloads)? < needed {
        app.store
            .postpone_job(job.id, "waiting for disk space", now() + 300, now())?;
        let told = std::mem::replace(&mut app.health.lock().disk_told, true);
        if !told {
            app.tell(
                EventKind::Disk,
                None,
                "Downloads wait: there is not enough free disk space.",
            );
        }
        return Ok(());
    }
    app.health.lock().disk_told = false;
    app.engine
        .add(&AddTorrent {
            source: job.source.clone(),
            info_hash: job.info_hash.clone(),
            files: files.iter().map(|file| file.index).collect(),
        })
        .await?;
    let started = app
        .store
        .step_job(job.id, job.state, JobState::Downloading, now())?;
    let state = app.store.job(job.id)?.map(|own| own.state);
    if !started && state == Some(JobState::Cancelled) {
        // It was cancelled before the engine had it.
        app.engine.remove(&job.info_hash).await?;
    }
    Ok(())
}

async fn check(app: &App, job: &Job, status: Option<&TorrentStatus>) -> Result<()> {
    let Some(status) = status else {
        // The engine lost its state. Files on disk are found again.
        app.store
            .step_job(job.id, job.state, JobState::Queued, now())?;
        return Ok(());
    };
    if let Some(error) = &status.error {
        bail!("the download failed: {error}");
    }
    // The status may be older than a choice of files that has just grown.
    let wanted: u64 = job
        .files
        .iter()
        .filter(|file| file.state != FileState::Filed)
        .map(|file| file.size)
        .sum();
    if status.finished && status.total >= wanted {
        app.store
            .step_job(job.id, job.state, JobState::Uploading, now())?;
        app.finished.notify_one();
    }
    Ok(())
}

/// Put a download into Drive. Tells whether it is through: it stops between two
/// files when a much smaller one is ready.
async fn upload(app: &App, job: &Job) -> Result<bool> {
    let links = links(app, job).await?;
    if fetch_linked(app, job, &links).await? {
        // It comes back here with them.
        return Ok(true);
    }
    let mut filed = Vec::new();
    let mut left_out = Vec::new();
    // Videos before their subtitles, whose names follow.
    let mut files: Vec<&JobFile> = job.files.iter().collect();
    files.sort_by_key(|file| file.companion);
    for file in files {
        if file.state != FileState::Wanted {
            continue;
        }
        let (file, beside) = match with_its_episode(app, job, file, &links).await? {
            Beside::Episode(file) => (file, None),
            Beside::Library(file, place) => (file, Some(place)),
            Beside::Nothing => {
                app.store.file_left_out(job.id, file.index)?;
                left_out.push(file.series_id);
                continue;
            }
        };
        let file = &file;
        let series = app
            .store
            .series(file.series_id)?
            .context("the series is gone")?;
        match put_away(app, job, file, &series, beside).await {
            Ok(uid) => {
                app.store.file_filed(job.id, file.index, &uid)?;
                if !file.companion || openings::is_asked_for(file) {
                    filed.push((series.clone(), file.item.clone()));
                }
                if makes_way(app, job.id)? {
                    announce(app, job, &filed);
                    return Ok(false);
                }
            }
            Err(e) if e.is::<Conflict>() || e.is::<Unusable>() => {
                app.store.file_held(job.id, file.index, &format!("{e:#}"))?;
                app.tell(
                    EventKind::Held,
                    Some(series.id),
                    &format!("{}: {e:#}", series.title),
                );
            }
            Err(e) => {
                announce(app, job, &filed);
                return Err(e);
            }
        }
    }
    announce(app, job, &filed);
    if let Some(series) = left_out.first() {
        let text = format!(
            "{}: {} of its openings and endings are not the ones your episodes are played with, \
             so they were left out.",
            job.title,
            left_out.len()
        );
        app.note(EventKind::Info, Some(*series), &text);
    }
    let job = app.store.job(job.id)?.context("the job is gone")?;
    if job.state != JobState::Uploading {
        // Cancelled, or asked for more, while the last file went up.
        return Ok(true);
    }
    if job.files.iter().any(|file| file.state == FileState::Held) {
        app.store
            .hold_job(job.id, "some of its files need a look", now())?;
    } else if job.files.iter().all(|file| file.state == FileState::Filed) {
        app.store
            .step_job(job.id, job.state, JobState::Seeding, now())?;
    }
    Ok(true)
}

/// What the chapters of an episode link to, by its place in the torrent.
type Links = Vec<(usize, Vec<SegmentUid>)>;

/// Read something from the head of a downloaded video. Nothing when it is not
/// there, which is told when it is filed.
async fn head_of<T: Default + Send + 'static>(
    app: &App,
    job: &Job,
    file: &JobFile,
    read: fn(&mut std::fs::File) -> std::io::Result<T>,
) -> Result<T> {
    let matroska = file.path.to_ascii_lowercase().ends_with(".mkv");
    let Ok(path) = locate(&app.downloads, &job.info_hash, &file.path) else {
        return Ok(T::default());
    };
    if !matroska {
        return Ok(T::default());
    }
    let found = tokio::task::spawn_blocking(move || read(&mut std::fs::File::open(path)?)).await?;
    Ok(found.unwrap_or_default())
}

/// The episodes of a download that keep their opening or ending elsewhere.
async fn links(app: &App, job: &Job) -> Result<Links> {
    let mut links = Links::new();
    for file in &job.files {
        if file.rule.kind != Kind::Anime || file.companion {
            continue;
        }
        let found = head_of(app, job, file, matroska::links_of).await?;
        if !found.is_empty() {
            links.push((file.index, found));
        }
    }
    Ok(links)
}

/// Episodes with ordered chapters are played with the openings and endings that
/// came with them, so those are downloaded as well. Tells whether there was
/// anything to add. Asked again, it finds them in the job.
async fn fetch_linked(app: &App, job: &Job, links: &Links) -> Result<bool> {
    let own: Vec<&JobFile> = job
        .files
        .iter()
        .filter(|file| links.iter().any(|(index, _)| *index == file.index))
        .collect();
    if own.is_empty() {
        return Ok(false);
    }
    let info = app.engine.inspect(&job.source).await?;
    let mut more = Vec::new();
    for file in &info.files {
        let known = job.files.iter().any(|known| known.index == file.index);
        if known || !layout::is_credits(file.name()) {
            continue;
        }
        // Which episode plays it is known once it is here.
        let shared = |other: &&&JobFile| {
            let folders = |path: &str| -> Vec<String> {
                let folders = path.rsplit_once('/').map_or("", |(folders, _)| folders);
                folders.split('/').map(ToOwned::to_owned).collect()
            };
            let (a, b) = (folders(&file.path), folders(&other.path));
            a.iter().zip(&b).take_while(|(a, b)| a == b).count()
        };
        let Some(beside) = own.iter().max_by_key(shared) else {
            continue;
        };
        more.push(JobFile {
            index: file.index,
            path: file.path.clone(),
            size: file.size,
            companion: true,
            state: FileState::Wanted,
            node_uid: None,
            error: None,
            ..(*beside).clone()
        });
    }
    let uploading = |own: Job| own.state == JobState::Uploading;
    if more.is_empty() || !app.store.job(job.id)?.is_some_and(uploading) {
        return Ok(false);
    }
    let (_, added) = watch::enqueue(app, &job.source, &job.title, &info, &more)?;
    Ok(added)
}

/// What a file goes with.
enum Beside {
    /// Its own rule says where it goes, or that of an episode of its job.
    Episode(JobFile),
    /// Episodes that were in the library before.
    Library(JobFile, Place),
    /// An opening that was asked for and that no episode is played with.
    Nothing,
}

/// An opening or ending goes where an episode is that plays it.
async fn with_its_episode(app: &App, job: &Job, file: &JobFile, links: &Links) -> Result<Beside> {
    let mut file = file.clone();
    if !file.companion || !naming::is_video_file(&file.path) {
        return Ok(Beside::Episode(file));
    }
    let uid = head_of(app, job, &file, matroska::uid_of).await?;
    let episode = links
        .iter()
        .find(|(_, links)| uid.is_some_and(|uid| links.contains(&uid)))
        .and_then(|(index, _)| job.files.iter().find(|own| own.index == *index));
    if let Some(episode) = episode {
        file.series_id = episode.series_id;
        file.item = episode.item.clone();
        file.rule = episode.rule.clone();
        return Ok(Beside::Episode(file));
    }
    let name = file.path.rsplit('/').next().unwrap_or(&file.path);
    let lacking = match uid {
        Some(uid) => openings::place_for(app, uid, name)?,
        None => None,
    };
    Ok(match lacking {
        Some((series, place)) => {
            file.series_id = series;
            Beside::Library(file, place)
        }
        None if openings::is_asked_for(&file) => Beside::Nothing,
        None => Beside::Episode(file),
    })
}

/// Resolves once a job that is being uploaded has been cancelled, or its
/// library removed.
async fn given_up(app: &App, id: i64) -> Result<()> {
    loop {
        let told = app.cancelled.notified();
        tokio::pin!(told);
        // Before the look, so nothing in between is missed.
        told.as_mut().enable();
        if app
            .store
            .job(id)?
            .is_none_or(|own| own.state == JobState::Cancelled || own.files.is_empty())
        {
            return Ok(());
        }
        told.await;
    }
}

/// One line for each series, however many files arrived.
fn announce(app: &App, job: &Job, filed: &[(Series, Item)]) {
    // The files of a release may be for several series in turn.
    let ids: BTreeSet<i64> = filed.iter().map(|(series, _)| series.id).collect();
    for id in ids {
        let mut items = filed.iter().filter(|(series, _)| series.id == id);
        let Some((series, first)) = items.next() else {
            continue;
        };
        if series.kind == Kind::Other {
            let text = format!("{}: {}", series.title, job.title);
            match job.quiet {
                true => app.note(EventKind::Filed, Some(id), &text),
                false => app.tell(EventKind::Filed, Some(id), &text),
            }
            continue;
        }
        let text = match items.count() {
            0 => format!("{} {}", series.title, spoken(first)),
            more => format!("{}: {} new files", series.title, more + 1),
        };
        app.tell(EventKind::Filed, Some(id), &text);
    }
}

/// An item the way people write it.
pub fn spoken(item: &Item) -> String {
    match item {
        Item::Episode { season, number } => format!("S{season:02}E{number:02}"),
        Item::Chapter(number) => format!("chapter {number}"),
        Item::Volume(number) => format!("volume {number}"),
        Item::Film => "film".into(),
        Item::Extra(name) => name.clone(),
        Item::File(path) => path.rsplit('/').next().unwrap_or(path).to_owned(),
    }
}

/// A download that must not go into the library as it is.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Unusable(String);

/// A torrent file on disk. The path was written by a stranger, and the folder
/// by a process that talks to strangers: neither may lead out of it.
fn locate(downloads: &Path, info_hash: &str, path: &str) -> Result<PathBuf> {
    let folder = downloads.join(torrent_folder(info_hash).context("not a torrent hash")?);
    let path = Path::new(path);
    if !path
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(Unusable("its path leads out of the torrent".into()).into());
    }
    let found = folder
        .join(path)
        .canonicalize()
        .context("the downloaded file is missing")?;
    if !found.starts_with(folder.canonicalize()?) {
        return Err(Unusable("its path leads out of the torrent".into()).into());
    }
    Ok(found)
}

async fn put_away(
    app: &App,
    job: &Job,
    file: &JobFile,
    series: &Series,
    beside: Option<Place>,
) -> Result<String> {
    let from = locate(&app.downloads, &job.info_hash, &file.path)?;
    let size = std::fs::metadata(&from)?.len();
    if size != file.size {
        bail!(
            "the downloaded file is {size} bytes and should be {}",
            file.size
        );
    }
    let book = inspect(file, &from).await?;
    let place = beside
        .or_else(|| place(job, file, series))
        .ok_or_else(|| Unusable("no name could be found for it".into()))?;

    let _folders = app.folders.lock().await;
    let shelf = app.shelf.lock().await;
    // As it is now: an earlier file of this job may have made the folder.
    let series = app.store.series(series.id)?.context("the series is gone")?;
    let root = app
        .store
        .root(series.root_id)?
        .context("the library folder is gone")?;
    let mut shelved = app.store.files(series.id)?;
    let editions = app.store.editions(series.id)?;
    let edition = match series.kind {
        Kind::Anime => Edition::of(&job.title),
        Kind::Manga | Kind::Other => Edition::default(),
    };
    let earlier = shelved.iter().find(|old| {
        let owned = Owned {
            version: old.version,
            group: old.group.clone(),
            edition: match editions.get(&old.uid) {
                Some(edition) => *edition,
                None => Edition::stated(&old.name),
            },
        };
        !file.companion
            && old.item.as_ref() == Some(&file.item)
            && owned.is_corrected_by(&file.rule, file.version, &edition)
    });
    *app.uploading.lock() = Some((job.id, file.index));
    let filing = Filing {
        kind: series.kind,
        root: &root.uid,
        series_folder: series.folder_uid.as_deref(),
        series_title: &series.title,
        place: &place,
        from: &from,
        corrects: earlier.map(|old| old.uid.as_str()),
    };
    let filed = tokio::select! {
        biased;
        gone = given_up(app, job.id) => {
            gone.and_then(|()| bail!("it was cancelled on its way to Drive"))
        }
        filed = async {
            let spot = tsukai_drive::prepare(&*app.drive, &filing).await?;
            // Before a scan sees the folder and takes it for another series.
            app.store.set_series_folder(series.id, &spot.series_folder)?;
            drop(shelf);
            let entry = tsukai_drive::file(&*app.drive, &filing, &spot).await?;
            Ok((spot, entry))
        } => filed,
    };
    *app.uploading.lock() = None;
    let (spot, entry) = filed?;

    let _shelf = app.shelf.lock().await;
    // Much may have happened meanwhile, in Tsukai as well as in Drive.
    if app.drive.entry(&entry.uid).await?.is_none() {
        bail!("it was put in the trash on its way to Drive");
    }
    shelved = app.store.files(series.id)?;
    app.store
        .set_series_folder(series.id, &spot.series_folder)?;
    let release = Release::parse(&entry.name, series.kind);
    app.store.put_file(
        series.id,
        &LibraryFile {
            uid: entry.uid.clone(),
            parent_uid: entry.parent.clone().unwrap_or_default(),
            folder: spot.folder,
            name: entry.name,
            size: entry.size,
            item: (!file.companion).then(|| file.item.clone()),
            group: file.rule.group.clone().or(release.group),
            height: release.height,
            version: file.version,
            leftover: false,
        },
    )?;
    if let (true, Some(book)) = (file.replace_chapters, book) {
        retire(app, &series, &file.item, &book, &shelved).await?;
    }
    Ok(entry.uid)
}

/// Look inside a comic before it goes into the library.
async fn inspect(file: &JobFile, from: &Path) -> Result<Option<chapters::Book>> {
    let archive = from
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cbz") || ext.eq_ignore_ascii_case("zip"));
    if file.rule.kind != Kind::Manga || !archive {
        return Ok(None);
    }
    let from = from.to_owned();
    let book = tokio::task::spawn_blocking(move || {
        chapters::inspect(std::io::BufReader::new(std::fs::File::open(from)?))
            .map_err(|_| anyhow::Error::from(Unusable("the archive is damaged".into())))
    })
    .await??;
    if book.pages == 0 {
        let why = if book.unreadable > 0 {
            "its pages are in a format Proton Read cannot open"
        } else {
            "there are no pages in it"
        };
        return Err(Unusable(why.into()).into());
    }
    Ok(Some(book))
}

/// Where a file goes. A subtitle takes the name its video gets, and an opening
/// or ending keeps its own beside the episodes that play it.
fn place(job: &Job, file: &JobFile, series: &Series) -> Option<Place> {
    let name = |path: &str| path.rsplit('/').next().unwrap_or(path).to_owned();
    let stem = |name: &str| {
        name.rsplit_once('.')
            .map_or(name.to_owned(), |(s, _)| s.to_owned())
    };
    if !file.companion {
        return layout::place(&file.rule, &series.title, &file.item, &name(&file.path));
    }
    let own = name(&file.path);
    if naming::is_video_file(&own) {
        let episode = job.files.iter().find(|other| {
            !other.companion && other.series_id == file.series_id && other.item == file.item
        })?;
        let name = name(&episode.path);
        let placed = layout::place(&episode.rule, &series.title, &episode.item, &name)?;
        return Some(Place {
            shelf: placed.shelf,
            name: layout::clean_name(&own)?,
        });
    }
    let video = job.files.iter().find(|other| {
        !other.companion
            && other.series_id == file.series_id
            && other.item == file.item
            && own.starts_with(&stem(&name(&other.path)))
    })?;
    let placed = layout::place(&video.rule, &series.title, &video.item, &name(&video.path))?;
    let rest = own.strip_prefix(&stem(&name(&video.path)))?;
    Some(Place {
        shelf: placed.shelf,
        name: layout::clean_name(&format!("{}{rest}", stem(&placed.name)))?,
    })
}

/// Move files to Drive's trash and out of the library.
pub async fn discard(app: &App, uids: &[String]) -> Result<()> {
    if uids.is_empty() {
        return Ok(());
    }
    app.drive.trash(uids).await?;
    for uid in uids {
        app.store.forget_file(uid)?;
    }
    Ok(())
}

/// How many pages a chapter in Drive has, or nothing when it cannot be read.
async fn pages_of(app: &App, file: &LibraryFile) -> Option<usize> {
    // The directory of an archive is at its end, and far shorter than this.
    const END: u64 = 1 << 20;
    let start = file.size.saturating_sub(END);
    let read = app.drive.read(&file.uid, start, END).await;
    let bytes = read
        .inspect_err(|e| tracing::warn!("could not look into {}: {e:#}", file.name))
        .ok()?;
    let book = chapters::inspect_end(file.size, bytes).ok()?;
    Some(book.pages)
}

/// Move the chapters a volume covers to Drive's trash. Its page names say which
/// ones, but some groups number volumes and chapters differently. So the page
/// counts have to agree as well, or the owner decides.
async fn retire(
    app: &App,
    series: &Series,
    volume: &Item,
    book: &chapters::Book,
    shelved: &[LibraryFile],
) -> Result<()> {
    let any_loose = shelved
        .iter()
        .any(|old| matches!(old.item, Some(Item::Chapter(_))));
    if !any_loose {
        return Ok(());
    }
    if book.chapters.is_empty() {
        app.tell(
            EventKind::Info,
            Some(series.id),
            &format!(
                "{} {} does not say which chapters it covers, so none were moved to the trash.",
                series.title,
                spoken(volume)
            ),
        );
        return Ok(());
    }
    let covered: Vec<(&LibraryFile, usize)> = shelved
        .iter()
        .filter_map(|old| match &old.item {
            Some(Item::Chapter(number)) => Some((old, *book.chapters.get(number)?)),
            _ => None,
        })
        .collect();
    if covered.is_empty() {
        return Ok(());
    }
    let mut agree = true;
    for (old, pages) in &covered {
        let alone = pages_of(app, old).await;
        agree &= alone.is_some_and(|alone| chapters::same_length(*pages, alone));
    }
    if !agree {
        let listed: Vec<_> = covered
            .iter()
            .map(|(old, _)| serde_json::json!({ "uid": old.uid, "item": old.item }))
            .collect();
        let question = serde_json::json!({
            "volume": volume,
            "title": format!("{} {}", series.title, spoken(volume)),
            "chapters": listed,
        });
        let subject = format!("{volume} chapters");
        if app.store.ask(series.id, &subject, &question, now())? {
            app.tell(
                EventKind::Question,
                Some(series.id),
                &format!(
                    "{} {} says it covers {} of your chapters, but they are not as long. \
                     They may be others with the same numbers, so they were left alone. \
                     Should they go to the trash?",
                    series.title,
                    spoken(volume),
                    covered.len()
                ),
            );
        }
        return Ok(());
    }
    let uids: Vec<String> = covered.iter().map(|(old, _)| old.uid.clone()).collect();
    discard(app, &uids).await?;
    app.tell(
        EventKind::Info,
        Some(series.id),
        &format!(
            "{} {} took the place of {} chapters, which are in Drive's trash.",
            series.title,
            spoken(volume),
            covered.len()
        ),
    );
    Ok(())
}

/// Drop the local copies that have been shared for long enough.
async fn clean(app: &App, torrents: &HashMap<String, TorrentStatus>) -> Result<()> {
    let default = app.settings()?.seeding;
    let jobs: HashMap<i64, Job> = app
        .store
        .open_jobs()?
        .into_iter()
        .filter(|job| job.state == JobState::Seeding)
        .map(|job| (job.id, job))
        .collect();
    let seeds: Vec<Seed> = jobs
        .values()
        .map(|job| Seed {
            job: job.id,
            policy: job
                .files
                .iter()
                .find_map(|file| file.rule.seeding)
                .unwrap_or(default),
            downloaded: job.files.iter().map(|file| file.size).sum(),
            uploaded: torrents
                .get(&job.info_hash)
                .map_or(0, |torrent| torrent.uploaded),
            since: job.filed_at.unwrap_or(job.updated_at),
        })
        .collect();
    for id in seeding::finished(&seeds, now()) {
        if let Err(e) = app.engine.remove(&jobs[&id].info_hash).await {
            tracing::warn!(job = id, "could not clean up: {e:#}");
            continue;
        }
        app.store
            .step_job(id, JobState::Seeding, JobState::Cleaned, now())?;
    }
    Ok(())
}

/// Give a job up. What it has filed stays in Drive, and a file on its way there
/// does not arrive.
pub async fn cancel(app: &App, id: i64) -> Result<()> {
    let job = app.store.job(id)?.context("no such job")?;
    app.engine.remove(&job.info_hash).await?;
    app.store.set_job(id, JobState::Cancelled, now())?;
    app.cancelled.notify_waiters();
    // A series that was only added for this is not in the library.
    app.store.forget_bare()?;
    Ok(())
}

/// Give up on several at once. With `unfollow`, so is what asked for them, or
/// it would look for the same episodes elsewhere.
pub async fn cancel_all(app: &App, ids: &[i64], unfollow: bool) -> Result<()> {
    let mut follows = BTreeSet::new();
    for id in ids {
        let job = app.store.job(*id)?.context("no such job")?;
        follows.extend(job.files.iter().filter_map(|file| file.follow_id));
    }
    if unfollow {
        for id in follows {
            app.store.remove_follow(id)?;
        }
    }
    for id in ids {
        cancel(app, *id).await?;
    }
    Ok(())
}
