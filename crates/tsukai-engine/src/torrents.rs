//! The torrent session.

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use librqbit::api::TorrentIdOrHash;
use librqbit::dht::{DhtPersistenceConfig, Id20};
use librqbit::limits::LimitsConfig;
use librqbit::{
    AddTorrent as Add, AddTorrentOptions, AddTorrentResponse, ConnectionOptions, DhtSessionConfig,
    ListenerMode, ListenerOptions, ManagedTorrent, Session, SessionOptions,
    SessionPersistenceConfig,
};
use parking_lot::Mutex;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tsukai_core::chapters::{self, Book};
use tsukai_core::plan::TorrentFile;

use crate::{AddTorrent, EngineConfig, TorrentInfo, TorrentStatus, Within, torrent_folder};

/// How long to look for peers who can describe a magnet link.
const MAGNET_TIMEOUT: Duration = Duration::from_secs(90);
/// How long to wait for the end of an archive.
const PEEK_TIMEOUT: Duration = Duration::from_secs(60);
/// The directory of an archive is at its end, and far shorter than this.
const END: u64 = 512 << 10;
/// Torrent files kept from an inspection, for the add that usually follows.
const KEPT_FILES: usize = 32;
/// And how large they may be together. Most are far below one megabyte.
const KEPT_BYTES: usize = 64 << 20;

pub struct Torrents {
    session: Arc<Session>,
    downloads: PathBuf,
    uploads: PathBuf,
    given: Mutex<HashMap<String, Given>>,
    inspected: Mutex<Vec<(String, Vec<u8>)>>,
    peeks: Peeks,
    pub port: u16,
}

/// Torrents that are only here for a look into one of their files.
struct Peeks {
    /// Names the one there is, for a start after a crash in the middle of it.
    note: PathBuf,
    /// Held for as long as a look takes: there is one at a time.
    turn: tokio::sync::Mutex<()>,
    now: Mutex<Option<String>>,
    end: tokio::sync::Notify,
}

impl Peeks {
    fn new(state: &Path) -> Self {
        Self {
            note: state.join("peek"),
            turn: tokio::sync::Mutex::default(),
            now: Mutex::default(),
            end: tokio::sync::Notify::new(),
        }
    }
}

/// librqbit counts from zero at each start; this keeps the sum.
#[derive(Debug, Clone, Copy, Default)]
struct Given {
    before: u64,
    now: u64,
}

impl Given {
    fn observe(&mut self, session: u64) -> u64 {
        if session < self.now {
            self.before += self.now;
        }
        self.now = session;
        self.before + self.now
    }
}

