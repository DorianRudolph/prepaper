//! Storage of announcements: versions, metadata, figures, search index, events.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use rusqlite::types::ToSql;
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::doc::render::FigureRef;
use crate::doc::{self, Author, PaperMeta, RelatedPublication, VersionContent};
use crate::db::{self, now};
use crate::error::AppError;

#[derive(Debug, Clone)]
pub struct Paper {
    pub id: i64,
    pub public_id: Option<String>,
    pub submitter_id: Option<i64>,
    pub state: String,
    #[allow(dead_code)]
    pub created_at: i64,
    pub announced_at: Option<i64>,
    pub meta: PaperMeta,
    #[allow(dead_code)]
    pub meta_updated_at: i64,
    pub retracted_at: Option<i64>,
    pub retraction_reason: Option<String>,
    /// Retracted by the administrators rather than by the authors.
    pub retracted_by_admin: bool,
    pub interest_count: i64,
}

const PAPER_COLS: &str = "id, public_id, submitter_id, state, created_at, announced_at, meta, meta_updated_at, retracted_at, retraction_reason, interest_count, retracted_by_admin";

fn paper_from_row(r: &Row) -> rusqlite::Result<Paper> {
    let meta: String = r.get(6)?;
    Ok(Paper {
        id: r.get(0)?,
        public_id: r.get(1)?,
        submitter_id: r.get(2)?,
        state: r.get(3)?,
        created_at: r.get(4)?,
        announced_at: r.get(5)?,
        meta: serde_json::from_str(&meta).unwrap_or_default(),
        meta_updated_at: r.get(7)?,
        retracted_at: r.get(8)?,
        retraction_reason: r.get(9)?,
        interest_count: r.get(10)?,
        retracted_by_admin: r.get(11)?,
    })
}

pub fn load(conn: &Connection, id: i64) -> rusqlite::Result<Option<Paper>> {
    conn.query_row(&format!("SELECT {PAPER_COLS} FROM papers WHERE id = ?1"), [id], paper_from_row).optional()
}

pub fn load_public(conn: &Connection, public_id: &str) -> rusqlite::Result<Option<Paper>> {
    conn.query_row(&format!("SELECT {PAPER_COLS} FROM papers WHERE public_id = ?1"), [public_id], paper_from_row)
        .optional()
}

#[derive(Debug, Clone)]
pub struct Version {
    pub id: i64,
    pub version: i64,
    pub submitter_id: Option<i64>,
    pub submitter_name: Option<String>,
    pub submitter_researcher_id: Option<i64>,
    pub content: VersionContent,
    pub source: String,
    pub digest: String,
    pub submitted_at: i64,
    pub announced_at: Option<i64>,
    /// The administrators' decision on a pending version: "approved" or
    /// "held" (see `announce::Status`).
    pub review: Option<String>,
    pub pending_meta: Option<PendingMeta>,
    pub review_revision: i64,
}

/// Keep the submitted values and their baseline so publication preserves
/// unrelated metadata edits made after the revision was submitted.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingMeta {
    base: PaperMeta,
    proposed: PaperMeta,
}

impl PendingMeta {
    pub fn apply(&self, latest: &PaperMeta) -> PaperMeta {
        let object = |meta: &PaperMeta| {
            serde_json::to_value(meta).unwrap().as_object().unwrap().clone()
        };
        let base = object(&self.base);
        let proposed = object(&self.proposed);
        let mut merged = object(latest);
        merged.retain(|key, _| !base.contains_key(key) || proposed.contains_key(key));
        for (key, value) in proposed {
            if base.get(&key) != Some(&value) {
                merged.insert(key, value);
            }
        }
        serde_json::from_value(serde_json::Value::Object(merged)).unwrap()
    }
}

fn version_from_row(r: &Row) -> rusqlite::Result<Version> {
    let authors: String = r.get(4)?;
    let evidence: String = r.get(7)?;
    let ai: String = r.get(8)?;
    let macros: String = r.get(9)?;
    Ok(Version {
        id: r.get(0)?,
        version: r.get(1)?,
        submitter_id: r.get(2)?,
        content: VersionContent {
            title: r.get(3)?,
            authors: serde_json::from_str(&authors).unwrap_or_default(),
            abstract_: r.get(5)?,
            body: r.get(6)?,
            evidence: serde_json::from_str(&evidence).unwrap_or_default(),
            ai_disclosure: serde_json::from_str(&ai).unwrap_or_default(),
            macros: serde_json::from_str(&macros).unwrap_or_default(),
            bib: r.get(10)?,
        },
        source: r.get(11)?,
        digest: r.get(12)?,
        submitted_at: r.get(13)?,
        announced_at: r.get(14)?,
        submitter_name: r.get(15)?,
        review: r.get(16)?,
        pending_meta: r.get::<_, Option<String>>(17)?.map(|s| {
            serde_json::from_str(&s).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(17, rusqlite::types::Type::Text, Box::new(e))
            })
        }).transpose()?,
        review_revision: r.get(18)?,
        submitter_researcher_id: r.get(19)?,
    })
}

pub fn versions(conn: &Connection, paper_id: i64) -> rusqlite::Result<Vec<Version>> {
    let mut st = conn.prepare(
        "SELECT v.id, v.version, v.submitter_id, v.title, v.authors, v.abstract, v.body, v.evidence, v.ai_disclosure,
                v.macros, v.bib, v.source, v.digest, v.submitted_at, v.announced_at, v.submitter_name, v.review, v.pending_meta, v.review_revision,
                v.submitter_researcher_id
         FROM paper_versions v
         WHERE v.paper_id = ?1 ORDER BY v.version",
    )?;
    st.query_map([paper_id], version_from_row)?.collect()
}

pub fn figures(conn: &Connection, version_id: i64) -> rusqlite::Result<HashMap<String, FigureRef>> {
    let mut st = conn.prepare(
        "SELECT f.name, b.hash, b.mime, b.width, b.height FROM version_figures f JOIN blobs b ON b.hash = f.blob_hash
         WHERE f.version_id = ?1",
    )?;
    let rows = st.query_map([version_id], |r| {
        let mime: String = r.get(2)?;
        let hash: String = r.get(1)?;
        Ok((
            r.get::<_, String>(0)?,
            FigureRef { url: media_url(&hash, &mime), width: r.get(3)?, height: r.get(4)? },
        ))
    })?;
    rows.collect()
}

pub fn media_url(hash: &str, mime: &str) -> String {
    format!("/media/{hash}.{}", crate::media::ext_for_mime(mime))
}

