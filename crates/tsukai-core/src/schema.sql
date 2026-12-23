-- A library folder in Drive. `uid` is the Drive node, so a move keeps it.
CREATE TABLE roots (
    id INTEGER PRIMARY KEY,
    uid TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    scanned_at INTEGER
);

CREATE TABLE series (
    id INTEGER PRIMARY KEY,
    root_id INTEGER NOT NULL REFERENCES roots(id) ON DELETE CASCADE,
    -- NULL until the first file is filed: the folder is made then.
    folder_uid TEXT UNIQUE,
    title TEXT NOT NULL,
    meta TEXT,
    created_at INTEGER NOT NULL
);
CREATE INDEX series_root ON series(root_id);

-- What the last scan saw, plus what has been filed since.
CREATE TABLE files (
    uid TEXT PRIMARY KEY,
    series_id INTEGER NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    parent_uid TEXT NOT NULL,
    folder TEXT NOT NULL,
    name TEXT NOT NULL,
    size INTEGER NOT NULL,
    item TEXT,
    release_group TEXT,
    height INTEGER,
    version INTEGER NOT NULL DEFAULT 1,
    leftover INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX files_series ON files(series_id);

CREATE TABLE follows (
    id INTEGER PRIMARY KEY,
    series_id INTEGER NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    enabled INTEGER NOT NULL DEFAULT 1,
    rule TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    found_at INTEGER,
    late_told_at INTEGER
);
CREATE INDEX follows_series ON follows(series_id);

-- Releases a follow has already looked into, so a feed read again is cheap.
CREATE TABLE seen (
    follow_id INTEGER NOT NULL REFERENCES follows(id) ON DELETE CASCADE,
    release TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (follow_id, release)
) WITHOUT ROWID;

-- One torrent. Several series may take files from it.
CREATE TABLE jobs (
    id INTEGER PRIMARY KEY,
    info_hash TEXT NOT NULL UNIQUE,
    source TEXT NOT NULL,
    title TEXT NOT NULL,
    state TEXT NOT NULL,
    error TEXT,
    attempts INTEGER NOT NULL DEFAULT 0,
    retry_at INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    filed_at INTEGER
);
CREATE INDEX jobs_state ON jobs(state);

CREATE TABLE job_files (
    job_id INTEGER NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    idx INTEGER NOT NULL,
    series_id INTEGER NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    follow_id INTEGER REFERENCES follows(id) ON DELETE SET NULL,
    path TEXT NOT NULL,
    size INTEGER NOT NULL,
    item TEXT NOT NULL,
    version INTEGER NOT NULL DEFAULT 1,
    companion INTEGER NOT NULL DEFAULT 0,
    replace_chapters INTEGER NOT NULL DEFAULT 0,
    -- The rule as it was when the file was chosen: where it goes and what it is
    -- called must not change under a running download.
    rule TEXT NOT NULL,
    state TEXT NOT NULL,
    node_uid TEXT,
    error TEXT,
    PRIMARY KEY (job_id, idx)
);
CREATE INDEX job_files_series ON job_files(series_id);

-- Questions only the owner can answer.
CREATE TABLE decisions (
    id INTEGER PRIMARY KEY,
    series_id INTEGER NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    subject TEXT NOT NULL,
    question TEXT NOT NULL,
    answer TEXT,
    created_at INTEGER NOT NULL,
    UNIQUE (series_id, subject)
);

CREATE TABLE events (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    kind TEXT NOT NULL,
    series_id INTEGER REFERENCES series(id) ON DELETE SET NULL,
    text TEXT NOT NULL,
    mailed INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX events_unmailed ON events(mailed) WHERE mailed = 0;

CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
) WITHOUT ROWID;

CREATE TABLE covers (
    series_id INTEGER PRIMARY KEY REFERENCES series(id) ON DELETE CASCADE,
    media_type TEXT NOT NULL,
    bytes BLOB NOT NULL
);

CREATE TABLE logins (
    token_hash TEXT PRIMARY KEY,
    expires_at INTEGER NOT NULL
) WITHOUT ROWID;
