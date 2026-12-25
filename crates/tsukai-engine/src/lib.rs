//! The part of Tsukai that talks to feeds and peers.
//!
//! It runs as a process of its own, usually in the network namespace of a VPN
//! container, and is driven over a unix socket. It holds no Proton session and
//! no database: whoever breaks into it finds downloads and nothing else.

mod client;
mod feed;
mod fetch;
mod listing;
mod server;
mod torrents;

use std::path::PathBuf;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tsukai_core::chapters::Book;
use tsukai_core::plan::TorrentFile;

pub use client::EngineClient;
pub use server::run;

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub socket: PathBuf,
    /// Shared with the application, which reads finished files from here.
    pub downloads: PathBuf,
    /// Torrent session state.
    pub state: PathBuf,
    /// The VPN's network device. Everything is bound to it.
    pub device: Option<String>,
    /// Run without a device. Peers then see the machine's own address.
    pub allow_no_vpn: bool,
    /// A file the VPN container writes its forwarded port to.
    pub port_file: Option<PathBuf>,
    /// The port to listen on when there is no such file.
    pub port: u16,
    /// Bytes per second; `None` for no limit.
    pub upload_limit: Option<u32>,
    pub download_limit: Option<u32>,
    /// Let feeds live on private addresses, such as an indexer at home.
    pub allow_private_sources: bool,
}

/// One entry of a feed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FeedEntry {
    pub title: String,
    /// Where the torrent is: the address of a `.torrent` or of the page it is
    /// on, a magnet link, or the file itself as a `data:` address.
    pub source: String,
    /// What identifies the entry when the feed is read again.
    pub id: String,
    pub page: Option<String>,
    /// Epoch seconds.
    pub published: Option<i64>,
    pub size: Option<u64>,
    pub seeders: Option<u32>,
    pub info_hash: Option<String>,
    pub trusted: bool,
    /// Who put it there, where the site says so.
    #[serde(default)]
    pub uploader: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TorrentInfo {
    pub info_hash: String,
    pub name: String,
    pub files: Vec<TorrentFile>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TorrentStatus {
    pub info_hash: String,
    /// Every chosen file is here and checked.
    pub finished: bool,
    pub error: Option<String>,
    /// Of the chosen files.
    pub total: u64,
    pub done: u64,
    /// Since the torrent was added, over restarts.
    pub uploaded: u64,
    /// Bytes per second.
    pub down_speed: u64,
    pub up_speed: u64,
    pub peers: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EngineStatus {
    pub device: Option<String>,
    /// Bound to a VPN device that is up.
    pub protected: bool,
    /// Whether peers and feeds can be reached at all right now.
    pub ready: bool,
    pub port: Option<u16>,
    /// The VPN forwards `port`, so peers can connect to us.
    pub forwarded: bool,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AddTorrent {
    pub source: String,
    pub info_hash: String,
    /// Every file wanted so far, not only the new ones.
    pub files: Vec<usize>,
}

/// A comic archive in a torrent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Within {
    pub source: String,
    pub info_hash: String,
    pub file: usize,
}

/// The engine as the application sees it.
#[async_trait]
pub trait Engine: Send + Sync {
    async fn status(&self) -> anyhow::Result<EngineStatus>;
    async fn feed(&self, url: &str) -> anyhow::Result<Vec<FeedEntry>>;
    /// Read one page of a site's list of torrents, which may be a feed as well.
    /// `later` for a page after the first, where a site that has no more often
    /// answers that there is no such page: that is an empty one.
    async fn listing(&self, url: &str, later: bool) -> anyhow::Result<Vec<FeedEntry>>;
    /// List a torrent's files without downloading any.
    async fn inspect(&self, source: &str) -> anyhow::Result<TorrentInfo>;
    /// Read what a comic archive holds from its end, without the rest of it.
    async fn peek(&self, within: &Within) -> anyhow::Result<Book>;
    /// Start a torrent, or widen the choice of files of a running one.
    async fn add(&self, torrent: &AddTorrent) -> anyhow::Result<()>;
    async fn torrents(&self) -> anyhow::Result<Vec<TorrentStatus>>;
    /// Stop a torrent and delete its files. Fine when it is already gone.
    async fn remove(&self, info_hash: &str) -> anyhow::Result<()>;
}

/// Where a torrent's files are, below the downloads folder.
pub fn torrent_folder(info_hash: &str) -> Option<String> {
    (info_hash.len() == 40 && info_hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| info_hash.to_ascii_lowercase())
}