impl Torrents {
    pub async fn start(config: &EngineConfig, port: u16) -> Result<Self> {
        for folder in [&config.downloads, &config.state] {
            std::fs::create_dir_all(folder)
                .with_context(|| format!("could not create {}", folder.display()))?;
        }
        let options = SessionOptions {
            // Its default place is the home folder, which a container may not have.
            dht: Some(DhtSessionConfig {
                persistence: Some(DhtPersistenceConfig {
                    config_filename: Some(config.state.join("dht.json")),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            bind_device_name: config.device.clone(),
            // The tunnel has no IPv6; a v6 socket could only go around it.
            ipv4_only: true,
            disable_local_service_discovery: true,
            fastresume: true,
            persistence: Some(SessionPersistenceConfig::Json {
                folder: Some(config.state.clone()),
            }),
            listen: Some(ListenerOptions {
                mode: ListenerMode::TcpAndUtp,
                listen_addr: SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)),
                enable_upnp_port_forwarding: false,
                ipv4_only: true,
                ..Default::default()
            }),
            connect: Some(ConnectionOptions::default()),
            ratelimits: LimitsConfig {
                upload_bps: config.upload_limit.and_then(std::num::NonZeroU32::new),
                download_bps: config.download_limit.and_then(std::num::NonZeroU32::new),
            },
            concurrent_init_limit: Some(2),
            ..Default::default()
        };
        let session = Session::new_with_opts(config.downloads.clone(), options)
            .await
            .context("could not start the torrent session")?;
        let uploads = config.state.join("uploads.json");
        let given = match std::fs::read(&uploads) {
            Ok(bytes) => serde_json::from_slice::<HashMap<String, u64>>(&bytes).unwrap_or_default(),
            Err(_) => HashMap::new(),
        };
        let torrents = Self {
            session,
            peeks: Peeks::new(&config.state),
            downloads: config.downloads.clone(),
            uploads,
            given: Mutex::new(
                given
                    .into_iter()
                    .map(|(hash, before)| (hash, Given { before, now: 0 }))
                    .collect(),
            ),
            inspected: Mutex::new(Vec::new()),
            port,
        };
        torrents.clear_peek().await?;
        Ok(torrents)
    }

    pub async fn stop(&self) {
        self.save_uploads();
        self.session.stop().await;
    }

    /// Wait for something, but not beyond the end of the session: another one
    /// may own its files and its port by then.
    async fn while_it_runs<T>(&self, work: impl Future<Output = T>) -> Result<T> {
        tokio::select! {
            done = work => Ok(done),
            () = self.session.cancellation_token().cancelled() => {
                bail!("the session is starting again")
            }
        }
    }

    /// Read a torrent's file list, from the bytes of a `.torrent` or a magnet.
    pub async fn inspect(&self, source: Source) -> Result<TorrentInfo> {
        let add = match &source {
            Source::Magnet(link) => Add::from_url(link.clone()),
            Source::File(bytes) => Add::from_bytes(bytes.clone()),
        };
        let options = AddTorrentOptions {
            list_only: true,
            ..Default::default()
        };
        let adding = self.session.add_torrent(add, Some(options));
        let answer = self
            .while_it_runs(tokio::time::timeout(MAGNET_TIMEOUT, adding))
            .await?
            .context("no peer could describe this torrent in time")??;
        let AddTorrentResponse::ListOnly(listed) = answer else {
            bail!("the torrent session did not list the files");
        };
        let info_hash = listed.info_hash.as_string();
        let files: Vec<_> = listed
            .info
            .iter_file_details()
            .enumerate()
            .map(|(index, file)| TorrentFile {
                index,
                path: file.filename.to_vec().join("/"),
                size: file.len,
            })
            .collect();
        let name = listed
            .info
            .name()
            .map_or_else(|| info_hash.clone(), |name| name.into_owned());

        let bytes = listed.torrent_bytes.to_vec();
        keep(&mut self.inspected.lock(), info_hash.clone(), bytes);
        Ok(TorrentInfo {
            info_hash,
            name,
            files,
        })
    }

    /// The torrent file of an earlier inspection.
    pub fn kept(&self, info_hash: &str) -> Option<Vec<u8>> {
        let kept = self.inspected.lock();
        kept.iter()
            .find(|(hash, _)| hash == info_hash)
            .map(|(_, bytes)| bytes.clone())
    }

    /// Read the directory of a comic archive, which is at its end, and leave
    /// the rest of the torrent alone.
    pub async fn peek(&self, within: &Within, source: Source) -> Result<Book> {
        let hash = torrent_folder(&within.info_hash).context("not a torrent hash")?;
        let _turn = self.peeks.turn.lock().await;
        if let Some(running) = self.find(&hash) {
            return self.read_end(running, within.file).await;
        }
        // Noted first: the session takes its torrents up again after a crash.
        std::fs::write(&self.peeks.note, &hash)?;
        let end = self.peeks.end.notified();
        tokio::pin!(end);
        end.as_mut().enable();
        *self.peeks.now.lock() = Some(hash.clone());
        let look = async {
            let options = AddTorrentOptions {
                only_files: Some(Vec::new()),
                output_folder: Some(self.peek_folder(&hash).to_string_lossy().into_owned()),
                overwrite: true,
                ..Default::default()
            };
            let add = match source {
                Source::Magnet(link) => Add::from_url(link),
                Source::File(bytes) => Add::from_bytes(bytes),
            };
            let adding = self.session.add_torrent(add, Some(options));
            let added = tokio::time::timeout(PEEK_TIMEOUT, adding)
                .await
                .context("no peer could describe this torrent in time")??;
            let AddTorrentResponse::Added(_, handle) = added else {
                bail!("the source now holds another torrent");
            };
            if handle.info_hash().as_string() != hash {
                self.session
                    .delete(TorrentIdOrHash::Hash(handle.info_hash()), true)
                    .await?;
                bail!("the source now holds another torrent");
            }
            self.read_end(handle, within.file).await
        };
        let book = tokio::select! {
            book = self.while_it_runs(look) => book.flatten(),
            () = end => Err(anyhow::anyhow!("it is being downloaded now")),
        };
        // After the end of the session the next one clears up.
        let cleared = if self.session.cancellation_token().is_cancelled() {
            Ok(())
        } else {
            self.clear_peek().await
        };
        *self.peeks.now.lock() = None;
        cleared.and(book)
    }

    async fn read_end(&self, torrent: Arc<ManagedTorrent>, file: usize) -> Result<Book> {
        let read = async {
            let mut stream = torrent.stream(file).await?;
            let size = stream.len();
            stream
                .seek(std::io::SeekFrom::Start(size.saturating_sub(END)))
                .await?;
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes).await?;
            anyhow::Ok((size, bytes))
        };
        let (size, bytes) = self
            .while_it_runs(tokio::time::timeout(PEEK_TIMEOUT, read))
            .await?
            .context("nobody sent the part that says so in time")??;
        chapters::inspect_end(size, bytes).context("this is no archive that can be read")
    }

    /// Make way for a download of the torrent that is being looked into.
    pub async fn end_peek(&self, info_hash: &str) {
        let same = |now: &String| now.eq_ignore_ascii_case(info_hash);
        if self.peeks.now.lock().as_ref().is_some_and(same) {
            self.peeks.end.notify_waiters();
            drop(self.peeks.turn.lock().await);
        }
    }

    fn peek_folder(&self, hash: &str) -> PathBuf {
        self.downloads.join(format!("peek-{hash}"))
    }

    /// Remove the torrent of a look, also of one that a crash cut short.
    async fn clear_peek(&self) -> Result<()> {
        let hash = match std::fs::read_to_string(&self.peeks.note) {
            Ok(hash) => hash,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if let Some(hash) = torrent_folder(&hash) {
            if let (Some(_), Some(id)) = (self.find(&hash), id(&hash)) {
                self.session.delete(id, true).await?;
            }
            remove_folder(&self.peek_folder(&hash))?;
        }
        std::fs::remove_file(&self.peeks.note)?;
        Ok(())
    }

    fn find(&self, info_hash: &str) -> Option<Arc<ManagedTorrent>> {
        self.session.get(id(info_hash)?)
    }

    pub fn has(&self, info_hash: &str) -> bool {
        self.find(info_hash).is_some()
    }

    pub async fn add(&self, torrent: &AddTorrent, source: Option<Source>) -> Result<()> {
        let folder = torrent_folder(&torrent.info_hash).context("not a torrent hash")?;
        if torrent.files.is_empty() {
            bail!("no files were chosen");
        }
        if let Some(running) = self.find(&torrent.info_hash) {
            let checked = running.wait_until_initialized();
            self.while_it_runs(tokio::time::timeout(Duration::from_secs(600), checked))
                .await?
                .context("the files on disk are still being checked")??;
            let wanted: HashSet<usize> = torrent.files.iter().copied().collect();
            let chosen: Option<HashSet<usize>> = running
                .only_files()
                .map(|files| files.into_iter().collect());
            if chosen.as_ref() != Some(&wanted) {
                self.session.update_only_files(&running, &wanted).await?;
            }
            if running.is_paused() {
                self.session.unpause(&running).await?;
            }
            return Ok(());
        }
        let add = match source.context("the torrent file is missing")? {
            Source::Magnet(link) => Add::from_url(link),
            Source::File(bytes) => Add::from_bytes(bytes),
        };
        let options = AddTorrentOptions {
            only_files: Some(torrent.files.clone()),
            output_folder: Some(self.downloads.join(&folder).to_string_lossy().into_owned()),
            // Without it, files from before a restart are an error.
            overwrite: true,
            ..Default::default()
        };
        let adding = self.session.add_torrent(add, Some(options));
        let handle = self
            .while_it_runs(tokio::time::timeout(MAGNET_TIMEOUT, adding))
            .await?
            .context("no peer could describe this torrent in time")??
            .into_handle()
            .context("the torrent session did not take the torrent")?;
        let got = handle.info_hash().as_string();
        if got != folder {
            self.session
                .delete(TorrentIdOrHash::Hash(handle.info_hash()), true)
                .await?;
            bail!("the source now holds another torrent, {got}");
        }
        Ok(())
    }

    pub fn list(&self) -> Vec<TorrentStatus> {
        let handles: Vec<_> = self
            .session
            .with_torrents(|torrents| torrents.map(|(_, torrent)| torrent.clone()).collect());
        let peeked = self.peeks.now.lock().clone();
        let mut given = self.given.lock();
        handles
            .into_iter()
            .filter(|torrent| Some(torrent.info_hash().as_string()) != peeked)
            .map(|torrent| {
                let info_hash = torrent.info_hash().as_string();
                let stats = torrent.stats();
                let speed = |mbps: f64| (mbps * 1024.0 * 1024.0) as u64;
                let (down_speed, up_speed, peers) = stats.live.as_ref().map_or((0, 0, 0), |live| {
                    (
                        speed(live.download_speed.mbps),
                        speed(live.upload_speed.mbps),
                        live.snapshot.peer_stats.live,
                    )
                });
                let uploaded = given
                    .entry(info_hash.clone())
                    .or_default()
                    .observe(stats.uploaded_bytes);
                TorrentStatus {
                    info_hash,
                    finished: stats.finished && stats.error.is_none(),
                    error: stats.error,
                    total: stats.total_bytes,
                    done: stats.progress_bytes,
                    uploaded,
                    down_speed,
                    up_speed,
                    peers,
                }
            })
            .collect()
    }

    pub async fn remove(&self, info_hash: &str) -> Result<()> {
        let folder = torrent_folder(info_hash).context("not a torrent hash")?;
        if let (Some(_), Some(id)) = (self.find(info_hash), id(info_hash)) {
            self.session.delete(id, true).await?;
        }
        // librqbit leaves folders, and files it was not told about.
        remove_folder(&self.downloads.join(&folder))?;
        self.given.lock().remove(&folder);
        self.save_uploads();
        Ok(())
    }

    pub fn save_uploads(&self) {
        let totals: HashMap<_, _> = self
            .given
            .lock()
            .iter()
            .map(|(hash, given)| (hash.clone(), given.before + given.now))
            .collect();
        let temporary = self.uploads.with_extension("tmp");
        let written = serde_json::to_vec(&totals)
            .map_err(std::io::Error::other)
            .and_then(|bytes| std::fs::write(&temporary, bytes))
            .and_then(|()| std::fs::rename(&temporary, &self.uploads));
        if let Err(e) = written {
            tracing::warn!("could not save the upload totals: {e}");
        }
    }
}

fn id(info_hash: &str) -> Option<TorrentIdOrHash> {
    info_hash.parse::<Id20>().ok().map(TorrentIdOrHash::Hash)
}

fn remove_folder(folder: &Path) -> Result<()> {
    match std::fs::remove_dir_all(folder) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("could not delete {}", folder.display())),
    }
}