pub fn add_event(conn: &Connection, paper_id: i64, kind: &str, detail: &str, at: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO paper_events (paper_id, kind, detail, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![paper_id, kind, detail, at],
    )?;
    Ok(())
}

/// Store unversioned metadata and its query indexes.
pub fn save_meta(conn: &Connection, paper_id: i64, meta: &PaperMeta) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE papers SET meta = ?2, meta_updated_at = ?3 WHERE id = ?1",
        params![paper_id, serde_json::to_string(meta).unwrap(), now()],
    )?;
    conn.execute("DELETE FROM paper_categories WHERE paper_id = ?1", [paper_id])?;
    conn.execute(
        "INSERT OR IGNORE INTO paper_categories (paper_id, category, is_primary) VALUES (?1, ?2, 1)",
        params![paper_id, meta.primary_category],
    )?;
    for c in &meta.secondary_categories {
        conn.execute(
            "INSERT OR IGNORE INTO paper_categories (paper_id, category, is_primary) VALUES (?1, ?2, 0)",
            params![paper_id, c],
        )?;
    }
    conn.execute("DELETE FROM paper_keywords WHERE paper_id = ?1", [paper_id])?;
    for k in &meta.keywords {
        conn.execute(
            "INSERT OR IGNORE INTO paper_keywords (paper_id, keyword, label) VALUES (?1, ?2, ?3)",
            params![paper_id, normalize_keyword(k), k.split_whitespace().collect::<Vec<_>>().join(" ")],
        )?;
    }
    conn.execute("DELETE FROM paper_msc WHERE paper_id = ?1", [paper_id])?;
    for c in &meta.msc {
        conn.execute("INSERT OR IGNORE INTO paper_msc (paper_id, code) VALUES (?1, ?2)", params![paper_id, c])?;
    }
    Ok(())
}

pub fn normalize_keyword(k: &str) -> String {
    k.trim().to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Fill in `added` dates of new additional evidence and describe what changed.
pub fn meta_changes(old: &PaperMeta, new: &mut PaperMeta) -> Vec<(&'static str, String)> {
    let today = crate::util::ts(now()).format("%Y-%m-%d").to_string();
    // Evidence without a date is new, unless it is a stored item (the same
    // title and URL) that lost its date; edited items keep theirs.
    let (mut added_evidence, mut kept_evidence) = (Vec::new(), Vec::new());
    for e in &mut new.additional_evidence {
        if e.added.is_none() {
            match old.additional_evidence.iter().find(|o| o.title == e.title && o.url == e.url) {
                Some(o) => e.added = o.added.clone().or_else(|| Some(today.clone())),
                None => {
                    e.added = Some(today.clone());
                    added_evidence.push(e.title.clone());
                    continue;
                }
            }
        }
        kept_evidence.push(e.clone());
    }
    // A publication is new unless it shares its citation, URL or identifier
    // with a stored one (it was then edited).
    let same = |o: &RelatedPublication, r: &RelatedPublication| {
        (!r.citation.is_empty() && o.citation == r.citation) || (r.url.is_some() && o.url == r.url) || (r.identifier.is_some() && o.identifier == r.identifier)
    };
    let (mut added_related, mut kept_related) = (Vec::new(), Vec::new());
    for r in &new.related_publications {
        if old.related_publications.iter().any(|o| same(o, r)) {
            kept_related.push(r.clone());
        } else {
            added_related.push(if r.citation.is_empty() { r.url.clone().or(r.identifier.clone()).unwrap_or_default() } else { r.citation.clone() });
        }
    }
    let mut ev = Vec::new();
    if old.manuscript_status != new.manuscript_status {
        ev.push(("manuscript", doc::label(doc::MANUSCRIPT_STATUSES, &new.manuscript_status).to_string()));
    }
    if old.collaboration_status != new.collaboration_status || old.collaboration_text != new.collaboration_text {
        ev.push(("collaboration", doc::label(doc::COLLAB_STATUSES, &new.collaboration_status).to_string()));
    }
    ev.extend(added_evidence.into_iter().map(|t| ("evidence_added", t)));
    ev.extend(added_related.into_iter().map(|t| ("publication_added", t)));
    let mut what = Vec::new();
    if old.keywords != new.keywords {
        what.push("keywords");
    }
    if old.msc != new.msc {
        what.push("MSC2020 codes");
    }
    if old.secondary_categories != new.secondary_categories || old.primary_category != new.primary_category {
        what.push("categories");
    }
    // Edited or removed items.
    if kept_evidence != old.additional_evidence {
        what.push("evidence");
    }
    if kept_related != old.related_publications {
        what.push("related publications");
    }
    if !what.is_empty() {
        let detail = match what.as_slice() {
            [one] => one.to_string(),
            [init @ .., last] => format!("{} and {last}", init.join(", ")),
            [] => unreachable!(),
        };
        ev.push(("metadata", detail));
    }
    ev
}

pub fn update_fts(conn: &Connection, paper_id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM paper_fts WHERE rowid = ?1", [paper_id])?;
    let Some(p) = load(conn, paper_id)? else { return Ok(()) };
    let vs = versions(conn, paper_id)?;
    let Some(v) = vs.iter().rev().find(|v| v.announced_at.is_some()) else { return Ok(()) };
    let authors: Vec<&str> = v.content.authors.iter().map(|a| a.name.as_str()).collect();
    conn.execute(
        "INSERT INTO paper_fts (rowid, title, authors, abstract, body, keywords) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            paper_id,
            v.content.title,
            authors.join(", "),
            v.content.abstract_,
            v.content.body,
            p.meta.keywords.iter().chain(&p.meta.msc).cloned().collect::<Vec<_>>().join(", ")
        ],
    )?;
    Ok(())
}

/// Versions listing a user's linked byline, scoped by the caller to a paper
/// and the versions relevant to that operation.
pub const AUTHOR_MATCH: &str = "va.researcher_id = (SELECT id FROM researchers WHERE user_id = ?1)";

/// Whether the account owns a byline on the latest announced version or a pending one.
pub fn is_author(conn: &Connection, paper_id: i64, user_id: i64) -> rusqlite::Result<bool> {
    conn.query_row(
        &format!("SELECT EXISTS (
           SELECT 1 FROM version_authors va JOIN paper_versions v ON v.id = va.version_id
           WHERE v.paper_id = ?2 AND ({AUTHOR_MATCH})
             AND v.version >= (SELECT COALESCE(MAX(version), 0) FROM paper_versions WHERE paper_id = ?2 AND announced_at IS NOT NULL))"),
        params![user_id, paper_id],
        |r| r.get(0),
    )
}

