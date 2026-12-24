//! The running service: what every part of it shares.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use parking_lot::Mutex;
use tokio::sync::Notify;
use tsukai_core::store::{EventKind, Store};
use tsukai_drive::Drive;
use tsukai_engine::Engine;

use crate::anilist::AniList;
use crate::collection::Progress;
use crate::config::Settings;
use crate::discover::Browser;
use crate::errands::Errands;
use crate::numbering::AniZip;
use crate::watch::Feeds;

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

pub struct App {
    pub store: Store,
    pub drive: Arc<dyn Drive>,
    pub engine: Arc<dyn Engine>,
    pub anilist: AniList,
    pub numbering: AniZip,
    pub downloads: PathBuf,
    /// Held while a file is filed or the library scanned, so a scan never puts
    /// an older view over what was just filed.
    pub shelf: tokio::sync::Mutex<()>,
    pub feeds: Feeds,
    pub errands: Errands,
    pub browser: Browser,
    pub collecting: Mutex<Progress>,
    /// The file on its way to Drive, as its job and its place in it.
    pub uploading: Mutex<Option<(i64, usize)>>,
    /// A job was cancelled, which may be the one on its way to Drive.
    pub cancelled: Notify,
    /// Work to do now rather than at the next tick.
    pub nudge: Notify,
    pub health: Mutex<Health>,
}

/// What is wrong at the moment, so that each trouble is told once.
#[derive(Debug, Clone, Default)]
pub struct Health {
    pub engine_down_since: Option<i64>,
    pub engine_told: bool,
    pub signed_out_told: bool,
    pub disk_told: bool,
    pub mail_error: Option<String>,
    /// By library: one that can be read says nothing about another.
    pub scan_errors: BTreeMap<i64, String>,
}

impl App {
    pub fn new(
        store: Store,
        drive: Arc<dyn Drive>,
        engine: Arc<dyn Engine>,
        anilist: AniList,
        numbering: AniZip,
        downloads: PathBuf,
    ) -> Self {
        Self {
            store,
            drive,
            engine,
            anilist,
            numbering,
            downloads,
            shelf: tokio::sync::Mutex::new(()),
            feeds: Feeds::default(),
            errands: Errands::default(),
            browser: Browser::default(),
            collecting: Mutex::default(),
            uploading: Mutex::default(),
            cancelled: Notify::new(),
            nudge: Notify::new(),
            health: Mutex::default(),
        }
    }

    pub fn settings(&self) -> Result<Settings> {
        Ok(self.store.setting(Settings::KEY)?.unwrap_or_default())
    }

    /// Note something for the activity list and the next mail.
    pub fn tell(&self, kind: EventKind, series: Option<i64>, text: &str) {
        tracing::info!(kind = kind.as_str(), "{text}");
        if let Err(e) = self.store.event(kind, series, text, now()) {
            tracing::error!("could not note an event: {e}");
        }
    }

    /// Note something for the activity list alone.
    pub fn note(&self, kind: EventKind, series: Option<i64>, text: &str) {
        tracing::info!(kind = kind.as_str(), "{text}");
        if let Err(e) = self.store.quiet_event(kind, series, text, now()) {
            tracing::error!("could not note an event: {e}");
        }
    }

    /// Mail once that Proton wants a person, until it is settled.
    pub fn tell_signed_out(&self) {
        let told = std::mem::replace(&mut self.health.lock().signed_out_told, true);
        if !told {
            self.tell(
                EventKind::Proton,
                None,
                "Proton needs you to sign in. Finished downloads wait until then.",
            );
        }
    }
}

/// Free bytes on the file system `path` is on.
pub fn free_space(path: &Path) -> Result<u64> {
    let stat = rustix::fs::statvfs(path)?;
    Ok(stat.f_bavail * stat.f_frsize)
}

/// All bytes of the file system `path` is on.
pub fn disk_size(path: &Path) -> Result<u64> {
    let stat = rustix::fs::statvfs(path)?;
    Ok(stat.f_blocks * stat.f_frsize)
}
