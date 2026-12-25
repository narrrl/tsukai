//! The engine process: watches the VPN, runs the session, answers the socket.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;
use tsukai_core::chapters::Book;

use crate::fetch::{Fetcher, Refused, torrent_on};
use crate::torrents::{Source, Torrents};
use crate::{
    AddTorrent, EngineConfig, EngineStatus, FeedEntry, TorrentInfo, TorrentStatus, Within, feed,
    listing,
};

/// How long the VPN's device may be missing before the process gives up. In a
/// container that is what gets it started again, in the VPN's new namespace.
const DEVICE_PATIENCE: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_secs(5);

struct Running {
    config: EngineConfig,
    fetcher: Fetcher,
    /// `None` while the session starts again on another port. Only held for a
    /// moment: a magnet link may take minutes, and whoever wants to write in
    /// the meantime would keep everybody else out as well.
    torrents: RwLock<Option<Arc<Torrents>>>,
}

impl Running {
    async fn session(&self) -> Result<Arc<Torrents>> {
        let torrents = self.torrents.read().await;
        torrents.clone().context("the session is starting")
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Address {
    pub address: String,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Page {
    pub address: String,
    pub later: bool,
}

pub(crate) struct Failure(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for Failure {
    fn from(error: E) -> Self {
        Self(error.into())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (StatusCode::BAD_GATEWAY, format!("{:#}", self.0)).into_response()
    }
}

type Answer<T> = std::result::Result<Json<T>, Failure>;

fn device_is_up(device: &str) -> bool {
    device_works(Path::new("/sys/class/net"), device)
}

/// Whether the device is there and the tunnel behind it has a way out.
///
/// When the VPN's container dies, its network namespace lives on for as long as
/// the engine is in it. The tunnel's device can stay behind in there, but the
/// interface that carried the tunnel is gone, and the restarted VPN is in
/// another namespace. Only starting again gets the engine there.
fn device_works(interfaces: &Path, device: &str) -> bool {
    // A device name is one path component; anything else is not a device.
    if device.contains('/') || !interfaces.join(device).exists() {
        return false;
    }
    if device == "lo" {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(interfaces) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        name != "lo" && name != device && is_switched_on(&entry.path())
    })
}

/// The kernel adds idle tunnel devices of its own to every namespace, which
/// are never switched on.
fn is_switched_on(interface: &Path) -> bool {
    const IFF_UP: u32 = 1;
    std::fs::read_to_string(interface.join("flags"))
        .ok()
        .and_then(|flags| u32::from_str_radix(flags.trim().strip_prefix("0x")?, 16).ok())
        .is_some_and(|flags| flags & IFF_UP != 0)
}

/// Run the engine until it fails or `stop` resolves.
pub async fn run(config: EngineConfig, stop: impl Future<Output = ()> + Send) -> Result<()> {
    match &config.device {
        Some(device) => {
            let mut waited = Duration::ZERO;
            while !device_is_up(device) {
                if waited >= DEVICE_PATIENCE {
                    bail!("the VPN device {device} did not come up");
                }
                tokio::time::sleep(TICK).await;
                waited += TICK;
            }
        }
        None if config.allow_no_vpn => {
            tracing::warn!("running without a VPN: peers see this machine's own address");
        }
        None => bail!(
            "no VPN device is set. Set engine.device, or engine.allow_no_vpn = true to run \
             without one, which shows this machine's address to every peer"
        ),
    }

    let port = forwarded_port(&config).unwrap_or(config.port);
    let torrents = Torrents::start(&config, port).await?;
    tracing::info!(port, device = config.device, "torrent session started");
    let running = Arc::new(Running {
        fetcher: Fetcher::new(config.device.as_deref(), config.allow_private_sources)?,
        torrents: RwLock::new(Some(Arc::new(torrents))),
        config,
    });

    let socket = &running.config.socket;
    if let Some(folder) = socket.parent() {
        std::fs::create_dir_all(folder)?;
    }
    // Left behind by a process that was killed.
    match std::fs::remove_file(socket) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let listener = tokio::net::UnixListener::bind(socket)
        .with_context(|| format!("could not listen on {}", socket.display()))?;

    let serve = axum::serve(listener, router(running.clone()));
    let result = tokio::select! {
        result = serve => result.map_err(Into::into),
        result = watch(running.clone()) => result,
        () = stop => Ok(()),
    };
    if let Some(torrents) = running.torrents.write().await.take() {
        torrents.stop().await;
    }
    let _ = std::fs::remove_file(&running.config.socket);
    result
}

fn forwarded_port(config: &EngineConfig) -> Option<u16> {
    let text = std::fs::read_to_string(config.port_file.as_ref()?).ok()?;
    // One port a line; the first is as good as any.
    text.lines()
        .next()?
        .trim()
        .parse()
        .ok()
        .filter(|port| *port != 0)
}

/// Follow the VPN: leave when its device is gone, move when its port changes.
async fn watch(running: Arc<Running>) -> Result<()> {
    let mut missing = Duration::ZERO;
    let mut ticks = 0u32;
    loop {
        tokio::time::sleep(TICK).await;
        ticks = ticks.wrapping_add(1);
        if let Some(device) = &running.config.device {
            if device_is_up(device) {
                missing = Duration::ZERO;
            } else {
                missing += TICK;
                if missing >= DEVICE_PATIENCE {
                    bail!("the VPN device {device} is gone, or cut off from the network");
                }
                continue;
            }
        }
        if ticks.is_multiple_of(12)
            && let Some(torrents) = &*running.torrents.read().await
        {
            // Reading the list is what adds up the uploads.
            torrents.list();
            torrents.save_uploads();
        }
        let Some(port) = forwarded_port(&running.config) else {
            continue;
        };
        let mut torrents = running.torrents.write().await;
        if torrents.as_ref().is_some_and(|now| now.port == port) {
            continue;
        }
        // The session's port is fixed when it starts.
        tracing::info!(
            port,
            "the forwarded port changed, starting the session again"
        );
        if let Some(old) = torrents.take() {
            old.stop().await;
        }
        *torrents = Some(Arc::new(Torrents::start(&running.config, port).await?));
    }
}

fn router(running: Arc<Running>) -> Router {
    Router::new()
        .route("/status", get(status))
        .route("/feed", post(read_feed))
        .route("/listing", post(read_listing))
        .route("/inspect", post(inspect))
        .route("/peek", post(peek))
        .route("/torrents", get(list).post(add))
        .route("/torrents/{info_hash}", delete(remove))
        .with_state(running)
}

async fn status(State(running): State<Arc<Running>>) -> Json<EngineStatus> {
    let device = running.config.device.clone();
    let up = device.as_deref().is_some_and(device_is_up);
    let torrents = running.torrents.read().await;
    Json(EngineStatus {
        protected: up,
        ready: torrents.is_some() && (up || device.is_none()),
        port: torrents.as_ref().map(|torrents| torrents.port),
        forwarded: forwarded_port(&running.config).is_some(),
        device,
        version: env!("CARGO_PKG_VERSION").into(),
    })
}

/// What a `.torrent` file given as an address begins with.
const TORRENT_DATA: &str = "data:application/x-bittorrent;base64,";

async fn read_feed(
    State(running): State<Arc<Running>>,
    Json(url): Json<Address>,
) -> Answer<Vec<FeedEntry>> {
    let body = running.fetcher.get(&url.address).await?;
    Ok(Json(feed::parse(&String::from_utf8_lossy(&body))?))
}

async fn read_listing(
    State(running): State<Arc<Running>>,
    Json(page): Json<Page>,
) -> Answer<Vec<FeedEntry>> {
    let body = match running.fetcher.get(&page.address).await {
        Ok(body) => body,
        Err(e) if page.later && is_past_the_end(&e) => return Ok(Json(Vec::new())),
        Err(e) => return Err(e.into()),
    };
    Ok(Json(entries(
        &String::from_utf8_lossy(&body),
        &page.address,
    )?))
}

/// Whether a site says that it has no such page.
fn is_past_the_end(error: &anyhow::Error) -> bool {
    use axum::http::StatusCode as Status;
    let refused = error
        .downcast_ref::<Refused>()
        .map(|refused| refused.status);
    matches!(refused, Some(Status::NOT_FOUND | Status::FORBIDDEN))
}

/// The entries of a feed, or of a page with a list.
fn entries(body: &str, address: &str) -> Result<Vec<FeedEntry>> {
    let start = body.trim_start_matches('\u{feff}').trim_start();
    let start: String = start.chars().take(200).collect::<String>().to_lowercase();
    if ["<?xml", "<rss", "<rdf"]
        .iter()
        .any(|own| start.starts_with(own))
        && !start.contains("<html")
    {
        return feed::parse(body);
    }
    listing::parse(body, address)
}

impl Running {
    async fn source(&self, address: &str) -> Result<Source> {
        if address.starts_with("magnet:") {
            return Ok(Source::Magnet(address.to_owned()));
        }
        if let Some(file) = address.strip_prefix(TORRENT_DATA) {
            let bytes = base64::engine::general_purpose::STANDARD.decode(file);
            return Ok(Source::File(
                bytes.context("the file did not arrive whole")?,
            ));
        }
        let body = self.fetcher.get(address).await?;
        // A torrent is a dictionary, which begins with a `d`.
        if body.first() == Some(&b'd') {
            return Ok(Source::File(body));
        }
        let link = torrent_on(&String::from_utf8_lossy(&body), address)?;
        if link.starts_with("magnet:") {
            return Ok(Source::Magnet(link));
        }
        Ok(Source::File(self.fetcher.get(&link).await?))
    }
}

async fn inspect(
    State(running): State<Arc<Running>>,
    Json(url): Json<Address>,
) -> Answer<TorrentInfo> {
    let source = running.source(&url.address).await?;
    Ok(Json(running.session().await?.inspect(source).await?))
}

async fn peek(State(running): State<Arc<Running>>, Json(within): Json<Within>) -> Answer<Book> {
    let source = match running.session().await?.kept(&within.info_hash) {
        Some(bytes) => Source::File(bytes),
        None => running.source(&within.source).await?,
    };
    let torrents = running.session().await?;
    Ok(Json(torrents.peek(&within, source).await?))
}

async fn add(State(running): State<Arc<Running>>, Json(torrent): Json<AddTorrent>) -> Answer<()> {
    let torrents = running.session().await?;
    torrents.end_peek(&torrent.info_hash).await;
    if torrents.has(&torrent.info_hash) {
        torrents.add(&torrent, None).await?;
        return Ok(Json(()));
    }
    let source = match torrents.kept(&torrent.info_hash) {
        Some(bytes) => Source::File(bytes),
        None => running.source(&torrent.source).await?,
    };
    // Fetching takes a while, and there may be another session by now.
    let torrents = running.session().await?;
    torrents.add(&torrent, Some(source)).await?;
    Ok(Json(()))
}

async fn list(State(running): State<Arc<Running>>) -> Answer<Vec<TorrentStatus>> {
    Ok(Json(running.session().await?.list()))
}

async fn remove(
    State(running): State<Arc<Running>>,
    UrlPath(info_hash): UrlPath<String>,
) -> Answer<()> {
    running.session().await?.remove(&info_hash).await?;
    Ok(Json(()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Engine, EngineClient};

    fn config(folder: &Path) -> EngineConfig {
        EngineConfig {
            socket: folder.join("run/engine.sock"),
            downloads: folder.join("downloads"),
            state: folder.join("state"),
            device: None,
            allow_no_vpn: false,
            port_file: Some(folder.join("port")),
            port: 0,
            upload_limit: None,
            download_limit: None,
            allow_private_sources: false,
        }
    }

    #[tokio::test]
    async fn it_does_not_start_without_a_vpn_unless_told_to() {
        let dir = tempfile::tempdir().unwrap();
        let error = run(config(dir.path()), std::future::pending())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("allow_no_vpn"), "{error}");
        assert!(!dir.path().join("state").exists());
    }

    /// Nobody can describe the torrent, and still everything else goes on.
    #[tokio::test]
    async fn a_slow_magnet_link_holds_nobody_up() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = config(dir.path());
        config.device = Some("lo".into());
        let torrents = Torrents::start(&config, 0).await.unwrap();
        let running = Arc::new(Running {
            fetcher: Fetcher::new(None, false).unwrap(),
            torrents: RwLock::new(Some(Arc::new(torrents))),
            config,
        });
        let address = format!("magnet:?xt=urn:btih:{}", "ab".repeat(20));
        let asked = tokio::spawn(inspect(State(running.clone()), Json(Address { address })));
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!asked.is_finished());

        // What follows the port asks for this lock again and again.
        let mut torrents = tokio::time::timeout(Duration::from_secs(5), running.torrents.write())
            .await
            .expect("the lock is held while a magnet link is looked up");
        // A session that ends takes what waits for it along.
        torrents.take().unwrap().stop().await;
        let answer = tokio::time::timeout(Duration::from_secs(5), asked).await;
        let failure = answer.unwrap().unwrap().err().unwrap();
        assert!(failure.0.to_string().contains("starting"), "{}", failure.0);
    }

    #[test]
    fn a_page_is_read_whether_it_is_a_feed_or_a_list() {
        let read = |body: &str| entries(body, "https://example.org/").unwrap().len();
        let feed = "<?xml version='1.0'?><rss><channel><item><title>Harbor</title>\
                    <link>https://example.org/1.torrent</link></item></channel></rss>";
        assert_eq!(read(feed), 1);
        let list = "<!DOCTYPE html><table><tr><td><a href='/view/1'>Harbor</a>\
                    <a href='/1.torrent'>get</a></td></tr></table>";
        assert_eq!(read(list), 1);
    }

    #[test]
    fn a_device_is_a_name_and_not_a_path() {
        assert!(device_is_up("lo"));
        assert!(!device_is_up("tun-none"));
        assert!(!device_is_up("../net/lo"));
    }

    #[test]
    fn a_tunnel_left_behind_by_its_vpn_does_not_count() {
        let dir = tempfile::tempdir().unwrap();
        let interface = |name: &str, flags: &str| {
            std::fs::create_dir_all(dir.path().join(name)).unwrap();
            std::fs::write(dir.path().join(name).join("flags"), flags).unwrap();
        };
        interface("lo", "0x9\n");
        interface("tun0", "0x1091\n");
        interface("tunl0", "0x80\n");
        assert!(!device_works(dir.path(), "tun0"));
        interface("eth0", "0x1003\n");
        assert!(device_works(dir.path(), "tun0"));
        assert!(!device_works(dir.path(), "tun1"));
    }

    #[test]
    fn a_forwarded_port_is_read_once_it_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let config = config(dir.path());
        assert_eq!(forwarded_port(&config), None);
        for (text, port) in [
            ("", None),
            ("0\n", None),
            ("51820\n", Some(51820)),
            ("99999", None),
        ] {
            std::fs::write(dir.path().join("port"), text).unwrap();
            assert_eq!(forwarded_port(&config), port, "{text:?}");
        }
    }

    /// Bound to the loopback device: the whole process, without reaching out.
    #[tokio::test(flavor = "multi_thread")]
    async fn it_answers_on_its_socket_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = config(dir.path());
        config.device = Some("lo".into());
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let socket = config.socket.clone();
        let engine = tokio::spawn(run(config, async {
            let _ = stopped.await;
        }));
        let client = EngineClient::new(&socket).unwrap();
        let mut status = client.status().await;
        for _ in 0..100 {
            if status.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            status = client.status().await;
        }
        let status = status.unwrap();
        assert!(status.ready && status.protected && !status.forwarded);
        assert!(client.torrents().await.unwrap().is_empty());
        let refused = client.feed("http://127.0.0.1:8000/").await.unwrap_err();
        assert!(refused.to_string().contains("private network"), "{refused}");
        stop.send(()).unwrap();
        engine.await.unwrap().unwrap();
        assert!(!socket.exists());
    }
}
