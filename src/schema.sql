-- Prepaper SQLite schema.
-- All timestamps are unix seconds (UTC).
-- Personal data lives only in this database (never in logs), so access and
-- erasure requests can be served from here alone. Tables holding personal
-- data reference users(id) with ON DELETE CASCADE or SET NULL.

CREATE TABLE meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE users (
  id                      INTEGER PRIMARY KEY,
  name                    TEXT NOT NULL,
  is_admin                INTEGER NOT NULL DEFAULT 0,
  created_at              INTEGER NOT NULL,
  last_login_at           INTEGER,
  endorsed_at             INTEGER,
  endorsement_revoked_at  INTEGER,
  feed_categories         TEXT NOT NULL DEFAULT '[]'
);

-- Permanent internal identities. Account deletion severs the connection.
-- No name, credentials or external identifier lives on this record.
CREATE TABLE researchers (
  id      INTEGER PRIMARY KEY AUTOINCREMENT,
  user_id INTEGER UNIQUE REFERENCES users(id) ON DELETE SET NULL
);
CREATE TRIGGER researchers_create AFTER INSERT ON users BEGIN
  INSERT INTO researchers (user_id) VALUES (NEW.id);
END;

CREATE TABLE local_accounts (
  user_id             INTEGER PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
  username            TEXT NOT NULL UNIQUE,
  salt                BLOB NOT NULL,
  password_hash       BLOB NOT NULL,
  recovery_hash       TEXT,
  recovery_expires_at INTEGER,
  can_invite          INTEGER NOT NULL DEFAULT 0,
  can_link_orcid      INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE invites (
  token_hash TEXT PRIMARY KEY,
  issuer_id  INTEGER REFERENCES local_accounts(user_id) ON DELETE CASCADE,
  expires_at INTEGER NOT NULL
);

CREATE TABLE sessions (
  token_hash TEXT PRIMARY KEY,
  user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  csrf       TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
);
CREATE INDEX sessions_user ON sessions(user_id);
CREATE INDEX sessions_expiry ON sessions(expires_at);

-- Account activity visible to the account holder (data export) and nobody else.
CREATE TABLE activity (
  id         INTEGER PRIMARY KEY,
  user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  action     TEXT NOT NULL,
  detail     TEXT NOT NULL DEFAULT '',
  created_at INTEGER NOT NULL
);
CREATE INDEX activity_user ON activity(user_id, created_at);

CREATE TABLE orcid_links (
  -- A stale display consent form cannot opt a later connection into display.
  link_id        INTEGER PRIMARY KEY AUTOINCREMENT,
  user_id        INTEGER NOT NULL UNIQUE REFERENCES local_accounts(user_id) ON DELETE CASCADE,
  orcid          TEXT NOT NULL UNIQUE,
  verified_at    INTEGER NOT NULL,
  consent_at     INTEGER NOT NULL,
  notice_version TEXT NOT NULL,
  show_byline    INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE orcid_requests (
  session_hash   TEXT PRIMARY KEY REFERENCES sessions(token_hash) ON DELETE CASCADE,
  state_hash     TEXT NOT NULL UNIQUE,
  notice_version TEXT NOT NULL,
  consent_at     INTEGER NOT NULL,
  expires_at     INTEGER NOT NULL,
  exchanging     INTEGER NOT NULL DEFAULT 0
);

-- Content-addressed figure storage (sha256 of the sanitised bytes).
CREATE TABLE blobs (
  hash       TEXT PRIMARY KEY,
  mime       TEXT NOT NULL,
  size       INTEGER NOT NULL,
  width      INTEGER,
  height     INTEGER,
  data       BLOB NOT NULL,
  created_at INTEGER NOT NULL
);

CREATE TABLE papers (
  id            INTEGER PRIMARY KEY,
  public_id     TEXT UNIQUE,
  submitter_id  INTEGER REFERENCES users(id) ON DELETE SET NULL,
  state         TEXT NOT NULL CHECK (state IN ('pending', 'announced', 'retracted')),
  created_at    INTEGER NOT NULL,
  announced_at  INTEGER,
  -- Unversioned metadata (categories, keywords, manuscript, collaboration,
  -- related publications, additional evidence) as JSON; see doc::PaperMeta.
  meta          TEXT NOT NULL,
  meta_updated_at INTEGER NOT NULL,
  retracted_at  INTEGER,
  retraction_reason TEXT,
  retracted_by_admin INTEGER NOT NULL DEFAULT 0,
  interest_count INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX papers_announced ON papers(announced_at);

CREATE TABLE paper_categories (
  paper_id   INTEGER NOT NULL REFERENCES papers(id) ON DELETE CASCADE,
  category   TEXT NOT NULL,
  is_primary INTEGER NOT NULL,
  PRIMARY KEY (paper_id, category)
);
CREATE INDEX paper_categories_cat ON paper_categories(category);

CREATE TABLE paper_keywords (
  paper_id INTEGER NOT NULL REFERENCES papers(id) ON DELETE CASCADE,
  keyword  TEXT NOT NULL,
  label    TEXT,
  PRIMARY KEY (paper_id, keyword)
);
CREATE INDEX paper_keywords_kw ON paper_keywords(keyword);

CREATE TABLE paper_msc (
  paper_id INTEGER NOT NULL REFERENCES papers(id) ON DELETE CASCADE,
  code     TEXT NOT NULL,
  PRIMARY KEY (paper_id, code)
);
CREATE INDEX paper_msc_code ON paper_msc(code);

-- Versioned content: title, authors, abstract, text, supporting
-- evidence (plus what is needed to render them: macros, bibliography, figures).
CREATE TABLE paper_versions (
  id            INTEGER PRIMARY KEY,
  paper_id      INTEGER NOT NULL REFERENCES papers(id) ON DELETE CASCADE,
  version       INTEGER NOT NULL,
  submitter_id  INTEGER REFERENCES users(id) ON DELETE SET NULL,
  submitter_researcher_id INTEGER REFERENCES researchers(id),
  submitter_name TEXT,
  title         TEXT NOT NULL,
  authors       TEXT NOT NULL,
  abstract      TEXT NOT NULL,
  body          TEXT NOT NULL,
  evidence      TEXT NOT NULL,
  ai_disclosure TEXT NOT NULL,
  macros        TEXT NOT NULL,
  bib           TEXT NOT NULL,
  source        TEXT NOT NULL,
  digest        TEXT NOT NULL,
  submitted_at  INTEGER NOT NULL,
  announced_at  INTEGER,
  review          TEXT CHECK (review IN ('approved', 'held')),
  pending_meta    TEXT,
  review_revision INTEGER NOT NULL DEFAULT 0,
  UNIQUE (paper_id, version)
);
CREATE INDEX paper_versions_pending ON paper_versions(announced_at, submitted_at);

CREATE TABLE paper_claims (
  token_hash TEXT PRIMARY KEY,
  version_id INTEGER NOT NULL REFERENCES paper_versions(id) ON DELETE CASCADE,
  byline     TEXT NOT NULL,
  issuer_id  INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  expires_at INTEGER NOT NULL,
  UNIQUE (version_id, byline)
);

CREATE TABLE version_authors (
  version_id INTEGER NOT NULL REFERENCES paper_versions(id) ON DELETE CASCADE,
  position   INTEGER NOT NULL,
  name       TEXT NOT NULL,
  researcher_id INTEGER REFERENCES researchers(id),
  UNIQUE (version_id, researcher_id),
  PRIMARY KEY (version_id, position)
);
CREATE INDEX version_authors_researcher ON version_authors(researcher_id);

CREATE TABLE version_figures (
  version_id INTEGER NOT NULL REFERENCES paper_versions(id) ON DELETE CASCADE,
  name       TEXT NOT NULL,
  blob_hash  TEXT NOT NULL REFERENCES blobs(hash),
  PRIMARY KEY (version_id, name)
);

-- Public change log of a paper, used for the "updates" feed. No user ids.
CREATE TABLE paper_events (
  id         INTEGER PRIMARY KEY,
  paper_id   INTEGER NOT NULL REFERENCES papers(id) ON DELETE CASCADE,
  kind       TEXT NOT NULL,
  detail     TEXT NOT NULL DEFAULT '',
  created_at INTEGER NOT NULL
);
CREATE INDEX paper_events_paper ON paper_events(paper_id, created_at);

CREATE TABLE interests (
  user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  paper_id   INTEGER NOT NULL REFERENCES papers(id) ON DELETE CASCADE,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (user_id, paper_id)
);
CREATE INDEX interests_paper ON interests(paper_id);

CREATE TRIGGER interests_inc AFTER INSERT ON interests BEGIN
  UPDATE papers SET interest_count = interest_count + 1 WHERE id = NEW.paper_id;
END;
CREATE TRIGGER interests_dec AFTER DELETE ON interests BEGIN
  UPDATE papers SET interest_count = interest_count - 1 WHERE id = OLD.paper_id;
END;

CREATE TABLE drafts (
  id         INTEGER PRIMARY KEY,
  user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  paper_id   INTEGER REFERENCES papers(id) ON DELETE CASCADE,
  source     TEXT NOT NULL,
  bib        TEXT NOT NULL DEFAULT '',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  returned_at INTEGER,
  returned_reason TEXT
);
CREATE INDEX drafts_user ON drafts(user_id);

CREATE TABLE draft_figures (
  draft_id  INTEGER NOT NULL REFERENCES drafts(id) ON DELETE CASCADE,
  name      TEXT NOT NULL,
  blob_hash TEXT NOT NULL REFERENCES blobs(hash),
  PRIMARY KEY (draft_id, name)
);

-- Identifiers of deleted announcements, so they are never reused.
CREATE TABLE tombstones (
  public_id  TEXT PRIMARY KEY,
  deleted_at INTEGER NOT NULL,
  by_admin   INTEGER NOT NULL DEFAULT 0
);

-- Per-day counters for public identifiers pp:YYYYMMDD:NNNN.
CREATE TABLE id_counters (
  day  TEXT PRIMARY KEY,
  next INTEGER NOT NULL
);

CREATE TABLE announcements (
  id          INTEGER PRIMARY KEY,
  at          INTEGER NOT NULL UNIQUE,
  new_count   INTEGER NOT NULL,
  rev_count   INTEGER NOT NULL
);

CREATE VIRTUAL TABLE paper_fts USING fts5(
  title, authors, abstract, body, keywords,
  tokenize = 'unicode61 remove_diacritics 2'
);
