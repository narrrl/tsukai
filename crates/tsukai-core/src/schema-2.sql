-- Seasons, films and specials as a metadata provider files them. A copy that
-- can be fetched again.
CREATE TABLE entries (
    id INTEGER PRIMARY KEY,
    body TEXT NOT NULL,
    fetched_at INTEGER NOT NULL,
    -- Season and number of each episode on television, from another provider.
    numbering TEXT NOT NULL DEFAULT '[]',
    numbered_at INTEGER
);
