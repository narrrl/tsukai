//! What Tsukai remembers, in one SQLite file.
//!
//! Files and series are a copy of what is in Drive and can be scanned again.
//! Follows, jobs and answers cannot, and a scan leaves them alone.

use std::collections::HashMap;
use std::path::Path;
use std::str::FromStr;

use parking_lot::Mutex;
use proton_base_rs::{Schema, Step};
use rusqlite::types::Type;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::edition::Edition;
use crate::errand::{Errand, Place, Progress, Told};
use crate::follow::Rule;
use crate::matroska::SegmentUid;
use crate::plan::{Library, Owned};
use crate::release::{Item, Kind};
use crate::story::{Aired, Entry};

/// Never edit a step that has shipped; add one.
const STEPS: &[Step] = &[
    Step::Sql(include_str!("schema.sql")),
    Step::Sql(include_str!("schema-2.sql")),
    Step::Sql(include_str!("schema-3.sql")),
    Step::Sql(include_str!("schema-4.sql")),
    Step::Sql(include_str!("schema-5.sql")),
];
/// "TSUK"
const SCHEMA: Schema = Schema::new(STEPS).application_id(0x5453_554b);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error(transparent)]
    Schema(#[from] proton_base_rs::Error),
    #[error("stored data does not read back: {0}")]
    Json(#[from] serde_json::Error),
    #[error("the database is damaged: {0}")]
    Damaged(String),
    #[error("{table} had {before} rows and has {after} now")]
    Lost {
        table: String,
        before: i64,
        after: i64,
    },
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

macro_rules! text_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$inner:meta])* $variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name { $($(#[$inner])* #[serde(rename = $text)] $variant),+ }
        impl $name {
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }
        }
        impl FromStr for $name {
            type Err = String;
            fn from_str(text: &str) -> Result<Self, String> {
                match text { $($text => Ok(Self::$variant),)+ _ => Err(format!("unknown state {text:?}")) }
            }
        }
    };
}

text_enum! {
    /// Where a torrent stands. Each state is written before its work starts, so
    /// the work of any state can be begun again after a crash.
    JobState {
        Queued => "queued",
        Downloading => "downloading",
        /// Downloaded; being checked and uploaded.
        Uploading => "uploading",
        /// All in Drive; the local copy is still shared.
        Seeding => "seeding",
        /// Finished, and the local copy is gone.
        Cleaned => "cleaned",
        /// Waiting for the owner.
        Held => "held",
        Cancelled => "cancelled",
    }
}

text_enum! {
    FileState {
        Wanted => "wanted",
        Filed => "filed",
        Held => "held",
    }
}

text_enum! {
    FindState {
        /// Found in the past, and shown to the owner.
        Found => "found",
        /// To be downloaded when its turn comes.
        Wanted => "wanted",
        Queued => "queued",
        /// Not wanted.
        Passed => "passed",
        /// Could not be read, however often it was tried.
        Failed => "failed",
    }
}

