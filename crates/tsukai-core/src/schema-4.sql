-- What is fetched from sites for a folder of anything else.
CREATE TABLE errands (
    id INTEGER PRIMARY KEY,
    series_id INTEGER NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    enabled INTEGER NOT NULL DEFAULT 1,
    rule TEXT NOT NULL,
    -- How far its look back is, and what was seen last at each site.
    progress TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    found_at INTEGER
);
CREATE INDEX errands_series ON errands(series_id);

-- Entries that fit an errand. What was found in the past waits for its owner.
CREATE TABLE finds (
    errand_id INTEGER NOT NULL REFERENCES errands(id) ON DELETE CASCADE,
    release TEXT NOT NULL,
    title TEXT NOT NULL,
    source TEXT NOT NULL,
    size INTEGER,
    published INTEGER,
    past INTEGER NOT NULL,
    state TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    retry_at INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    at INTEGER NOT NULL,
    PRIMARY KEY (errand_id, release)
) WITHOUT ROWID;
CREATE INDEX finds_state ON finds(state);

-- Its arrival is not worth a mail, being one of many from the past.
ALTER TABLE jobs ADD COLUMN quiet INTEGER NOT NULL DEFAULT 0;
