//! The service from feed to Drive, against an engine and a Drive in memory.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use parking_lot::Mutex;
use tsukai_core::chapters::Book;
use tsukai_core::edition::Codec;
use tsukai_core::follow::{Rule, VolumePolicy};
use tsukai_core::plan::TorrentFile;
use tsukai_core::release::{Item, Kind};
use tsukai_core::seeding::SeedPolicy;
use tsukai_core::store::{EventKind, JobState, Store};
use tsukai_core::waiting::{Preset, Waiting};
use tsukai_drive::Drive;
use tsukai_drive::fake::FakeDrive;
use tsukai_engine::{
    AddTorrent, Engine, EngineStatus, FeedEntry, TorrentInfo, TorrentStatus, Within,
};

use crate::app::{App, now};
use crate::config::Settings;
use crate::{errands, pipeline, watch};

pub const FEED: &str = "https://example.org/feed";
const SITE: &str = "https://example.org/?";

/// Files of a torrent and what is in them.
type Contents = Vec<(String, Vec<u8>)>;

#[derive(Clone, Copy, PartialEq)]
enum During {
    Feed,
    Inspect,
}

#[derive(Default)]
struct State {
    feed: Vec<FeedEntry>,
    torrents: HashMap<String, (String, Contents)>,
    running: HashMap<String, Vec<usize>>,
    adds: usize,
    down: bool,
    /// Nobody shares anything.
    unshared: bool,
    /// The site shows its last page again after the end.
    repeats: bool,
    /// What a person does while the next torrent or feed is looked up.
    meanwhile: Option<(During, Box<dyn FnOnce() + Send>)>,
    /// A feed ends after this many, the newest first.
    longest: Option<usize>,
    /// Addresses of pages that were read.
    read: Vec<String>,
}

pub struct FakeEngine {
    state: Mutex<State>,
    downloads: std::path::PathBuf,
    /// Held by a test, it keeps a torrent from being taken in.
    gate: tokio::sync::Mutex<()>,
}

impl FakeEngine {
    /// Do something in the middle of the next lookup.
    fn meanwhile(&self, during: During, act: impl FnOnce() + Send + 'static) {
        self.state.lock().meanwhile = Some((during, Box::new(act)));
    }

    fn interrupt(&self, during: During) {
        let mut state = self.state.lock();
        let act = state.meanwhile.take_if(|(when, _)| *when == during);
        drop(state);
        if let Some((_, act)) = act {
            act();
        }
    }

    /// Put a release into the feed. The hash is made from `id`.
    pub fn release(&self, id: u8, title: &str, files: &[(&str, &[u8])]) {
        let hash = format!("{id:02x}").repeat(20);
        let mut state = self.state.lock();
        state.feed.push(FeedEntry {
            title: title.into(),
            source: format!("https://example.org/{hash}.torrent"),
            id: hash.clone(),
            published: Some(i64::from(id)),
            info_hash: Some(hash.clone()),
            ..FeedEntry::default()
        });
        let files = files
            .iter()
            .map(|(name, body)| ((*name).to_owned(), body.to_vec()))
            .collect();
        state.torrents.insert(hash, (title.into(), files));
    }

    /// Let a feed give this many releases and no more.
    pub fn cut_off(&self, longest: usize) {
        self.state.lock().longest = Some(longest);
    }

    /// Put out what was released last at this moment.
    fn published(&self, at: i64) {
        let mut state = self.state.lock();
        state.feed.last_mut().unwrap().published = Some(at);
    }

    fn enter(&self) -> Result<parking_lot::MutexGuard<'_, State>> {
        let state = self.state.lock();
        if state.down {
            bail!("the engine is down");
        }
        Ok(state)
    }
}

#[async_trait]
impl Engine for FakeEngine {
    async fn status(&self) -> Result<EngineStatus> {
        drop(self.enter()?);
        Ok(EngineStatus {
            protected: true,
            ready: true,
            ..EngineStatus::default()
        })
    }

    async fn feed(&self, url: &str) -> Result<Vec<FeedEntry>> {
        if url.starts_with(SITE) {
            return self.listing(url, false).await;
        }
        assert!(url.starts_with(FEED), "{url}");
        self.interrupt(During::Feed);
        let words = url.split_once("?q=").map_or("", |(_, words)| words);
        let words = words.to_lowercase();
        let mut feed = self.enter()?.feed.clone();
        feed.retain(|entry| {
            let title = entry.title.to_lowercase();
            words.split('+').all(|word| title.contains(word))
        });
        if let Some(longest) = self.enter()?.longest {
            feed.sort_by_key(|entry| std::cmp::Reverse(entry.published));
            feed.truncate(longest);
        }
        Ok(feed)
    }

    /// A site with two entries to a page. Its feed is the first page.
    async fn listing(&self, url: &str, later: bool) -> Result<Vec<FeedEntry>> {
        let mut state = self.enter()?;
        state.read.push(url.to_owned());
        if !url.starts_with(SITE) {
            bail!("no such site");
        }
        let page = url.split_once("&p=").map_or("1", |(_, page)| page);
        let page: usize = page.parse()?;
        let mut all = state.feed.clone();
        all.sort_by_key(|entry| std::cmp::Reverse(entry.published));
        let mut pages = all.chunks(2);
        let last = pages.len();
        match pages.nth(page - 1) {
            Some(page) => Ok(page.to_vec()),
            None if state.repeats && last > 0 => Ok(all.chunks(2).last().unwrap().to_vec()),
            None if later => Ok(Vec::new()),
            None => bail!("no such page"),
        }
    }

    async fn inspect(&self, source: &str) -> Result<TorrentInfo> {
        self.interrupt(During::Inspect);
        let hash = source
            .trim_start_matches("https://example.org/")
            .trim_end_matches(".torrent");
        let state = self.enter()?;
        let (name, files) = state.torrents.get(hash).context("no such torrent")?;
        Ok(TorrentInfo {
            info_hash: hash.into(),
            name: name.clone(),
            files: files
                .iter()
                .enumerate()
                .map(|(index, (path, body))| TorrentFile {
                    index,
                    path: path.clone(),
                    size: body.len() as u64,
                })
                .collect(),
        })
    }

    async fn peek(&self, within: &Within) -> Result<Book> {
        let state = self.enter()?;
        let (_, files) = &state.torrents[&within.info_hash];
        let body = files[within.file].1.clone();
        Ok(tsukai_core::chapters::inspect_end(body.len() as u64, body)?)
    }

    /// Everything asked for is there at once.
    async fn add(&self, torrent: &AddTorrent) -> Result<()> {
        self.enter()?.adds += 1;
        drop(self.gate.lock().await);
        let mut state = self.enter()?;
        let (_, files) = &state.torrents[&torrent.info_hash];
        for index in &torrent.files {
            let path = self
                .downloads
                .join(&torrent.info_hash)
                .join(&files[*index].0);
            std::fs::create_dir_all(path.parent().unwrap())?;
            std::fs::write(path, &files[*index].1)?;
        }
        state
            .running
            .insert(torrent.info_hash.clone(), torrent.files.clone());
        Ok(())
    }

    async fn torrents(&self) -> Result<Vec<TorrentStatus>> {
        let state = self.enter()?;
        Ok(state
            .running
            .iter()
            .map(|(hash, files)| {
                let total = files
                    .iter()
                    .map(|index| state.torrents[hash].1[*index].1.len() as u64)
                    .sum();
                TorrentStatus {
                    info_hash: hash.clone(),
                    finished: !state.unshared,
                    total,
                    done: if state.unshared { 0 } else { total },
                    ..TorrentStatus::default()
                }
            })
            .collect())
    }

    async fn remove(&self, info_hash: &str) -> Result<()> {
        self.enter()?.running.remove(info_hash);
        let _ = std::fs::remove_dir_all(self.downloads.join(info_hash));
        Ok(())
    }
}

pub struct Case {
    pub app: Arc<App>,
    pub drive: Arc<FakeDrive>,
    pub engine: Arc<FakeEngine>,
    pub root: i64,
    pub series: i64,
    dir: tempfile::TempDir,
}

impl Case {
    pub fn new(kind: Kind) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tsukai.db")).unwrap();
        let settings = Settings {
            seeding: SeedPolicy::None,
            min_free_bytes: 0,
            ..Settings::default()
        };
        store.set_setting(Settings::KEY, &settings).unwrap();
        let root = store.add_root(FakeDrive::ROOT, "Library", kind).unwrap();
        let series = store.add_series(root, "Harbor", None, now()).unwrap();
        let drive = Arc::new(FakeDrive::new());
        let engine = Arc::new(FakeEngine {
            state: Mutex::default(),
            downloads: dir.path().join("downloads"),
            gate: tokio::sync::Mutex::default(),
        });
        std::fs::create_dir(dir.path().join("downloads")).unwrap();
        let app = Self::boot(store, &drive, &engine);
        Self {
            app,
            drive,
            engine,
            root,
            series,
            dir,
        }
    }

    fn boot(store: Store, drive: &Arc<FakeDrive>, engine: &Arc<FakeEngine>) -> Arc<App> {
        Arc::new(App::new(
            store,
            drive.clone(),
            engine.clone(),
            crate::anilist::AniList::new().unwrap(),
            crate::numbering::AniZip::new().unwrap(),
            engine.downloads.clone(),
            engine.downloads.join("backups"),
        ))
    }

    /// The process dies and comes back: only the database is kept.
    pub fn restart(&mut self) {
        let store = Store::open(&self.dir.path().join("tsukai.db")).unwrap();
        self.app = Self::boot(store, &self.drive, &self.engine);
    }

    pub fn with_source(&self) {
        let mut settings = self.app.settings().unwrap();
        settings.sources = vec![crate::config::Source {
            name: "Site".into(),
            kind: Kind::Anime,
            url: format!("{FEED}?q={{query}}"),
        }];
        let store = &self.app.store;
        store.set_setting(Settings::KEY, &settings).unwrap();
    }

    /// Follow a show nobody has released yet.
    fn wait(&self, waiting: Waiting) -> i64 {
        self.with_source();
        let rule = Rule {
            titles: vec!["Harbor".into()],
            waits: Some(Waiting {
                entry: 7,
                title: "Harbor".into(),
                preset: Preset {
                    groups: vec!["Oak".into(), "Elm".into()],
                    wait_hours: waiting.preset.wait_hours,
                    codecs: vec![Codec::Hevc, Codec::Av1],
                    ..Preset::default()
                },
                ..waiting
            }),
            ..Rule::default()
        };
        self.app
            .store
            .add_follow(self.series, &rule, now())
            .unwrap()
    }

    /// Put out one episode the usual way, some hours ago.
    fn episode(&self, id: u8, title: &str, hours: i64) {
        let file = format!("{title}.mkv");
        self.engine.release(id, title, &[(&file, b"video")]);
        self.engine.published(now() - hours * 3600);
    }

    fn videos(&self) -> Vec<String> {
        let mut paths = self.drive.paths();
        paths.retain(|path| path.ends_with(".mkv"));
        paths
    }

    pub fn follow(&self, rule: Rule) -> i64 {
        let rule = Rule {
            titles: vec!["Harbor".into()],
            feeds: vec![FEED.into()],
            group: Some("Oak".into()),
            ..rule
        };
        self.app
            .store
            .add_follow(self.series, &rule, now())
            .unwrap()
    }

    /// Poll, then work until nothing moves.
    pub async fn run(&self) {
        self.app.feeds.wake();
        watch::poll(&self.app).await.unwrap();
        self.work().await;
    }

    async fn work(&self) {
        for _ in 0..5 {
            both_loops(&self.app).await.unwrap();
        }
    }

    fn states(&self) -> Vec<JobState> {
        let mut jobs = self.app.store.recent_jobs(50).unwrap();
        jobs.sort_by_key(|job| job.id);
        jobs.iter().map(|job| job.state).collect()
    }

    fn events(&self, kind: EventKind) -> Vec<String> {
        let events = self.app.store.events(50).unwrap();
        events
            .into_iter()
            .filter(|event| event.kind == kind)
            .map(|event| event.text)
            .collect()
    }
}

fn season_three() -> Rule {
    Rule {
        season: Some(3),
        ..Rule::default()
    }
}

fn manga() -> Rule {
    Rule {
        kind: Kind::Manga,
        ..Rule::default()
    }
}

