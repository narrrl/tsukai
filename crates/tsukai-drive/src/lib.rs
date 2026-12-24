//! Tsukai's library in Proton Drive.
//!
//! [`Account`] signs in and keeps the session, [`Drive`] is what the rest of
//! the program may do with it, and [`file`] puts a finished download in place.
//! Nothing here deletes: the most that ever happens to a file is the trash.

mod account;
mod drive;
#[cfg(any(test, feature = "fake"))]
pub mod fake;
mod filing;
mod scan;
mod session;

use std::path::Path;

use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tsukai_core::release::Kind;
use tsukai_core::store::ScannedSeries;

pub use account::{Account, Ask, DISCLOSURE, LoginStep};
pub use filing::{Conflict, Filing, Spot, file, prepare, season_folder};
pub use scan::read_series;
pub use session::SessionStore;

/// A file or folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub uid: String,
    pub parent: Option<String>,
    pub name: String,
    pub folder: bool,
    /// Plaintext size where it is known, else what it takes up in Drive.
    pub size: u64,
}

/// A place a library folder can be looked for: My Files, or a computer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Volume {
    pub uid: String,
    pub name: String,
    pub device: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quota {
    pub used: u64,
    pub total: u64,
}

/// There is no usable Proton session. Only a person can change that.
#[derive(Debug, thiserror::Error)]
#[error("Proton needs you to sign in again")]
pub struct SignedOut;

/// Whether `error` comes from [`SignedOut`].
pub fn is_signed_out(error: &anyhow::Error) -> bool {
    error.downcast_ref::<SignedOut>().is_some()
}

/// What the program does with Drive. Ids are Drive node ids as text.
#[async_trait]
pub trait Drive: Send + Sync {
    async fn volumes(&self) -> Result<Vec<Volume>>;
    async fn quota(&self) -> Result<Quota>;
    async fn entry(&self, uid: &str) -> Result<Option<Entry>>;
    /// What a folder holds, without the trash and without unfinished uploads.
    /// The sizes are what the files take up in Drive: the true ones cost a key
    /// derivation each, and a long show has hundreds.
    async fn children(&self, folder: &str) -> Result<Vec<Entry>>;
    async fn create_folder(&self, parent: &str, name: &str) -> Result<String>;
    /// Part of a file. Nothing is read past its end.
    async fn read(&self, uid: &str, offset: u64, length: u64) -> Result<Vec<u8>>;
    /// Upload a new file. Returns once Drive has all of it.
    async fn upload(&self, parent: &str, name: &str, from: &Path) -> Result<String>;
    /// Upload a new revision, which keeps the file's id.
    async fn revise(&self, file: &str, from: &Path) -> Result<()>;
    /// How much of the file being uploaded has been read for it so far.
    fn sent(&self) -> u64 {
        0
    }
    async fn rename(&self, uid: &str, name: &str) -> Result<()>;
    async fn move_to(&self, uids: &[String], folder: &str) -> Result<()>;
    async fn trash(&self, uids: &[String]) -> Result<()>;
    /// Read a whole library folder.
    async fn scan(&self, root: &str, kind: Kind) -> Result<Vec<ScannedSeries>>;
    /// Whether anything below `root` changed since it was last scanned.
    async fn changed(&self, root: &str) -> Result<bool>;
}

/// The type a file is stored under, which is what other apps open it by.
fn media_type(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "mkv" => "video/x-matroska",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "mov" => "video/quicktime",
        "ts" | "m2ts" => "video/mp2t",
        "cbz" => "application/vnd.comicbook+zip",
        "zip" => "application/zip",
        "pdf" => "application/pdf",
        "srt" => "application/x-subrip",
        "ass" | "ssa" => "text/x-ssa",
        "vtt" => "text/vtt",
        _ => "application/octet-stream",
    }
}
