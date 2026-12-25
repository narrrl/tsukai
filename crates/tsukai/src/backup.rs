//! Copies of the database, one for each day.
//!
//! They lie beside the original, so they help against a mistake and not against
//! a broken disk. For that, one a week can go into Drive. The key that opens the
//! Proton session is never in them, and one that leaves this machine has no
//! password and no logins either.

use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{Days, NaiveDate};
use serde::{Deserialize, Serialize};
use tsukai_core::store::EventKind;
use tsukai_drive::{Entry, is_signed_out};

use crate::app::{App, now};
use crate::web::auth::PASSWORD;

/// How many days are kept.
const KEPT: usize = 7;
/// The folder in My Files for the copies in Drive, how many of them are kept
/// there, and the days between two.
pub const FOLDER: &str = "Tsukai backups";
const KEPT_IN_DRIVE: usize = 4;
const DAYS: u64 = 7;
/// How long no copy could be put into Drive before it is told, in seconds.
const PATIENCE: i64 = 86_400;

/// What is known of the copies in Drive.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InDrive {
    folder: Option<String>,
    pub last: Option<NaiveDate>,
}

impl InDrive {
    const KEY: &str = "drive_backup";

    pub fn read(app: &App) -> Result<Self> {
        Ok(app.store.setting(Self::KEY)?.unwrap_or_default())
    }

    fn is_due(&self, today: NaiveDate) -> bool {
        // One from the future is of a clock that was wrong.
        self.last
            .is_none_or(|last| last > today || last + Days::new(DAYS) <= today)
    }
}

/// The day a copy was made, if the name is that of one.
fn day_of(name: &str) -> Option<NaiveDate> {
    let day = name.strip_prefix("tsukai-")?.strip_suffix(".db")?;
    NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()
}