pub fn require_author(conn: &Connection, paper_id: i64, user_id: i64) -> Result<(), AppError> {
    if !is_author(conn, paper_id, user_id)? {
        return Err(AppError::forbidden("Only authors linked to this announcement can do this."));
    }
    Ok(())
}

/// A claim is scoped to one paper. After publication the author list is
/// fixed across revisions except for explicit removals and corrections.
pub fn add_member(conn: &Connection, paper_id: i64, user_id: i64, byline: &str) -> rusqlite::Result<usize> {
    if member_byline(conn, paper_id, user_id)?.is_some() {
        return Ok(0);
    }
    conn.execute(
        "UPDATE version_authors SET researcher_id = (SELECT id FROM researchers WHERE user_id = ?2)
         WHERE version_id IN (SELECT id FROM paper_versions WHERE paper_id = ?1)
           AND name = ?3 AND researcher_id IS NULL
           AND (SELECT COUNT(*) FROM version_authors other
                WHERE other.version_id = version_authors.version_id AND other.name = ?3) = 1",
        params![paper_id, user_id, byline],
    )
}

pub fn member_byline(conn: &Connection, paper_id: i64, user_id: i64) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        &format!("SELECT va.name FROM version_authors va JOIN paper_versions v ON v.id = va.version_id
                  WHERE v.paper_id = ?2 AND {AUTHOR_MATCH} ORDER BY v.version DESC LIMIT 1"),
        params![user_id, paper_id], |r| r.get(0),
    ).optional()
}

fn author_ids(conn: &Connection, version: i64) -> rusqlite::Result<Vec<Option<i64>>> {
    conn.prepare("SELECT researcher_id FROM version_authors WHERE version_id = ?1 ORDER BY position")?
        .query_map([version], |r| r.get(0))?.collect()
}

fn save_authors(conn: &Connection, version_id: i64, authors: &[Author], ids: &[Option<i64>]) -> rusqlite::Result<()> {
    assert_eq!(authors.len(), ids.len());
    conn.execute("DELETE FROM version_authors WHERE version_id = ?1", [version_id])?;
    for (i, a) in authors.iter().enumerate() {
        conn.execute(
            "INSERT INTO version_authors (version_id, position, name, researcher_id) VALUES (?1, ?2, ?3, ?4)",
            params![version_id, i as i64, a.name, ids[i]],
        )?;
    }
    Ok(())
}

fn save_figures(conn: &Connection, version_id: i64, figures: &[(String, String)]) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM version_figures WHERE version_id = ?1", [version_id])?;
    for (name, hash) in figures {
        conn.execute(
            "INSERT INTO version_figures (version_id, name, blob_hash) VALUES (?1, ?2, ?3)",
            params![version_id, name, hash],
        )?;
    }
    Ok(())
}

pub fn digest(source: &str, bib: &str, figures: &[(String, String)]) -> String {
    let mut s = String::new();
    s.push_str(source);
    s.push('\0');
    s.push_str(bib);
    let mut figs = figures.to_vec();
    figs.sort();
    for (n, h) in figs {
        s.push('\0');
        s.push_str(&n);
        s.push(' ');
        s.push_str(&h);
    }
    crate::util::sha256_hex(s.as_bytes())
}

pub struct NewVersion<'a> {
    pub content: &'a VersionContent,
    pub source: &'a str,
    pub figures: &'a [(String, String)],
}

fn same_content(a: &VersionContent, b: &VersionContent) -> bool {
    a.title == b.title
        && a.authors == b.authors
        && a.abstract_ == b.abstract_
        && a.body == b.body
        && a.evidence == b.evidence
        && a.ai_disclosure == b.ai_disclosure
        && a.macros == b.macros
        && a.bib == b.bib
}

pub enum SubmitOutcome {
    /// A new paper, pending its first announcement.
    Created { paper_id: i64 },
    /// A new or updated pending version of an existing paper.
    Versioned { paper_id: i64 },
    /// Only unversioned metadata changed.
    MetaOnly { paper_id: i64 },
}

