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
    /// The folder for copies of the database. Held while one is made.
    pub backups: Mutex<PathBuf>,
    /// Held while the place of a file is found, what was filed is written down
    /// or the library is scanned, so a scan never puts an older view over what
    /// was just filed. Not during an upload, which can take hours.
    pub shelf: tokio::sync::Mutex<()>,
    /// Held while a file goes up, and by what may put a folder in the trash: the
    /// file could be on its way there. Always taken before `shelf`.
    pub folders: tokio::sync::Mutex<()>,
    pub feeds: Feeds,
    pub errands: Errands,
    pub browser: Browser,
    pub collecting: Mutex<Progress>,
    /// The file on its way to Drive, as its job and its place in it.
    pub uploading: Mutex<Option<(i64, usize)>>,
    /// A job was cancelled, which may be the one on its way to Drive.
    pub cancelled: Notify,
    /// Jobs to look at now rather than at the next tick.
    pub nudge: Notify,
    /// The same for what waits for its upload.
    pub finished: Notify,
    pub health: Mutex<Health>,
    /// Held while the settings are read, changed and written.
    changing: Mutex<()>,
}

/// What is wrong at the moment, so that each trouble is told once.
#[derive(Debug, Clone, Default)]
pub struct Health {
    pub engine_down_since: Option<i64>,
    pub engine_told: bool,
    pub signed_out_told: bool,
    pub disk_told: bool,
    pub backup_told: bool,
    /// Since when no copy could be put into Drive, and whether that was told.
    pub drive_backup_down: Option<(i64, bool)>,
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
        backups: PathBuf,
    ) -> Self {
        Self {
            store,
            drive,
            engine,
            anilist,
            numbering,
            downloads,
            backups: Mutex::new(backups),
            shelf: tokio::sync::Mutex::new(()),
            folders: tokio::sync::Mutex::new(()),
            feeds: Feeds::default(),
            errands: Errands::default(),
            browser: Browser::default(),
            collecting: Mutex::default(),
            uploading: Mutex::default(),
            cancelled: Notify::new(),
            nudge: Notify::new(),
            finished: Notify::new(),
            health: Mutex::default(),
            changing: Mutex::default(),
        }
    }

    pub fn settings(&self) -> Result<Settings> {
        Ok(self.store.setting(Settings::KEY)?.unwrap_or_default())
    }

    /// Change the settings. One change at a time, so none undoes another.
    pub fn change_settings(&self, change: impl FnOnce(&mut Settings) -> Result<()>) -> Result<()> {
        let _changing = self.changing.lock();
        let mut settings = self.settings()?;
        change(&mut settings)?;
        self.store.set_setting(Settings::KEY, &settings)?;
        Ok(())
    }

    /// Look at every job now, wherever it stands.
    pub fn hurry(&self) {
        self.nudge.notify_one();
        self.finished.notify_one();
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
