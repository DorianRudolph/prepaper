-- Additive to schema 17. No existing submission gets a retrospective receipt.
-- A fresh key distinguishes successive contents even if a version id is reused.
CREATE TABLE IF NOT EXISTS timestamps (
    version_id INTEGER PRIMARY KEY REFERENCES paper_versions(id) ON DELETE CASCADE,
    receipt_id TEXT NOT NULL UNIQUE DEFAULT (lower(hex(randomblob(24)))),
    queued_at INTEGER NOT NULL DEFAULT (unixepoch()),
    next_attempt INTEGER DEFAULT (unixepoch()),
    attempts INTEGER NOT NULL DEFAULT 0,
    failure TEXT,
    stamped_at INTEGER,
    imprint TEXT,
    response BLOB,
    CHECK ((response IS NULL) = (stamped_at IS NULL)),
    CHECK ((response IS NULL) = (imprint IS NULL))
);
CREATE INDEX IF NOT EXISTS timestamps_due ON timestamps(next_attempt) WHERE next_attempt IS NOT NULL;

-- A correction keeps the choice for that version. Changing the random key
-- in the same transaction also invalidates old links and in-flight replies.
CREATE TRIGGER IF NOT EXISTS timestamps_replace
AFTER UPDATE OF digest, submitted_at, submitter_name ON paper_versions
WHEN OLD.digest IS NOT NEW.digest OR OLD.submitted_at IS NOT NEW.submitted_at
     OR OLD.submitter_name IS NOT NEW.submitter_name
BEGIN
    UPDATE timestamps SET receipt_id = lower(hex(randomblob(24))), queued_at = unixepoch(),
        next_attempt = unixepoch(), attempts = 0, failure = NULL,
        stamped_at = NULL, imprint = NULL, response = NULL
    WHERE version_id = NEW.id;
END;