/// Store a submission. `paper_id` is set for revisions.
pub fn submit(
    conn: &Connection,
    submitter_id: i64,
    paper_id: Option<i64>,
    nv: &NewVersion,
    mut meta: PaperMeta,
) -> Result<SubmitOutcome, AppError> {
    let t = now();
    let c = nv.content;
    let (researcher, profile): (i64, String) = conn.query_row(
        "SELECT r.id, u.name FROM users u JOIN researchers r ON r.user_id = u.id WHERE u.id = ?1",
        [submitter_id], |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let submitter = match paper_id {
        None => profile,
        Some(pid) => member_byline(conn, pid, submitter_id)?.ok_or(AppError::NotFound)?,
    };
    let initial_ids = || -> Result<Vec<Option<i64>>, AppError> {
        if c.authors.iter().filter(|a| a.name == submitter).count() != 1 {
            return Err(AppError::bad("List your own byline exactly once."));
        }
        Ok(c.authors.iter().map(|a| (a.name == submitter).then_some(researcher)).collect())
    };
    let figure_digest = digest(nv.source, &c.bib, nv.figures);
    let insert = |pid: i64, version: i64| -> rusqlite::Result<i64> {
        conn.execute(
            "INSERT INTO paper_versions (paper_id, version, submitter_id, title, authors, abstract, body, evidence,
               ai_disclosure, macros, bib, source, digest, submitted_at, submitter_researcher_id, submitter_name)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                pid,
                version,
                submitter_id,
                c.title,
                serde_json::to_string(&c.authors).unwrap(),
                c.abstract_,
                c.body,
                serde_json::to_string(&c.evidence).unwrap(),
                serde_json::to_string(&c.ai_disclosure).unwrap(),
                serde_json::to_string(&c.macros).unwrap(),
                c.bib,
                nv.source,
                figure_digest,
                t, researcher, submitter
            ],
        )?;
        let vid = conn.last_insert_rowid();
        save_figures(conn, vid, nv.figures)?;
        Ok(vid)
    };

    let Some(pid) = paper_id else {
        let ids = initial_ids()?;
        meta_changes(&PaperMeta::default(), &mut meta);
        conn.execute(
            "INSERT INTO papers (submitter_id, state, created_at, meta, meta_updated_at) VALUES (?1, 'pending', ?2, '{}', ?2)",
            params![submitter_id, t],
        )?;
        let pid = conn.last_insert_rowid();
        save_meta(conn, pid, &meta)?;
        let vid = insert(pid, 1)?;
        save_authors(conn, vid, &c.authors, &ids)?;
        db::activity(conn, submitter_id, "submitted", &format!("paper {pid} v1"))?;
        return Ok(SubmitOutcome::Created { paper_id: pid });
    };

    let paper = load(conn, pid)?.ok_or(AppError::NotFound)?;
    if paper.state == "retracted" {
        return Err(AppError::bad("This announcement has been retracted and can no longer be revised."));
    }
    let vs = versions(conn, pid)?;
    let latest = vs.last().ok_or(AppError::NotFound)?;
    let ids = if latest.version == 1 && latest.announced_at.is_none() {
        initial_ids()?
    } else {
        // Copy the existing slots. Never let a revision attach an identity
        // by typing a name, or replace another researcher's byline.
        let mut ids = author_ids(conn, latest.id)?;
        let pos = ids.iter().position(|id| *id == Some(researcher)).ok_or(AppError::NotFound)?;
        if latest.content.authors != c.authors {
            let mut remaining = latest.content.authors.clone();
            remaining.remove(pos);
            if remaining.is_empty() || remaining != c.authors {
                return Err(AppError::bad("Keep the published bylines in order. Use Account for a name correction."));
            }
            ids.remove(pos);
        }
        ids
    };
    let figs_now = figure_pairs(conn, latest.id)?;
    let mut new_figs = nv.figures.to_vec();
    new_figs.sort();

    let events = meta_changes(&paper.meta, &mut meta);
    let hold_meta = paper.public_id.is_some();
    let previous_meta = latest.pending_meta.as_ref().map(|pending| pending.apply(&paper.meta));
    let pending_changes = hold_meta && previous_meta.as_ref().unwrap_or(&paper.meta) != &meta;
    let pending_meta = if hold_meta && paper.meta != meta {
        Some(serde_json::to_string(&PendingMeta { base: paper.meta.clone(), proposed: meta.clone() })?)
    } else {
        None
    };
    if !hold_meta {
        save_meta(conn, pid, &meta)?;
        if paper.public_id.is_some() {
            for (kind, detail) in &events {
                add_event(conn, pid, kind, detail, t)?;
            }
            update_fts(conn, pid)?;
        }
    }

    if same_content(&latest.content, c) && figs_now == new_figs && !pending_changes {
        db::activity(conn, submitter_id, "updated_metadata", &format!("paper {pid}"))?;
        return Ok(SubmitOutcome::MetaOnly { paper_id: pid });
    }
    let version = if latest.announced_at.is_none() {
        // Replace the pending version; its priority time becomes now. An
        // approval was for the old text, but a hold stays.
        conn.execute(
            "UPDATE paper_versions SET submitter_id = ?2, title = ?3, authors = ?4, abstract = ?5, body = ?6, evidence = ?7,
               ai_disclosure = ?8, macros = ?9, bib = ?10, source = ?11, digest = ?12, submitted_at = ?13,
               submitter_researcher_id = ?14, submitter_name = ?15,
               review = CASE WHEN review = 'held' THEN 'held' END, review_revision = review_revision + 1
             WHERE id = ?1",
            params![
                latest.id,
                submitter_id,
                c.title,
                serde_json::to_string(&c.authors).unwrap(),
                c.abstract_,
                c.body,
                serde_json::to_string(&c.evidence).unwrap(),
                serde_json::to_string(&c.ai_disclosure).unwrap(),
                serde_json::to_string(&c.macros).unwrap(),
                c.bib,
                nv.source,
                figure_digest,
                t, researcher, submitter
            ],
        )?;
        save_authors(conn, latest.id, &c.authors, &ids)?;
        save_figures(conn, latest.id, nv.figures)?;
        latest.version
    } else {
        let vid = insert(pid, latest.version + 1)?;
        save_authors(conn, vid, &c.authors, &ids)?;
        latest.version + 1
    };
    if hold_meta {
        conn.execute(
            "UPDATE paper_versions SET pending_meta = ?3 WHERE paper_id = ?1 AND version = ?2",
            params![pid, version, pending_meta],
        )?;
    }
    db::activity(conn, submitter_id, "submitted", &format!("paper {pid} v{version}"))?;
    Ok(SubmitOutcome::Versioned { paper_id: pid })
}