/// A torrent on its way into the session.
pub enum Source {
    Magnet(String),
    File(Vec<u8>),
}

/// Keep the file of the latest inspection, and drop the oldest for it.
fn keep(kept: &mut Vec<(String, Vec<u8>)>, info_hash: String, bytes: Vec<u8>) {
    kept.retain(|(hash, _)| *hash != info_hash);
    kept.push((info_hash, bytes));
    let size = |kept: &[(String, Vec<u8>)]| kept.iter().map(|(_, own)| own.len()).sum::<usize>();
    while kept.len() > KEPT_FILES || (kept.len() > 1 && size(kept) > KEPT_BYTES) {
        kept.remove(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspected_files_stay_within_bounds() {
        let mut kept = Vec::new();
        for number in 0..40 {
            keep(&mut kept, number.to_string(), vec![0]);
        }
        assert_eq!((kept.len(), kept[0].0.as_str()), (KEPT_FILES, "8"));
        for name in ["a", "b", "b", "c"] {
            keep(&mut kept, name.into(), vec![0; KEPT_BYTES / 2]);
        }
        let names: Vec<&str> = kept.iter().map(|(hash, _)| hash.as_str()).collect();
        assert_eq!(names, ["b", "c"]);
    }

    #[test]
    fn what_was_given_adds_up_over_restarts() {
        let mut given = Given {
            before: 100,
            now: 0,
        };
        assert_eq!(given.observe(5), 105);
        assert_eq!(given.observe(20), 120);
        // The session began again.
        assert_eq!(given.observe(3), 123);
    }

    fn config(folder: &Path) -> EngineConfig {
        EngineConfig {
            socket: folder.join("engine.sock"),
            downloads: folder.join("downloads"),
            state: folder.join("state"),
            device: None,
            allow_no_vpn: true,
            port_file: None,
            port: 0,
            upload_limit: None,
            download_limit: None,
            allow_private_sources: true,
        }
    }

    /// Two sessions on this machine, one of which has the files.
    struct Pair {
        dir: tempfile::TempDir,
        seeder: Arc<Session>,
        torrents: Torrents,
        /// The torrent file.
        file: Vec<u8>,
    }

    impl Pair {
        async fn new(files: &[(&str, Vec<u8>)]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let origin = dir.path().join("origin");
            std::fs::create_dir(&origin).unwrap();
            for (name, body) in files {
                std::fs::write(origin.join(name), body).unwrap();
            }
            let free_port = || {
                std::net::TcpListener::bind("127.0.0.1:0")
                    .unwrap()
                    .local_addr()
                    .unwrap()
                    .port()
            };
            let (seed_port, own_port) = (free_port(), free_port());
            let offline = |port| SessionOptions {
                dht: None,
                disable_local_service_discovery: true,
                ipv4_only: true,
                listen: Some(ListenerOptions {
                    mode: ListenerMode::TcpOnly,
                    listen_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
                    ipv4_only: true,
                    ..Default::default()
                }),
                ..Default::default()
            };
            let seeder = Session::new_with_opts(dir.path().join("unused"), offline(seed_port))
                .await
                .unwrap();
            let (created, _) = seeder
                .create_and_serve_torrent(&origin, Default::default())
                .await
                .map_err(|e| anyhow::anyhow!("{e:?}"))
                .unwrap();
            let file = created.as_bytes().unwrap().to_vec();

            let config = config(dir.path());
            std::fs::create_dir_all(&config.state).unwrap();
            let torrents = Torrents {
                session: Session::new_with_opts(config.downloads.clone(), offline(own_port))
                    .await
                    .unwrap(),
                downloads: config.downloads.clone(),
                uploads: config.state.join("uploads.json"),
                given: Mutex::default(),
                inspected: Mutex::default(),
                peeks: Peeks::new(&config.state),
                port: own_port,
            };
            Self {
                dir,
                seeder,
                torrents,
                file,
            }
        }

        /// No tracker and no DHT here: the seeder calls on us itself.
        async fn greet(&self) {
            let known = self
                .seeder
                .with_torrents(|all| all.next().map(|(id, _)| id));
            if let Some(known) = known {
                let known = TorrentIdOrHash::Id(known);
                self.seeder.delete(known, false).await.unwrap();
            }
            let own = SocketAddr::from((Ipv4Addr::LOCALHOST, self.torrents.port));
            let options = AddTorrentOptions {
                initial_peers: Some(vec![own]),
                output_folder: Some(self.dir.path().join("origin").to_string_lossy().into()),
                overwrite: true,
                ..Default::default()
            };
            self.seeder
                .add_torrent(Add::from_bytes(self.file.clone()), Some(options))
                .await
                .unwrap();
        }
    }

    /// Call the seeder until the torrent is in the session, as a look waits
    /// for peers of its own.
    async fn greet_once_there(pair: &Pair, info_hash: &str) {
        while !pair.torrents.has(info_hash) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        pair.greet().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_look_into_an_archive_takes_only_its_end() {
        use std::io::Write as _;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for page in 0..24u8 {
            let name = format!("Harbor - c{:03} - p{page:03}.jpg", 4 + page / 12);
            zip.start_file(name, stored).unwrap();
            zip.write_all(&vec![page; 1 << 20]).unwrap();
        }
        let volume = zip.finish().unwrap().into_inner();
        let pair = Pair::new(&[
            ("Harbor v01.cbz", vec![7; 300_000]),
            ("Harbor v02.cbz", volume),
        ])
        .await;
        let source = || Source::File(pair.file.clone());
        let info = pair.torrents.inspect(source()).await.unwrap();
        let at = |name: &str| {
            let file = info.files.iter().find(|file| file.path == name);
            file.unwrap().index
        };
        let within = |name: &str| Within {
            source: String::new(),
            info_hash: info.info_hash.clone(),
            file: at(name),
        };
        let second = within("Harbor v02.cbz");
        let (book, (), listed) = tokio::join!(
            pair.torrents.peek(&second, source()),
            greet_once_there(&pair, &info.info_hash),
            async {
                while !pair.torrents.has(&info.info_hash) {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                pair.torrents.list().len()
            },
        );
        let chapters = book.unwrap().chapters;
        assert_eq!(
            chapters.into_iter().collect::<Vec<_>>(),
            [("4".to_owned(), 12), ("5".to_owned(), 12)]
        );
        let sent: u64 = pair
            .seeder
            .with_torrents(|all| all.map(|(_, torrent)| torrent.stats().uploaded_bytes).sum());
        assert!((1..12 << 20).contains(&sent), "{sent} bytes of 24 MiB");
        // It is nobody's download, and nothing stays of it.
        assert_eq!(listed, 0);
        assert!(!pair.torrents.has(&info.info_hash));
        assert!(!pair.torrents.peek_folder(&info.info_hash).exists());
        assert!(!pair.torrents.peeks.note.exists());

        // A download of the same torrent does not wait for a look that nobody
        // answers.
        let first = within("Harbor v01.cbz");
        let began = std::time::Instant::now();
        pair.seeder.stop().await;
        let (book, ()) = tokio::join!(pair.torrents.peek(&first, source()), async {
            while !pair.torrents.has(&info.info_hash) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            pair.torrents.end_peek(&info.info_hash).await;
            assert!(!pair.torrents.has(&info.info_hash));
        });
        assert!(book.is_err());
        assert!(began.elapsed() < PEEK_TIMEOUT / 2);

        // One that a crash cut short is cleared up at the next start.
        std::fs::write(&pair.torrents.peeks.note, &info.info_hash).unwrap();
        let folder = pair.torrents.peek_folder(&info.info_hash);
        std::fs::create_dir_all(&folder).unwrap();
        pair.torrents.clear_peek().await.unwrap();
        assert!(!folder.exists());
        assert!(!pair.torrents.peeks.note.exists());
    }

    /// The other session takes one of the files, then widens its choice.
    #[tokio::test(flavor = "multi_thread")]
    async fn chosen_files_arrive_from_a_peer_and_the_choice_can_grow() {
        let body = |seed: u8| -> Vec<u8> {
            (0..300_000u32)
                .map(|n| (n.wrapping_mul(2_654_435_761) >> 13) as u8 ^ seed)
                .collect()
        };
        let pair = Pair::new(&[("Harbor 001.cbz", body(1)), ("Harbor 002.cbz", body(2))]).await;
        let (torrents, file) = (&pair.torrents, pair.file.clone());
        let info = torrents.inspect(Source::File(file)).await.unwrap();
        assert_eq!(info.files.len(), 2);
        let second = info
            .files
            .iter()
            .find(|file| file.path == "Harbor 002.cbz")
            .unwrap()
            .index;

        let mut torrent = AddTorrent {
            source: String::new(),
            info_hash: info.info_hash.clone(),
            files: vec![second],
        };
        let kept = torrents.kept(&info.info_hash).unwrap();
        torrents
            .add(&torrent, Some(Source::File(kept)))
            .await
            .unwrap();
        let handle = torrents.find(&info.info_hash).unwrap();
        pair.greet().await;
        let arrived = async |count: usize| {
            for _ in 0..300 {
                let status = &torrents.list()[0];
                if status.finished
                    && torrents.session.get(id(&info.info_hash).unwrap()).is_some()
                    && handle.only_files().is_none_or(|files| files.len() == count)
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            panic!("nothing arrived: {:?}", torrents.list());
        };
        arrived(1).await;
        let folder = torrents.downloads.join(&info.info_hash);
        assert_eq!(
            std::fs::read(folder.join("Harbor 002.cbz")).unwrap(),
            body(2)
        );

        torrent.files = info.files.iter().map(|file| file.index).collect();
        torrents.add(&torrent, None).await.unwrap();
        arrived(2).await;
        assert_eq!(
            std::fs::read(folder.join("Harbor 001.cbz")).unwrap(),
            body(1)
        );

        torrents.remove(&info.info_hash).await.unwrap();
        assert!(!folder.exists());
        assert!(!torrents.has(&info.info_hash));
        // Once more is no error: the application may ask again after a crash.
        torrents.remove(&info.info_hash).await.unwrap();
        assert!(torrents.remove("../../etc").await.is_err());
    }
}