text_enum! {
    EventKind {
        Filed => "filed",
        Held => "held",
        Question => "question",
        Late => "late",
        Vpn => "vpn",
        Proton => "proton",
        Disk => "disk",
        Info => "info",
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Root {
    pub id: i64,
    pub uid: String,
    pub name: String,
    pub kind: Kind,
    pub scanned_at: Option<i64>,
}

/// What a metadata provider knows about a series.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    pub anilist_id: Option<u64>,
    pub titles: Vec<String>,
    pub description: String,
    /// How many episodes or chapters there are, once that is settled.
    pub count: Option<u32>,
    pub status: Option<String>,
    pub year: Option<u32>,
    pub cover: Option<String>,
    /// The next episode's number and air time in epoch seconds.
    pub next: Option<(u32, i64)>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Series {
    pub id: i64,
    pub root_id: i64,
    pub kind: Kind,
    pub folder_uid: Option<String>,
    pub title: String,
    pub meta: Option<Meta>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LibraryFile {
    pub uid: String,
    pub parent_uid: String,
    /// The folders between the series and the file, such as `Season 03`.
    pub folder: String,
    pub name: String,
    pub size: u64,
    pub item: Option<Item>,
    pub group: Option<String>,
    pub height: Option<u32>,
    pub version: u32,
    pub leftover: bool,
}

/// An entry, when it was last fetched, and when its numbering was.
#[derive(Debug, Clone, PartialEq)]
pub struct KnownEntry {
    pub entry: Entry,
    pub fetched_at: i64,
    pub numbered_at: Option<i64>,
}

/// Which segment a video is, and which others its chapters are played from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KnownHead {
    pub own: Option<SegmentUid>,
    pub links: Vec<SegmentUid>,
}

/// A series folder as a scan found it.
#[derive(Debug, Clone, PartialEq)]
pub struct ScannedSeries {
    pub folder_uid: String,
    pub title: String,
    pub files: Vec<LibraryFile>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Follow {
    pub id: i64,
    pub series_id: i64,
    pub enabled: bool,
    pub rule: Rule,
    pub created_at: i64,
    /// When it last found something.
    pub found_at: Option<i64>,
    #[serde(skip)]
    pub late_told_at: Option<i64>,
}

impl Follow {
    /// Whether its owner has left it alone since `known` was looked up.
    pub fn is_as(&self, known: &Self) -> bool {
        (self.series_id, self.enabled, &self.rule) == (known.series_id, known.enabled, &known.rule)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Job {
    pub id: i64,
    pub info_hash: String,
    /// Where the torrent came from: an address, a magnet link, or the file
    /// itself, which is too much to list.
    #[serde(skip_serializing)]
    pub source: String,
    pub title: String,
    pub state: JobState,
    pub error: Option<String>,
    pub attempts: u32,
    pub retry_at: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub filed_at: Option<i64>,
    /// Its owner knows that nobody shares it.
    pub unshared_told: bool,
    /// One of many from the past, whose arrival is no news.
    pub quiet: bool,
    pub files: Vec<JobFile>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JobFile {
    pub index: usize,
    pub series_id: i64,
    pub follow_id: Option<i64>,
    pub path: String,
    pub size: u64,
    pub item: Item,
    pub version: u32,
    /// A subtitle filed beside its video. It does not count as the episode.
    pub companion: bool,
    pub replace_chapters: bool,
    #[serde(skip)]
    pub rule: Rule,
    pub state: FileState,
    pub node_uid: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Decision {
    pub id: i64,
    pub series_id: i64,
    pub subject: String,
    pub question: serde_json::Value,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Event {
    pub id: i64,
    pub at: i64,
    pub kind: EventKind,
    pub series_id: Option<i64>,
    pub text: String,
}

/// An errand and the folder it is for.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StoredErrand {
    pub id: i64,
    pub series_id: i64,
    pub enabled: bool,
    pub rule: Errand,
    pub progress: Progress,
    pub created_at: i64,
    pub found_at: Option<i64>,
}

/// An entry of a site that fits an errand.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Find {
    #[serde(skip)]
    pub errand_id: i64,
    /// What identifies it: its hash where that is known.
    pub release: String,
    pub title: String,
    #[serde(skip)]
    pub source: String,
    pub size: Option<u64>,
    pub published: Option<i64>,
    /// It was out before the errand began.
    pub past: bool,
    pub state: FindState,
    pub attempts: u32,
    pub error: Option<String>,
}

pub struct Store {
    conn: Mutex<Connection>,
}

fn json<T: DeserializeOwned>(row: &Row<'_>, column: &str) -> rusqlite::Result<T> {
    let text: String = row.get(column)?;
    serde_json::from_str(&text)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(e)))
}

fn parsed<T>(row: &Row<'_>, column: &str) -> rusqlite::Result<T>
where
    T: FromStr,
    T::Err: std::fmt::Display,
{
    let text: String = row.get(column)?;
    text.parse().map_err(|e: T::Err| {
        rusqlite::Error::FromSqlConversionFailure(0, Type::Text, e.to_string().into())
    })
}

fn kind(row: &Row<'_>) -> rusqlite::Result<Kind> {
    let text: String = row.get("kind")?;
    Ok(match text.as_str() {
        "manga" => Kind::Manga,
        "other" => Kind::Other,
        _ => Kind::Anime,
    })
}

fn root(row: &Row<'_>) -> rusqlite::Result<Root> {
    Ok(Root {
        id: row.get("id")?,
        uid: row.get("uid")?,
        name: row.get("name")?,
        kind: kind(row)?,
        scanned_at: row.get("scanned_at")?,
    })
}

const EMPTY_JOBS: &str = "DELETE FROM jobs WHERE state IN ('cleaned', 'cancelled')
     AND NOT EXISTS (SELECT 1 FROM job_files WHERE job_id = jobs.id)";

/// A series `s` that is only a name.
const BARE: &str = "s.folder_uid IS NULL
     AND NOT EXISTS (SELECT 1 FROM files WHERE series_id = s.id)
     AND NOT EXISTS (SELECT 1 FROM job_files f JOIN jobs j ON j.id = f.job_id
                     WHERE f.series_id = s.id AND j.state NOT IN ('cancelled', 'cleaned'))";

const SERIES: &str = "SELECT s.id, s.root_id, r.kind, s.folder_uid, s.title, s.meta \
                      FROM series s JOIN roots r ON r.id = s.root_id";

fn series(row: &Row<'_>) -> rusqlite::Result<Series> {
    let meta: Option<String> = row.get("meta")?;
    Ok(Series {
        id: row.get("id")?,
        root_id: row.get("root_id")?,
        kind: kind(row)?,
        folder_uid: row.get("folder_uid")?,
        title: row.get("title")?,
        // Metadata can be fetched again; a shape from another version is none.
        meta: meta.and_then(|meta| serde_json::from_str(&meta).ok()),
    })
}

fn library_file(row: &Row<'_>) -> rusqlite::Result<LibraryFile> {
    let item: Option<String> = row.get("item")?;
    Ok(LibraryFile {
        uid: row.get("uid")?,
        parent_uid: row.get("parent_uid")?,
        folder: row.get("folder")?,
        name: row.get("name")?,
        size: row.get::<_, i64>("size")? as u64,
        item: item.and_then(|item| item.parse().ok()),
        group: row.get("release_group")?,
        height: row.get("height")?,
        version: row.get("version")?,
        leftover: row.get("leftover")?,
    })
}

fn follow(row: &Row<'_>) -> rusqlite::Result<Follow> {
    Ok(Follow {
        id: row.get("id")?,
        series_id: row.get("series_id")?,
        enabled: row.get("enabled")?,
        rule: json(row, "rule")?,
        created_at: row.get("created_at")?,
        found_at: row.get("found_at")?,
        late_told_at: row.get("late_told_at")?,
    })
}

fn job(row: &Row<'_>) -> rusqlite::Result<Job> {
    Ok(Job {
        id: row.get("id")?,
        info_hash: row.get("info_hash")?,
        source: row.get("source")?,
        title: row.get("title")?,
        state: parsed(row, "state")?,
        error: row.get("error")?,
        attempts: row.get("attempts")?,
        retry_at: row.get("retry_at")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        filed_at: row.get("filed_at")?,
        unshared_told: row.get("unshared_told")?,
        quiet: row.get("quiet")?,
        files: Vec::new(),
    })
}

fn job_file(row: &Row<'_>) -> rusqlite::Result<JobFile> {
    Ok(JobFile {
        index: row.get::<_, i64>("idx")? as usize,
        series_id: row.get("series_id")?,
        follow_id: row.get("follow_id")?,
        path: row.get("path")?,
        size: row.get::<_, i64>("size")? as u64,
        item: parsed(row, "item")?,
        version: row.get("version")?,
        companion: row.get("companion")?,
        replace_chapters: row.get("replace_chapters")?,
        rule: json(row, "rule")?,
        state: parsed(row, "state")?,
        node_uid: row.get("node_uid")?,
        error: row.get("error")?,
    })
}

fn errand(row: &Row<'_>) -> rusqlite::Result<StoredErrand> {
    Ok(StoredErrand {
        id: row.get("id")?,
        series_id: row.get("series_id")?,
        enabled: row.get("enabled")?,
        rule: json(row, "rule")?,
        progress: json(row, "progress")?,
        created_at: row.get("created_at")?,
        found_at: row.get("found_at")?,
    })
}

fn stored_errand(conn: &Connection, id: i64) -> rusqlite::Result<Option<StoredErrand>> {
    conn.query_row("SELECT * FROM errands WHERE id = ?1", [id], errand)
        .optional()
}

/// What waits for its download and is not wanted by a changed rule. Who
/// uploaded it is not known any more.
fn unfit(conn: &Connection, errand_id: i64, rule: &Errand) -> rusqlite::Result<Vec<String>> {
    let rule = Errand {
        uploader: None,
        ..rule.clone()
    };
    let Ok(judge) = rule.judge() else {
        return Ok(Vec::new());
    };
    let mut statement =
        conn.prepare("SELECT * FROM finds WHERE errand_id = ?1 AND state = 'wanted'")?;
    let waiting = statement.query_map([errand_id], find)?;
    let mut out = Vec::new();
    for waiting in waiting {
        let waiting = waiting?;
        let told = Told {
            title: &waiting.title,
            size: waiting.size,
            uploader: None,
        };
        if judge.refuses(&Place::default(), &told).is_some() {
            out.push(waiting.release);
        }
    }
    Ok(out)
}

fn find(row: &Row<'_>) -> rusqlite::Result<Find> {
    Ok(Find {
        errand_id: row.get("errand_id")?,
        release: row.get("release")?,
        title: row.get("title")?,
        source: row.get("source")?,
        size: row.get::<_, Option<i64>>("size")?.map(|size| size as u64),
        published: row.get("published")?,
        past: row.get("past")?,
        state: parsed(row, "state")?,
        attempts: row.get("attempts")?,
        error: row.get("error")?,
    })
}

fn insert_file(conn: &Connection, series_id: i64, file: &LibraryFile) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO files
         (uid, series_id, parent_uid, folder, name, size, item, release_group, height, version, leftover)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            file.uid,
            series_id,
            file.parent_uid,
            file.folder,
            file.name,
            file.size as i64,
            file.item.as_ref().map(Item::to_string),
            file.group,
            file.height,
            file.version,
            file.leftover,
        ],
    )?;
    Ok(())
}

/// What it took to bring a database up to this version.
#[derive(Debug, PartialEq)]
pub struct Raised {
    pub from: u32,
    pub to: u32,
    /// Every table and how many rows it holds.
    pub tables: Vec<(String, i64)>,
}

fn row_counts(conn: &Connection) -> Result<Vec<(String, i64)>> {
    let mut statement = conn.prepare(
        "SELECT name FROM sqlite_master
         WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )?;
    let names = statement.query_map([], |row| row.get(0))?;
    names
        .map(|name| {
            let name: String = name?;
            let count = format!("SELECT count(*) FROM \"{name}\"");
            Ok((name, conn.query_row(&count, [], |row| row.get(0))?))
        })
        .collect()
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::with(Connection::open(path)?)
    }

    /// Bring the database at `path` up to this version, and check that it is
    /// sound and that no table lost a row on the way.
    pub fn raise(path: &Path) -> Result<Raised> {
        // One that is not there is a mistake here, and not a new start.
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let from = SCHEMA.check(&conn)?;
        let before = row_counts(&conn)?;
        let store = Self::with(conn)?;
        let conn = store.conn.lock();
        let verdict: String = conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        if verdict != "ok" {
            return Err(Error::Damaged(verdict));
        }
        if conn.prepare("PRAGMA foreign_key_check")?.exists([])? {
            return Err(Error::Damaged("a row points to one that is gone".into()));
        }
        let tables = row_counts(&conn)?;
        for (table, before) in before {
            let after = tables.iter().find(|(name, _)| *name == table);
            let after = after.map_or(0, |(_, count)| *count);
            if after < before {
                return Err(Error::Lost {
                    table,
                    before,
                    after,
                });
            }
        }
        Ok(Raised {
            from,
            to: SCHEMA.version(),
            tables,
        })
    }

    pub fn in_memory() -> Result<Self> {
        Self::with(Connection::open_in_memory()?)
    }

    fn with(mut conn: Connection) -> Result<Self> {
        // Before any pragma that writes, so a refused file is left untouched.
        SCHEMA.check(&conn)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        SCHEMA.migrate(&mut conn)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn all<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        read: fn(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>> {
        let conn = self.conn.lock();
        let mut statement = conn.prepare_cached(sql)?;
        let rows = statement.query_map(params, read)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn one<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        read: fn(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Option<T>> {
        let conn = self.conn.lock();
        Ok(conn.query_row(sql, params, read).optional()?)
    }

    fn run(&self, sql: &str, params: impl rusqlite::Params) -> Result<usize> {
        Ok(self.conn.lock().execute(sql, params)?)
    }

    /// Write a copy of everything to `to`, which must not exist or be empty.
    pub fn copy_to(&self, to: &Path) -> Result<()> {
        self.run("VACUUM INTO ?1", [to.to_string_lossy()])?;
        Ok(())
    }

    /// The same for a copy that leaves this machine: without the logins and
    /// without the setting `secret`, of which nothing stays in the file.
    pub fn copy_without(&self, to: &Path, secret: &str) -> Result<()> {
        self.copy_to(to)?;
        let copy = Connection::open(to)?;
        // The container has no folder for temporary files.
        copy.pragma_update(None, "temp_store", "MEMORY")?;
        copy.execute("DELETE FROM logins", [])?;
        copy.execute("DELETE FROM settings WHERE key = ?1", [secret])?;
        copy.execute("VACUUM", [])?;
        Ok(())
    }

    // Settings

    pub fn setting<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let text: Option<String> =
            self.one("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })?;
        Ok(text.map(|text| serde_json::from_str(&text)).transpose()?)
    }

    pub fn set_setting<T: Serialize + ?Sized>(&self, key: &str, value: &T) -> Result<()> {
        self.run(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    // Roots

    pub fn roots(&self) -> Result<Vec<Root>> {
        self.all("SELECT * FROM roots ORDER BY name", [], root)
    }

    pub fn root(&self, id: i64) -> Result<Option<Root>> {
        self.one("SELECT * FROM roots WHERE id = ?1", [id], root)
    }

    pub fn add_root(&self, uid: &str, name: &str, kind: Kind) -> Result<i64> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO roots (uid, name, kind) VALUES (?1, ?2, ?3)
             ON CONFLICT (uid) DO UPDATE SET name = excluded.name",
            params![uid, name, kind.as_str()],
        )?;
        Ok(
            conn.query_row("SELECT id FROM roots WHERE uid = ?1", [uid], |row| {
                row.get(0)
            })?,
        )
    }

    /// Forget a root and everything known about it. Drive is not touched.
    /// Returns what it was and how many series it had.
    pub fn remove_root(&self, id: i64) -> Result<Option<(Root, usize)>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let found = tx
            .query_row("SELECT * FROM roots WHERE id = ?1", [id], root)
            .optional()?;
        let Some(found) = found else {
            return Ok(None);
        };
        let series: i64 = tx.query_row(
            "SELECT count(*) FROM series WHERE root_id = ?1",
            [id],
            |row| row.get(0),
        )?;
        tx.execute("DELETE FROM roots WHERE id = ?1", [id])?;
        tx.execute(EMPTY_JOBS, [])?;
        tx.commit()?;
        Ok(Some((found, series as usize)))
    }

    /// Forget jobs that are over and whose files belong to nothing any more.
    pub fn forget_empty_jobs(&self) -> Result<()> {
        self.run(EMPTY_JOBS, [])?;
        Ok(())
    }

    /// Take over what a scan of a root found.
    ///
    /// A series whose folder is gone is dropped, unless something still hangs
    /// on it: then only its folder and files are forgotten, and the folder is
    /// made again when the next file arrives.
    pub fn record_scan(&self, root_id: i64, found: &[ScannedSeries], now: i64) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut present = Vec::with_capacity(found.len());
        for scanned in found {
            let known: Option<i64> = tx
                .query_row(
                    "SELECT id FROM series WHERE folder_uid = ?1",
                    [&scanned.folder_uid],
                    |row| row.get(0),
                )
                .optional()?;
            let id = match known {
                Some(id) => {
                    tx.execute(
                        "UPDATE series SET title = ?2, root_id = ?3 WHERE id = ?1",
                        params![id, scanned.title, root_id],
                    )?;
                    id
                }
                None => {
                    // A series added before its folder existed.
                    let waiting: Option<i64> = tx
                        .query_row(
                            "SELECT id FROM series
                             WHERE root_id = ?1 AND folder_uid IS NULL AND title = ?2",
                            params![root_id, scanned.title],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if let Some(id) = waiting {
                        tx.execute(
                            "UPDATE series SET folder_uid = ?2 WHERE id = ?1",
                            params![id, scanned.folder_uid],
                        )?;
                        id
                    } else {
                        tx.execute(
                            "INSERT INTO series (root_id, folder_uid, title, created_at)
                             VALUES (?1, ?2, ?3, ?4)",
                            params![root_id, scanned.folder_uid, scanned.title, now],
                        )?;
                        tx.last_insert_rowid()
                    }
                }
            };
            present.push(id);
            tx.execute("DELETE FROM files WHERE series_id = ?1", [id])?;
            for file in &scanned.files {
                insert_file(&tx, id, file)?;
            }
        }
        let known: Vec<i64> = {
            let mut statement =
                tx.prepare("SELECT id FROM series WHERE root_id = ?1 AND folder_uid IS NOT NULL")?;
            let rows = statement.query_map([root_id], |row| row.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for id in known.into_iter().filter(|id| !present.contains(id)) {
            let dropped = tx.execute(
                "DELETE FROM series WHERE id = ?1
                 AND NOT EXISTS (SELECT 1 FROM follows WHERE series_id = ?1)
                 AND NOT EXISTS (SELECT 1 FROM errands WHERE series_id = ?1)
                 AND NOT EXISTS (SELECT 1 FROM job_files WHERE series_id = ?1 AND state != 'filed')",
                [id],
            )?;
            if dropped == 0 {
                tx.execute("UPDATE series SET folder_uid = NULL WHERE id = ?1", [id])?;
                tx.execute("DELETE FROM files WHERE series_id = ?1", [id])?;
            }
        }
        tx.execute(
            "UPDATE roots SET scanned_at = ?2 WHERE id = ?1",
            params![root_id, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    // Series

    pub fn all_series(&self) -> Result<Vec<Series>> {
        self.all(
            &format!("{SERIES} ORDER BY s.title COLLATE NOCASE"),
            [],
            series,
        )
    }

    pub fn series(&self, id: i64) -> Result<Option<Series>> {
        self.one(&format!("{SERIES} WHERE s.id = ?1"), [id], series)
    }

    pub fn add_series(
        &self,
        root_id: i64,
        title: &str,
        meta: Option<&Meta>,
        now: i64,
    ) -> Result<i64> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO series (root_id, title, meta, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![
                root_id,
                title,
                meta.map(serde_json::to_string).transpose()?,
                now
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn set_series_folder(&self, id: i64, folder_uid: &str) -> Result<()> {
        self.run(
            "UPDATE series SET folder_uid = ?2 WHERE id = ?1",
            params![id, folder_uid],
        )?;
        Ok(())
    }

    pub fn set_series_title(&self, id: i64, title: &str) -> Result<()> {
        self.run(
            "UPDATE series SET title = ?2 WHERE id = ?1",
            params![id, title],
        )?;
        Ok(())
    }

    pub fn set_meta(&self, id: i64, meta: Option<&Meta>) -> Result<()> {
        self.run(
            "UPDATE series SET meta = ?2 WHERE id = ?1",
            params![id, meta.map(serde_json::to_string).transpose()?],
        )?;
        Ok(())
    }

    pub fn remove_series(&self, id: i64) -> Result<()> {
        self.run("DELETE FROM series WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Whether nothing ever came of a series: no folder, no file, and nothing on
    /// its way.
    pub fn is_bare(&self, id: i64) -> Result<bool> {
        let found = self.one(
            &format!("SELECT 1 FROM series s WHERE s.id = ?1 AND {BARE}"),
            [id],
            |_| Ok(()),
        )?;
        Ok(found.is_some())
    }

    /// Forget the series nothing came of, unless they are followed.
    pub fn forget_bare(&self) -> Result<()> {
        self.run(
            &format!(
                "DELETE FROM series AS s WHERE {BARE}
                 AND NOT EXISTS (SELECT 1 FROM follows WHERE series_id = s.id)
                 AND NOT EXISTS (SELECT 1 FROM errands WHERE series_id = s.id)"
            ),
            [],
        )?;
        Ok(())
    }

    pub fn cover(&self, series_id: i64) -> Result<Option<(String, Vec<u8>)>> {
        self.one(
            "SELECT media_type, bytes FROM covers WHERE series_id = ?1",
            [series_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    }

    pub fn set_cover(&self, series_id: i64, media_type: &str, bytes: &[u8]) -> Result<()> {
        self.run(
            "INSERT OR REPLACE INTO covers (series_id, media_type, bytes) VALUES (?1, ?2, ?3)",
            params![series_id, media_type, bytes],
        )?;
        Ok(())
    }

    // Library files

    pub fn files(&self, series_id: i64) -> Result<Vec<LibraryFile>> {
        self.all(
            "SELECT * FROM files WHERE series_id = ?1 ORDER BY folder, name",
            [series_id],
            library_file,
        )
    }

    pub fn put_file(&self, series_id: i64, file: &LibraryFile) -> Result<()> {
        insert_file(&self.conn.lock(), series_id, file)?;
        Ok(())
    }

    /// Note that files filed for one series lie in another now.
    pub fn refile(&self, uids: &[String], series_id: i64) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        for uid in uids {
            let to = params![uid, series_id];
            tx.execute(
                "UPDATE job_files SET series_id = ?2 WHERE node_uid = ?1",
                to,
            )?;
            tx.execute("UPDATE files SET series_id = ?2 WHERE uid = ?1", to)?;
        }
        tx.commit()?;
        Ok(())
    }

    // Entries

    pub fn entries(&self) -> Result<HashMap<u64, KnownEntry>> {
        let read = |row: &Row<'_>| -> rusqlite::Result<KnownEntry> {
            let numbering: Vec<Aired> = json(row, "numbering")?;
            Ok(KnownEntry {
                entry: Entry {
                    numbering,
                    ..json(row, "body")?
                },
                fetched_at: row.get("fetched_at")?,
                numbered_at: row.get("numbered_at")?,
            })
        };
        let found = self.all("SELECT * FROM entries", [], read)?;
        Ok(found
            .into_iter()
            .map(|known| (known.entry.id, known))
            .collect())
    }

    /// Remember an entry. Its numbering comes from elsewhere and stays.
    pub fn put_entry(&self, entry: &Entry, now: i64) -> Result<()> {
        let body = Entry {
            numbering: Vec::new(),
            ..entry.clone()
        };
        self.run(
            "INSERT INTO entries (id, body, fetched_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (id) DO UPDATE SET body = ?2, fetched_at = ?3",
            params![entry.id as i64, serde_json::to_string(&body)?, now],
        )?;
        Ok(())
    }

    pub fn set_numbering(&self, id: u64, numbering: &[Aired], now: i64) -> Result<()> {
        self.run(
            "UPDATE entries SET numbering = ?2, numbered_at = ?3 WHERE id = ?1",
            params![id as i64, serde_json::to_string(numbering)?, now],
        )?;
        Ok(())
    }

    /// Videos whose head has not been read, or was before they were changed.
    /// Only a Matroska file has one worth reading.
    pub fn unread_heads(&self) -> Result<Vec<LibraryFile>> {
        self.all(
            "SELECT f.* FROM files f
             JOIN series s ON s.id = f.series_id JOIN roots r ON r.id = s.root_id
             LEFT JOIN heads h ON h.uid = f.uid AND h.size = f.size
             WHERE r.kind = 'anime' AND f.leftover = 0 AND lower(f.name) LIKE '%.mkv'
             AND h.uid IS NULL ORDER BY s.title, f.folder, f.name",
            [],
            library_file,
        )
    }

    pub fn put_head(
        &self,
        uid: &str,
        size: u64,
        own: Option<SegmentUid>,
        links: &[SegmentUid],
    ) -> Result<()> {
        self.run(
            "INSERT OR REPLACE INTO heads (uid, size, own, links) VALUES (?1, ?2, ?3, ?4)",
            params![
                uid,
                size as i64,
                own.map(|own| own.to_vec()),
                links.concat()
            ],
        )?;
        Ok(())
    }

    /// What is known of the heads of videos, by their id in Drive.
    pub fn heads(&self) -> Result<HashMap<String, KnownHead>> {
        let read = |row: &Row<'_>| -> rusqlite::Result<(String, KnownHead)> {
            let own: Option<Vec<u8>> = row.get("own")?;
            let links: Vec<u8> = row.get("links")?;
            let head = KnownHead {
                own: own.and_then(|own| own.try_into().ok()),
                links: links.as_chunks().0.to_vec(),
            };
            Ok((row.get("uid")?, head))
        };
        Ok(self
            .all("SELECT * FROM heads", [], read)?
            .into_iter()
            .collect())
    }

    /// Drop what was read of files that are gone.
    pub fn forget_heads(&self) -> Result<()> {
        self.run(
            "DELETE FROM heads WHERE uid NOT IN (SELECT uid FROM files)",
            [],
        )?;
        Ok(())
    }

    /// The release a file in Drive came from: its source and its title.
    pub fn origin(&self, uid: &str) -> Result<Option<(String, String)>> {
        self.one(
            "SELECT j.source, j.title FROM job_files f JOIN jobs j ON j.id = f.job_id
             WHERE f.node_uid = ?1 ORDER BY j.id DESC LIMIT 1",
            [uid],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    }

    pub fn forget_file(&self, uid: &str) -> Result<()> {
        self.run("DELETE FROM files WHERE uid = ?1", [uid])?;
        Ok(())
    }

    /// What a series has, counting what is on its way there.
    pub fn library(&self, series_id: i64) -> Result<Library> {
        let mut library = Library::new();
        let mut add = |item: Item, version: u32, group: Option<String>, edition: Edition| {
            let owned = library.entry(item).or_default();
            if version > owned.version {
                *owned = Owned {
                    version,
                    group,
                    edition,
                };
            }
        };
        let editions = self.editions(series_id)?;
        for file in self.files(series_id)? {
            if let (Some(item), false) = (file.item, file.leftover) {
                let edition = editions.get(&file.uid).copied();
                let edition = edition.unwrap_or_else(|| Edition::stated(&file.name));
                add(item, file.version, file.group, edition);
            }
        }
        let coming = self.all(
            "SELECT f.*, j.title AS job_title FROM job_files f JOIN jobs j ON j.id = f.job_id
             WHERE f.series_id = ?1 AND f.companion = 0 AND f.state != 'filed'
             AND j.state NOT IN ('cancelled', 'cleaned')",
            [series_id],
            |row| Ok((job_file(row)?, row.get::<_, String>("job_title")?)),
        )?;
        for (file, title) in coming {
            add(
                file.item,
                file.version,
                file.rule.group,
                Edition::of(&title),
            );
        }
        Ok(library)
    }

    /// Which version the files are that came through the queue, by their id in
    /// Drive. The title of a release says it where its files often do not.
    pub fn editions(&self, series_id: i64) -> Result<HashMap<String, Edition>> {
        let filed = self.all(
            "SELECT f.node_uid, j.title FROM job_files f JOIN jobs j ON j.id = f.job_id
             WHERE f.series_id = ?1 AND f.companion = 0 AND f.state = 'filed'
             AND f.node_uid IS NOT NULL ORDER BY f.version, j.id",
            [series_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )?;
        Ok(filed
            .into_iter()
            .map(|(uid, title)| (uid, Edition::of(&title)))
            .collect())
    }

    // Follows

    pub fn follows(&self) -> Result<Vec<Follow>> {
        self.all("SELECT * FROM follows ORDER BY id", [], follow)
    }

    pub fn follow(&self, id: i64) -> Result<Option<Follow>> {
        self.one("SELECT * FROM follows WHERE id = ?1", [id], follow)
    }

    pub fn add_follow(&self, series_id: i64, rule: &Rule, now: i64) -> Result<i64> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO follows (series_id, rule, created_at) VALUES (?1, ?2, ?3)",
            params![series_id, serde_json::to_string(rule)?, now],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Change a rule, or switch it on or off. What another rule has looked at
    /// counts for nothing any more, since the new one may want what the old one
    /// refused.
    pub fn update_follow(&self, id: i64, rule: &Rule, enabled: bool) -> Result<bool> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let before: Option<String> = tx
            .query_row("SELECT rule FROM follows WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        let Some(before) = before else {
            return Ok(false);
        };
        tx.execute(
            "UPDATE follows SET rule = ?2, enabled = ?3 WHERE id = ?1",
            params![id, serde_json::to_string(rule)?, enabled],
        )?;
        if serde_json::from_str::<Rule>(&before).ok().as_ref() != Some(rule) {
            tx.execute("DELETE FROM seen WHERE follow_id = ?1", [id])?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Switch a follow on or off and leave its rule as it is.
    pub fn switch_follow(&self, id: i64, enabled: bool) -> Result<bool> {
        let changed = self.run(
            "UPDATE follows SET enabled = ?2 WHERE id = ?1",
            params![id, enabled],
        )?;
        Ok(changed > 0)
    }

    /// Write down what was found out about a follow, unless its owner changed
    /// it since `known` was looked up. Returns whether it was written.
    pub fn learn_follow(&self, known: &Follow, rule: &Rule) -> Result<bool> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let now = tx
            .query_row("SELECT * FROM follows WHERE id = ?1", [known.id], follow)
            .optional()?;
        if !now.is_some_and(|now| now.is_as(known)) {
            return Ok(false);
        }
        tx.execute(
            "UPDATE follows SET rule = ?2 WHERE id = ?1",
            params![known.id, serde_json::to_string(rule)?],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Hand a follow over to another series. What it has seen still counts.
    pub fn move_follow(&self, id: i64, series_id: i64, rule: &Rule) -> Result<()> {
        self.run(
            "UPDATE follows SET series_id = ?2, rule = ?3 WHERE id = ?1",
            params![id, series_id, serde_json::to_string(rule)?],
        )?;
        Ok(())
    }

    pub fn remove_follow(&self, id: i64) -> Result<()> {
        self.run("DELETE FROM follows WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn follow_found(&self, id: i64, now: i64) -> Result<()> {
        self.run(
            "UPDATE follows SET found_at = ?2, late_told_at = NULL WHERE id = ?1",
            params![id, now],
        )?;
        Ok(())
    }

    pub fn follow_late_told(&self, id: i64, now: i64) -> Result<()> {
        self.run(
            "UPDATE follows SET late_told_at = ?2 WHERE id = ?1",
            params![id, now],
        )?;
        Ok(())
    }

    pub fn has_seen(&self, follow_id: i64, release: &str) -> Result<bool> {
        Ok(self
            .one(
                "SELECT 1 FROM seen WHERE follow_id = ?1 AND release = ?2",
                params![follow_id, release],
                |_| Ok(()),
            )?
            .is_some())
    }

    pub fn mark_seen(&self, follow_id: i64, release: &str, now: i64) -> Result<()> {
        self.run(
            "INSERT OR REPLACE INTO seen (follow_id, release, at) VALUES (?1, ?2, ?3)",
            params![follow_id, release, now],
        )?;
        Ok(())
    }

    // Jobs

    fn fill(&self, mut jobs: Vec<Job>) -> Result<Vec<Job>> {
        for job in &mut jobs {
            job.files = self.all(
                "SELECT * FROM job_files WHERE job_id = ?1 ORDER BY idx",
                [job.id],
                job_file,
            )?;
        }
        Ok(jobs)
    }

    /// Jobs with something left to do, the oldest first.
    pub fn open_jobs(&self) -> Result<Vec<Job>> {
        let jobs = self.all(
            "SELECT * FROM jobs WHERE state NOT IN ('cleaned', 'cancelled') ORDER BY id",
            [],
            job,
        )?;
        self.fill(jobs)
    }

    /// Every job that is still open, and the latest that are over. One that
    /// seeds for weeks does not change, so its age says nothing.
    pub fn recent_jobs(&self, over: u32) -> Result<Vec<Job>> {
        let jobs = self.all(
            "SELECT * FROM jobs WHERE state NOT IN ('cleaned', 'cancelled')
             OR id IN (SELECT id FROM jobs WHERE state IN ('cleaned', 'cancelled')
                       ORDER BY updated_at DESC, id DESC LIMIT ?1)
             ORDER BY updated_at DESC, id DESC",
            [over],
            job,
        )?;
        self.fill(jobs)
    }

    pub fn job(&self, id: i64) -> Result<Option<Job>> {
        let found = self.one("SELECT * FROM jobs WHERE id = ?1", [id], job)?;
        Ok(self.fill(found.into_iter().collect())?.pop())
    }

    pub fn job_of(&self, info_hash: &str) -> Result<Option<Job>> {
        let found = self.one("SELECT * FROM jobs WHERE info_hash = ?1", [info_hash], job)?;
        Ok(self.fill(found.into_iter().collect())?.pop())
    }

    /// Let a job arrive without a mail.
    pub fn hush_job(&self, id: i64) -> Result<()> {
        self.run("UPDATE jobs SET quiet = 1 WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Queue files of a torrent.
    ///
    /// A torrent that is already known gets the new files added: a weekly pack
    /// serves several series, and a rule changed later may want more of it.
    /// Returns the job, and whether anything was new.
    pub fn queue(
        &self,
        info_hash: &str,
        source: &str,
        title: &str,
        files: &[JobFile],
        now: i64,
    ) -> Result<(i64, bool)> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO jobs (info_hash, source, title, state, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'queued', ?4, ?4) ON CONFLICT (info_hash) DO NOTHING",
            params![info_hash, source, title, now],
        )?;
        let (id, state): (i64, String) = tx.query_row(
            "SELECT id, state FROM jobs WHERE info_hash = ?1",
            [info_hash],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        // The leftovers of a job the owner cancelled are not wanted again.
        if state == JobState::Cancelled.as_str() {
            tx.execute(
                "DELETE FROM job_files WHERE job_id = ?1 AND state != 'filed'",
                [id],
            )?;
        }
        let mut added = 0;
        for file in files {
            added += tx.execute(
                "INSERT INTO job_files
                 (job_id, idx, series_id, follow_id, path, size, item, version, companion,
                  replace_chapters, rule, state)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'wanted')
                 ON CONFLICT (job_id, idx) DO NOTHING",
                params![
                    id,
                    file.index as i64,
                    file.series_id,
                    file.follow_id,
                    file.path,
                    file.size as i64,
                    file.item.to_string(),
                    file.version,
                    file.companion,
                    file.replace_chapters,
                    serde_json::to_string(&file.rule)?,
                ],
            )?;
        }
        if added > 0 {
            tx.execute(
                "UPDATE jobs SET state = 'queued', source = ?2, error = NULL, attempts = 0,
                 retry_at = 0, filed_at = NULL, updated_at = ?3 WHERE id = ?1",
                params![id, source, now],
            )?;
        }
        tx.commit()?;
        Ok((id, added > 0))
    }

    /// Move a job on. Success clears what went wrong before.
    pub fn set_job(&self, id: i64, state: JobState, now: i64) -> Result<()> {
        self.run(
            "UPDATE jobs SET state = ?2, updated_at = ?3, error = NULL, attempts = 0, retry_at = 0,
             filed_at = CASE WHEN ?2 = 'seeding' THEN coalesce(filed_at, ?3) ELSE filed_at END
             WHERE id = ?1",
            params![id, state.as_str(), now],
        )?;
        Ok(())
    }

    /// Move a job on, unless it is no longer where the work began: the owner may
    /// have cancelled it, or asked for more of it. Tells whether it moved.
    pub fn step_job(&self, id: i64, from: JobState, to: JobState, now: i64) -> Result<bool> {
        let moved = self.conn.lock().execute(
            "UPDATE jobs SET state = ?2, updated_at = ?3, error = NULL, attempts = 0, retry_at = 0,
             filed_at = CASE WHEN ?2 = 'seeding' THEN coalesce(filed_at, ?3) ELSE filed_at END
             WHERE id = ?1 AND state = ?4",
            params![id, to.as_str(), now, from.as_str()],
        )?;
        Ok(moved > 0)
    }

    /// The files of a torrent that a follow took and the owner cancelled.
    pub fn given_up(&self, follow_id: i64, info_hash: &str) -> Result<Vec<usize>> {
        self.all(
            "SELECT f.idx FROM job_files f JOIN jobs j ON j.id = f.job_id
             WHERE j.info_hash = ?1 AND j.state = 'cancelled'
             AND f.follow_id = ?2 AND f.state != 'filed'",
            params![info_hash, follow_id],
            |row| Ok(row.get::<_, i64>(0)? as usize),
        )
    }

    pub fn job_unshared_told(&self, id: i64) -> Result<()> {
        self.run("UPDATE jobs SET unshared_told = 1 WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Note a failure and when to try the same state again.
    pub fn job_failed(&self, id: i64, error: &str, retry_at: i64, now: i64) -> Result<()> {
        self.run(
            "UPDATE jobs SET error = ?2, retry_at = ?3, attempts = attempts + 1, updated_at = ?4
             WHERE id = ?1",
            params![id, error, retry_at, now],
        )?;
        Ok(())
    }

    /// Leave a job be until `retry_at`, through no fault of its own.
    pub fn postpone_job(&self, id: i64, reason: &str, retry_at: i64, now: i64) -> Result<()> {
        self.run(
            "UPDATE jobs SET error = ?2, retry_at = ?3, updated_at = ?4 WHERE id = ?1",
            params![id, reason, retry_at, now],
        )?;
        Ok(())
    }

    /// Stop a job until the owner says what to do.
    pub fn hold_job(&self, id: i64, error: &str, now: i64) -> Result<()> {
        self.run(
            "UPDATE jobs SET state = 'held', error = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, error, now],
        )?;
        Ok(())
    }

    /// Start a held or failing job over. Files already filed stay filed.
    pub fn retry_job(&self, id: i64, now: i64) -> Result<()> {
        self.run(
            "UPDATE job_files SET state = 'wanted', error = NULL
             WHERE job_id = ?1 AND state = 'held'",
            [id],
        )?;
        self.set_job(id, JobState::Queued, now)
    }

    pub fn file_filed(&self, job_id: i64, index: usize, node_uid: &str) -> Result<()> {
        self.run(
            "UPDATE job_files SET state = 'filed', node_uid = ?3, error = NULL
             WHERE job_id = ?1 AND idx = ?2",
            params![job_id, index as i64, node_uid],
        )?;
        Ok(())
    }

    /// Done with a file that turned out to be of no use.
    pub fn file_left_out(&self, job_id: i64, index: usize) -> Result<()> {
        self.run(
            "UPDATE job_files SET state = 'filed', node_uid = NULL, error = NULL
             WHERE job_id = ?1 AND idx = ?2",
            params![job_id, index as i64],
        )?;
        Ok(())
    }

    pub fn file_held(&self, job_id: i64, index: usize, error: &str) -> Result<()> {
        self.run(
            "UPDATE job_files SET state = 'held', error = ?3 WHERE job_id = ?1 AND idx = ?2",
            params![job_id, index as i64, error],
        )?;
        Ok(())
    }

    // Errands

    pub fn errands(&self) -> Result<Vec<StoredErrand>> {
        self.all("SELECT * FROM errands ORDER BY id", [], errand)
    }

    pub fn errand(&self, id: i64) -> Result<Option<StoredErrand>> {
        self.one("SELECT * FROM errands WHERE id = ?1", [id], errand)
    }

    pub fn add_errand(&self, series_id: i64, rule: &Errand, now: i64) -> Result<i64> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO errands (series_id, rule, progress, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![
                series_id,
                serde_json::to_string(rule)?,
                serde_json::to_string(&Progress::begin(rule))?,
                now
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Change an errand. One that looks for something else begins anew: what is
    /// out by now is no news to it, it looks back again, and what waited for an
    /// answer is found once more if it still fits.
    pub fn update_errand(&self, id: i64, rule: &Errand, enabled: bool, now: i64) -> Result<bool> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let Some(known) = stored_errand(&tx, id)? else {
            return Ok(false);
        };
        tx.execute(
            "UPDATE errands SET enabled = ?2, rule = ?3 WHERE id = ?1",
            params![id, enabled, serde_json::to_string(rule)?],
        )?;
        if !known.rule.looks_alike(rule) {
            let progress = Progress::begin(rule);
            tx.execute(
                "UPDATE errands SET created_at = ?2, progress = ?3 WHERE id = ?1",
                params![id, now, serde_json::to_string(&progress)?],
            )?;
            tx.execute(
                "DELETE FROM finds WHERE errand_id = ?1 AND state = 'found'",
                [id],
            )?;
            for release in unfit(&tx, id, rule)? {
                tx.execute(
                    "DELETE FROM finds WHERE errand_id = ?1 AND release = ?2",
                    params![id, release],
                )?;
            }
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn remove_errand(&self, id: i64) -> Result<()> {
        self.run("DELETE FROM errands WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Note what a reading brought, together with how far it got. An entry
    /// that is known stays as it is. Nothing is noted when the rule has been
    /// changed since `errand` was looked up; returns whether it was not.
    pub fn note_finds(&self, errand: &StoredErrand, finds: &[Find], now: i64) -> Result<bool> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let known = stored_errand(&tx, errand.id)?;
        if known.is_none_or(|known| known.rule != errand.rule) {
            return Ok(false);
        }
        tx.execute(
            "UPDATE errands SET progress = ?2 WHERE id = ?1",
            params![errand.id, serde_json::to_string(&errand.progress)?],
        )?;
        let mut news = false;
        for find in finds {
            let added = tx.execute(
                "INSERT INTO finds
                 (errand_id, release, title, source, size, published, past, state, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT (errand_id, release) DO NOTHING",
                params![
                    errand.id,
                    find.release,
                    find.title,
                    find.source,
                    find.size.map(|size| size as i64),
                    find.published,
                    find.past,
                    find.state.as_str(),
                    now
                ],
            )?;
            news |= added > 0 && find.state == FindState::Wanted;
        }
        if news {
            tx.execute(
                "UPDATE errands SET found_at = ?2 WHERE id = ?1",
                params![errand.id, now],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// What an errand found, the latest first.
    pub fn finds(&self, errand_id: i64, state: FindState) -> Result<Vec<Find>> {
        self.all(
            "SELECT * FROM finds WHERE errand_id = ?1 AND state = ?2
             ORDER BY published DESC, title",
            params![errand_id, state.as_str()],
            find,
        )
    }

    /// How many finds of an errand are in a state, and how large they are.
    pub fn count_finds(&self, errand_id: i64, state: FindState) -> Result<(u64, u64)> {
        let found = self.one(
            "SELECT count(*), coalesce(sum(size), 0) FROM finds
             WHERE errand_id = ?1 AND state = ?2",
            params![errand_id, state.as_str()],
            |row| Ok((row.get::<_, i64>(0)? as u64, row.get::<_, i64>(1)? as u64)),
        )?;
        Ok(found.unwrap_or_default())
    }

    /// What to download next: new before past, the latest first.
    pub fn next_find(&self, now: i64) -> Result<Option<Find>> {
        self.one(
            "SELECT f.* FROM finds f JOIN errands e ON e.id = f.errand_id
             WHERE f.state = 'wanted' AND f.retry_at <= ?1 AND e.enabled
             ORDER BY f.past, f.published DESC, f.title LIMIT 1",
            [now],
            find,
        )
    }

    /// The errand a find is to be downloaded for, as both are now. Nothing when
    /// its owner stopped either since the find was looked up.
    pub fn errand_wanting(&self, find: &Find) -> Result<Option<StoredErrand>> {
        self.one(
            "SELECT e.* FROM errands e JOIN finds f ON f.errand_id = e.id
             WHERE e.id = ?1 AND e.enabled AND f.release = ?2 AND f.state = 'wanted'",
            params![find.errand_id, find.release],
            errand,
        )
    }

    /// Note what became of a find, unless its owner decided otherwise since it
    /// was looked up.
    pub fn set_find(&self, find: &Find, state: FindState) -> Result<()> {
        self.run(
            "UPDATE finds SET state = ?3, error = NULL
             WHERE errand_id = ?1 AND release = ?2 AND state = ?4",
            params![
                find.errand_id,
                find.release,
                state.as_str(),
                find.state.as_str()
            ],
        )?;
        Ok(())
    }

    pub fn find_failed(
        &self,
        find: &Find,
        state: FindState,
        error: &str,
        retry_at: i64,
    ) -> Result<()> {
        self.run(
            "UPDATE finds SET state = ?3, error = ?4, retry_at = ?5, attempts = attempts + 1
             WHERE errand_id = ?1 AND release = ?2 AND state = ?6",
            params![
                find.errand_id,
                find.release,
                state.as_str(),
                error,
                retry_at,
                find.state.as_str()
            ],
        )?;
        Ok(())
    }

    /// Take these finds, whatever became of them so far.
    pub fn take_finds(&self, errand_id: i64, chosen: &[String]) -> Result<usize> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut taken = 0;
        for release in chosen {
            taken += tx.execute(
                "UPDATE finds SET state = 'wanted', attempts = 0, retry_at = 0, error = NULL
                 WHERE errand_id = ?1 AND release = ?2
                 AND state IN ('found', 'passed', 'failed')",
                params![errand_id, release],
            )?;
        }
        tx.commit()?;
        Ok(taken)
    }

    /// Take everything that waits for an answer, and pass on these.
    pub fn take_finds_except(&self, errand_id: i64, passed: &[String]) -> Result<usize> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        for release in passed {
            tx.execute(
                "UPDATE finds SET state = 'passed'
                 WHERE errand_id = ?1 AND release = ?2 AND state = 'found'",
                params![errand_id, release],
            )?;
        }
        let taken = tx.execute(
            "UPDATE finds SET state = 'wanted' WHERE errand_id = ?1 AND state = 'found'",
            [errand_id],
        )?;
        tx.commit()?;
        Ok(taken)
    }

    /// Pass on whatever is in a state.
    pub fn pass_finds(&self, errand_id: i64, state: FindState) -> Result<usize> {
        self.run(
            "UPDATE finds SET state = 'passed' WHERE errand_id = ?1 AND state = ?2",
            params![errand_id, state.as_str()],
        )
    }

    // Decisions

    /// Ask something once. Asking about the same subject again changes nothing,
    /// whether it has been answered or not.
    pub fn ask(
        &self,
        series_id: i64,
        subject: &str,
        question: &serde_json::Value,
        now: i64,
    ) -> Result<bool> {
        let added = self.run(
            "INSERT INTO decisions (series_id, subject, question, created_at)
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT (series_id, subject) DO NOTHING",
            params![series_id, subject, question.to_string(), now],
        )?;
        Ok(added > 0)
    }

    pub fn open_decisions(&self) -> Result<Vec<Decision>> {
        self.all(
            "SELECT * FROM decisions WHERE answer IS NULL ORDER BY id",
            [],
            decision,
        )
    }

    /// Everything a series was asked about, answered or not.
    pub fn asked(&self, series_id: i64) -> Result<Vec<Decision>> {
        self.all(
            "SELECT * FROM decisions WHERE series_id = ?1 ORDER BY id",
            [series_id],
            decision,
        )
    }

    /// Take a question back, so that it may be asked again.
    pub fn forget_question(&self, id: i64) -> Result<()> {
        self.run(
            "DELETE FROM decisions WHERE id = ?1 AND answer IS NULL",
            [id],
        )?;
        Ok(())
    }

    pub fn decision(&self, id: i64) -> Result<Option<Decision>> {
        self.one(
            "SELECT * FROM decisions WHERE id = ?1 AND answer IS NULL",
            [id],
            decision,
        )
    }

    /// Whether the answer was the first one given.
    pub fn answer(&self, id: i64, answer: &str) -> Result<bool> {
        Ok(self.run(
            "UPDATE decisions SET answer = ?2 WHERE id = ?1 AND answer IS NULL",
            params![id, answer],
        )? > 0)
    }

    // Events

    pub fn event(
        &self,
        kind: EventKind,
        series_id: Option<i64>,
        text: &str,
        now: i64,
    ) -> Result<()> {
        self.run(
            "INSERT INTO events (at, kind, series_id, text) VALUES (?1, ?2, ?3, ?4)",
            params![now, kind.as_str(), series_id, text],
        )?;
        Ok(())
    }

    /// The same for something not worth a mail.
    pub fn quiet_event(
        &self,
        kind: EventKind,
        series_id: Option<i64>,
        text: &str,
        now: i64,
    ) -> Result<()> {
        self.run(
            "INSERT INTO events (at, kind, series_id, text, mailed) VALUES (?1, ?2, ?3, ?4, 1)",
            params![now, kind.as_str(), series_id, text],
        )?;
        Ok(())
    }

    pub fn events(&self, limit: u32) -> Result<Vec<Event>> {
        self.all(
            "SELECT * FROM events ORDER BY id DESC LIMIT ?1",
            [limit],
            event,
        )
    }

    pub fn unmailed(&self) -> Result<Vec<Event>> {
        self.all(
            "SELECT * FROM events WHERE mailed = 0 ORDER BY id",
            [],
            event,
        )
    }

    /// Mark events as sent, up to and including `last`.
    pub fn mailed(&self, ids: &[i64]) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        for id in ids {
            tx.execute("UPDATE events SET mailed = 1 WHERE id = ?1", [id])?;
        }
        tx.commit()?;
        Ok(())
    }

    // Web logins

    pub fn add_login(&self, token_hash: &str, expires_at: i64, now: i64) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute("DELETE FROM logins WHERE expires_at <= ?1", [now])?;
        conn.execute(
            "INSERT OR REPLACE INTO logins (token_hash, expires_at) VALUES (?1, ?2)",
            params![token_hash, expires_at],
        )?;
        Ok(())
    }

    pub fn has_login(&self, token_hash: &str, now: i64) -> Result<bool> {
        Ok(self
            .one(
                "SELECT 1 FROM logins WHERE token_hash = ?1 AND expires_at > ?2",
                params![token_hash, now],
                |_| Ok(()),
            )?
            .is_some())
    }

    pub fn remove_login(&self, token_hash: &str) -> Result<()> {
        self.run("DELETE FROM logins WHERE token_hash = ?1", [token_hash])?;
        Ok(())
    }

    pub fn remove_logins(&self) -> Result<()> {
        self.run("DELETE FROM logins", [])?;
        Ok(())
    }
}

fn decision(row: &Row<'_>) -> rusqlite::Result<Decision> {
    Ok(Decision {
        id: row.get("id")?,
        series_id: row.get("series_id")?,
        subject: row.get("subject")?,
        question: json(row, "question")?,
        created_at: row.get("created_at")?,
    })
}

fn event(row: &Row<'_>) -> rusqlite::Result<Event> {
    Ok(Event {
        id: row.get("id")?,
        at: row.get("at")?,
        kind: parsed(row, "kind")?,
        series_id: row.get("series_id")?,
        text: row.get("text")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seeding::SeedPolicy;

    fn library_file(uid: &str, item: &str) -> LibraryFile {
        LibraryFile {
            uid: uid.into(),
            parent_uid: "p".into(),
            folder: String::new(),
            name: format!("{uid}.mkv"),
            size: 5,
            item: Some(item.parse().unwrap()),
            group: Some("Rowan".into()),
            height: Some(1080),
            version: 1,
            leftover: false,
        }
    }

    fn scanned(uid: &str, title: &str, files: Vec<LibraryFile>) -> ScannedSeries {
        ScannedSeries {
            folder_uid: uid.into(),
            title: title.into(),
            files,
        }
    }

    fn wanted(series_id: i64, index: usize, item: &str) -> JobFile {
        JobFile {
            index,
            series_id,
            follow_id: None,
            path: format!("{index}.mkv"),
            size: 5,
            item: item.parse().unwrap(),
            version: 1,
            companion: false,
            replace_chapters: false,
            rule: Rule::default(),
            state: FileState::Wanted,
            node_uid: None,
            error: None,
        }
    }

    fn with_series() -> (Store, i64, i64) {
        let store = Store::in_memory().unwrap();
        let root = store.add_root("root", "anime", Kind::Anime).unwrap();
        let series = store.add_series(root, "Harbor", None, 1).unwrap();
        (store, root, series)
    }

    #[test]
    fn a_database_opens_again_and_a_strangers_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tsukai.db");
        Store::open(&path)
            .unwrap()
            .set_setting("a", &vec![1, 2])
            .unwrap();
        let again: Option<Vec<i32>> = Store::open(&path).unwrap().setting("a").unwrap();
        assert_eq!(again, Some(vec![1, 2]));

        let copy = dir.path().join("copy.db");
        Store::open(&path).unwrap().copy_to(&copy).unwrap();
        let copied: Option<Vec<i32>> = Store::open(&copy).unwrap().setting("a").unwrap();
        assert_eq!(copied, Some(vec![1, 2]));
        // Never over something that is there.
        assert!(Store::open(&path).unwrap().copy_to(&copy).is_err());

        let other = dir.path().join("other.db");
        Connection::open(&other)
            .unwrap()
            .execute_batch("CREATE TABLE mine (x)")
            .unwrap();
        assert!(Store::open(&other).is_err());
    }

    #[test]
    fn a_database_is_raised_with_everything_in_it() {
        const FIRST: &[Step] = &[Step::Sql(include_str!("schema.sql"))];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tsukai.db");
        assert!(Store::raise(&path).is_err());
        assert!(!path.exists());

        let mut old = Connection::open(&path).unwrap();
        let first = Schema::new(FIRST).application_id(0x5453_554b);
        first.migrate(&mut old).unwrap();
        old.execute("INSERT INTO settings (key, value) VALUES ('a', '1')", [])
            .unwrap();
        drop(old);

        let raised = Store::raise(&path).unwrap();
        assert_eq!((raised.from, raised.to), (1, SCHEMA.version()));
        assert!(raised.tables.contains(&("settings".into(), 1)));
        let again = Store::raise(&path).unwrap();
        assert_eq!((again.from, again.tables), (again.to, raised.tables));

        // A child without its parent, as an interrupted repair by hand leaves it.
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO series (root_id, title, created_at) VALUES (99, 'Harbor', 1)",
        )
        .unwrap();
        drop(conn);
        assert!(matches!(Store::raise(&path), Err(Error::Damaged(_))));
    }

    #[test]
    fn a_scan_keeps_a_followed_series_whose_folder_is_gone() {
        let (store, root, _) = with_series();
        let both = [
            scanned("a", "Harbor", vec![library_file("1", "s01e01")]),
            scanned("b", "Lantern", vec![library_file("2", "s01e01")]),
        ];
        store.record_scan(root, &both, 2).unwrap();
        let all = store.all_series().unwrap();
        // The series added by hand took over the folder of its name.
        assert_eq!(all.len(), 2);
        let harbor = all.iter().find(|s| s.title == "Harbor").unwrap().id;
        store.add_follow(harbor, &Rule::default(), 2).unwrap();

        store.record_scan(root, &[], 3).unwrap();
        let left = store.all_series().unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!((left[0].id, &left[0].folder_uid), (harbor, &None));
        assert!(store.files(harbor).unwrap().is_empty());
        assert_eq!(store.follows().unwrap().len(), 1);
    }

    #[test]
    fn what_is_on_its_way_counts_as_owned_until_cancelled() {
        let (store, _, series) = with_series();
        let (job, new) = store
            .queue("h", "magnet", "t", &[wanted(series, 0, "s01e02")], 1)
            .unwrap();
        assert!(new);
        let two: Item = "s01e02".parse().unwrap();
        assert!(store.library(series).unwrap().contains_key(&two));
        store.set_job(job, JobState::Cancelled, 2).unwrap();
        assert!(!store.library(series).unwrap().contains_key(&two));
    }

    #[test]
    fn a_known_torrent_takes_more_files_without_losing_the_filed_ones() {
        let (store, root, series) = with_series();
        let other = store.add_series(root, "Lantern", None, 1).unwrap();
        let (job, _) = store
            .queue("h", "s", "t", &[wanted(series, 0, "s01e01")], 1)
            .unwrap();
        store.file_filed(job, 0, "node").unwrap();
        store.set_job(job, JobState::Seeding, 5).unwrap();

        let same = [wanted(series, 0, "s01e01")];
        assert_eq!(store.queue("h", "s", "t", &same, 6).unwrap(), (job, false));
        assert_eq!(store.job(job).unwrap().unwrap().state, JobState::Seeding);

        let more = [wanted(other, 1, "s01e01")];
        assert_eq!(store.queue("h", "s", "t", &more, 7).unwrap(), (job, true));
        let job = store.job(job).unwrap().unwrap();
        assert_eq!(job.state, JobState::Queued);
        let states: Vec<_> = job.files.iter().map(|file| file.state).collect();
        assert_eq!(states, [FileState::Filed, FileState::Wanted]);
    }

    #[test]
    fn a_failure_is_counted_and_success_forgets_it() {
        let (store, _, series) = with_series();
        let (id, _) = store
            .queue("h", "s", "t", &[wanted(series, 0, "s01e01")], 1)
            .unwrap();
        store.job_failed(id, "no route", 60, 2).unwrap();
        store.job_failed(id, "no route", 120, 3).unwrap();
        let job = store.job(id).unwrap().unwrap();
        assert_eq!((job.attempts, job.retry_at), (2, 120));
        store.set_job(id, JobState::Seeding, 4).unwrap();
        store.set_job(id, JobState::Seeding, 9).unwrap();
        let job = store.job(id).unwrap().unwrap();
        assert_eq!((job.attempts, job.error, job.filed_at), (0, None, Some(4)));
    }

    #[test]
    fn a_job_only_moves_on_from_where_the_work_began() {
        let (store, _, series) = with_series();
        let (id, _) = store
            .queue("h", "s", "t", &[wanted(series, 0, "s01e01")], 1)
            .unwrap();
        let (queued, up) = (JobState::Queued, JobState::Uploading);
        assert!(store.step_job(id, queued, up, 2).unwrap());
        store.set_job(id, JobState::Cancelled, 3).unwrap();
        assert!(!store.step_job(id, up, JobState::Seeding, 4).unwrap());
        let job = store.job(id).unwrap().unwrap();
        assert_eq!((job.state, job.filed_at), (JobState::Cancelled, None));
    }

    #[test]
    fn a_question_is_asked_and_answered_once() {
        let (store, _, series) = with_series();
        let question = serde_json::json!({"volume": 3});
        assert!(store.ask(series, "volume:3", &question, 1).unwrap());
        assert!(!store.ask(series, "volume:3", &question, 2).unwrap());
        let id = store.open_decisions().unwrap()[0].id;
        assert!(store.answer(id, "keep").unwrap());
        assert!(!store.answer(id, "replace").unwrap());
        assert!(store.open_decisions().unwrap().is_empty());
        assert!(!store.ask(series, "volume:3", &question, 3).unwrap());
    }

    #[test]
    fn a_changed_rule_looks_at_old_releases_again() {
        let (store, _, series) = with_series();
        let id = store.add_follow(series, &Rule::default(), 1).unwrap();
        store.mark_seen(id, "r", 1).unwrap();
        assert!(store.has_seen(id, "r").unwrap());
        // Pausing changes nothing about it.
        for enabled in [false, true] {
            assert!(store.update_follow(id, &Rule::default(), enabled).unwrap());
            assert!(store.has_seen(id, "r").unwrap());
        }
        let other = Rule {
            season: Some(2),
            ..Rule::default()
        };
        assert!(store.update_follow(id, &other, true).unwrap());
        assert!(!store.has_seen(id, "r").unwrap());
        assert!(!store.update_follow(id + 1, &other, true).unwrap());
    }

    fn found(errand_id: i64, release: &str, past: bool, state: FindState) -> Find {
        Find {
            errand_id,
            release: release.into(),
            title: format!("Harbor {release}"),
            source: String::new(),
            size: Some(5),
            published: Some(1),
            past,
            state,
            attempts: 0,
            error: None,
        }
    }

    #[test]
    fn a_database_of_the_version_before_keeps_its_follows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tsukai.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            let before = Schema::new(&STEPS[..3]).application_id(0x5453_554b);
            before.migrate(&mut conn).unwrap();
            conn.execute_batch(
                "INSERT INTO roots (id, uid, name, kind) VALUES (1, 'r', 'Anime', 'anime');
                 INSERT INTO series (id, root_id, title, created_at) VALUES (1, 1, 'Harbor', 1);
                 INSERT INTO follows (series_id, rule, created_at)
                 VALUES (1, '{\"titles\":[\"Harbor\"]}', 1);
                 INSERT INTO jobs (info_hash, source, title, state, created_at, updated_at)
                 VALUES ('ab', 's', 'Harbor - 01', 'seeding', 1, 1);",
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.follows().unwrap()[0].rule.titles, ["Harbor"]);
        assert!(!store.open_jobs().unwrap()[0].quiet);
        assert!(store.errands().unwrap().is_empty());
    }

    #[test]
    fn a_folder_with_an_errand_stays_without_a_file() {
        let (store, root, series) = with_series();
        store.add_errand(series, &Errand::default(), 1).unwrap();
        store.forget_bare().unwrap();
        store.record_scan(root, &[], 2).unwrap();
        assert!(store.series(series).unwrap().is_some());
    }

    #[test]
    fn new_entries_come_before_past_ones_and_unticked_ones_never() {
        let (store, _, series) = with_series();
        let id = store.add_errand(series, &Errand::default(), 1).unwrap();
        let errand = store.errand(id).unwrap().unwrap();
        let finds = [
            found(id, "a", true, FindState::Found),
            found(id, "b", true, FindState::Found),
            found(id, "c", false, FindState::Wanted),
        ];
        assert!(store.note_finds(&errand, &finds, 1).unwrap());
        assert_eq!(store.count_finds(id, FindState::Found).unwrap(), (2, 10));
        assert_eq!(store.take_finds_except(id, &["a".into()]).unwrap(), 1);
        let mut order = Vec::new();
        while let Some(next) = store.next_find(1).unwrap() {
            store.set_find(&next, FindState::Queued).unwrap();
            order.push(next.release);
        }
        assert_eq!(order, ["c", "b"]);
        // Found once more, it is still not wanted.
        store.note_finds(&errand, &finds, 2).unwrap();
        assert_eq!(store.count_finds(id, FindState::Found).unwrap().0, 0);
        // Unless its owner thinks better of it.
        assert_eq!(store.take_finds(id, &["a".into()]).unwrap(), 1);
        assert_eq!(store.pass_finds(id, FindState::Wanted).unwrap(), 1);
    }

    #[test]
    fn a_reading_for_a_rule_since_changed_counts_for_nothing() {
        let (store, _, series) = with_series();
        let id = store.add_errand(series, &Errand::default(), 1).unwrap();
        let before = store.errand(id).unwrap().unwrap();
        let waiting = [
            found(id, "a", false, FindState::Wanted),
            found(id, "b", false, FindState::Wanted),
        ];
        store.note_finds(&before, &waiting, 1).unwrap();
        let rule = Errand {
            words: "harbor a".into(),
            excluded: vec!["harbor b".into()],
            ..Errand::default()
        };
        assert!(store.update_errand(id, &rule, true, 9).unwrap());
        assert_eq!(store.errand(id).unwrap().unwrap().created_at, 9);
        let late = [found(id, "d", false, FindState::Wanted)];
        assert!(!store.note_finds(&before, &late, 1).unwrap());
        let left = store.finds(id, FindState::Wanted).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].release, "a");
        // How it is shared afterwards changes nothing about what is found.
        let shared = Errand {
            seeding: Some(SeedPolicy::None),
            ..rule
        };
        assert!(store.update_errand(id, &shared, true, 20).unwrap());
        let errand = store.errand(id).unwrap().unwrap();
        assert_eq!((errand.created_at, errand.rule), (9, shared));
    }

    #[test]
    fn an_expired_login_is_no_login() {
        let store = Store::in_memory().unwrap();
        store.add_login("a", 100, 1).unwrap();
        assert!(store.has_login("a", 99).unwrap());
        assert!(!store.has_login("a", 100).unwrap());
    }
}
