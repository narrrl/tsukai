-- What the head of a video in Drive says: which segment it is, and which others
-- its chapters are played from. Read once for each file and size.
CREATE TABLE heads (
    uid TEXT PRIMARY KEY,
    size INTEGER NOT NULL,
    own BLOB,
    -- 16 bytes for each, one after the other.
    links BLOB NOT NULL
) WITHOUT ROWID;
