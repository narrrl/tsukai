-- Whether its owner was told that nobody shares it.
ALTER TABLE jobs ADD COLUMN unshared_told INTEGER NOT NULL DEFAULT 0;