/// A version's figures as (name, blob hash) pairs, sorted by name.
pub fn figure_pairs(conn: &Connection, version_id: i64) -> rusqlite::Result<Vec<(String, String)>> {
    let mut st = conn.prepare("SELECT name, blob_hash FROM version_figures WHERE version_id = ?1 ORDER BY name")?;
    st.query_map([version_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
}

/// Remove a uniquely named byline from a source file.
pub fn source_without_byline(source: &str, name: &str) -> Option<String> {
    rewrite_byline(source, name, None)
}

fn rewrite_byline(source: &str, name: &str, replacement: Option<&str>) -> Option<String> {
    let parsed = doc::parse_source(source);
    let mut front = parsed.front?;
    if front.authors.iter().filter(|a| a.name == name).count() != 1 {
        return None;
    }
    if let Some(new) = replacement {
        front.authors.iter_mut().find(|a| a.name == name)?.name = new.to_owned();
    } else {
        front.authors.retain(|a| a.name != name);
    }
    Some(doc::yaml::emit_source(&front, &parsed.body))
}

pub fn remove_author_everywhere(conn: &Connection, paper_id: i64, user_id: i64) -> Result<(), AppError> {
    change_byline(conn, paper_id, user_id, None)
}

/// Apply a correction or exceptional erasure in the caller's write transaction.
/// Preserve other researchers' positions and never record previous names in events.
pub fn change_byline(conn: &Connection, paper_id: i64, user_id: i64, replacement: Option<&str>) -> Result<(), AppError> {
    let byline = member_byline(conn, paper_id, user_id)?.ok_or(AppError::NotFound)?;
    let researcher: i64 = conn.query_row("SELECT id FROM researchers WHERE user_id = ?1", [user_id], |r| r.get(0))?;
    let versions = versions(conn, paper_id)?;
    if let Some(name) = replacement
        && versions.iter().any(|v| v.content.authors.iter().any(|a| a.name == name))
    {
        return Err(AppError::bad("That name is already on this announcement. Choose a distinct byline."));
    }
    for v in versions {
        let mut ids = author_ids(conn, v.id)?;
        let Some(pos) = ids.iter().position(|id| *id == Some(researcher)) else { continue };
        let mut authors = v.content.authors;
        if let Some(new) = replacement {
            authors[pos].name = new.to_owned();
        } else {
            authors.remove(pos);
            ids.remove(pos);
        }
        if authors.is_empty() {
            return Err(AppError::bad(format!(
                "You are the only author of version {}, so your name cannot be removed from it. You can delete the announcement instead.",
                v.version
            )));
        }
        let source = rewrite_byline(&v.source, &byline, replacement)
            .ok_or_else(|| AppError::bad(format!("The source of version {} could not be read. Please contact the administrators.", v.version)))?;
        let dg = digest(&source, &v.content.bib, &figure_pairs(conn, v.id)?);
        conn.execute(
            "UPDATE paper_versions SET authors = ?2, source = ?3, digest = ?4,
               review = CASE WHEN review = 'held' THEN 'held' END, review_revision = review_revision + 1
             WHERE id = ?1",
            params![v.id, serde_json::to_string(&authors)?, source, dg],
        )?;
        save_authors(conn, v.id, &authors, &ids)?;
    }
    // A version submitted to leave the author list still has an uploader.
    conn.execute(
        "UPDATE paper_versions SET submitter_name = ?3,
            submitter_id = CASE WHEN ?3 IS NOT NULL THEN submitter_id END,
            submitter_researcher_id = CASE WHEN ?3 IS NOT NULL THEN submitter_researcher_id END
         WHERE paper_id = ?1 AND submitter_researcher_id = ?2",
        params![paper_id, researcher, replacement],
    )?;
    if replacement.is_none() {
        conn.execute("UPDATE papers SET submitter_id = NULL WHERE id = ?1 AND submitter_id = ?2", params![paper_id, user_id])?;
        conn.execute("DELETE FROM drafts WHERE paper_id = ?1 AND user_id = ?2", params![paper_id, user_id])?;
        db::gc_blobs(conn)?;
    }
    let drafts: Vec<(i64, String)> = {
        let mut st = conn.prepare("SELECT id, source FROM drafts WHERE paper_id = ?1")?;
        st.query_map([paper_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    for (id, source) in drafts {
        if let Some(new) = rewrite_byline(&source, &byline, replacement) {
            conn.execute("UPDATE drafts SET source = ?2 WHERE id = ?1", params![id, new])?;
        }
    }
    let event = if replacement.is_some() { "name_corrected" } else { "author_removed" };
    add_event(conn, paper_id, event, "", now())?;
    update_fts(conn, paper_id)?;
    Ok(())
}

/// A draft of `user_id`'s holding a version's text and figures, to revise it.
pub fn draft_from_version(conn: &Connection, user_id: i64, paper: &Paper, v: &Version) -> rusqlite::Result<i64> {
    let meta = v.pending_meta.as_ref().map(|changes| changes.apply(&paper.meta));
    let front = doc::assemble(&v.content, meta.as_ref().unwrap_or(&paper.meta));
    let source = doc::yaml::emit_source(&front, &v.content.body);
    conn.execute(
        "INSERT INTO drafts (user_id, paper_id, source, bib, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        params![user_id, paper.id, source, v.content.bib, now()],
    )?;
    let did = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO draft_figures (draft_id, name, blob_hash) SELECT ?1, name, blob_hash FROM version_figures WHERE version_id = ?2",
        params![did, v.id],
    )?;
    Ok(did)
}

/// The administrators return a pending version to its authors instead of
/// announcing it: it is withdrawn, its submitter gets it back as a draft
/// (unless they have one of the paper already), and the authors' drafts of
/// it show the reason. Drafts of a paper that was never announced become
/// drafts of a new announcement. False if nothing is pending.
pub fn return_to_authors(conn: &Connection, paper_id: i64, reason: &str) -> rusqlite::Result<bool> {
    let Some(paper) = load(conn, paper_id)? else { return Ok(false) };
    let vs = versions(conn, paper_id)?;
    let Some(last) = vs.last().filter(|v| v.announced_at.is_none()) else { return Ok(false) };
    if let Some(uid) = last.submitter_id {
        let has_draft = conn
            .query_row("SELECT 1 FROM drafts WHERE user_id = ?1 AND paper_id = ?2", params![uid, paper_id], |_| Ok(()))
            .optional()?
            .is_some();
        if !has_draft {
            draft_from_version(conn, uid, &paper, last)?;
        }
    }
    conn.execute(
        "UPDATE drafts SET returned_at = ?2, returned_reason = ?3, paper_id = CASE WHEN ?4 THEN paper_id END WHERE paper_id = ?1",
        params![paper_id, now(), reason, paper.public_id.is_some()],
    )?;
    cancel_pending(conn, paper_id)
}

/// Withdraw the pending version. A paper that was never announced disappears.
pub fn cancel_pending(conn: &Connection, paper_id: i64) -> rusqlite::Result<bool> {
    let vs = versions(conn, paper_id)?;
    let Some(last) = vs.last() else { return Ok(false) };
    if last.announced_at.is_some() {
        return Ok(false);
    }
    if vs.len() == 1 {
        conn.execute("DELETE FROM papers WHERE id = ?1", [paper_id])?;
    } else {
        conn.execute("DELETE FROM paper_versions WHERE id = ?1", [last.id])?;
    }
    db::gc_blobs(conn)?;
    Ok(true)
}

/// Retract an announced paper, by its authors or by the administrators. A
/// pending new version is withdrawn, since a retracted paper is not revised.
/// False if it was already retracted.
pub fn retract(conn: &Connection, paper_id: i64, reason: &str, by_admin: bool) -> rusqlite::Result<bool> {
    let t = now();
    let n = conn.execute(
        "UPDATE papers SET state = 'retracted', retracted_at = ?2, retraction_reason = ?3, retracted_by_admin = ?4
         WHERE id = ?1 AND state = 'announced'",
        params![paper_id, t, reason, by_admin],
    )?;
    if n == 0 {
        return Ok(false);
    }
    cancel_pending(conn, paper_id)?;
    add_event(conn, paper_id, "retracted", if by_admin { "by the administrators" } else { "" }, t)?;
    Ok(true)
}

/// Delete an announcement completely, by its authors or by the
/// administrators, keeping only a tombstone of its identifier.
pub fn delete(conn: &Connection, paper_id: i64, by_admin: bool) -> rusqlite::Result<()> {
    if let Some(p) = load(conn, paper_id)? {
        if let Some(pid) = &p.public_id {
            conn.execute(
                "INSERT OR IGNORE INTO tombstones (public_id, deleted_at, by_admin) VALUES (?1, ?2, ?3)",
                params![pid, now(), by_admin],
            )?;
        }
    }
    conn.execute("DELETE FROM paper_fts WHERE rowid = ?1", [paper_id])?;
    // Delete interests explicitly so the counter trigger stays consistent.
    conn.execute("DELETE FROM interests WHERE paper_id = ?1", [paper_id])?;
    conn.execute("DELETE FROM papers WHERE id = ?1", [paper_id])?;
    db::gc_blobs(conn)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Listings

// Both public views use the same permission and display settings for a linked byline.
pub const PUBLIC_ORCID: &str = "(SELECT l.orcid FROM researchers r
    JOIN local_accounts a ON a.user_id = r.user_id AND a.can_link_orcid = 1
    JOIN orcid_links l ON l.user_id = r.user_id AND l.show_byline = 1
    WHERE r.id = va.researcher_id)";

pub struct PublicAuthor {
    pub name: String,
    pub orcid: Option<String>,
}

/// Use the most recently published name. A private profile edit must not change it.
pub fn public_author(conn: &Connection, id: i64) -> rusqlite::Result<Option<PublicAuthor>> {
    conn.query_row(
        &format!("SELECT va.name, {PUBLIC_ORCID} FROM version_authors va
            JOIN paper_versions v ON v.id = va.version_id JOIN papers p ON p.id = v.paper_id
            WHERE va.researcher_id = ?1 AND v.announced_at IS NOT NULL AND p.public_id IS NOT NULL
            ORDER BY v.announced_at DESC, p.public_id DESC, v.version DESC LIMIT 1"),
        [id], |r| Ok(PublicAuthor { name: r.get(0)?, orcid: r.get(1)? }),
    ).optional()
}

/// Before the first public credit, only the owner may preview their account name.
pub fn author_preview(conn: &Connection, id: i64, owner: i64) -> rusqlite::Result<Option<PublicAuthor>> {
    conn.query_row(
        &format!("SELECT va.name, {PUBLIC_ORCID} FROM (
            SELECT r.id AS researcher_id, u.name FROM researchers r JOIN users u ON u.id = r.user_id
            WHERE r.id = ?1 AND r.user_id = ?2
        ) va"),
        params![id, owner], |r| Ok(PublicAuthor { name: r.get(0)?, orcid: r.get(1)? }),
    ).optional()
}

#[derive(Debug, Clone, Deserialize)]
pub struct Byline {
    pub name: String,
    pub researcher_id: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub paper_id: i64,
    pub public_id: String,
    pub state: String,
    pub first_announced_at: i64,
    pub version_announced_at: i64,
    pub version: i64,
    pub interest_count: i64,
    pub meta: PaperMeta,
    pub title: String,
    pub authors: Vec<Byline>,
    pub historical: bool,
    pub abstract_: String,
    pub macros: indexmap::IndexMap<String, String>,
}

#[derive(Default)]
pub struct Filter {
    pub categories: Option<Vec<String>>,
    pub primary_only: bool,
    pub keyword: Option<String>,
    /// An MSC2020 code prefix, as from `msc::prefix`: `05`, `05C` or `05C15`.
    pub msc: Option<String>,
    pub since: Option<i64>,
    pub version_announced_at: Option<i64>,
    pub collaboration: Option<String>,
    pub fts: Option<String>,
    pub paper_ids: Option<Vec<i64>>,
    pub researcher_id: Option<i64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Newest,
    Interest,
    Relevance,
}

pub fn list(conn: &Connection, f: &Filter, order: Order, limit: i64, offset: i64) -> rusqlite::Result<(Vec<Item>, i64)> {
    let mut wh: Vec<String> = vec!["p.public_id IS NOT NULL".into()];
    let mut ps: Vec<Box<dyn ToSql>> = Vec::new();
    let push = |ps: &mut Vec<Box<dyn ToSql>>, v: Box<dyn ToSql>| -> String {
        ps.push(v);
        format!("?{}", ps.len())
    };
    if let Some(cats) = &f.categories {
        let marks: Vec<String> = cats.iter().map(|c| push(&mut ps, Box::new(c.clone()))).collect();
        let prim = if f.primary_only { " AND is_primary = 1" } else { "" };
        wh.push(format!("p.id IN (SELECT paper_id FROM paper_categories WHERE category IN ({}){prim})", marks.join(",")));
    }
    if let Some(k) = &f.keyword {
        let m = push(&mut ps, Box::new(normalize_keyword(k)));
        wh.push(format!("p.id IN (SELECT paper_id FROM paper_keywords WHERE keyword = {m})"));
    }
    if let Some(prefix) = &f.msc {
        // Codes are [0-9A-Z-], so the prefix has no LIKE wildcards.
        let m = push(&mut ps, Box::new(format!("{prefix}%")));
        wh.push(format!("p.id IN (SELECT paper_id FROM paper_msc WHERE code LIKE {m})"));
    }
    if let Some(s) = f.since {
        let m = push(&mut ps, Box::new(s));
        wh.push(format!("p.announced_at >= {m}"));
    }
    if let Some(a) = f.version_announced_at {
        let m = push(&mut ps, Box::new(a));
        wh.push(format!("v.announced_at = {m}"));
    }
    if let Some(c) = &f.collaboration {
        let m = push(&mut ps, Box::new(c.clone()));
        wh.push(format!("json_extract(p.meta, '$.collaboration_status') = {m}"));
    }
    if let Some(ids) = &f.paper_ids {
        if ids.is_empty() {
            wh.push("0".into());
        } else {
            let list: Vec<String> = ids.iter().map(|i| i.to_string()).collect();
            wh.push(format!("p.id IN ({})", list.join(",")));
        }
    }
    // An author may have left the byline in a later revision. List each paper
    // once, at the latest announced version that still credits this researcher.
    let (mut from, historical) = if let Some(id) = f.researcher_id {
        let m = push(&mut ps, Box::new(id));
        (format!("(SELECT pv.paper_id, MAX(pv.version) AS version FROM version_authors va
            JOIN paper_versions pv ON pv.id = va.version_id
            WHERE va.researcher_id = {m} AND pv.announced_at IS NOT NULL GROUP BY pv.paper_id) credit
            JOIN papers p ON p.id = credit.paper_id
            JOIN paper_versions v ON v.paper_id = p.id AND v.version = credit.version"),
         "EXISTS (SELECT 1 FROM paper_versions newer WHERE newer.paper_id = p.id
                  AND newer.version > v.version AND newer.announced_at IS NOT NULL)")
    } else {
        (String::from("papers p JOIN paper_versions v ON v.paper_id = p.id AND v.version =
           (SELECT MAX(version) FROM paper_versions WHERE paper_id = p.id AND announced_at IS NOT NULL)"), "0")
    };
    if let Some(q) = &f.fts {
        let m = push(&mut ps, Box::new(q.clone()));
        from.push_str(&format!(" JOIN (SELECT rowid AS fid, bm25(paper_fts, 10.0, 5.0, 3.0, 1.0, 4.0) AS rank FROM paper_fts WHERE paper_fts MATCH {m}) s ON s.fid = p.id"));
    }
    let order_sql = match (order, f.fts.is_some()) {
        (Order::Relevance, true) => "s.rank, p.announced_at DESC",
        (Order::Interest, _) => "p.interest_count DESC, v.announced_at DESC, p.id DESC",
        _ => "v.announced_at DESC, p.public_id DESC",
    };
    let where_sql = wh.join(" AND ");
    let count: i64 = conn.query_row(
        &format!("SELECT COUNT(*) FROM {from} WHERE {where_sql}"),
        rusqlite::params_from_iter(ps.iter().map(|b| b.as_ref())),
        |r| r.get(0),
    )?;
    let lm = push(&mut ps, Box::new(limit));
    let om = push(&mut ps, Box::new(offset));
    let sql = format!(
        "SELECT p.id, p.public_id, p.state, p.announced_at, v.announced_at, v.version, p.interest_count, p.meta,
                v.title, (SELECT json_group_array(json_object('name', va.name, 'researcher_id', va.researcher_id)
                            ORDER BY va.position) FROM version_authors va WHERE va.version_id = v.id),
                v.abstract, v.macros, {historical}
         FROM {from} WHERE {where_sql} ORDER BY {order_sql} LIMIT {lm} OFFSET {om}"
    );
    let mut st = conn.prepare(&sql)?;
    let rows = st.query_map(rusqlite::params_from_iter(ps.iter().map(|b| b.as_ref())), |r| {
        let meta: String = r.get(7)?;
        let authors: String = r.get(9)?;
        let macros: String = r.get(11)?;
        Ok(Item {
            paper_id: r.get(0)?,
            public_id: r.get(1)?,
            state: r.get(2)?,
            first_announced_at: r.get(3)?,
            version_announced_at: r.get(4)?,
            version: r.get(5)?,
            interest_count: r.get(6)?,
            meta: serde_json::from_str(&meta).unwrap_or_default(),
            title: r.get(8)?,
            authors: serde_json::from_str(&authors).map_err(|e| rusqlite::Error::FromSqlConversionFailure(
                9, rusqlite::types::Type::Text, Box::new(e)))?,
            historical: r.get(12)?,
            abstract_: r.get(10)?,
            macros: serde_json::from_str(&macros).unwrap_or_default(),
        })
    })?;
    Ok((rows.collect::<Result<_, _>>()?, count))
}

/// Turn free text into a safe FTS5 query: every term quoted, all terms required,
/// prefix match on the last one.
pub fn fts_query(q: &str) -> Option<String> {
    let mut terms: Vec<String> = Vec::new();
    let mut rest = q.trim();
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('"') {
            let end = r.find('"').unwrap_or(r.len());
            let phrase = r[..end].trim();
            if !phrase.is_empty() {
                terms.push(format!("\"{}\"", phrase.replace('"', "")));
            }
            rest = r.get(end + 1..).unwrap_or("").trim_start();
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let word: String = rest[..end].chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == '.' || *c == '\'').collect();
            let word = word.replace('\'', "");
            if !word.is_empty() {
                terms.push(format!("\"{word}\""));
            }
            rest = rest[end..].trim_start();
        }
        if terms.len() >= 12 {
            break;
        }
    }
    if let Some(last) = terms.last_mut() {
        if !last.contains(' ') {
            last.push('*');
        }
    }
    if terms.is_empty() { None } else { Some(terms.join(" ")) }
}

/// The most recent announcement time that still has something to show
/// (announcements can become empty when their only entry is deleted).
pub fn last_announcement(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    conn.query_row("SELECT MAX(announced_at) FROM paper_versions", [], |r| r.get(0))
}

/// The most recent announcement time at which `categories` received something.
pub fn last_announcement_for(conn: &Connection, categories: &[String]) -> rusqlite::Result<Option<i64>> {
    let marks: Vec<String> = (1..=categories.len()).map(|i| format!("?{i}")).collect();
    conn.query_row(
        &format!(
            "SELECT MAX(v.announced_at) FROM paper_versions v JOIN paper_categories c ON c.paper_id = v.paper_id
             WHERE c.category IN ({})",
            marks.join(",")
        ),
        rusqlite::params_from_iter(categories.iter()),
        |r| r.get(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::Evidence;

    #[test]
    fn each_version_names_the_author_who_submitted_it() {
        let mut c = Connection::open_in_memory().unwrap();
        db::initialize_schema(&mut c).unwrap();
        for name in ["A. Example", "B. Example"] {
            c.execute("INSERT INTO users (name, created_at) VALUES (?1, 0)", [name]).unwrap();
        }
        let authors = vec![
            Author { name: "A. Example".into() },
            Author { name: "B. Example".into() },
        ];
        let content = |title: &str| VersionContent {
            title: title.into(),
            authors: authors.clone(),
            abstract_: "Abstract.".into(),
            body: String::new(),
            evidence: vec![],
            ai_disclosure: Default::default(),
            macros: Default::default(),
            bib: String::new(),
        };
        let submit_as = |user: i64, pid: Option<i64>, title: &str| {
            let c2 = content(title);
            let source = doc::yaml::emit_source(&doc::assemble(&c2, &PaperMeta::default()), &c2.body);
            match submit(&c, user, pid, &NewVersion { content: &c2, source: &source, figures: &[] }, PaperMeta::default()).unwrap() {
                SubmitOutcome::Created { paper_id } | SubmitOutcome::Versioned { paper_id } | SubmitOutcome::MetaOnly { paper_id } => paper_id,
            }
        };
        let names = |pid: i64| -> Vec<Option<String>> {
            versions(&c, pid).unwrap().iter().map(|v| v.submitter_name.clone()).collect()
        };

        // Alice submits; the second author need not be first to submit a revision.
        let pid = submit_as(1, None, "First");
        add_member(&c, pid, 2, "B. Example").unwrap();
        c.execute("UPDATE paper_versions SET announced_at = 1", []).unwrap();
        submit_as(2, Some(pid), "Second");
        assert_eq!(names(pid), [Some("A. Example".into()), Some("B. Example".into())]);
        // Editing the pending version makes the editor its submitter.
        submit_as(1, Some(pid), "Second, corrected");
        assert_eq!(names(pid), [Some("A. Example".into()), Some("A. Example".into())]);
        // Removing one's name also removes it as the submitter.
        remove_author_everywhere(&c, pid, 1).unwrap();
        assert_eq!(names(pid), [None, None]);
    }

    #[test]
    fn authorship_survives_correction_and_cannot_be_inherited_by_another_account() {
        let mut c = Connection::open_in_memory().unwrap();
        c.pragma_update(None, "foreign_keys", true).unwrap();
        db::initialize_schema(&mut c).unwrap();
        c.execute_batch("INSERT INTO users (id,name,created_at) VALUES
            (101,'Ada',0), (202,'Grace',0), (303,'Grace',0);").unwrap();
        let write = |uid, pid, names: &[&str], title: &str| {
            let content = VersionContent {
                title: title.into(),
                authors: names.iter().map(|name| Author { name: name.to_string() }).collect(),
                abstract_: "Abstract.".into(),
                body: "Same text.".into(),
                evidence: vec![],
                ai_disclosure: Default::default(),
                macros: Default::default(),
                bib: String::new(),
            };
            let source = doc::yaml::emit_source(&doc::assemble(&content, &PaperMeta::default()), &content.body);
            submit(&c, uid, pid, &NewVersion { content: &content, source: &source, figures: &[] }, PaperMeta::default())
        };
        let names = ["Ada", "Grace"];
        let SubmitOutcome::Created { paper_id: pid } = write(101, None, &names, "First").unwrap() else { panic!() };
        let publications = |id| {
            let f = Filter { researcher_id: Some(id), ..Default::default() };
            let (items, count) = list(&c, &f, Order::Newest, 50, 0).unwrap();
            assert_eq!(items.len() as i64, count);
            items
        };
        assert!(public_author(&c, 1).unwrap().is_none());
        assert!(publications(1).is_empty());
        c.execute_batch("UPDATE papers SET state = 'announced', public_id = 'pp:20261212:0001', announced_at = 1;
                         UPDATE paper_versions SET announced_at = 1;").unwrap();
        let first = publications(1).pop().unwrap();
        assert_eq!(first.authors[0].researcher_id, Some(1));
        assert_eq!(first.authors[1].researcher_id, None);
        assert!(public_author(&c, 2).unwrap().is_none());
        assert!(!is_author(&c, pid, 202).unwrap());
        assert_eq!(add_member(&c, pid, 202, "Grace").unwrap(), 1);
        assert_eq!(publications(2)[0].authors[1].researcher_id, Some(2));
        assert!(publications(3).is_empty());
        assert!(!is_author(&c, pid, 303).unwrap());
        assert!(write(101, Some(pid), &["Ada", "Someone else"], "Second").is_err());
        write(202, Some(pid), &names, "Second").unwrap();
        c.execute_batch("UPDATE users SET name = 'Profile' WHERE id = 202;
                         UPDATE paper_versions SET review = 'approved' WHERE version = 2;").unwrap();
        assert_eq!(member_byline(&c, pid, 202).unwrap().as_deref(), Some("Grace"));
        assert_eq!(public_author(&c, 2).unwrap().unwrap().name, "Grace");
        assert_eq!(publications(2)[0].title, "First");
        assert!(change_byline(&c, pid, 303, Some("Imposter")).is_err());
        assert!(change_byline(&c, pid, 202, Some("Ada")).is_err());
        change_byline(&c, pid, 202, Some("Hopper")).unwrap();
        assert_eq!(public_author(&c, 2).unwrap().unwrap().name, "Hopper");
        let vs = versions(&c, pid).unwrap();
        assert_eq!(vs[0].submitter_name.as_deref(), Some("Ada"));
        assert_eq!(vs[1].submitter_name.as_deref(), Some("Hopper"));
        assert!(vs[1].review.is_none());
        for v in &vs {
            assert_eq!(v.content.authors[1].name, "Hopper");
            assert!(v.source.contains("Hopper") && !v.source.contains("Grace"));
            assert_eq!(v.digest, digest(&v.source, "", &[]));
            assert_eq!(author_ids(&c, v.id).unwrap(), [Some(1), Some(2)]);
        }
        let indexed: String = c.query_row("SELECT authors FROM paper_fts WHERE rowid = ?1", [pid], |r| r.get(0)).unwrap();
        assert_eq!(indexed, "Ada, Hopper");
        c.execute_batch("UPDATE paper_versions SET announced_at = 2 WHERE version = 2;
                         DELETE FROM users WHERE id = 202;
                         INSERT INTO users (id,name,created_at) VALUES (202,'Hopper',0);").unwrap();
        assert!(!is_author(&c, pid, 202).unwrap());
        assert_eq!(add_member(&c, pid, 202, "Hopper").unwrap(), 0);
        assert_eq!(versions(&c, pid).unwrap()[1].submitter_name.as_deref(), Some("Hopper"));
        write(101, Some(pid), &["Hopper"], "Second").unwrap();
        let last = versions(&c, pid).unwrap().pop().unwrap();
        assert_eq!(last.submitter_name.as_deref(), Some("Ada"));
        assert_eq!(last.submitter_researcher_id, Some(1));
        assert_eq!(author_ids(&c, last.id).unwrap(), [Some(2)]);
        c.execute("UPDATE paper_versions SET announced_at = 3 WHERE version = 3", []).unwrap();
        let ada = publications(1);
        assert_eq!(ada.len(), 1);
        assert!(ada[0].historical && ada[0].version == 2);
        let hopper = publications(2);
        assert_eq!(hopper.len(), 1);
        assert!(!hopper[0].historical && hopper[0].version == 3);
        remove_author_everywhere(&c, pid, 101).unwrap();
        assert!(public_author(&c, 1).unwrap().is_none());
        assert!(publications(1).is_empty());
        assert!(versions(&c, pid).unwrap().last().unwrap().submitter_name.is_none());
    }

    #[test]
    fn edited_items_are_not_announced_as_new() {
        let ev = |title: &str, added: Option<&str>| Evidence {
            kind: "code".into(),
            title: title.into(),
            url: Some("https://example.org/a".into()),
            added: added.map(Into::into),
            ..Default::default()
        };
        let rel = |citation: &str, url: &str| RelatedPublication { kind: "journal".into(), citation: citation.into(), url: Some(url.into()), identifier: None };
        let old = PaperMeta {
            additional_evidence: vec![ev("Code", Some("2026-01-02"))],
            related_publications: vec![rel("A. Paper. 2026.", "https://example.org/p")],
            ..Default::default()
        };
        let mut new = old.clone();
        new.additional_evidence[0].title = "Code, second release".into();
        new.related_publications[0].citation = "A. Paper. J. Ex. 2026.".into();
        new.additional_evidence.push(ev("Data", None));
        let events = meta_changes(&old, &mut new);
        assert_eq!(new.additional_evidence[0].added.as_deref(), Some("2026-01-02"));
        assert!(new.additional_evidence[1].added.is_some());
        let kinds: Vec<_> = events.iter().map(|(k, d)| format!("{k}: {d}")).collect();
        assert_eq!(kinds, ["evidence_added: Data", "metadata: evidence and related publications"]);
    }
}
