//! Copies of the database, one for each day.
//!
//! They lie beside the original, so they help against a mistake and not against
//! a broken disk. The key that opens the Proton session is never in them.

use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::NaiveDate;

use crate::app::App;

/// How many days are kept.
const KEPT: usize = 7;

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
        let part = write(app, &folder)?;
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
    let part = write(app, &app.backups.lock())?;
    let bytes = std::fs::read(&part)?;
    std::fs::remove_file(&part)?;
    Ok(bytes)
}

/// Write a copy under a name that is not taken for a finished one.
fn write(app: &App, folder: &Path) -> Result<PathBuf> {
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
    app.store.copy_to(&to)?;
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
}