/// Make the copy of a day unless it is there, and drop the oldest ones.
pub fn daily(app: &App, today: NaiveDate) -> Result<()> {
    let folder = app.backups.lock();
    let to = folder.join(format!("tsukai-{today}.db"));
    if !to.exists() {
        // Under another name until it is whole.
        let part = write(app, &folder, false)?;
        std::fs::rename(&part, &to)?;
        tracing::info!("the database was copied to {}", to.display());
    }
    let mut copies: Vec<(NaiveDate, PathBuf)> = std::fs::read_dir(&*folder)?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            Some((day_of(entry.file_name().to_str()?)?, entry.path()))
        })
        .collect();
    copies.sort();
    let extra = copies.len().saturating_sub(KEPT);
    for (_, path) in &copies[..extra] {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

/// A copy of this moment, to be kept somewhere else.
pub fn fresh(app: &App) -> Result<Vec<u8>> {
    let part = write(app, &app.backups.lock(), true)?;
    let bytes = std::fs::read(&part)?;
    std::fs::remove_file(&part)?;
    Ok(bytes)
}

/// Put a copy into Drive when the last one there is a week old.
pub async fn weekly(app: &App, today: NaiveDate) -> Result<()> {
    if !app.settings()?.drive_backup {
        app.health.lock().drive_backup_down = None;
        return Ok(());
    }
    if !InDrive::read(app)?.is_due(today) {
        return Ok(());
    }
    // One file goes up at a time.
    let _up = app.folders.lock().await;
    let result = to_drive(app, today).await;
    let mut health = app.health.lock();
    match &result {
        Ok(()) => health.drive_backup_down = None,
        // Told by itself, and it goes on after the next sign-in.
        Err(e) if is_signed_out(e) => return Ok(()),
        Err(_) => {
            let (since, told) = health.drive_backup_down.unwrap_or((now(), false));
            let tell = !told && now() - since >= PATIENCE;
            health.drive_backup_down = Some((since, told || tell));
            drop(health);
            if tell {
                let text = "For a day, no copy of the database could be put into Drive. \
                            The log says why.";
                app.tell(EventKind::Disk, None, text);
            }
        }
    }
    result
}

async fn to_drive(app: &App, today: NaiveDate) -> Result<()> {
    let mut known = InDrive::read(app)?;
    // Another round may have been faster.
    if !known.is_due(today) {
        return Ok(());
    }
    let folder = folder_in_drive(app, known.folder.as_deref()).await?;
    if known.folder.as_ref() != Some(&folder) {
        known.folder = Some(folder.clone());
        app.store.set_setting(InDrive::KEY, &known)?;
    }
    // Drive knows best what is there: a crash may have come after the upload.
    let latest = copies_in(app, &folder)
        .await?
        .into_iter()
        .map(|(day, _)| day);
    let latest = latest.filter(|day| *day <= today).max();
    known.last = latest;
    if known.is_due(today) {
        let part = {
            let own = app.backups.lock();
            let part = write(app, &own, true)?;
            // The daily copy uses that name as well.
            let to = own.join("drive.part");
            std::fs::rename(&part, &to)?;
            to
        };
        let name = format!("tsukai-{today}.db");
        let sent = app.drive.upload(&folder, &name, &part).await;
        std::fs::remove_file(&part)?;
        sent?;
        known.last = Some(today);
        tracing::info!("a copy of the database was put into Drive");
    }
    let mut copies = copies_in(app, &folder).await?;
    copies.sort();
    let extra = copies.len().saturating_sub(KEPT_IN_DRIVE);
    let old: Vec<String> = copies.drain(..extra).map(|(_, uid)| uid).collect();
    if !old.is_empty() {
        app.drive.trash(&old).await?;
    }
    app.store.set_setting(InDrive::KEY, &known)?;
    Ok(())
}

/// The folder for the copies, which may have been moved or renamed since.
async fn folder_in_drive(app: &App, known: Option<&str>) -> Result<String> {
    if let Some(uid) = known
        && let Some(folder) = app.drive.entry(uid).await?
    {
        return Ok(folder.uid);
    }
    let volumes = app.drive.volumes().await?;
    let home = volumes.into_iter().find(|volume| !volume.device);
    let home = home.context("Drive has no My Files")?.uid;
    let there = app.drive.children(&home).await?;
    if let Some(folder) = there
        .into_iter()
        .find(|one| one.folder && one.name == FOLDER)
    {
        return Ok(folder.uid);
    }
    app.drive.create_folder(&home, FOLDER).await
}

/// The copies in a folder of Drive, and nothing a person has put there.
async fn copies_in(app: &App, folder: &str) -> Result<Vec<(NaiveDate, String)>> {
    let day = |one: Entry| (!one.folder).then_some((day_of(&one.name)?, one.uid));
    let all = app.drive.children(folder).await?;
    Ok(all.into_iter().filter_map(day).collect())
}

/// Write a copy under a name that is not taken for a finished one. One that
/// goes `away` has nothing in it that opens the interface.
fn write(app: &App, folder: &Path, away: bool) -> Result<PathBuf> {
    std::fs::create_dir_all(folder)
        .with_context(|| format!("could not create {}", folder.display()))?;
    let to = folder.join("tsukai.part");
    // Of a try that was cut short.
    match std::fs::remove_file(&to) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    // Readable by nobody else: what is followed is private.
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&to)
        .with_context(|| format!("could not write {}", to.display()))?;
    if away {
        app.store.copy_without(&to, PASSWORD)?;
    } else {
        app.store.copy_to(&to)?;
    }
    file.sync_all()?;
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Case;
    use tsukai_core::release::Kind;
    use tsukai_core::store::Store;

    #[tokio::test]
    async fn a_week_of_copies_is_kept_and_nothing_else_is_touched() {
        let case = Case::new(Kind::Anime);
        let folder = case.app.backups.lock().clone();
        let day = |day| NaiveDate::from_ymd_opt(2026, 3, day).unwrap();
        daily(&case.app, day(1)).unwrap();
        // What a person or a crash left there.
        std::fs::write(folder.join("mine.db"), "mine").unwrap();
        std::fs::write(folder.join("tsukai.part"), "half").unwrap();
        for number in 2..=9 {
            daily(&case.app, day(number)).unwrap();
        }
        let names = || {
            let all = std::fs::read_dir(&folder).unwrap();
            let mut names: Vec<_> = all.map(|one| one.unwrap().file_name()).collect();
            names.sort();
            names
        };
        let kept = names();
        assert_eq!(kept.len(), KEPT + 1);
        assert_eq!(kept[0], "mine.db");
        assert_eq!(kept[1], "tsukai-2026-03-03.db");

        // The copy of a day stays as it was made.
        let last = folder.join("tsukai-2026-03-09.db");
        case.app.store.set_setting("later", &1).unwrap();
        daily(&case.app, day(9)).unwrap();
        let copy = Store::open(&last).unwrap();
        assert_eq!(copy.setting::<i32>("later").unwrap(), None);
        assert_eq!(copy.all_series().unwrap().len(), 1);
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&last).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        // One to take away is of this moment, and leaves nothing behind.
        let away = folder.join("away");
        std::fs::write(&away, fresh(&case.app).unwrap()).unwrap();
        let away = Store::open(&away).unwrap();
        assert_eq!(away.setting::<i32>("later").unwrap(), Some(1));
        assert!(!folder.join("tsukai.part").exists());
    }

    #[tokio::test]
    async fn a_copy_a_week_goes_into_drive_without_what_opens_the_interface() {
        let mut case = Case::new(Kind::Anime);
        let day = |day| NaiveDate::from_ymd_opt(2026, 3, day).unwrap();
        case.app
            .store
            .set_setting(PASSWORD, "a-secret-hash")
            .unwrap();
        case.app
            .store
            .add_login("a-login-hash", i64::MAX, 0)
            .unwrap();
        // Nobody asked for it yet.
        weekly(&case.app, day(1)).await.unwrap();
        assert!(case.drive.paths().is_empty());

        let on = |settings: &mut crate::config::Settings| {
            settings.drive_backup = true;
            Ok(())
        };
        case.app.change_settings(on).unwrap();
        case.drive.fail_next("upload");
        assert!(weekly(&case.app, day(1)).await.is_err());
        assert_eq!(case.drive.paths(), ["Tsukai backups/"]);
        case.drive.sign_out(true);
        weekly(&case.app, day(1)).await.unwrap();
        case.drive.sign_out(false);
        weekly(&case.app, day(1)).await.unwrap();
        weekly(&case.app, day(7)).await.unwrap();
        let first = "Tsukai backups/tsukai-2026-03-01.db";
        assert_eq!(case.drive.paths(), ["Tsukai backups/", first]);

        // Neither is in the file, not even as a leftover.
        let folder = InDrive::read(&case.app).unwrap().folder.unwrap();
        let uid = copies_in(&case.app, &folder).await.unwrap()[0].1.clone();
        let body = case.drive.content(&uid);
        for secret in ["a-secret-hash", "a-login-hash"] {
            let mut parts = body.windows(secret.len());
            assert!(!parts.any(|part| part == secret.as_bytes()), "{secret}");
        }
        let copy = case.app.backups.lock().join("copy");
        std::fs::write(&copy, body).unwrap();
        assert_eq!(Store::open(&copy).unwrap().all_series().unwrap().len(), 1);
        let kept = case.app.store.setting::<String>(PASSWORD).unwrap();
        assert_eq!(kept.as_deref(), Some("a-secret-hash"));

        // A crash after the upload: Drive says that it is there.
        let known = InDrive {
            folder: Some(folder.clone()),
            last: None,
        };
        case.app.store.set_setting(InDrive::KEY, &known).unwrap();
        case.restart();
        weekly(&case.app, day(2)).await.unwrap();
        assert_eq!(case.drive.uploads(), 1);
        assert_eq!(InDrive::read(&case.app).unwrap().last, Some(day(1)));

        // The fifth takes the place of the first, and of nothing else.
        let mine = case.app.backups.lock().join("mine");
        std::fs::write(&mine, "mine").unwrap();
        let drive = &case.app.drive;
        drive.upload(&folder, "mine.db", &mine).await.unwrap();
        for number in [8, 15, 22, 29] {
            weekly(&case.app, day(number)).await.unwrap();
        }
        let paths = case.drive.paths();
        assert_eq!(paths.len(), 6, "{paths:?}");
        assert_eq!(paths[1], "Tsukai backups/mine.db");
        assert_eq!(paths[2], "Tsukai backups/tsukai-2026-03-08.db");
        assert_eq!(case.drive.trashed(), [uid]);
        assert!(!case.app.backups.lock().join("drive.part").exists());

        // Somebody has put the folder into the trash.
        drive.trash(std::slice::from_ref(&folder)).await.unwrap();
        let later = NaiveDate::from_ymd_opt(2026, 4, 5).unwrap();
        weekly(&case.app, later).await.unwrap();
        assert_ne!(InDrive::read(&case.app).unwrap().folder, Some(folder));
    }
}