/// A comic whose pages say which chapters they are from.
fn comic(pages: &[&str]) -> Vec<u8> {
    use std::io::Write as _;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for page in pages {
        zip.start_file(*page, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"page").unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[tokio::test]
async fn an_episode_goes_from_the_feed_to_drive_once() {
    let case = Case::new(Kind::Anime);
    case.follow(season_three());
    case.engine.release(
        1,
        "[Oak] Harbor - S03E12 [1080p]",
        &[
            ("[Oak] Harbor - S03E12 [1080p].mkv", b"video"),
            ("[Oak] Harbor - S03E12 [1080p].en.ass", b"subtitle"),
            ("readme.txt", b"hello"),
        ],
    );
    case.engine
        .release(2, "[Elm] Harbor - S03E13 [1080p]", &[("a.mkv", b"x")]);
    case.run().await;
    case.run().await;
    assert_eq!(
        case.drive.paths(),
        [
            "Harbor/",
            "Harbor/Season 03/",
            "Harbor/Season 03/[Oak] Harbor - S03E12 [1080p].en.ass",
            "Harbor/Season 03/[Oak] Harbor - S03E12 [1080p].mkv",
        ]
    );
    assert_eq!(case.drive.uploads(), 2);
    assert_eq!(case.states(), [JobState::Cleaned]);
    assert_eq!(case.events(EventKind::Filed), ["Harbor S03E12"]);
    // Shared for as long as asked, which was not at all.
    assert!(
        std::fs::read_dir(&case.app.downloads)
            .unwrap()
            .next()
            .is_none()
    );
}

/// The process dies at each step in turn, and nothing is lost or done twice.
#[tokio::test]
async fn a_crash_at_any_step_changes_nothing_in_the_end() {
    for step in ["entry", "children", "create_folder", "upload", "none"] {
        for skipped in 0..3 {
            let mut case = Case::new(Kind::Anime);
            case.follow(season_three());
            case.engine.release(
                1,
                "[Oak] Harbor - S03E12",
                &[("[Oak] Harbor - S03E12.mkv", b"video")],
            );
            watch::poll(&case.app).await.unwrap();
            for _ in 0..skipped {
                both_loops(&case.app).await.unwrap();
            }
            case.drive.fail_next(step);
            both_loops(&case.app).await.unwrap();
            case.restart();
            // The wait after a failure is over.
            for job in case.app.store.open_jobs().unwrap() {
                if job.error.is_some() {
                    case.app.store.set_job(job.id, job.state, now()).unwrap();
                }
            }
            case.run().await;
            // A leftover failure hits a later call, so once more.
            for job in case.app.store.open_jobs().unwrap() {
                case.app.store.set_job(job.id, job.state, now()).unwrap();
            }
            case.run().await;
            assert_eq!(case.drive.uploads(), 1, "{step} after {skipped}");
            assert_eq!(case.states(), [JobState::Cleaned], "{step} after {skipped}");
        }
    }
}

/// The head of a Matroska file with this identity, whose chapters are played
/// from the files with these.
fn matroska(own: u8, links: &[u8]) -> Vec<u8> {
    let element = |id: &[u8], data: &[u8]| {
        let size = (data.len() as u64 | 1 << 56).to_be_bytes();
        [id, &size, data].concat()
    };
    let atoms = links.iter().map(|link| {
        let link = element(&[0x6E, 0x67], &[*link; 16]);
        element(&[0xB6], &link)
    });
    let ordered = element(&[0x45, 0xDD], &[1]);
    let edition = element(
        &[0x45, 0xB9],
        &[ordered, atoms.flatten().collect()].concat(),
    );
    let info = element(&[0x73, 0xA4], &[own; 16]);
    let segment = [
        element(&[0x15, 0x49, 0xA9, 0x66], &info),
        element(&[0x10, 0x43, 0xA7, 0x70], &edition),
    ];
    [
        element(&[0x1A, 0x45, 0xDF, 0xA3], b""),
        element(&[0x18, 0x53, 0x80, 0x67], &segment.concat()),
    ]
    .concat()
}

/// An episode that keeps its opening in a file of its own is only whole with
/// it, wherever that lies in the torrent, and whatever goes wrong on the way.
#[tokio::test]
async fn an_opening_that_episodes_link_to_comes_along() {
    let (one, opening) = (matroska(1, &[7]), matroska(7, &[]));
    for step in ["entry", "children", "create_folder", "upload", "none"] {
        for skipped in 0..5 {
            let mut case = Case::new(Kind::Anime);
            case.follow(season_three());
            case.engine.release(
                1,
                "[Oak] Harbor S03 (Batch)",
                &[
                    ("Extras/[Oak] Harbor - NCOP.mkv", &opening),
                    ("Extras/[Oak] Harbor - Trailer.mkv", b"trailer"),
                    ("[Oak] Harbor - S03E01.mkv", &one),
                    ("[Oak] Harbor - S03E02.mkv", b"whole"),
                ],
            );
            watch::poll(&case.app).await.unwrap();
            for _ in 0..skipped {
                both_loops(&case.app).await.unwrap();
            }
            case.drive.fail_next(step);
            both_loops(&case.app).await.unwrap();
            case.restart();
            for _ in 0..2 {
                for job in case.app.store.open_jobs().unwrap() {
                    case.app.store.set_job(job.id, job.state, now()).unwrap();
                }
                case.run().await;
            }
            assert_eq!(
                case.drive.paths(),
                [
                    "Harbor/",
                    "Harbor/Season 03/",
                    "Harbor/Season 03/[Oak] Harbor - NCOP.mkv",
                    "Harbor/Season 03/[Oak] Harbor - S03E01.mkv",
                    "Harbor/Season 03/[Oak] Harbor - S03E02.mkv",
                ],
                "{step} after {skipped}"
            );
            assert_eq!(case.drive.uploads(), 3, "{step} after {skipped}");
            assert_eq!(case.states(), [JobState::Cleaned], "{step} after {skipped}");
            // It is no episode and no film, now and after a scan.
            let store = &case.app.store;
            let items = || store.library(case.series).unwrap().len();
            assert_eq!(items(), 2);
            crate::upkeep::scan_all(&case.app).await.unwrap();
            assert_eq!(items(), 2);
        }
    }
}

/// Put a file into the library by hand, folders and all.
async fn by_hand(case: &Case, path: &str, body: &[u8]) {
    use tsukai_drive::Drive as _;
    let mut at = FakeDrive::ROOT.to_owned();
    let (folders, name) = path.rsplit_once('/').unwrap();
    for folder in folders.split('/') {
        let there = case.drive.children(&at).await.unwrap();
        at = match there.into_iter().find(|entry| entry.name == folder) {
            Some(entry) => entry.uid,
            None => case.drive.create_folder(&at, folder).await.unwrap(),
        };
    }
    let from = case.dir.path().join("by-hand");
    std::fs::write(&from, body).unwrap();
    case.drive.upload(&at, name, &from).await.unwrap();
}

/// Episodes that came before Tsukai lack an opening. One lies in another
/// folder, the other has to be downloaded, and a third fits nothing.
#[tokio::test]
async fn openings_the_library_lacks_are_found_moved_and_fetched() {
    for step in ["entry", "children", "upload", "none"] {
        let mut case = Case::new(Kind::Anime);
        by_hand(
            &case,
            "Harbor/Season 01/Harbor - S01E01.mkv",
            &matroska(1, &[7]),
        )
        .await;
        by_hand(
            &case,
            "Harbor/Season 01/Harbor - S01E02.mkv",
            &matroska(2, &[7, 8]),
        )
        .await;
        by_hand(
            &case,
            "Harbor/Season 01/Harbor - S01E03.mkv",
            &matroska(3, &[]),
        )
        .await;
        by_hand(&case, "Harbor/Extras/Harbor - OP.mkv", &matroska(7, &[])).await;
        crate::upkeep::scan_all(&case.app).await.unwrap();
        assert!(crate::openings::gaps(&case.app).unwrap().is_empty());
        assert_eq!(case.app.store.unread_heads().unwrap().len(), 4);
        // What could not be read is read in the next round.
        case.drive.fail_next("read");
        crate::openings::read(&case.app).await.unwrap();
        assert_eq!(case.app.store.unread_heads().unwrap().len(), 1);
        crate::openings::read(&case.app).await.unwrap();
        assert!(case.app.store.unread_heads().unwrap().is_empty());

        let gaps = crate::openings::gaps(&case.app).unwrap();
        assert_eq!(gaps.len(), 1);
        let gap = &gaps[0];
        assert_eq!(
            (gap.folder.as_str(), gap.episodes, gap.gone),
            ("Season 01", 2, 1)
        );
        assert_eq!(gap.near.len(), 1);
        let series = case.app.store.series(gap.series).unwrap().unwrap();
        assert_eq!(crate::openings::bring(&case.app, &series).await.unwrap(), 1);
        assert_eq!(crate::openings::bring(&case.app, &series).await.unwrap(), 0);
        let gaps = crate::openings::gaps(&case.app).unwrap();
        assert_eq!(
            (gaps[0].episodes, gaps[0].gone, gaps[0].near.len()),
            (1, 1, 0)
        );

        case.engine
            .release(1, "[Oak] Harbor", &[("[Oak] Harbor - 01.mkv", b"video")]);
        let whole = format!("https://example.org/{}.torrent", "01".repeat(20));
        let refused = crate::openings::fetch(&case.app, &series, &whole, "").await;
        assert!(refused.is_err());
        let (ending, other) = (matroska(8, &[]), matroska(9, &[]));
        case.engine.release(
            2,
            "[Oak] Harbor (Batch)",
            &[
                ("[Oak] Harbor - 01.mkv", b"video"),
                ("Extras/[Oak] Harbor - ED.mkv", &ending),
                ("Extras/[Oak] Harbor - ED2.mkv", &other),
            ],
        );
        let batch = format!("https://example.org/{}.torrent", "02".repeat(20));
        let count = crate::openings::fetch(&case.app, &series, &batch, "").await;
        assert_eq!(count.unwrap(), 2);
        both_loops(&case.app).await.unwrap();
        both_loops(&case.app).await.unwrap();
        case.drive.fail_next(step);
        both_loops(&case.app).await.unwrap();
        case.restart();
        for _ in 0..2 {
            for job in case.app.store.open_jobs().unwrap() {
                case.app.store.set_job(job.id, job.state, now()).unwrap();
            }
            case.run().await;
        }
        assert_eq!(
            case.videos(),
            [
                "Harbor/Season 01/Harbor - OP.mkv",
                "Harbor/Season 01/Harbor - S01E01.mkv",
                "Harbor/Season 01/Harbor - S01E02.mkv",
                "Harbor/Season 01/Harbor - S01E03.mkv",
                "Harbor/Season 01/[Oak] Harbor - ED.mkv",
            ],
            "{step}"
        );
        assert_eq!(case.states(), [JobState::Cleaned], "{step}");
        crate::upkeep::scan_all(&case.app).await.unwrap();
        crate::openings::read(&case.app).await.unwrap();
        assert!(crate::openings::gaps(&case.app).unwrap().is_empty());
        assert_eq!(case.app.store.library(series.id).unwrap().len(), 3);
    }
}

/// An opening two folders need stays where it is used, and is not moved to and
/// fro between them.
#[tokio::test]
async fn an_opening_in_use_is_not_moved_away() {
    let case = Case::new(Kind::Anime);
    by_hand(
        &case,
        "Harbor/Season 01/Harbor - S01E01.mkv",
        &matroska(1, &[7]),
    )
    .await;
    by_hand(&case, "Harbor/Season 01/Harbor - OP.mkv", &matroska(7, &[])).await;
    by_hand(
        &case,
        "Harbor/Season 02/Harbor - S02E01.mkv",
        &matroska(2, &[7]),
    )
    .await;
    crate::upkeep::scan_all(&case.app).await.unwrap();
    crate::openings::read(&case.app).await.unwrap();
    let gaps = crate::openings::gaps(&case.app).unwrap();
    assert_eq!(gaps.len(), 1);
    let gap = &gaps[0];
    assert_eq!(gap.folder, "Season 02");
    assert_eq!((gap.gone, gap.shared, gap.near.len()), (0, 0, 0));
    assert_eq!(gap.strays.len(), 1);
}

/// Episodes in a folder of their own go to the files they are played with when
/// others are played with those as well, unless that folder has them already.
#[tokio::test]
async fn episodes_apart_from_their_opening_are_moved_to_it() {
    for step in ["children", "move_to", "scan", "none"] {
        let case = Case::new(Kind::Anime);
        for (path, body) in [
            ("Harbor/Harbor - OP.mkv", matroska(7, &[])),
            ("Harbor/Harbor - 02.mkv", matroska(2, &[7])),
            ("Harbor/Harbor - 03.mkv", matroska(3, &[7])),
            ("Harbor/Batch/Harbor - 01.mkv", matroska(1, &[7])),
            ("Harbor/Batch/Harbor - 01.en.ass", b"text".to_vec()),
            ("Harbor/Batch/Harbor - 02 (v2).mkv", matroska(4, &[7])),
            ("Harbor/Batch/Harbor - 04.mkv", matroska(5, &[7, 8])),
        ] {
            by_hand(&case, path, &body).await;
        }
        crate::upkeep::scan_all(&case.app).await.unwrap();
        crate::openings::read(&case.app).await.unwrap();
        let gaps = crate::openings::gaps(&case.app).unwrap();
        assert_eq!(gaps.len(), 1);
        let gap = &gaps[0];
        assert_eq!((gap.folder.as_str(), gap.episodes), ("Batch", 3));
        let strays: Vec<_> = gap
            .strays
            .iter()
            .map(|one| (&*one.name, &*one.to))
            .collect();
        assert_eq!(strays, [("Harbor - 01.mkv", "")]);
        // Of the other two, one lacks a file nobody has.
        assert_eq!((gap.gone, gap.shared, gap.near.len()), (1, 1, 0));

        let series = case.app.store.series(gap.series).unwrap().unwrap();
        case.drive.fail_next(step);
        let first = crate::openings::bring(&case.app, &series).await;
        assert_eq!(first.is_ok(), step == "none", "{step}");
        crate::upkeep::scan_all(&case.app).await.unwrap();
        let again = crate::openings::bring(&case.app, &series).await.unwrap();
        assert_eq!(again, usize::from(matches!(step, "children" | "move_to")));
        let paths = case.drive.paths();
        for path in ["Harbor/Harbor - 01.mkv", "Harbor/Harbor - 01.en.ass"] {
            assert!(paths.iter().any(|own| own == path), "{step}: {paths:?}");
        }
        let gaps = crate::openings::gaps(&case.app).unwrap();
        assert_eq!((gaps[0].episodes, gaps[0].strays.len()), (2, 0));
    }
}

/// Without a link, an opening stays where it is.
#[tokio::test]
async fn an_opening_nothing_links_to_is_left_out() {
    let case = Case::new(Kind::Anime);
    case.follow(season_three());
    case.engine.release(
        1,
        "[Oak] Harbor S03 (Batch)",
        &[
            ("[Oak] Harbor - NCOP.mkv", &matroska(7, &[])),
            ("[Oak] Harbor - S03E01.mkv", &matroska(1, &[])),
        ],
    );
    case.run().await;
    assert_eq!(
        case.videos(),
        ["Harbor/Season 03/[Oak] Harbor - S03E01.mkv"]
    );
}

/// One round of both loops the service has for its jobs.
async fn both_loops(app: &App) -> anyhow::Result<()> {
    pipeline::upload_finished(app).await?;
    pipeline::advance(app).await
}

/// Cancelled while its file is on the way to Drive: the file does not arrive,
/// and nothing brings the job back.
#[tokio::test]
async fn a_job_cancelled_during_its_upload_stays_cancelled() {
    let mut case = Case::new(Kind::Anime);
    case.follow(season_three());
    let pack = [
        ("[Oak] Harbor - S03E12.mkv", b"video" as &[u8]),
        ("[Oak] Harbor - S03E13.mkv", b"video"),
    ];
    case.engine.release(1, "[Oak] Harbor S03 (Batch)", &pack);
    watch::poll(&case.app).await.unwrap();
    case.drive.stall_uploads(true);
    let app = case.app.clone();
    let work = tokio::spawn(async move {
        for _ in 0..3 {
            both_loops(&app).await.unwrap();
        }
    });
    case.drive.stalled().await;
    assert_eq!(case.states(), [JobState::Uploading]);
    // One that waits meanwhile is cancelled before its turn.
    let title = "[Oak] Harbor - S03E14";
    case.engine
        .release(2, title, &[("[Oak] Harbor - S03E14.mkv", b"video")]);
    case.app.feeds.wake();
    watch::poll(&case.app).await.unwrap();
    pipeline::cancel(&case.app, 2).await.unwrap();

    pipeline::cancel(&case.app, 1).await.unwrap();
    let patience = std::time::Duration::from_secs(10);
    tokio::time::timeout(patience, work).await.unwrap().unwrap();
    // The library is free again.
    assert!(case.app.shelf.try_lock().is_ok());
    assert!(case.app.uploading.lock().is_none());

    case.drive.stall_uploads(false);
    case.run().await;
    case.restart();
    case.run().await;
    assert_eq!(case.states(), [JobState::Cancelled, JobState::Cancelled]);
    assert_eq!(case.drive.uploads(), 0);
    assert_eq!(case.engine.state.lock().adds, 1);
    assert!(case.events(EventKind::Held).is_empty());
}

/// A large file takes hours. The library can be read and renamed meanwhile, and
/// the other downloads go on.
#[tokio::test]
async fn an_upload_keeps_nothing_else_waiting() {
    let case = Case::new(Kind::Anime);
    case.follow(season_three());
    let release = |number: u8, title: &str| {
        let file = format!("{title}.mkv");
        case.engine.release(number, title, &[(&file, b"video")]);
    };
    release(1, "[Oak] Harbor - S03E12");
    watch::poll(&case.app).await.unwrap();
    pipeline::advance(&case.app).await.unwrap();
    pipeline::advance(&case.app).await.unwrap();
    assert_eq!(case.states(), [JobState::Uploading]);
    case.drive.stall_uploads(true);
    let app = case.app.clone();
    let upload = tokio::spawn(async move { pipeline::upload_finished(&app).await });
    case.drive.stalled().await;

    // Its folder is there already, and stays the folder of this series.
    let series = case.app.store.all_series().unwrap().len();
    let patience = std::time::Duration::from_secs(5);
    let scan = crate::upkeep::scan_all(&case.app);
    tokio::time::timeout(patience, scan).await.unwrap().unwrap();
    assert_eq!(case.app.store.all_series().unwrap().len(), series);
    release(2, "[Oak] Harbor - S03E13");
    case.app.feeds.wake();
    watch::poll(&case.app).await.unwrap();
    for _ in 0..2 {
        let step = pipeline::advance(&case.app);
        tokio::time::timeout(patience, step).await.unwrap().unwrap();
    }
    assert_eq!(case.states(), [JobState::Uploading, JobState::Uploading]);
    // What may put a folder in the trash has to wait.
    assert!(case.app.folders.try_lock().is_err());

    case.drive.stall_uploads(false);
    upload.await.unwrap().unwrap();
    assert!(case.app.folders.try_lock().is_ok());
    case.run().await;
    assert_eq!(case.states(), [JobState::Cleaned, JobState::Cleaned]);
    assert_eq!(case.drive.uploads(), 2);
    assert_eq!(case.app.store.files(case.series).unwrap().len(), 2);
    assert!(case.events(EventKind::Held).is_empty());
}

/// An episode does not wait for the whole show before it.
#[tokio::test]
async fn a_small_download_goes_up_between_the_files_of_a_large_one() {
    let case = Case::new(Kind::Anime);
    case.follow(season_three());
    let name = |number: u8| format!("[Oak] Harbor - S03E{number:02}.mkv");
    let names = [1, 2, 3, 4].map(name);
    let long = vec![b'x'; 4000];
    let files: Vec<(&str, &[u8])> = names
        .iter()
        .map(|n| (n.as_str(), long.as_slice()))
        .collect();
    let engine = &case.engine;
    engine.release(1, "[Oak] Harbor - S03 [Batch]", &files);
    watch::poll(&case.app).await.unwrap();
    for _ in 0..2 {
        pipeline::advance(&case.app).await.unwrap();
    }
    case.drive.stall_uploads(true);
    let app = case.app.clone();
    let upload = tokio::spawn(async move { pipeline::upload_finished(&app).await });
    case.drive.stalled().await;
    engine.release(2, "[Oak] Harbor - S03E09", &[(&name(9), b"short")]);
    case.app.feeds.wake();
    watch::poll(&case.app).await.unwrap();
    for _ in 0..2 {
        pipeline::advance(&case.app).await.unwrap();
    }
    case.drive.stall_uploads(false);
    upload.await.unwrap().unwrap();

    let filed: Vec<String> = case.events(EventKind::Filed);
    assert_eq!(filed.len(), 3, "{filed:?}");
    assert!(
        filed.iter().any(|text| text.ends_with("3 new files")),
        "{filed:?}"
    );
    assert_eq!(case.drive.uploads(), 5);
    case.run().await;
    assert_eq!(case.states(), [JobState::Cleaned, JobState::Cleaned]);
}

/// Without its library a download has nowhere to go, wherever it stands.
#[tokio::test]
async fn downloads_for_a_removed_library_are_given_up() {
    for steps in 0..3 {
        let case = Case::new(Kind::Anime);
        case.follow(season_three());
        let title = "[Oak] Harbor - S03E12";
        case.engine
            .release(1, title, &[("[Oak] Harbor - S03E12.mkv", b"video")]);
        watch::poll(&case.app).await.unwrap();
        for _ in 0..steps {
            both_loops(&case.app).await.unwrap();
        }
        let (root, series) = case.app.store.remove_root(case.root).unwrap().unwrap();
        assert_eq!((root.name.as_str(), series), ("Library", 1));
        assert!(case.app.store.remove_root(case.root).unwrap().is_none());
        case.work().await;
        assert_eq!(case.states(), [JobState::Cancelled], "after {steps}");
        assert!(case.engine.state.lock().running.is_empty());
        assert_eq!(case.drive.uploads(), 0);
        // Nothing is left to say about it.
        crate::upkeep::scan_all(&case.app).await.unwrap();
        assert!(case.states().is_empty());
    }
}

#[tokio::test]
async fn a_library_that_works_does_not_hide_one_that_fails() {
    let case = Case::new(Kind::Anime);
    let root = FakeDrive::ROOT;
    let folder = case.drive.create_folder(root, "Attic").await.unwrap();
    let store = &case.app.store;
    let attic = store.add_root(&folder, "Attic", Kind::Manga).unwrap();
    // The first by name is read first.
    case.drive.fail_next("scan");
    crate::upkeep::scan_all(&case.app).await.unwrap();
    let errors = case.app.health.lock().scan_errors.clone();
    assert_eq!(errors.keys().copied().collect::<Vec<_>>(), [attic]);
    assert!(errors[&attic].starts_with("Attic: "), "{errors:?}");
    // It is tried again long before the next round.
    case.drive.fail_next("scan");
    crate::upkeep::scan_failed(&case.app).await.unwrap();
    assert_eq!(case.app.health.lock().scan_errors.len(), 1);
    crate::upkeep::scan_failed(&case.app).await.unwrap();
    assert!(case.app.health.lock().scan_errors.is_empty());
}

/// Cancelled while the engine still looks for the torrent.
#[tokio::test]
async fn a_job_cancelled_before_the_engine_has_it_is_taken_out_again() {
    let case = Case::new(Kind::Anime);
    case.follow(season_three());
    let title = "[Oak] Harbor - S03E12";
    case.engine
        .release(1, title, &[("[Oak] Harbor - S03E12.mkv", b"video")]);
    watch::poll(&case.app).await.unwrap();
    let gate = case.engine.gate.lock().await;
    let app = case.app.clone();
    let work = tokio::spawn(async move { both_loops(&app).await });
    while case.engine.state.lock().adds == 0 {
        tokio::task::yield_now().await;
    }
    pipeline::cancel(&case.app, 1).await.unwrap();
    drop(gate);
    work.await.unwrap().unwrap();
    assert_eq!(case.states(), [JobState::Cancelled]);
    assert!(case.engine.state.lock().running.is_empty());
}

/// One that seeds for weeks does not change, while others come and go.
#[tokio::test]
async fn an_open_job_stays_in_the_queue_however_old_it_is() {
    let case = Case::new(Kind::Anime);
    case.follow(season_three());
    for number in 1..=4 {
        let title = format!("[Oak] Harbor - S03E0{number}");
        let file = format!("{title}.mkv");
        case.engine.release(number, &title, &[(&file, b"video")]);
    }
    watch::poll(&case.app).await.unwrap();
    let store = &case.app.store;
    store.set_job(1, JobState::Seeding, 10).unwrap();
    for id in 2..=4 {
        store.set_job(id, JobState::Cleaned, 10 + id).unwrap();
    }
    let ids = |over| {
        let jobs = store.recent_jobs(over).unwrap();
        jobs.iter().map(|job| job.id).collect::<Vec<_>>()
    };
    assert_eq!(ids(2), [4, 3, 1]);
    assert_eq!(ids(0), [1]);
}

/// Neither a pause nor another rule brings back what the owner cancelled.
#[tokio::test]
async fn what_was_cancelled_does_not_come_back_by_itself() {
    let case = Case::new(Kind::Anime);
    let id = case.follow(season_three());
    let title = "[Oak] Harbor - S03E12";
    case.engine
        .release(1, title, &[("[Oak] Harbor - S03E12.mkv", b"video")]);
    watch::poll(&case.app).await.unwrap();
    pipeline::cancel(&case.app, 1).await.unwrap();

    let rule = case.app.store.follow(id).unwrap().unwrap().rule;
    for enabled in [false, true] {
        case.app.store.update_follow(id, &rule, enabled).unwrap();
        case.run().await;
    }
    assert_eq!(case.states(), [JobState::Cancelled]);

    let other = Rule {
        corrections: !rule.corrections,
        ..rule
    };
    case.app.store.update_follow(id, &other, true).unwrap();
    case.run().await;
    assert_eq!(case.states(), [JobState::Cancelled]);

    // A new follow is a new wish.
    case.app.store.remove_follow(id).unwrap();
    case.follow(season_three());
    case.run().await;
    assert_eq!(case.states(), [JobState::Cleaned]);
}

#[tokio::test]
async fn filed_but_not_noted_is_found_again() {
    let mut case = Case::new(Kind::Anime);
    case.follow(season_three());
    case.engine.release(
        1,
        "[Oak] Harbor - S03E12",
        &[("[Oak] Harbor - S03E12.mkv", b"video")],
    );
    // As an upload that arrived just before the power went.
    let series = case
        .drive
        .create_folder(FakeDrive::ROOT, "Harbor")
        .await
        .unwrap();
    let season = case
        .drive
        .create_folder(&series, "Season 03")
        .await
        .unwrap();
    let local = case.dir.path().join("video");
    std::fs::write(&local, b"video").unwrap();
    case.drive
        .upload(&season, "[Oak] Harbor - S03E12.mkv", &local)
        .await
        .unwrap();
    case.restart();
    case.run().await;
    assert_eq!(case.drive.uploads(), 1);
    assert_eq!(case.states(), [JobState::Cleaned]);
}

#[tokio::test]
async fn a_corrected_episode_replaces_the_first_and_keeps_its_id() {
    let case = Case::new(Kind::Anime);
    case.follow(season_three());
    case.engine.release(
        1,
        "[Oak] Harbor - S03E12",
        &[("[Oak] Harbor - S03E12.mkv", b"video")],
    );
    case.run().await;
    let before = case.app.store.files(case.series).unwrap()[0].uid.clone();
    case.engine.release(
        2,
        "[Oak] Harbor - S03E12v2",
        &[("[Oak] Harbor - S03E12v2.mkv", b"better video")],
    );
    case.run().await;
    let files = case.app.store.files(case.series).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(
        (files[0].uid.as_str(), files[0].version),
        (before.as_str(), 2)
    );
    assert_eq!(case.drive.content(&before), b"better video");
    assert!(case.drive.trashed().is_empty());
}

#[tokio::test]
async fn signed_out_of_proton_downloads_wait_and_one_mail_goes_out() {
    let case = Case::new(Kind::Anime);
    case.follow(season_three());
    case.drive.sign_out(true);
    case.engine.release(
        1,
        "[Oak] Harbor - S03E12",
        &[("[Oak] Harbor - S03E12.mkv", b"video")],
    );
    case.run().await;
    case.run().await;
    assert_eq!(case.states(), [JobState::Uploading]);
    assert_eq!(case.events(EventKind::Proton).len(), 1);
    case.drive.sign_out(false);
    case.run().await;
    assert_eq!(case.states(), [JobState::Cleaned]);
}

#[tokio::test]
async fn what_nobody_shares_is_told_once_and_given_up_together() {
    let mut case = Case::new(Kind::Anime);
    let follow = case.follow(season_three());
    case.engine.state.lock().unshared = true;
    for number in 1..=3 {
        let title = format!("[Oak] Harbor - S03E{number:02}");
        let file = format!("{title}.mkv");
        case.engine.release(number, &title, &[(&file, b"video")]);
    }
    case.run().await;
    assert_eq!(case.states(), [JobState::Downloading; 3]);
    assert!(case.events(EventKind::Held).is_empty());

    let jobs = case.app.store.open_jobs().unwrap();
    let ids: Vec<i64> = jobs.iter().map(|job| job.id).collect();
    for id in &ids {
        let begun = now() - 4000;
        case.app
            .store
            .set_job(*id, JobState::Downloading, begun)
            .unwrap();
    }
    case.work().await;
    case.restart();
    case.work().await;
    let told = case.events(EventKind::Held);
    assert_eq!(told.len(), 1);
    assert!(
        told[0].starts_with("Harbor: nobody seems to share 3 downloads."),
        "{told:?}"
    );

    pipeline::cancel_all(&case.app, &ids, true).await.unwrap();
    assert_eq!(case.states(), [JobState::Cancelled; 3]);
    assert!(
        case.app
            .store
            .follows()
            .unwrap()
            .iter()
            .all(|own| own.id != follow)
    );
}

#[tokio::test]
async fn uploads_go_on_while_the_engine_is_away() {
    let case = Case::new(Kind::Anime);
    case.follow(season_three());
    case.engine.release(
        1,
        "[Oak] Harbor - S03E12",
        &[("[Oak] Harbor - S03E12.mkv", b"video")],
    );
    watch::poll(&case.app).await.unwrap();
    both_loops(&case.app).await.unwrap();
    both_loops(&case.app).await.unwrap();
    assert_eq!(case.states(), [JobState::Uploading]);
    case.engine.state.lock().down = true;
    case.work().await;
    assert_eq!(case.states(), [JobState::Seeding]);
    case.engine.state.lock().down = false;
    case.work().await;
    assert_eq!(case.states(), [JobState::Cleaned]);
}

#[tokio::test]
async fn a_growing_batch_gives_only_its_new_chapter() {
    let case = Case::new(Kind::Manga);
    case.follow(manga());
    let page = comic(&["001.jpg"]);
    case.engine.release(
        1,
        "Harbor 001-002 (Digital) (Oak)",
        &[
            ("Harbor 001 (Digital) (Oak).cbz", &page),
            ("Harbor 002 (Digital) (Oak).cbz", &page),
        ],
    );
    case.run().await;
    assert_eq!(case.drive.uploads(), 2);
    case.engine.release(
        2,
        "Harbor 001-003 (Digital) (Oak)",
        &[
            ("Harbor 001 (Digital) (Oak).cbz", &page),
            ("Harbor 002 (Digital) (Oak).cbz", &page),
            ("Harbor 003 (Digital) (Oak).cbz", &page),
        ],
    );
    case.run().await;
    assert_eq!(case.drive.uploads(), 3);
    assert_eq!(
        case.events(EventKind::Filed),
        ["Harbor chapter 3", "Harbor: 2 new files"]
    );
}

#[tokio::test]
async fn a_volume_waits_for_an_answer_and_then_replaces_its_chapters() {
    let case = Case::new(Kind::Manga);
    case.follow(Rule {
        volumes: VolumePolicy::Ask,
        ..manga()
    });
    let page = comic(&["001.jpg"]);
    case.engine.release(
        1,
        "Harbor 001-003 (Digital) (Oak)",
        &[
            ("Harbor 001 (Digital) (Oak).cbz", &page),
            ("Harbor 002 (Digital) (Oak).cbz", &page),
            ("Harbor 003 (Digital) (Oak).cbz", &page),
        ],
    );
    case.run().await;
    let volume = comic(&["Harbor - c001 - p001.jpg", "Harbor - c002 - p020.jpg"]);
    case.engine.release(
        2,
        "Harbor v01 (Digital) (Oak)",
        &[("Harbor v01 (Digital) (Oak).cbz", &volume)],
    );
    case.run().await;
    case.run().await;
    let open = case.app.store.open_decisions().unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(case.drive.uploads(), 3);

    // What it covers can be known before anything is downloaded.
    let covers = watch::covers(&case.app, open[0].id, &Item::Volume(1));
    let chapters = ["1", "2"].map(|number| Item::Chapter(number.into()));
    let covers = covers.await.unwrap();
    assert_eq!(
        (&covers.chapters[..], &covers.here[..]),
        (&chapters[..], &chapters[..])
    );
    let other = watch::covers(&case.app, open[0].id, &Item::Volume(2)).await;
    assert!(other.is_err());
    case.work().await;
    assert_eq!(case.drive.uploads(), 3);

    watch::decide(&case.app, open[0].id, "replace")
        .await
        .unwrap();
    assert!(watch::decide(&case.app, open[0].id, "keep").await.is_err());
    case.work().await;
    assert_eq!(
        case.drive.paths(),
        [
            "Harbor/",
            "Harbor/Harbor 003 (Digital) (Oak).cbz",
            "Harbor/Harbor v01 (Digital) (Oak).cbz",
        ]
    );
    assert_eq!(case.drive.trashed().len(), 2);
}

#[tokio::test]
async fn chapters_of_another_length_are_not_the_ones_in_a_volume() {
    let mut case = Case::new(Kind::Manga);
    case.follow(Rule {
        volumes: VolumePolicy::Replace,
        ..manga()
    });
    let pages = |chapter: u32, count: u32| -> Vec<String> {
        (0..count)
            .map(|page| format!("Harbor - c{chapter:03} - p{page:03}.jpg"))
            .collect()
    };
    let book = |names: Vec<String>| comic(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let (one, two) = (book(pages(1, 20)), book(pages(2, 40)));
    case.engine.release(
        1,
        "Harbor 001-002 (Digital) (Oak)",
        &[
            ("Harbor 001 (Digital) (Oak).cbz", &one),
            ("Harbor 002 (Digital) (Oak).cbz", &two),
        ],
    );
    case.run().await;
    // The second chapter in the volume is half as long as the one here.
    let volume = book([pages(1, 21), pages(2, 20)].concat());
    case.engine.release(
        2,
        "Harbor v01 (Digital) (Oak)",
        &[("Harbor v01 (Digital) (Oak).cbz", &volume)],
    );
    case.run().await;
    case.restart();
    case.run().await;
    assert!(case.drive.trashed().is_empty());
    assert_eq!(case.drive.uploads(), 3);
    let open = case.app.store.open_decisions().unwrap();
    assert_eq!(open.len(), 1);
    watch::decide(&case.app, open[0].id, "replace")
        .await
        .unwrap();
    assert_eq!(case.drive.trashed().len(), 2);
    assert!(case.app.store.open_decisions().unwrap().is_empty());
}

#[tokio::test]
async fn chapters_that_are_in_a_volume_are_not_fetched_again() {
    let case = Case::new(Kind::Manga);
    let page = comic(&["001.jpg"]);
    let release = |number: u32, title: &str, names: &[&str]| {
        let files: Vec<(&str, &[u8])> = names.iter().map(|name| (*name, &page[..])).collect();
        case.engine.release(number as _, title, &files);
    };
    case.follow(manga());
    release(
        1,
        "Harbor v01-02 (Digital) (Oak)",
        &[
            "Harbor v01 (Digital) (Oak).cbz",
            "Harbor v02 (Digital) (Oak).cbz",
        ],
    );
    // Nothing is there that a volume could replace, so nobody is asked.
    case.run().await;
    assert_eq!(case.drive.uploads(), 2);
    assert!(case.app.store.open_decisions().unwrap().is_empty());
    release(
        2,
        "Harbor v01 + 008-012 (Digital) (Oak)",
        &[
            "Harbor v01 (Digital) (Oak).cbz",
            "Harbor 008 (Digital) (Oak).cbz",
            "Harbor 012 (Digital) (Oak).cbz",
        ],
    );
    case.run().await;
    assert_eq!(case.drive.uploads(), 2);
    // Only a person can tell where the volumes end.
    let open = case.app.store.open_decisions().unwrap();
    assert_eq!(open.len(), 1);
    assert!(
        watch::decide(&case.app, open[0].id, "replace")
            .await
            .is_err()
    );
    watch::decide(&case.app, open[0].id, "12").await.unwrap();
    case.run().await;
    assert_eq!(case.drive.uploads(), 3);
    assert!(case.app.store.open_decisions().unwrap().is_empty());
    release(
        3,
        "Harbor v01-02 + 013-014 (Digital) (Oak)",
        &[
            "Harbor v02 (Digital) (Oak).cbz",
            "Harbor 013 (Digital) (Oak).cbz",
            "Harbor 014 (Digital) (Oak).cbz",
        ],
    );
    case.run().await;
    assert_eq!(case.drive.uploads(), 5);
}

#[tokio::test]
async fn one_release_is_one_question_which_goes_with_its_follow() {
    let case = Case::new(Kind::Manga);
    let follow = case.follow(Rule {
        volumes: VolumePolicy::Ask,
        ..manga()
    });
    let page = comic(&["001.jpg"]);
    case.engine.release(
        1,
        "Harbor 030 (Digital) (Oak)",
        &[("Harbor 030 (Digital) (Oak).cbz", &page)],
    );
    case.run().await;
    case.engine.release(
        2,
        "Harbor (Digital) (Oak)",
        &[
            ("Harbor v01 (Digital) (Oak).cbz", &page),
            ("Harbor v02 (Digital) (Oak).cbz", &page),
            ("Harbor v03 (Digital) (Oak).cbz", &page),
        ],
    );
    case.run().await;
    case.run().await;
    assert_eq!(case.app.store.open_decisions().unwrap().len(), 1);
    assert_eq!(case.events(EventKind::Question).len(), 1);

    let by_volume = Rule {
        unit: tsukai_core::follow::Unit::Volumes,
        ..case.app.store.follow(follow).unwrap().unwrap().rule
    };
    case.app
        .store
        .update_follow(follow, &by_volume, true)
        .unwrap();
    case.run().await;
    assert!(case.app.store.open_decisions().unwrap().is_empty());
    assert_eq!(case.drive.uploads(), 4);
}

#[tokio::test]
async fn pages_nobody_can_read_are_held_back() {
    let case = Case::new(Kind::Manga);
    case.follow(manga());
    let pages = comic(&["001.jxl", "002.jxl"]);
    case.engine.release(
        1,
        "Harbor 001 (Digital) (Oak)",
        &[("Harbor 001 (Digital) (Oak).cbz", &pages)],
    );
    case.run().await;
    assert_eq!(case.states(), [JobState::Held]);
    assert_eq!(case.drive.uploads(), 0);
    assert_eq!(case.events(EventKind::Held).len(), 1);
    pipeline::cancel(&case.app, 1).await.unwrap();
    assert_eq!(case.states(), [JobState::Cancelled]);
}

#[tokio::test]
async fn a_path_out_of_the_torrent_is_never_followed() {
    let case = Case::new(Kind::Anime);
    case.follow(season_three());
    case.engine.release(
        1,
        "[Oak] Harbor - S03E12",
        &[("[Oak] Harbor - S03E12.mkv", b"video")],
    );
    watch::poll(&case.app).await.unwrap();
    both_loops(&case.app).await.unwrap();
    // An engine someone has taken over puts a link where the file should be.
    let secret = case.dir.path().join("secret");
    std::fs::write(&secret, b"key!!").unwrap();
    let file = case
        .app
        .downloads
        .join("01".repeat(20))
        .join("[Oak] Harbor - S03E12.mkv");
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&secret, &file).unwrap();
    case.work().await;
    assert_eq!(case.drive.uploads(), 0);
    assert_eq!(case.states(), [JobState::Held]);
}

#[tokio::test]
async fn a_full_disk_holds_downloads_back() {
    let case = Case::new(Kind::Anime);
    case.follow(season_three());
    let settings = Settings {
        min_free_bytes: u64::MAX / 2,
        ..case.app.settings().unwrap()
    };
    case.app
        .store
        .set_setting(Settings::KEY, &settings)
        .unwrap();
    case.engine.release(
        1,
        "[Oak] Harbor - S03E12",
        &[("[Oak] Harbor - S03E12.mkv", b"video")],
    );
    case.run().await;
    assert_eq!(case.states(), [JobState::Queued]);
    assert_eq!(case.engine.state.lock().adds, 0);
    assert_eq!(case.events(EventKind::Disk).len(), 1);
}

/// A show that began some hours ago.
fn began(hours: i64) -> Waiting {
    Waiting {
        airs: Some(now() - hours * 3600),
        out: true,
        ..Waiting::default()
    }
}

#[tokio::test]
async fn a_choice_made_during_the_search_is_not_written_over() {
    let case = Case::new(Kind::Anime);
    let id = case.wait(began(1));
    case.episode(1, "[Oak] Harbor - S01E01 [1080p][HEVC]", 0);
    let app = case.app.clone();
    case.engine.meanwhile(During::Feed, move || {
        let mut rule = app.store.follow(id).unwrap().unwrap().rule;
        rule.waits.as_mut().unwrap().preset.groups = vec!["Elm".into()];
        assert!(app.store.update_follow(id, &rule, true).unwrap());
        app.feeds.wake();
    });
    crate::upcoming::choose(&case.app).await.unwrap();
    let rule = || case.app.store.follow(id).unwrap().unwrap().rule;
    assert_eq!(rule().waits.unwrap().preset.groups, ["Elm"]);
    assert!(case.events(EventKind::Info).is_empty());

    // The next round goes by the new list.
    case.episode(2, "[Elm] Harbor - S01E01 [1080p][HEVC]", 0);
    crate::upcoming::choose(&case.app).await.unwrap();
    assert_eq!(rule().group.as_deref(), Some("Elm"));
}

#[tokio::test]
async fn a_follow_stopped_during_a_lookup_takes_nothing() {
    let case = Case::new(Kind::Anime);
    let id = case.follow(Rule::default());
    case.episode(1, "[Oak] Harbor - 01 [1080p]", 0);
    let app = case.app.clone();
    case.engine.meanwhile(During::Inspect, move || {
        let rule = app.store.follow(id).unwrap().unwrap().rule;
        assert!(app.store.update_follow(id, &rule, false).unwrap());
    });
    watch::poll(&case.app).await.unwrap();
    assert!(case.states().is_empty());
}

/// What the old rule looked at must not count as seen by the new one.
#[tokio::test]
async fn a_rule_changed_during_a_lookup_is_the_one_that_counts() {
    for during in [During::Feed, During::Inspect] {
        let case = Case::new(Kind::Anime);
        let id = case.follow(Rule {
            from: Some(1),
            ..Rule::default()
        });
        case.engine.release(
            1,
            "[Oak] Harbor (01-02) [1080p] [Batch]",
            &[
                ("[Oak] Harbor - 01 [1080p].mkv", b"one"),
                ("[Oak] Harbor - 02 [1080p].mkv", b"two"),
            ],
        );
        let app = case.app.clone();
        case.engine.meanwhile(during, move || {
            let mut rule = app.store.follow(id).unwrap().unwrap().rule;
            rule.from = Some(2);
            assert!(app.store.update_follow(id, &rule, true).unwrap());
            app.feeds.wake();
        });
        watch::poll(&case.app).await.unwrap();
        assert!(case.states().is_empty());
        watch::poll(&case.app).await.unwrap();
        let jobs = case.app.store.open_jobs().unwrap();
        let items: Vec<String> = jobs[0].files.iter().map(|f| f.item.to_string()).collect();
        assert_eq!(items, ["s01e02"]);
    }
}

#[tokio::test]
async fn the_first_good_release_decides_who_is_followed() {
    let mut case = Case::new(Kind::Anime);
    let id = case.wait(began(1));
    // Another group, another codec, too small, and an old show of that name.
    case.episode(1, "[Birch] Harbor - S01E01 [1080p][HEVC]", 1);
    case.episode(2, "[Oak] Harbor - S01E01 [1080p][x264]", 1);
    case.episode(3, "[Elm] Harbor - S01E01 [720p][HEVC]", 1);
    case.episode(4, "[Oak] Harbor - 01 [1080p][HEVC]", 24 * 400);
    case.run().await;
    assert!(case.states().is_empty());
    assert!(case.events(EventKind::Late).is_empty());
    let rule = |case: &Case| case.app.store.follow(id).unwrap().unwrap().rule;
    assert!(rule(&case).waits.is_some());

    case.episode(5, "[Elm] Harbor - S01E01 [1080p][HEVC]", 0);
    // The process dies once it is decided and before anything is queued.
    crate::upcoming::choose(&case.app).await.unwrap();
    assert!(case.states().is_empty());
    case.app.feeds.wake();
    crate::upcoming::choose(&case.app).await.unwrap();
    case.restart();
    let chosen = rule(&case);
    assert_eq!(chosen.waits, None);
    assert_eq!(chosen.group.as_deref(), Some("Elm"));
    assert_eq!(chosen.height, Some(1080));
    assert_eq!(chosen.feeds, [format!("{FEED}?q=Harbor+Elm")]);
    assert_eq!(
        case.events(EventKind::Info),
        ["Following Harbor with Elm: 1080p HEVC. S01E01 is out."]
    );

    // From here on it is Elm's, although the better one comes after all.
    case.episode(6, "[Oak] Harbor - S01E01 [1080p][HEVC]", 0);
    case.episode(7, "[Oak] Harbor - S01E02 [1080p][HEVC]", 0);
    case.episode(8, "[Elm] Harbor - S01E02 [1080p][HEVC]", 0);
    case.episode(9, "[Elm] Harbor - S01E03 [1080p][HEVC]", 24 * 400);
    case.run().await;
    case.run().await;
    assert_eq!(
        case.videos(),
        [
            "Harbor/[Elm] Harbor - S01E01 [1080p][HEVC].mkv",
            "Harbor/[Elm] Harbor - S01E02 [1080p][HEVC].mkv",
        ]
    );
}

#[tokio::test]
async fn the_list_decides_between_two_and_can_be_waited_for() {
    let case = Case::new(Kind::Anime);
    case.wait(began(1));
    case.episode(1, "[Elm] Harbor - S01E01 [1080p][HEVC]", 1);
    case.episode(2, "[Oak] Harbor - S01E01 [1080p][AV1]", 0);
    case.run().await;
    assert_eq!(case.videos().len(), 1);
    assert!(case.videos()[0].contains("[Oak]"));

    let case = Case::new(Kind::Anime);
    let patient = |hours| Waiting {
        preset: Preset {
            wait_hours: 6,
            ..Preset::default()
        },
        ..began(hours)
    };
    let id = case.wait(patient(5));
    case.episode(1, "[Elm] Harbor - S01E01 [1080p][HEVC]", 4);
    case.run().await;
    assert!(case.states().is_empty());
    assert!(case.events(EventKind::Late).is_empty());
    case.app.store.remove_follow(id).unwrap();
    case.wait(patient(8));
    case.engine.published(now() - 7 * 3600);
    case.run().await;
    assert!(case.videos()[0].contains("[Elm]"));
}

#[tokio::test]
async fn nothing_is_asked_before_a_show_begins_and_one_mail_says_nobody_has_it() {
    let case = Case::new(Kind::Anime);
    case.wait(began(-48));
    // Whatever goes by its name this early is not it.
    case.episode(1, "[Oak] Harbor - S01E01 [1080p][HEVC]", 0);
    case.engine.state.lock().down = true;
    case.app.feeds.wake();
    watch::poll(&case.app).await.unwrap();
    assert!(!case.app.feeds.searches_anything());
    case.engine.state.lock().down = false;
    case.run().await;
    assert!(case.states().is_empty());

    let case = Case::new(Kind::Anime);
    case.wait(began(30));
    case.run().await;
    assert_eq!(
        case.events(EventKind::Late),
        ["Harbor has begun, and nobody has released it yet. The search goes on."]
    );
    let case = Case::new(Kind::Anime);
    case.wait(began(30));
    case.episode(1, "[Birch] Harbor - S01E01 [1080p][HEVC]", 20);
    case.episode(2, "[Oak] Harbor - S01E01 [1080p][x264]", 20);
    for _ in 0..3 {
        case.run().await;
    }
    let told = case.events(EventKind::Late);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(!told[0].contains("names no codec"));
    assert!(told[0].contains("Birch (1080p HEVC), Oak (1080p H.264)"));
    assert!(case.states().is_empty());
    // It is taken when it comes in the end.
    case.episode(3, "[Oak] Harbor - S01E01 [1080p][HEVC]", 0);
    case.run().await;
    assert_eq!(case.videos().len(), 1);
}

/// Many groups name no codec in their titles.
#[tokio::test]
async fn a_release_without_a_codec_is_taken_unless_one_was_asked_for() {
    let title = "[Oak] Harbor - S01E01 [1080p]";
    let case = Case::new(Kind::Anime);
    let id = case.wait(began(30));
    let mut rule = case.app.store.follow(id).unwrap().unwrap().rule;
    rule.waits.as_mut().unwrap().preset.codecs = Vec::new();
    case.app.store.update_follow(id, &rule, true).unwrap();
    case.episode(1, title, 20);
    case.run().await;
    assert_eq!(case.videos().len(), 1);

    let case = Case::new(Kind::Anime);
    case.wait(began(30));
    case.episode(1, title, 20);
    case.run().await;
    assert!(case.videos().is_empty());
    let told = case.events(EventKind::Late);
    assert!(
        told[0].contains("Oak is on your list, but names no codec"),
        "{told:?}"
    );
}

/// A second season that shares the folder of its show.
#[tokio::test]
async fn a_new_season_is_filed_beside_the_one_before() {
    let case = Case::new(Kind::Anime);
    let id = case.wait(Waiting {
        show: vec!["Harbor".into()],
        season: Some(2),
        offset: Some(12),
        within: true,
        ..began(1)
    });
    let follow = case.app.store.follow(id).unwrap().unwrap();
    let rule = Rule {
        titles: vec!["Harbor: Low Tide".into()],
        ..follow.rule
    };
    case.app.store.update_follow(id, &rule, true).unwrap();
    case.episode(1, "[Oak] Harbor - S01E01 [1080p][HEVC]", 1);
    case.run().await;
    assert!(case.states().is_empty());
    case.episode(2, "[Oak] Harbor Low Tide - 01 [1080p][HEVC]", 0);
    case.run().await;
    let videos = case.videos();
    assert_eq!(videos.len(), 1);
    assert!(videos[0].starts_with("Harbor/Season 02/"), "{videos:?}");
    let feeds = case.app.store.follow(id).unwrap().unwrap().rule.feeds;
    assert_eq!(feeds, [format!("{FEED}?q=Harbor+Low+Tide+Oak")]);
}

/// However a group writes the season, one search finds all of it.
#[tokio::test]
async fn a_new_season_is_searched_by_the_name_of_its_show() {
    let case = Case::new(Kind::Anime);
    let id = case.wait(Waiting {
        show: vec!["Harbor".into()],
        season: Some(2),
        offset: Some(12),
        ..began(1)
    });
    let follow = case.app.store.follow(id).unwrap().unwrap();
    let rule = Rule {
        titles: vec!["Harbor 2nd Season".into()],
        ..follow.rule
    };
    case.app.store.update_follow(id, &rule, true).unwrap();
    case.episode(1, "[Oak] Harbor 2nd Season - 01 [1080p][HEVC]", 1);
    case.run().await;
    case.episode(2, "[Oak] Harbor - S02E02 [1080p][HEVC]", 0);
    case.run().await;
    let feeds = case.app.store.follow(id).unwrap().unwrap().rule.feeds;
    assert_eq!(feeds, [format!("{FEED}?q=Harbor+Oak")]);
    assert_eq!(case.videos().len(), 2, "{:?}", case.videos());
}

/// A series that ended and is complete is left alone, until there is more.
#[tokio::test]
async fn a_complete_series_is_done_after_a_while() {
    let case = Case::new(Kind::Anime);
    let id = case.follow(Rule::default());
    let meta = |count| tsukai_core::store::Meta {
        status: Some("FINISHED".into()),
        count: Some(count),
        ..Default::default()
    };
    let store = &case.app.store;
    store.set_meta(case.series, Some(&meta(1))).unwrap();
    case.episode(1, "[Oak] Harbor - S01E01 [1080p]", 1);
    case.run().await;
    let done = || {
        let series = store.series(case.series).unwrap().unwrap();
        let follow = store.follow(id).unwrap().unwrap();
        // As if it had been made long ago, too.
        let follow = tsukai_core::store::Follow {
            created_at: 0,
            ..follow
        };
        watch::is_done(&case.app, &series, &follow).unwrap()
    };
    assert!(!done(), "it may be corrected yet");
    store.follow_found(id, now() - 30 * 86_400).unwrap();
    assert!(done());
    store.set_meta(case.series, Some(&meta(2))).unwrap();
    assert!(!done());
}

/// Said once, and not of a show that is over or not out yet.
#[tokio::test]
async fn a_follow_that_never_finds_anything_is_told() {
    let case = Case::new(Kind::Anime);
    let rule = Rule {
        titles: vec!["Lanterns".into()],
        ..Rule::default()
    };
    let store = &case.app.store;
    let made = |days: i64| store.add_follow(case.series, &rule, now() - days * 86_400);
    made(13).unwrap();
    crate::upkeep::watch_late(&case.app).await.unwrap();
    assert!(case.events(EventKind::Late).is_empty());
    made(15).unwrap();
    for _ in 0..2 {
        crate::upkeep::watch_late(&case.app).await.unwrap();
        let told = case.events(EventKind::Late);
        assert_eq!(told.len(), 1);
        assert!(told[0].contains("never found anything"), "{told:?}");
    }
    let over = tsukai_core::store::Meta {
        status: Some("FINISHED".into()),
        ..Default::default()
    };
    store.set_meta(case.series, Some(&over)).unwrap();
    made(15).unwrap();
    crate::upkeep::watch_late(&case.app).await.unwrap();
    assert_eq!(case.events(EventKind::Late).len(), 1);
}

mod site {
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use serde_json::{Value, json};
    use tower::ServiceExt as _;
    use tsukai_core::store::Meta;
    use tsukai_core::story::{Entry, Link, Relation};
    use tsukai_drive::{Account, SessionStore};

    use super::*;
    use crate::web;

    struct Site {
        case: Case,
        router: axum::Router,
        code: String,
        cookie: Option<String>,
    }

    impl Site {
        fn new() -> Self {
            Self::of(Kind::Anime)
        }

        fn of(kind: Kind) -> Self {
            let case = Case::new(kind);
            let folder = case.dir.path();
            let sessions =
                SessionStore::open(folder.join("session"), &folder.join("key"), true).unwrap();
            let web = web::Web::new(
                case.app.clone(),
                Arc::new(Account::open(sessions).unwrap()),
                None,
                &crate::config::Web::default(),
            )
            .unwrap();
            let code = web.auth.setup_code().unwrap();
            Self {
                router: web::router(Arc::new(web)),
                case,
                code,
                cookie: None,
            }
        }

        async fn send(
            &mut self,
            method: &str,
            path: &str,
            body: Value,
            origin: &str,
        ) -> (StatusCode, Value) {
            let mut request = Request::builder()
                .method(method)
                .uri(path)
                .header(header::HOST, "tsukai.test")
                .header(header::ORIGIN, origin)
                .header(header::CONTENT_TYPE, "application/json");
            if let Some(cookie) = &self.cookie {
                request = request.header(header::COOKIE, cookie);
            }
            let request = request.body(Body::from(body.to_string())).unwrap();
            let response = self.router.clone().oneshot(request).await.unwrap();
            assert!(response.headers().contains_key("content-security-policy"));
            if let Some(cookie) = response.headers().get(header::SET_COOKIE) {
                let cookie = cookie.to_str().unwrap();
                assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
                self.cookie = cookie.split(';').next().map(ToOwned::to_owned);
            }
            let status = response.status();
            // An open page learns of an update from it. Strangers are not told.
            let version = response.headers().get("x-tsukai-version");
            if status == StatusCode::UNAUTHORIZED {
                assert!(version.is_none());
            } else if path == "/api/home" {
                assert_eq!(version.unwrap(), env!("CARGO_PKG_VERSION"));
            }
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            (
                status,
                serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            )
        }

        async fn ask(&mut self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
            self.send(method, path, body, "http://tsukai.test").await
        }

        async fn set_up(&mut self) {
            let body = json!({ "code": self.code, "password": "a long password" });
            let (status, _) = self.ask("POST", "/api/setup", body).await;
            assert_eq!(status, StatusCode::OK);
        }
    }

    #[tokio::test]
    async fn nothing_is_shown_before_a_login() {
        let mut site = Site::new();
        for path in [
            "/api/home",
            "/api/series",
            "/api/settings",
            "/api/drive",
            "/api/jobs",
            "/api/backup",
        ] {
            let (status, _) = site.ask("GET", path, Value::Null).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        }
        let (_, session) = site.ask("GET", "/api/session", Value::Null).await;
        assert_eq!(session, json!({ "setup": true, "signed_in": false }));
    }

    #[tokio::test]
    async fn the_first_password_takes_the_code_from_the_log() {
        let mut site = Site::new();
        let guess = json!({ "code": "guess", "password": "a long password" });
        assert_eq!(
            site.ask("POST", "/api/setup", guess).await.0,
            StatusCode::FORBIDDEN
        );
        let short = json!({ "code": site.code, "password": "short" });
        assert_eq!(
            site.ask("POST", "/api/setup", short).await.0,
            StatusCode::BAD_REQUEST
        );
        site.set_up().await;
        assert_eq!(
            site.ask("GET", "/api/home", Value::Null).await.0,
            StatusCode::OK
        );
        // The code is spent.
        let again = json!({ "code": site.code, "password": "another password" });
        assert_eq!(
            site.ask("POST", "/api/setup", again).await.0,
            StatusCode::FORBIDDEN
        );

        site.ask("POST", "/api/logout", Value::Null).await;
        assert_eq!(
            site.ask("GET", "/api/home", Value::Null).await.0,
            StatusCode::UNAUTHORIZED
        );
        let wrong = json!({ "password": "wrong" });
        for _ in 0..3 {
            let (status, _) = site.ask("POST", "/api/login", wrong.clone()).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }
        // Even the right one has to wait now.
        let right = json!({ "password": "a long password" });
        assert_eq!(
            site.ask("POST", "/api/login", right).await.0,
            StatusCode::TOO_MANY_REQUESTS
        );
    }

    /// The number of a series that is gone goes to the next one, and its cover
    /// must not go with it.
    #[tokio::test]
    async fn a_browser_never_shows_the_cover_of_another_series() {
        let mut site = Site::new();
        site.set_up().await;
        let store = &site.case.app.store;
        let uri = format!("/api/series/{}/cover?v=2", site.case.series);
        let get = async |tag: Option<&str>| {
            let mut request = Request::get(&uri)
                .header(header::HOST, "tsukai.test")
                .header(header::COOKIE, site.cookie.clone().unwrap());
            if let Some(tag) = tag {
                request = request.header(header::IF_NONE_MATCH, tag);
            }
            let request = request.body(Body::empty()).unwrap();
            let response = site.router.clone().oneshot(request).await.unwrap();
            let headers = response.headers();
            assert_eq!(headers[header::CACHE_CONTROL], "private, no-cache");
            let tag = headers[header::ETAG].to_str().unwrap().to_owned();
            (response.status(), tag)
        };
        store
            .set_cover(site.case.series, "image/png", b"one")
            .unwrap();
        let (status, first) = get(None).await;
        assert_eq!(status, StatusCode::OK);
        for known in [first.clone(), format!("W/{first}")] {
            assert_eq!(get(Some(&known)).await.0, StatusCode::NOT_MODIFIED);
        }
        store
            .set_cover(site.case.series, "image/png", b"two")
            .unwrap();
        let (status, second) = get(Some(&first)).await;
        assert_eq!(status, StatusCode::OK);
        assert_ne!(first, second);
    }

    #[tokio::test]
    async fn another_site_cannot_write() {
        let mut site = Site::new();
        site.set_up().await;
        for origin in ["http://evil.test", "null", ""] {
            let (status, _) = site.send("POST", "/api/poll", Value::Null, origin).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{origin:?}");
        }
        assert_eq!(
            site.ask("POST", "/api/poll", Value::Null).await.0,
            StatusCode::OK
        );
    }

    fn store_follow(site: &Site) -> tsukai_core::store::Follow {
        site.case.app.store.follows().unwrap().remove(0)
    }

    #[tokio::test]
    async fn a_series_is_followed_from_the_interface() {
        let mut site = Site::new();
        site.set_up().await;
        site.case.engine.release(
            1,
            "[Oak] Harbor - S03E12",
            &[("[Oak] Harbor - S03E12.mkv", b"video")],
        );
        let id = site.case.series;
        let rule = json!({ "kind": "anime", "titles": ["Harbor"], "feeds": [FEED], "group": "Oak", "season": 3 });
        let body = json!({ "series_id": id, "rule": rule });
        let (status, verdicts) = site.ask("POST", "/api/preview", body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{verdicts}");
        assert_eq!(verdicts[0]["item"], "s03e12");
        assert_eq!(
            site.ask("POST", "/api/follows", body).await.0,
            StatusCode::OK
        );
        assert_eq!(
            site.ask("POST", "/api/poll", Value::Null).await.0,
            StatusCode::OK
        );
        watch::poll(&site.case.app).await.unwrap();
        site.case.work().await;
        let (_, series) = site
            .ask("GET", &format!("/api/series/{id}"), Value::Null)
            .await;
        assert_eq!(series["files"][0]["item"], "s03e12", "{series}");
        let (_, all) = site.ask("GET", "/api/series", Value::Null).await;
        assert_eq!(
            (&all[0]["last"], &all[0]["following"]),
            (&json!("s03e12"), &json!(true))
        );
        // A pause leaves the rule alone, whatever a page still shows of it.
        let follow = store_follow(&site);
        let path = format!("/api/follows/{}", follow.id);
        let (status, _) = site.ask("PUT", &path, json!({ "enabled": false })).await;
        assert_eq!(status, StatusCode::OK);
        let paused = store_follow(&site);
        assert!(!paused.enabled && paused.rule == follow.rule);
        let gone = site.ask("PUT", "/api/follows/99", json!({ "enabled": true }));
        assert_eq!(gone.await.0, StatusCode::NOT_FOUND);
        // It is in Drive now, so it is not just forgotten.
        let gone = site
            .ask("DELETE", &format!("/api/series/{id}"), Value::Null)
            .await;
        assert_eq!(gone.0, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn long_answers_are_compressed_for_who_can_read_them() {
        let mut site = Site::new();
        site.set_up().await;
        for (accepts, encoding) in [(Some("gzip, br"), Some("gzip")), (None, None)] {
            let mut request = Request::builder()
                .uri("/api/home")
                .header(header::HOST, "tsukai.test")
                .header(header::COOKIE, site.cookie.as_ref().unwrap());
            if let Some(accepts) = accepts {
                request = request.header(header::ACCEPT_ENCODING, accepts);
            }
            let request = request.body(Body::empty()).unwrap();
            let response = site.router.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let own = response.headers().get(header::CONTENT_ENCODING);
            assert_eq!(own.map(|own| own.to_str().unwrap()), encoding);
        }
    }

    #[tokio::test]
    async fn a_removed_library_is_noted_and_its_upload_stops() {
        let mut site = Site::new();
        site.set_up().await;
        site.case.follow(season_three());
        let title = "[Oak] Harbor - S03E12";
        let file = format!("{title}.mkv");
        site.case.engine.release(1, title, &[(&file, b"video")]);
        watch::poll(&site.case.app).await.unwrap();
        site.case.drive.stall_uploads(true);
        let app = site.case.app.clone();
        let work = tokio::spawn(async move {
            for _ in 0..3 {
                both_loops(&app).await.unwrap();
            }
        });
        site.case.drive.stalled().await;
        let path = format!("/api/roots/{}", site.case.root);
        let (status, _) = site.ask("DELETE", &path, Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        let patience = std::time::Duration::from_secs(10);
        tokio::time::timeout(patience, work).await.unwrap().unwrap();
        site.case.drive.stall_uploads(false);
        assert_eq!(site.case.drive.uploads(), 0);
        let notes = site.case.events(EventKind::Info);
        assert!(notes[0].contains("Library was removed"), "{notes:?}");
        assert!(site.case.events(EventKind::Held).is_empty());
        let (status, _) = site.ask("DELETE", &path, Value::Null).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_show_is_given_up_in_one_step() {
        let mut site = Site::new();
        with_source(&mut site).await;
        with_library(&site, &[1, 2]).await;
        episodes(&site, "Oak", 1, 3..=3);
        let case = &site.case;
        let id = case.series;
        let mut rule = season_three();
        rule.season = Some(1);
        case.follow(rule);
        watch::poll(&case.app).await.unwrap();
        assert_eq!(case.states(), [JobState::Queued]);
        let folder = case.app.store.series(id).unwrap().unwrap().folder_uid;
        let path = format!("/api/series/{id}/give-up");

        // Somebody was shown one file, and there are two.
        let (status, _) = site.ask("POST", &path, json!({ "files": 1 })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(site.case.app.store.follows().unwrap().len(), 1);

        let (status, answer) = site.ask("POST", &path, json!({ "files": 2 })).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let app = &site.case.app;
        assert!(app.store.series(id).unwrap().is_none());
        assert!(app.store.follows().unwrap().is_empty());
        assert_eq!(site.case.states(), [JobState::Cancelled]);
        assert!(app.drive.entry(&folder.unwrap()).await.unwrap().is_none());
        crate::upkeep::scan_all(app).await.unwrap();
        assert!(app.store.all_series().unwrap().is_empty());
    }

    /// A better release may be taken for episodes that are here. Neither copy is
    /// touched until a person has chosen, and one that went to the trash again is
    /// no longer told as news.
    #[tokio::test]
    async fn an_episode_that_is_here_can_be_taken_again() {
        let mut site = Site::new();
        site.set_up().await;
        with_library(&site, &[1]).await;
        let id = site.case.series;
        let before = site.case.app.store.files(id).unwrap();
        assert_eq!(before.len(), 1);
        site.case.engine.release(
            8,
            "[Birch] Harbor - S01E01 [BD 1080p].mkv",
            &[("[Birch] Harbor - S01E01 [BD 1080p].mkv", b"better")],
        );
        let source = format!("https://example.org/{}.torrent", "08".repeat(20));
        let goal = json!({ "series_id": id });
        let (looked, _) = take_all(&mut site, &goal, &source).await;
        assert_eq!(looked["owned"], json!(["s01e01"]));
        site.case.work().await;

        let files = site.case.app.store.files(id).unwrap();
        assert_eq!(files.len(), 2, "{files:?}");
        assert!(files.contains(&before[0]));
        let (_, home) = site.ask("GET", "/api/home", Value::Null).await;
        assert_eq!(home["dropped"], json!([]));

        let new = files.iter().find(|file| file.uid != before[0].uid).unwrap();
        let change = json!([{ "do": "trash", "uid": new.uid, "name": new.name }]);
        let changes = format!("/api/series/{id}/changes");
        assert_eq!(site.ask("POST", &changes, change).await.0, StatusCode::OK);
        let (_, home) = site.ask("GET", "/api/home", Value::Null).await;
        assert_eq!(home["dropped"], json!([id]));
    }

    #[tokio::test]
    async fn files_are_changed_only_within_their_series() {
        let mut site = Site::new();
        site.set_up().await;
        let drive = site.case.drive.clone();
        let root = FakeDrive::ROOT;
        let ours = drive.create_folder(root, "Harbor").await.unwrap();
        let other = drive.create_folder(root, "Lighthouse").await.unwrap();
        let local = site.case.dir.path().join("video");
        std::fs::write(&local, b"video").unwrap();
        let stray = drive
            .upload(&ours, ".Harbor - 01.mkv.51EoBz", &local)
            .await
            .unwrap();
        let foreign = drive
            .upload(&other, "Lighthouse - 01.mkv", &local)
            .await
            .unwrap();
        let scan = format!("/api/roots/{}/scan", site.case.root);
        assert_eq!(site.ask("POST", &scan, Value::Null).await.0, StatusCode::OK);

        let id = site.case.series;
        let (_, tidy) = site
            .ask("GET", &format!("/api/series/{id}/tidy"), Value::Null)
            .await;
        assert_eq!(tidy[0]["uid"], json!(stray));
        let changes = format!("/api/series/{id}/changes");
        let bad = json!([{ "do": "trash", "uid": foreign, "name": "x" }]);
        assert_eq!(
            site.ask("POST", &changes, bad).await.0,
            StatusCode::BAD_REQUEST
        );
        assert!(drive.trashed().is_empty());
        assert_eq!(site.ask("POST", &changes, tidy).await.0, StatusCode::OK);
        assert_eq!(drive.trashed(), [stray]);

        // Merging moves everything before the empty folder goes.
        let store = &site.case.app.store;
        let from = store
            .all_series()
            .unwrap()
            .into_iter()
            .find(|series| series.title == "Lighthouse")
            .unwrap();
        let merge = format!("/api/series/{}/merge", from.id);
        let (status, answer) = site.ask("POST", &merge, json!({ "into": id })).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(drive.paths(), ["Harbor/", "Harbor/Lighthouse - 01.mkv"]);
    }

    fn episodes(site: &Site, group: &str, season: u32, numbers: std::ops::RangeInclusive<u8>) {
        for number in numbers {
            let title = format!("[{group}] Harbor - S{season:02}E{number:02} [1080p]");
            let id = number + 20 * season as u8 + 100 * u8::from(group != "Oak");
            site.case
                .engine
                .release(id, &title, &[(&format!("{title}.mkv"), b"video")]);
        }
    }

    async fn with_source(site: &mut Site) {
        site.set_up().await;
        let mut settings = site.case.app.settings().unwrap();
        settings.sources = vec![crate::config::Source {
            name: "Site".into(),
            kind: Kind::Anime,
            url: format!("{FEED}?q={{query}}"),
        }];
        let store = &site.case.app.store;
        store.set_setting(Settings::KEY, &settings).unwrap();
    }

    /// Put the first three episodes of a season into Drive and scan it.
    async fn with_library(site: &Site, have: &[u8]) {
        let drive = &site.case.drive;
        let folder = drive
            .create_folder(FakeDrive::ROOT, "Harbor")
            .await
            .unwrap();
        for number in have {
            let name = format!("[Oak] Harbor - S01E{number:02} [1080p].mkv");
            let local = site.case.dir.path().join(&name);
            std::fs::write(&local, b"video").unwrap();
            drive.upload(&folder, &name, &local).await.unwrap();
        }
        crate::upkeep::scan_all(&site.case.app).await.unwrap();
    }

    async fn reviewed(site: &mut Site) -> Value {
        site.ask("POST", "/api/review", Value::Null).await;
        for _ in 0..200 {
            let (_, review) = site.ask("GET", "/api/review", Value::Null).await;
            if review["running"] == false {
                assert_eq!(review["error"], Value::Null, "{review}");
                return review;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the review does not end");
    }

    #[tokio::test]
    async fn the_library_is_followed_in_one_go() {
        let mut site = Site::new();
        with_source(&mut site).await;
        with_library(&site, &[1, 3]).await;
        episodes(&site, "Oak", 1, 1..=5);
        episodes(&site, "Elm", 1, 1..=6);

        let review = reviewed(&mut site).await;
        let found = &review["found"][0];
        assert_eq!(found["group"], "Oak", "{review}");
        assert_eq!(found["new"], json!(["s01e04", "s01e05"]));
        assert_eq!(found["gaps"], json!(["s01e02"]));

        let body = json!({ "series": [found["series"]], "gaps": true });
        let (status, answer) = site.ask("POST", "/api/follow-all", body.clone()).await;
        assert_eq!((status, &answer["followed"]), (StatusCode::OK, &json!(1)));
        // A second click follows nothing twice.
        let (_, again) = site.ask("POST", "/api/follow-all", body).await;
        assert_eq!(again["followed"], 0);
        watch::poll(&site.case.app).await.unwrap();
        assert_eq!(site.case.states().len(), 3);
    }

    /// Twelve were announced once, and a whole show came.
    #[tokio::test]
    async fn following_the_library_takes_only_what_it_announced() {
        let mut site = Site::new();
        with_source(&mut site).await;
        with_library(&site, &[5, 7]).await;
        episodes(&site, "Oak", 1, 6..=8);
        let names: Vec<String> = (1..=8)
            .map(|number| format!("[Oak] Harbor - S01E{number:02} [1080p].mkv"))
            .collect();
        let files: Vec<(&str, &[u8])> = names
            .iter()
            .map(|name| (name.as_str(), b"video".as_slice()))
            .collect();
        site.case
            .engine
            .release(90, "[Oak] Harbor S01 [1080p] (Batch)", &files);
        let review = reviewed(&mut site).await;
        let found = &review["found"][0];
        assert_eq!(found["gaps"], json!(["s01e06"]), "{review}");
        let body = json!({ "series": [found["series"]], "gaps": true });
        site.ask("POST", "/api/follow-all", body).await;
        watch::poll(&site.case.app).await.unwrap();
        let mut queued: Vec<String> = site
            .case
            .app
            .store
            .open_jobs()
            .unwrap()
            .iter()
            .flat_map(|job| job.files.iter().map(|file| file.item.to_string()))
            .collect();
        queued.sort();
        queued.dedup();
        assert_eq!(queued, ["s01e06", "s01e08"]);
    }

    #[tokio::test]
    async fn the_next_season_is_suggested_when_this_one_is_done() {
        let mut site = Site::new();
        with_source(&mut site).await;
        with_library(&site, &[1, 2]).await;
        episodes(&site, "Oak", 1, 1..=2);
        episodes(&site, "Oak", 2, 1..=1);
        let review = reviewed(&mut site).await;
        assert_eq!(review["found"][0]["new"], json!(["s02e01"]), "{review}");
        assert_eq!(review["found"][0]["rule"]["season"], 2);
    }

    #[tokio::test]
    async fn a_missing_episode_is_found_and_taken() {
        let mut site = Site::new();
        with_source(&mut site).await;
        with_library(&site, &[1, 3]).await;
        episodes(&site, "Oak", 1, 1..=3);
        let id = site.case.series;
        let path = format!("/api/series/{id}/offers");
        let (_, offers) = site.ask("GET", &path, Value::Null).await;
        let wanted: Vec<&Value> = offers
            .as_array()
            .unwrap()
            .iter()
            .filter(|offer| offer["owned"] == false)
            .collect();
        assert_eq!(wanted.len(), 1, "{offers}");
        assert_eq!(wanted[0]["item"], "s01e02");
        let grab =
            json!({ "series_id": id, "source": wanted[0]["source"], "title": wanted[0]["title"] });
        let (status, count) = site.ask("POST", "/api/grab", grab.clone()).await;
        assert_eq!((status, count), (StatusCode::OK, json!(1)));
        // It is on its way now, and not taken again.
        let (status, _) = site.ask("POST", "/api/grab", grab).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn a_new_series_is_started_from_a_group() {
        let mut site = Site::new();
        with_source(&mut site).await;
        site.case.engine.release(
            9,
            "[Oak] Minato no Akari (Paper Lanterns) - S01E04 [1080p]",
            &[("[Oak] Paper Lanterns - S01E04.mkv", b"video")],
        );
        let mut body = json!({
            "root_id": site.case.root, "title": "Paper Lanterns", "meta": null, "group": "Elm",
            "height": 1080, "season": 1, "from": null, "names": ["Minato no Akari"],
        });
        let (status, _) = site.ask("POST", "/api/start", body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(site.case.app.store.all_series().unwrap().len(), 1);

        body["group"] = json!("Oak");
        let (status, id) = site.ask("POST", "/api/start", body).await;
        assert_eq!(status, StatusCode::OK, "{id}");
        watch::poll(&site.case.app).await.unwrap();
        site.case.work().await;
        let (_, series) = site
            .ask("GET", &format!("/api/series/{id}"), Value::Null)
            .await;
        assert_eq!(series["files"][0]["item"], "s01e04", "{series}");
    }

    #[tokio::test]
    async fn a_source_is_found_from_a_pasted_address() {
        let mut site = Site::new();
        site.set_up().await;
        episodes(&site, "Oak", 1, 1..=1);
        let body = json!({ "address": format!("{FEED}?q=harbor"), "kind": "anime" });
        let (status, found) = site.ask("POST", "/api/sources/find", body).await;
        assert_eq!(status, StatusCode::OK, "{found}");
        assert_eq!(found["source"]["url"], format!("{FEED}?q={{query}}"));
        assert_eq!(found["source"]["name"], "example.org");
    }

    /// Two seasons that go by their own names, with an OVA and an ending.
    fn whole_show(site: &Site) -> String {
        site.case.engine.release(
            7,
            "[Oak] Harbor (Complete Series+OVA) [BD 1080p]",
            &[
                ("Harbor Dawn/[Oak]Harbor Dawn_-_01_(BD).mkv", b"three"),
                ("Harbor/Extras/[Oak]Harbor_-_NCED_(BD).mkv", b"ending"),
                ("Harbor/Extras/[Oak]Harbor_-_OVA_(BD).mkv", b"ova"),
                ("Harbor/[Oak]Harbor_-_01_(BD).mkv", b"one"),
            ],
        );
        format!("https://example.org/{}.torrent", "07".repeat(20))
    }

    #[tokio::test]
    async fn a_whole_show_is_filed_season_by_season() {
        let mut site = Site::new();
        site.set_up().await;
        let source = whole_show(&site);
        let id = site.case.series;
        let ask = json!({ "series_id": id, "source": source });
        let (status, looked) = site.ask("POST", "/api/look", ask).await;
        assert_eq!(status, StatusCode::OK, "{looked}");
        let parts = looked["parts"].as_array().unwrap();
        let told: Vec<_> = parts.iter().map(|p| (&p["name"], &p["season"])).collect();
        assert_eq!(
            told,
            [
                (&json!("Harbor"), &json!(1)),
                (&json!("Harbor Dawn"), &Value::Null),
                (&json!(""), &Value::Null)
            ]
        );
        let files = looked["files"].as_array().unwrap();
        assert_eq!(files.len(), 3, "the ending stays out: {looked}");

        // One click does not guess, and neither do two files for one episode.
        let title = &looked["title"];
        let grab = json!({ "series_id": id, "source": source, "title": title });
        let (status, answer) = site.ask("POST", "/api/grab", grab).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(answer.to_string().contains("Harbor Dawn"), "{answer}");
        let mut chosen: Vec<Value> = files
            .iter()
            .map(|file| match file["item"].is_null() {
                true => json!({ "index": file["index"], "item": "s01e01" }),
                false => json!({ "index": file["index"], "item": file["item"], "of": file["of"] }),
            })
            .collect();
        let take = |files: &[Value]| json!({ "series_id": id, "source": source, "title": title, "files": files });
        let (status, _) = site.ask("POST", "/api/take", take(&chosen)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        chosen[1]["item"] = json!("s03e01");
        let (status, answer) = site.ask("POST", "/api/take", take(&chosen)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        site.case.work().await;
        assert_eq!(
            site.case.drive.paths(),
            [
                "Harbor/",
                "Harbor/Extras/",
                "Harbor/Extras/[Oak]Harbor_-_OVA_(BD).mkv",
                "Harbor/Season 01/",
                "Harbor/Season 01/[Oak]Harbor_-_01_(BD).mkv",
                "Harbor/Season 03/",
                "Harbor/Season 03/[Oak]Harbor Dawn_-_01_(BD).mkv",
            ]
        );
        // A scan reads the same back.
        let before = site.case.app.store.library(id).unwrap();
        crate::upkeep::scan_all(&site.case.app).await.unwrap();
        assert_eq!(site.case.app.store.library(id).unwrap(), before);
        assert_eq!(before.len(), 3);
    }

    /// `Harbor`, its second season and its film, as AniList links them.
    fn harbor_on_anilist(site: &Site) -> Vec<Meta> {
        let one = |id: u64, title: &str, format: &str, count: u32, links: Vec<Link>| Entry {
            id,
            format: Some(format.into()),
            start: Some((2000 + id as u32, 1, 1)),
            meta: Meta {
                anilist_id: Some(id),
                titles: vec![title.into()],
                count: Some(count),
                status: Some("FINISHED".into()),
                ..Meta::default()
            },
            links,
            ..Entry::default()
        };
        let link = |relation, id| Link { relation, id };
        let entries = [
            one(
                1,
                "Harbor",
                "TV",
                2,
                vec![link(Relation::Sequel, 2), link(Relation::SideStory, 3)],
            ),
            one(2, "Harbor Dawn", "TV", 2, vec![link(Relation::Prequel, 1)]),
            one(
                3,
                "Harbor Gaiden: The Long Night",
                "MOVIE",
                1,
                vec![link(Relation::Parent, 1)],
            ),
        ];
        let store = &site.case.app.store;
        for entry in &entries {
            store.put_entry(entry, now()).unwrap();
        }
        let settings = Settings {
            anilist: true,
            ..site.case.app.settings().unwrap()
        };
        store.set_setting(Settings::KEY, &settings).unwrap();
        entries.into_iter().map(|entry| entry.meta).collect()
    }

    fn all_of_harbor(site: &Site) -> String {
        site.case.engine.release(
            8,
            "[Oak] Harbor (Season 1+2+Movie) [BD 1080p]",
            &[
                ("Harbor Dawn/[Oak] Harbor Dawn - 01.mkv", b"three"),
                ("Harbor Dawn/[Oak] Harbor Dawn - 01.ass", b"text"),
                ("Harbor Dawn/[Oak] Harbor Dawn - 02.mkv", b"four"),
                ("Harbor/[Oak] Harbor - 01.mkv", b"one"),
                ("Harbor/[Oak] Harbor - 02.mkv", b"two"),
                ("Movie/[Oak] Harbor Gaiden.mkv", b"film"),
            ],
        );
        format!("https://example.org/{}.torrent", "08".repeat(20))
    }

    async fn take_all(site: &mut Site, goal: &Value, source: &str) -> (Value, Value) {
        let mut ask = goal.clone();
        ask["source"] = json!(source);
        let (status, looked) = site.ask("POST", "/api/look", ask.clone()).await;
        assert_eq!(status, StatusCode::OK, "{looked}");
        ask["title"] = looked["title"].clone();
        let files = looked["files"].as_array().unwrap().iter();
        ask["files"] = files
            .map(|file| json!({ "index": file["index"], "item": file["item"], "of": file["of"] }))
            .collect();
        let (status, id) = site.ask("POST", "/api/take", ask).await;
        assert_eq!(status, StatusCode::OK, "{id}");
        (looked, id)
    }

    const EACH_ON_ITS_OWN: [&str; 9] = [
        "Harbor Dawn/",
        "Harbor Dawn/Harbor Dawn - S02E01 [Oak].ass",
        "Harbor Dawn/Harbor Dawn - S02E01 [Oak].mkv",
        "Harbor Dawn/Harbor Dawn - S02E02 [Oak].mkv",
        "Harbor Gaiden: The Long Night/",
        "Harbor Gaiden: The Long Night/[Oak] Harbor Gaiden.mkv",
        "Harbor/",
        "Harbor/[Oak] Harbor - 01.mkv",
        "Harbor/[Oak] Harbor - 02.mkv",
    ];

    /// Nothing was chosen, so each season and film gets a folder of its own.
    #[tokio::test]
    async fn a_whole_show_is_filed_entry_by_entry() {
        let mut site = Site::new();
        site.set_up().await;
        let metas = harbor_on_anilist(&site);
        let app = site.case.app.clone();
        app.store
            .set_meta(site.case.series, Some(&metas[0]))
            .unwrap();
        let source = all_of_harbor(&site);
        let goal = json!({ "series_id": site.case.series });
        let (looked, id) = take_all(&mut site, &goal, &source).await;
        assert_eq!(id, json!(site.case.series));
        let folders: Vec<&Value> = looked["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| &file["folder"])
            .collect();
        assert!(folders.contains(&&json!("Harbor Dawn")), "{looked}");
        assert!(folders.contains(&&Value::Null), "{looked}");

        site.case.work().await;
        assert_eq!(site.case.drive.paths(), EACH_ON_ITS_OWN);
        // A scan reads the same back, and nothing is left to move.
        let all = || -> Vec<_> {
            let all = app.store.all_series().unwrap().into_iter();
            all.map(|own| {
                (
                    own.title,
                    app.store
                        .library(own.id)
                        .unwrap()
                        .into_keys()
                        .collect::<Vec<_>>(),
                )
            })
            .collect()
        };
        let before = all();
        assert_eq!(before.len(), 3, "{before:?}");
        crate::upkeep::scan_all(&app).await.unwrap();
        assert_eq!(all(), before);
        let to = tsukai_core::arrange::Layout::Entries;
        crate::collection::choose(&app, &crate::collection::Choice::Layout { to }).unwrap();
        assert!(crate::collection::preview(&app, 1).unwrap().is_empty());
        // All of it is known to be here when it is looked at again.
        let (status, again) = site
            .ask(
                "POST",
                "/api/look",
                json!({ "series_id": id, "source": source }),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        for file in again["files"].as_array().unwrap() {
            let owned = again["owned"].as_array().unwrap();
            let here = match &file["folder"] {
                Value::Null => owned.contains(&file["item"]),
                _ => file["here"] == json!(true),
            };
            assert!(here, "{file} of {again}");
        }
    }

    /// AniList does not say that `Harbor Zero` and `Harbor` belong together, and
    /// neither is a season of the other.
    #[tokio::test]
    async fn shows_that_only_share_a_release_are_told_apart_by_name() {
        let mut site = Site::new();
        site.set_up().await;
        let main = harbor_on_anilist(&site)[0].clone();
        let app = site.case.app.clone();
        let store = &app.store;
        let one = |id: u64, title: &str, format: &str, count: u32, to: &[(Relation, u64)]| {
            let links = to.iter();
            let links = links.map(|(relation, id)| Link {
                relation: *relation,
                id: *id,
            });
            let entry = Entry {
                id,
                format: Some(format.into()),
                start: Some((2000 + id as u32, 1, 1)),
                meta: Meta {
                    anilist_id: Some(id),
                    titles: vec![title.into()],
                    count: Some(count),
                    ..main.clone()
                },
                links: links.collect(),
                ..Entry::default()
            };
            store.put_entry(&entry, now()).unwrap();
            entry.meta
        };
        let story = [
            (Relation::Sequel, 13),
            (Relation::SideStory, 14),
            (Relation::SideStory, 15),
        ];
        let zero = one(11, "Harbor Zero", "TV", 2, &[(Relation::Prequel, 16)]);
        for id in [1, 2, 3] {
            // Not of this story.
            one(id, &format!("Lanterns {id}"), "TV", 2, &[]);
        }
        one(12, "Harbor", "TV", 2, &story);
        one(
            13,
            "Harbor: Last Ferry",
            "OVA",
            1,
            &[(Relation::Prequel, 12)],
        );
        one(14, "Harbor The Movie – Café Lumière", "MOVIE", 1, &[]);
        one(15, "Harbor: Wise Lamp", "ONA", 2, &[]);
        one(
            16,
            "Harbor: Missing Link",
            "OVA",
            1,
            &[(Relation::Sequel, 11)],
        );

        site.case.engine.release(
            8,
            "[Oak] Harbor Complete Series (Harbor+Harbor Zero+OVAs+Specials+Movie) [BD]",
            &[
                ("[Oak] Harbor - The Movie - Cafe Lumiere.mkv", b"movie"),
                ("[Oak] Harbor/[Oak] Harbor - 01.mkv", b"one"),
                ("[Oak] Harbor/[Oak] Harbor - 02.mkv", b"two"),
                ("[Oak] Harbor/[Oak] Harbor OVA.mkv", b"ova"),
                ("[Oak] Harbor/OP 01.mkv", b"opening"),
                ("[Oak] Harbor Zero/[Oak] Harbor Zero - 01.mkv", b"zero one"),
                ("[Oak] Harbor Zero/[Oak] Harbor Zero - 02.mkv", b"zero two"),
                ("[Oak] Harbor Missing Link/[Oak] Harbor - 02β.mkv", b"link"),
                (
                    "[Oak] Harbor Wise Lamp (Specials)/[Oak] Harbor - Wise Lamp - 01.mkv",
                    b"lamp one",
                ),
            ],
        );
        store.remove_series(site.case.series).unwrap();
        let source = format!("https://example.org/{}.torrent", "08".repeat(20));
        let goal = json!({ "new": {
            "root_id": site.case.root, "title": "Harbor Zero", "meta": zero,
        } });
        let (looked, _) = take_all(&mut site, &goal, &source).await;
        for part in looked["parts"].as_array().unwrap() {
            let settled = part["sort"] != "season" || !part["season"].is_null();
            assert!(settled, "nothing is left to ask: {looked}");
        }
        site.case.work().await;
        assert_eq!(
            site.case.videos(),
            [
                "Harbor The Movie – Café Lumière/[Oak] Harbor - The Movie - Cafe Lumiere.mkv",
                "Harbor Zero/[Oak] Harbor Zero - 01.mkv",
                "Harbor Zero/[Oak] Harbor Zero - 02.mkv",
                "Harbor/[Oak] Harbor - 01.mkv",
                "Harbor/[Oak] Harbor - 02.mkv",
                "Harbor: Last Ferry/[Oak] Harbor OVA.mkv",
                "Harbor: Missing Link/[Oak] Harbor - 02β.mkv",
                "Harbor: Wise Lamp/[Oak] Harbor - Wise Lamp - 01.mkv",
            ]
        );
    }

    /// The release and AniList each write the seasons their own way, and the
    /// films carry their place where the number of an episode would be.
    #[tokio::test]
    async fn seasons_and_films_written_another_way_are_not_asked_about() {
        let mut site = Site::new();
        site.set_up().await;
        let main = harbor_on_anilist(&site)[0].clone();
        let store = &site.case.app.store;
        let one =
            |id: u64, titles: &[&str], format: &str, count: u32, to: Option<(Relation, u64)>| {
                let entry = Entry {
                    id,
                    format: Some(format.into()),
                    start: Some((2000 + id as u32, 1, 1)),
                    meta: Meta {
                        anilist_id: Some(id),
                        titles: titles.iter().map(|title| (*title).into()).collect(),
                        count: Some(count),
                        ..main.clone()
                    },
                    links: to
                        .map(|(relation, id)| Link { relation, id })
                        .into_iter()
                        .collect(),
                    ..Entry::default()
                };
                store.put_entry(&entry, now()).unwrap();
                entry.meta
            };
        let after = |id| Some((Relation::Prequel, id));
        let of = |id| Some((Relation::Parent, id));
        one(1, &["HARBOUR", "Harbor"], "TV", 2, None);
        let second = one(
            2,
            &["HARBOUR 2nd Season", "Harbor 2nd Season"],
            "TV",
            2,
            after(1),
        );
        one(
            3,
            &["HARBOUR HIGH TIDE", "Harbor HIGH TIDE"],
            "TV",
            2,
            after(2),
        );
        one(
            4,
            &["HARBOUR HIGH TIDE Part 2", "Harbor HIGH TIDE 2"],
            "TV",
            2,
            after(3),
        );
        one(
            5,
            &["Harbour The Movie: The Pier", "Harbor: Sanbashi"],
            "MOVIE",
            1,
            of(1),
        );
        one(
            6,
            &["Harbour The Movie: The Lamp", "Harbor: Akari"],
            "MOVIE",
            1,
            of(2),
        );

        site.case.engine.release(
            8,
            "[Oak] Harbor (Season 1-3+Movies) [BD1080p]",
            &[
                ("Harbor/[Oak]Harbor_-_01_(BD).mkv", b"1"),
                ("Harbor/[Oak]Harbor_-_02_(BD).mkv", b"2"),
                (
                    "Harbor Movies/[Oak]Harbor Movie 1 Sanbashi_-_01_(BD).mkv",
                    b"3",
                ),
                (
                    "Harbor Movies/[Oak]Harbor Movie 2 Akari_-_02_(BD).mkv",
                    b"4",
                ),
                (
                    "Harbor Second Season/[Oak]Harbor Second Season_-_01_(BD).mkv",
                    b"5",
                ),
                (
                    "Harbor Second Season/[Oak]Harbor Second Season_-_02_(BD).mkv",
                    b"6",
                ),
                ("Harbor High Tide/[Oak]Harbor High Tide_-_01_(BD).mkv", b"7"),
                ("Harbor High Tide/[Oak]Harbor High Tide_-_02_(BD).mkv", b"8"),
                (
                    "Harbor High Tide Part 2/[Oak]Harbor High Tide Part 2_-_01_(BD).mkv",
                    b"9",
                ),
                (
                    "Harbor High Tide Part 2/[Oak]Harbor High Tide Part 2_-_02_(BD).mkv",
                    b"10",
                ),
            ],
        );
        store.remove_series(site.case.series).unwrap();
        let source = format!("https://example.org/{}.torrent", "08".repeat(20));
        let goal = json!({ "new": {
            "root_id": site.case.root, "title": "HARBOUR 2nd Season", "meta": second,
        } });
        let (looked, _) = take_all(&mut site, &goal, &source).await;
        let parts = looked["parts"].as_array().unwrap().iter();
        let parts: Vec<_> = parts.map(|part| (&part["sort"], &part["season"])).collect();
        let (season, film) = (json!("season"), json!("film"));
        assert_eq!(
            parts,
            [
                (&season, &json!(1)),
                (&season, &json!(2)),
                (&season, &json!(3)),
                (&film, &Value::Null),
                (&film, &Value::Null),
            ],
            "{looked}"
        );
        let files = looked["files"].as_array().unwrap().iter();
        let part_two: Vec<&Value> = files
            .filter(|file| file["path"].as_str().unwrap().contains("Part 2"))
            .map(|file| &file["item"])
            .collect();
        assert_eq!(part_two, [&json!("s03e03"), &json!("s03e04")]);

        site.case.work().await;
        let held = || -> std::collections::BTreeMap<u64, Vec<String>> {
            let app = &site.case.app;
            let all = app.store.all_series().unwrap().into_iter();
            all.map(|own| {
                let items = app.store.library(own.id).unwrap().into_keys();
                let id = own.meta.unwrap().anilist_id.unwrap();
                (id, items.map(|item| item.to_string()).collect())
            })
            .collect()
        };
        let before = held();
        assert_eq!(before.len(), 6, "each has a folder of its own: {before:?}");
        assert_eq!(
            (&before[&5][..], &before[&6][..]),
            (&["film".to_owned()][..], &["film".to_owned()][..])
        );
        // A scan reads the same back.
        crate::upkeep::scan_all(&site.case.app).await.unwrap();
        assert_eq!(held(), before);
    }

    /// A stop between the download and the upload changes nothing about it.
    #[tokio::test]
    async fn files_of_several_series_survive_a_failing_drive() {
        let mut site = Site::new();
        site.set_up().await;
        harbor_on_anilist(&site);
        let store = &site.case.app.store;
        store.remove_series(site.case.series).unwrap();
        let metas = harbor_on_anilist(&site);
        let goal = json!({ "new": {
            "root_id": site.case.root, "title": "Harbor", "meta": metas[0],
        } });
        let source = all_of_harbor(&site);
        take_all(&mut site, &goal, &source).await;
        site.case.drive.fail_next("create_folder");
        for _ in 0..3 {
            site.case.work().await;
            let app = &site.case.app;
            for job in app.store.open_jobs().unwrap() {
                app.store.retry_job(job.id, now()).unwrap();
            }
        }
        assert_eq!(site.case.drive.paths(), EACH_ON_ITS_OWN);
    }

    /// Who wants one folder for a show gets it.
    #[tokio::test]
    async fn a_whole_show_stays_together_when_that_was_chosen() {
        let mut site = Site::new();
        site.set_up().await;
        let metas = harbor_on_anilist(&site);
        let store = &site.case.app.store;
        store.set_meta(site.case.series, Some(&metas[0])).unwrap();
        let to = tsukai_core::arrange::Layout::Seasons;
        crate::collection::choose(&site.case.app, &crate::collection::Choice::Layout { to })
            .unwrap();
        let source = all_of_harbor(&site);
        let goal = json!({ "series_id": site.case.series });
        take_all(&mut site, &goal, &source).await;
        site.case.work().await;
        let paths = site.case.drive.paths();
        assert!(
            paths.iter().all(|path| path.starts_with("Harbor/")),
            "{paths:?}"
        );
        assert!(paths.contains(&"Harbor/Season 02/".to_owned()), "{paths:?}");
    }

    /// Looking and leaving adds nothing, and neither does giving up again.
    #[tokio::test]
    async fn a_series_is_only_added_with_its_first_download() {
        let mut site = Site::new();
        with_source(&mut site).await;
        with_library(&site, &[1]).await;
        let source = whole_show(&site);
        let meta = json!({ "anilist_id": 5, "titles": ["Harbor Dawn"] });
        let new = json!({ "root_id": site.case.root, "title": "Harbor Dawn", "meta": meta });
        let titles = |site: &Site| -> Vec<String> {
            let all = site.case.app.store.all_series().unwrap();
            all.into_iter().map(|series| series.title).collect()
        };

        let look = json!({ "new": new, "source": source });
        let (status, looked) = site.ask("POST", "/api/look", look).await;
        assert_eq!(status, StatusCode::OK, "{looked}");
        assert_eq!(titles(&site), ["Harbor"]);

        let file = &looked["files"][0]["index"];
        let mut take = json!({
            "new": new, "source": source, "title": looked["title"],
            "files": [{ "index": file, "item": "s01e01" }],
        });
        for _ in 0..2 {
            let (status, id) = site.ask("POST", "/api/take", take.clone()).await;
            assert_eq!(status, StatusCode::OK, "{id}");
            assert_eq!(titles(&site), ["Harbor", "Harbor Dawn"]);
            let job = site.case.app.store.open_jobs().unwrap()[0].id;
            let queue = async |site: &mut Site| site.ask("GET", "/api/jobs", Value::Null).await.1;
            let open = queue(&mut site).await;
            assert_eq!(open["jobs"][0]["files"].as_array().unwrap().len(), 1);
            assert_eq!(open["titles"].as_object().unwrap().len(), 1);
            let (status, _) = site
                .ask("POST", &format!("/api/jobs/{job}/cancel"), Value::Null)
                .await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(titles(&site), ["Harbor"]);
            // Of one that is over, only what the list shows is sent.
            let over = queue(&mut site).await;
            assert_eq!(over["jobs"][0]["state"], "cancelled");
            assert_eq!(over["jobs"][0]["files"], json!([]));
            assert_eq!(over["titles"], json!({}));
        }

        // One with files is never taken for a new one.
        take["new"]["title"] = json!("Harbor");
        let (status, _) = site.ask("POST", "/api/take", take).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(site.case.app.store.open_jobs().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_follow_nothing_came_of_makes_way_for_the_next() {
        let mut site = Site::new();
        with_source(&mut site).await;
        for (id, group) in [(9, "Oak"), (10, "Elm")] {
            let title = format!("[{group}] Paper Lanterns - S01E04 [1080p]");
            let file = format!("{title}.mkv");
            site.case.engine.release(id, &title, &[(&file, b"video")]);
        }
        let mut ids = Vec::new();
        for group in ["Oak", "Elm"] {
            let body = json!({
                "root_id": site.case.root, "title": "Paper Lanterns", "meta": null,
                "group": group, "height": 1080, "season": 1, "from": null, "names": [],
            });
            let (status, id) = site.ask("POST", "/api/start", body).await;
            assert_eq!(status, StatusCode::OK, "{id}");
            ids.push(id.as_i64().unwrap());
            watch::poll(&site.case.app).await.unwrap();
            let job = site.case.app.store.open_jobs().unwrap()[0].id;
            pipeline::cancel(&site.case.app, job).await.unwrap();
        }
        assert_eq!(ids[0], ids[1]);
        let follows = site.case.app.store.follows().unwrap();
        assert_eq!(follows.len(), 1);
        assert_eq!(follows[0].rule.group.as_deref(), Some("Elm"));
    }

    #[tokio::test]
    async fn a_follow_takes_only_its_season_from_a_whole_show() {
        let mut site = Site::new();
        with_source(&mut site).await;
        whole_show(&site);
        let id = site.case.follow(Rule::default());
        assert!(id > 0);
        site.case.run().await;
        assert_eq!(
            site.case.drive.paths(),
            ["Harbor/", "Harbor/[Oak]Harbor_-_01_(BD).mkv"]
        );
    }

    /// The group counts the opener of a season on from the one before, and puts
    /// it right a day later.
    /// One group has the show from the disc and from the stream, and a file
    /// in the second is a `V2`: it corrects the stream's, not the disc's.
    #[tokio::test]
    async fn two_versions_of_one_group_are_not_mixed() {
        const DISC: &str =
            "[Oak] Paper Lanterns (Season 1) [BDRip] [1080p Dual Audio HEVC] (Batch)";
        const WEB: &str =
            "[Oak] Paper Lanterns (Season 1) [1080p] [Dual Audio HEVC WEBRip] (Batch)";
        let releases = |site: &Site| {
            site.case.engine.release(
                1,
                WEB,
                &[
                    ("[Oak] Paper Lanterns - 01.mkv", b"web one"),
                    ("[Oak] Paper Lanterns - 02 V2.mkv", b"web two"),
                ],
            );
            site.case.engine.release(
                2,
                DISC,
                &[
                    ("S01E01-Dusk.mkv", b"disc 1"),
                    ("S01E02-Dawn.mkv", b"disc 2"),
                ],
            );
        };
        for (chosen, marker) in [("any", "Dusk"), ("bluray", "Dusk"), ("web", "V2")] {
            let mut site = Site::new();
            with_source(&mut site).await;
            releases(&site);
            let path = "/api/groups?kind=anime&query=paper+lanterns";
            let (_, groups) = site.ask("GET", path, Value::Null).await;
            let versions = groups[0]["versions"].as_array().unwrap().clone();
            assert_eq!(versions.len(), 2, "{groups}");
            let edition = versions
                .iter()
                .map(|one| one["edition"].clone())
                .find(|edition| edition["medium"] == chosen)
                .unwrap_or(json!({}));
            let body = json!({
                "root_id": site.case.root, "title": "Paper Lanterns", "meta": null, "group": "Oak",
                "height": 1080, "edition": edition, "season": 1, "from": null, "names": [],
            });
            let (status, id) = site.ask("POST", "/api/start", body).await;
            assert_eq!(status, StatusCode::OK, "{id}");
            for _ in 0..2 {
                site.case.run().await;
            }
            let paths = site.case.drive.paths();
            let videos: Vec<_> = paths.iter().filter(|path| path.ends_with(".mkv")).collect();
            assert_eq!(videos.len(), 2, "{chosen}: {videos:?}");
            assert!(
                videos.iter().any(|path| path.contains(marker)),
                "{chosen}: {videos:?}"
            );
            assert_eq!(
                site.case.app.store.recent_jobs(9).unwrap().len(),
                1,
                "{chosen}"
            );
        }
    }

    #[tokio::test]
    async fn a_wrong_episode_number_is_put_right() {
        let mut site = Site::new();
        with_source(&mut site).await;
        with_library(&site, &[1, 2, 3]).await;
        let id = site.case.series;
        site.case.engine.release(
            1,
            "[Oak] Harbor - S02E04 [1080p]",
            &[("[Oak] Harbor - S02E04.mkv", b"opener")],
        );
        site.case.follow(Rule {
            season: Some(2),
            ..Rule::default()
        });
        site.case.run().await;
        let paths = site.case.drive.paths();
        assert!(
            paths.contains(&"Harbor/Season 02/Harbor - S02E01 [Oak].mkv".to_owned()),
            "{paths:?}"
        );

        // Its correction takes the same place, and the next one follows on.
        site.case.engine.release(
            2,
            "[Oak] Harbor - S02E01v2 [1080p]",
            &[("[Oak] Harbor - S02E01v2.mkv", b"opener again")],
        );
        site.case.engine.release(
            3,
            "[Oak] Harbor - S02E02 [1080p]",
            &[("[Oak] Harbor - S02E02.mkv", b"second")],
        );
        site.case.run().await;
        let seconds: Vec<String> = site
            .case
            .drive
            .paths()
            .into_iter()
            .filter(|path| path.contains("Season 02/") && path.ends_with(".mkv"))
            .collect();
        assert_eq!(
            seconds,
            [
                "Harbor/Season 02/[Oak] Harbor - S02E01v2.mkv",
                "Harbor/Season 02/[Oak] Harbor - S02E02.mkv",
            ]
        );
        // Nor is the first one offered as something that is missing.
        let path = format!("/api/series/{id}/offers");
        let (_, offers) = site.ask("GET", &path, Value::Null).await;
        for offer in offers.as_array().unwrap() {
            assert_eq!(offer["owned"], true, "{offers}");
        }
        assert_eq!(site.case.app.store.library(id).unwrap().len(), 5);
    }

    #[tokio::test]
    async fn a_torrent_is_added_by_hand_as_it_is() {
        let mut site = Site::of(Kind::Other);
        site.set_up().await;
        let files: &[(&str, &[u8])] = &[
            ("read me.txt", b"hello"),
            ("disc 1/a.bin", b"first"),
            ("disc 1/more/b.bin", b"second"),
            ("empty.txt", b""),
        ];
        site.case.engine.release(1, "Elm Tools v1.2", files);
        site.case
            .engine
            .release(2, "Elm Tools v1.2", &[("x", b"1"), ("y", b"2")]);
        let source = |id: u8| {
            let hash = format!("{id:02x}").repeat(20);
            format!("https://example.org/{hash}.torrent")
        };
        // The name of a folder there is means that folder.
        let new = json!({ "root_id": site.case.root, "title": "harbor" });
        let look = json!({ "new": new, "source": source(1) });
        let (_, seen) = site.ask("POST", "/api/look", look).await;
        assert_eq!(seen["files"].as_array().unwrap().len(), 3, "{seen}");
        assert_eq!(seen["parts"][0]["sort"], "files");

        let add = json!({ "new": new, "source": source(1), "files": [1, 2] });
        let (status, added) = site.ask("POST", "/api/add", add).await;
        assert_eq!(status, StatusCode::OK, "{added}");
        assert_eq!(added["series"], site.case.series);
        // Another torrent of the same name goes beside it.
        let add = json!({ "new": new, "source": source(2) });
        site.ask("POST", "/api/add", add.clone()).await;
        let (status, _) = site.ask("POST", "/api/add", add).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "it is in the queue");
        site.case.work().await;
        assert_eq!(
            site.case.drive.paths(),
            [
                "Harbor/",
                "Harbor/Elm Tools v1.2 [02020202]/",
                "Harbor/Elm Tools v1.2 [02020202]/x",
                "Harbor/Elm Tools v1.2 [02020202]/y",
                "Harbor/Elm Tools v1.2/",
                "Harbor/Elm Tools v1.2/disc 1/",
                "Harbor/Elm Tools v1.2/disc 1/a.bin",
                "Harbor/Elm Tools v1.2/disc 1/more/",
                "Harbor/Elm Tools v1.2/disc 1/more/b.bin",
            ]
        );
        assert_eq!(
            site.case.events(EventKind::Filed),
            ["Harbor: Elm Tools v1.2", "Harbor: Elm Tools v1.2"]
        );
        // The rest of it joins what is there.
        let add = json!({ "new": new, "source": source(1), "files": [0] });
        site.ask("POST", "/api/add", add).await;
        site.case.work().await;
        let paths = site.case.drive.paths();
        assert!(paths.contains(&"Harbor/Elm Tools v1.2/read me.txt".to_owned()));

        // A scan reads the same places from Drive.
        let before = site.case.app.store.library(site.case.series).unwrap();
        let root = site.case.app.store.root(site.case.root).unwrap().unwrap();
        crate::upkeep::scan(&site.case.app, &root, true)
            .await
            .unwrap();
        let after = site.case.app.store.library(site.case.series).unwrap();
        assert!(before.keys().eq(after.keys()), "{after:?}");
    }

    #[tokio::test]
    async fn a_site_is_watched_from_its_bare_address() {
        let mut site = Site::of(Kind::Other);
        site.set_up().await;
        for id in 1..=3 {
            let title = format!("Elm Tools v1.{id}");
            site.case.engine.release(id, &title, &[("a", b"1")]);
        }
        let address = json!({ "address": "example.org" });
        let (_, found) = site.ask("POST", "/api/sites/find", address).await;
        assert_eq!(found["titles"][0], "Elm Tools v1.3", "{found}");
        assert!(found["place"]["pages"].is_string(), "{found}");

        let rule = json!({ "places": [found["place"]], "words": "", "past": {} });
        let make = |rule: &Value| json!({ "series_id": site.case.series, "rule": rule });
        let whole_site = make(&rule);
        let mut chosen = rule.clone();
        chosen["words"] = json!("elm");
        let chosen = make(&chosen);
        let (status, _) = site.ask("POST", "/api/errands", whole_site).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = site.ask("POST", "/api/errands", chosen).await;
        assert_eq!(status, StatusCode::OK);
        errands::round(&site.case.app).await.unwrap();
        let (_, home) = site.ask("GET", "/api/home", Value::Null).await;
        assert_eq!(home["looked_back"][0]["count"], 3, "{home}");

        let (_, all) = site.ask("GET", "/api/errands", Value::Null).await;
        let id = all[0]["id"].as_i64().unwrap();
        let path = format!("/api/errands/{id}/finds?state=found");
        let (_, finds) = site.ask("GET", &path, Value::Null).await;
        let left = json!({ "except": [finds[0]["release"]] });
        let path = format!("/api/errands/{id}/take");
        let (_, taken) = site.ask("POST", &path, left).await;
        assert_eq!(taken, 2);
    }
}

/// Watching sites for a folder of anything else.
mod watches {
    use tsukai_core::errand::{Errand, Place, Span};
    use tsukai_core::store::FindState;

    use super::*;

    /// When the watches of these tests begin.
    const BEGAN: i64 = 100;

    fn rule() -> Errand {
        let feed = format!("{SITE}q={{query}}");
        Errand {
            places: vec![Place {
                pages: Some(format!("{feed}&p={{page}}")),
                feed,
            }],
            words: "elm".into(),
            ..Errand::default()
        }
    }

    fn everything() -> Errand {
        Errand {
            past: Some(Span::default()),
            ..rule()
        }
    }

    impl Case {
        fn errand(&self, rule: &Errand) -> i64 {
            let store = &self.app.store;
            store.add_errand(self.series, rule, BEGAN).unwrap()
        }

        /// Put out a release with one file, named after its number.
        fn tool(&self, id: u8) {
            let name = format!("elm {id}.bin");
            let title = format!("Elm Tools v{id}");
            self.engine.release(id, &title, &[(&name, b"tool")]);
        }

        async fn round(&self) {
            self.app.errands.wake();
            errands::round(&self.app).await.unwrap();
        }

        /// Look around and work until all is done.
        async fn watch(&self) {
            for _ in 0..4 {
                self.round().await;
                self.work().await;
            }
        }

        fn tools(&self) -> Vec<String> {
            let mut paths = self.drive.paths();
            paths.retain(|path| !path.ends_with('/'));
            paths
        }

        fn count(&self, errand: i64, state: FindState) -> u64 {
            self.app.store.count_finds(errand, state).unwrap().0
        }
    }

    #[tokio::test]
    async fn new_releases_are_taken_once_and_old_ones_left_alone() {
        let case = Case::new(Kind::Other);
        case.errand(&rule());
        case.tool(1);
        case.tool(101);
        case.engine.release(102, "Oak Tools", &[("oak.bin", b"x")]);
        case.watch().await;
        assert_eq!(case.tools(), ["Harbor/elm 101.bin"]);
        case.tool(103);
        case.watch().await;
        assert_eq!(case.tools(), ["Harbor/elm 101.bin", "Harbor/elm 103.bin"]);
        assert_eq!(case.drive.uploads(), 2);
        assert_eq!(
            case.events(EventKind::Filed),
            ["Harbor: Elm Tools v103", "Harbor: Elm Tools v101"]
        );
    }

    #[tokio::test]
    async fn a_look_back_waits_for_a_choice() {
        let case = Case::new(Kind::Other);
        for id in 1..=7 {
            case.tool(id);
        }
        let id = case.errand(&Errand {
            past: Some(Span {
                from: Some(3),
                until: Some(7),
            }),
            ..rule()
        });
        case.watch().await;
        assert!(case.tools().is_empty());
        assert_eq!(case.count(id, FindState::Found), 4);
        let told = case.events(EventKind::Question);
        assert_eq!(told.len(), 1);
        assert!(told[0].contains("found 4 releases"), "{told:?}");

        let finds = case.app.store.finds(id, FindState::Found).unwrap();
        assert_eq!(finds[0].title, "Elm Tools v6");
        let left = [finds[0].release.clone()];
        case.app.store.take_finds_except(id, &left).unwrap();
        case.watch().await;
        assert_eq!(
            case.tools(),
            ["Harbor/elm 3.bin", "Harbor/elm 4.bin", "Harbor/elm 5.bin"]
        );
        // Many at once are no news, but the list of events has them.
        assert_eq!(case.events(EventKind::Filed).len(), 3);
        let mails = case.app.store.unmailed().unwrap();
        assert!(mails.iter().all(|event| event.kind != EventKind::Filed));
    }

    #[tokio::test]
    async fn a_changed_watch_does_not_take_what_came_out_before() {
        let case = Case::new(Kind::Other);
        let id = case.errand(&rule());
        case.tool(101);
        case.engine.release(102, "Oak Tools", &[("oak.bin", b"x")]);
        case.watch().await;
        let oak = Errand {
            words: "oak".into(),
            ..rule()
        };
        let store = &case.app.store;
        assert!(store.update_errand(id, &oak, true, 103).unwrap());
        case.engine
            .release(104, "Oak Tools 2", &[("oak 2.bin", b"x")]);
        case.watch().await;
        assert_eq!(case.tools(), ["Harbor/elm 101.bin", "Harbor/oak 2.bin"]);
    }

    /// The process dies at each point of a look back and of a download.
    #[tokio::test]
    async fn a_crash_loses_nothing_and_doubles_nothing() {
        for rounds in 0..4 {
            for step in ["children", "create_folder", "upload", "none"] {
                let mut case = Case::new(Kind::Other);
                for id in 1..=13 {
                    case.tool(id);
                }
                let id = case.errand(&everything());
                for _ in 0..rounds {
                    case.round().await;
                    case.app.store.take_finds_except(id, &[]).unwrap();
                }
                case.drive.fail_next(step);
                both_loops(&case.app).await.unwrap();
                case.restart();
                for _ in 0..20 {
                    // The wait after a failure is over.
                    for job in case.app.store.open_jobs().unwrap() {
                        if job.error.is_some() {
                            case.app.store.set_job(job.id, job.state, now()).unwrap();
                        }
                    }
                    case.round().await;
                    case.app.store.take_finds_except(id, &[]).unwrap();
                    case.work().await;
                }
                assert_eq!(case.tools().len(), 13, "{step} after {rounds}");
                assert_eq!(case.drive.uploads(), 13, "{step} after {rounds}");
            }
        }
    }

    /// The process dies after a download is queued and before that is noted.
    #[tokio::test]
    async fn a_find_that_is_queued_already_is_left_at_that() {
        let case = Case::new(Kind::Other);
        let id = case.errand(&rule());
        case.tool(101);
        case.watch().await;
        let store = &case.app.store;
        let find = store.finds(id, FindState::Queued).unwrap().remove(0);
        store.set_find(&find, FindState::Wanted).unwrap();
        case.watch().await;
        assert_eq!(case.count(id, FindState::Queued), 1);
        assert_eq!(case.states().len(), 1);
        assert_eq!(case.drive.uploads(), 1);
    }

    #[tokio::test]
    async fn what_is_stopped_during_its_lookup_is_not_downloaded() {
        let case = Case::new(Kind::Other);
        let id = case.errand(&rule());
        case.tool(101);
        let app = case.app.clone();
        case.engine.meanwhile(During::Inspect, move || {
            assert_eq!(app.store.pass_finds(id, FindState::Wanted).unwrap(), 1);
        });
        case.watch().await;
        assert!(case.states().is_empty());
        assert_eq!(case.count(id, FindState::Passed), 1);

        // The whole watch, which goes on once it is switched on again.
        case.tool(102);
        let app = case.app.clone();
        case.engine.meanwhile(During::Inspect, move || {
            assert!(app.store.update_errand(id, &rule(), false, 200).unwrap());
        });
        case.watch().await;
        assert!(case.states().is_empty());
        assert_eq!(case.count(id, FindState::Wanted), 1);
        let store = &case.app.store;
        assert!(store.update_errand(id, &rule(), true, 201).unwrap());
        case.watch().await;
        assert_eq!(case.tools().len(), 1);
    }

    #[tokio::test]
    async fn a_site_that_repeats_its_last_page_comes_to_an_end() {
        let case = Case::new(Kind::Other);
        case.engine.state.lock().repeats = true;
        for id in 1..=5 {
            case.tool(id);
        }
        let id = case.errand(&everything());
        case.watch().await;
        assert_eq!(case.count(id, FindState::Found), 5);
        let errand = case.app.store.errand(id).unwrap().unwrap();
        assert!(!errand.progress.is_looking_back());
        let before = case.engine.state.lock().read.len();
        case.round().await;
        // The feed alone.
        assert_eq!(case.engine.state.lock().read.len(), before + 1);
    }

    #[tokio::test]
    async fn what_came_out_while_nobody_looked_is_made_up_for() {
        let mut case = Case::new(Kind::Other);
        case.errand(&rule());
        case.tool(101);
        case.watch().await;
        case.restart();
        // The feed holds two, so three of these are past its end.
        for id in 102..=106 {
            case.tool(id);
        }
        case.watch().await;
        assert_eq!(case.tools().len(), 6, "{:?}", case.tools());
        assert_eq!(case.drive.uploads(), 6);
    }

    #[tokio::test]
    async fn a_torrent_nobody_can_read_does_not_hold_up_the_others() {
        let case = Case::new(Kind::Other);
        let id = case.errand(&rule());
        case.tool(101);
        case.tool(102);
        let lost = format!("{:02x}", 102).repeat(20);
        case.engine.state.lock().torrents.remove(&lost);
        case.watch().await;
        assert_eq!(case.tools(), ["Harbor/elm 101.bin"]);
        let waiting = case.app.store.finds(id, FindState::Wanted).unwrap();
        assert_eq!(waiting[0].attempts, 1);
        assert!(waiting[0].error.is_some());
    }

    #[tokio::test]
    async fn only_a_few_downloads_run_at_a_time() {
        let case = Case::new(Kind::Other);
        case.engine.state.lock().unshared = true;
        let id = case.errand(&rule());
        for id in 101..=102 {
            case.tool(id);
        }
        case.round().await;
        for id in 103..=106 {
            case.tool(id);
            case.round().await;
            case.work().await;
        }
        assert_eq!(case.count(id, FindState::Queued), 3);
        assert_eq!(case.count(id, FindState::Wanted), 3);
    }

    #[tokio::test]
    async fn a_torrent_larger_than_the_disk_is_held() {
        let case = Case::new(Kind::Other);
        case.errand(&rule());
        case.tool(101);
        let settings = Settings {
            // All but three bytes, and the file has four.
            min_free_bytes: crate::app::disk_size(&case.app.downloads).unwrap() - 3,
            ..case.app.settings().unwrap()
        };
        case.app
            .store
            .set_setting(Settings::KEY, &settings)
            .unwrap();
        case.watch().await;
        assert_eq!(case.states(), [JobState::Held]);
        assert!(case.tools().is_empty());
    }

    #[tokio::test]
    async fn what_other_downloads_still_need_is_kept_free() {
        let case = Case::new(Kind::Other);
        case.engine.state.lock().unshared = true;
        case.errand(&rule());
        case.tool(101);
        case.tool(102);
        case.round().await;
        case.work().await;
        let jobs = case.app.store.open_jobs().unwrap();
        let states = case.engine.torrents().await.unwrap().into_iter();
        let mut states: HashMap<_, _> = states.map(|one| (one.info_hash.clone(), one)).collect();
        let needed = |jobs: &[tsukai_core::store::Job], states: &HashMap<_, _>| {
            pipeline::still_coming(jobs, states, jobs[0].id)
        };
        assert_eq!(needed(&jobs, &states), 4);
        states.get_mut(&jobs[1].info_hash).unwrap().done = 3;
        assert_eq!(needed(&jobs, &states), 1);
        // One nobody shares does not hold the disk for itself.
        states.get_mut(&jobs[1].info_hash).unwrap().done = 0;
        case.app.store.job_unshared_told(jobs[1].id).unwrap();
        let jobs = case.app.store.open_jobs().unwrap();
        assert_eq!(needed(&jobs, &states), 0);
    }

    #[tokio::test]
    async fn a_folder_that_is_watched_outlives_a_scan() {
        let case = Case::new(Kind::Other);
        case.errand(&rule());
        let root = case.app.store.root(case.root).unwrap().unwrap();
        crate::upkeep::scan(&case.app, &root, true).await.unwrap();
        assert!(case.app.store.series(case.series).unwrap().is_some());
    }

    #[tokio::test]
    async fn anilist_hears_nothing_of_it() {
        let case = Case::new(Kind::Other);
        let refused = case.app.anilist.search("Harbor", Kind::Other).await;
        assert!(format!("{:#}", refused.unwrap_err()).contains("anime and manga only"));
        let settings = Settings {
            anilist: true,
            ..case.app.settings().unwrap()
        };
        case.app
            .store
            .set_setting(Settings::KEY, &settings)
            .unwrap();
        crate::upkeep::describe(&case.app).await.unwrap();
        let series = case.app.store.series(case.series).unwrap().unwrap();
        assert_eq!(series.meta, None);
    }
}
