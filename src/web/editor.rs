//! Drafts and the announcement editor. The source file (Markdown with YAML
//! frontmatter) is the single source of truth; the browser keeps a form view
//! and the source view in sync through `/api/drafts/{id}/sync`, which parses,
//! validates, renders the preview and saves the draft.

use std::collections::HashMap;

use axum::extract::{Multipart, Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::{Form, Json};
use maud::{PreEscaped, html};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::AppState;
use super::auth::{AuthUser, Session};
use super::layout::{self, Ctx, Opts};
use super::listing::NoticeQ;
use super::widgets;
use crate::categories::GROUPS;
use crate::db::{self, now};
use crate::doc::render::FigureRef;
use crate::doc::validate::{self, Input};
use crate::doc::{self, Diag, FrontMatter, PaperMeta, VersionContent};
use crate::error::{ApiError, ApiResult, AppError, AppResult};
use crate::papers::{self, SubmitOutcome};
use crate::{announce, media, util};

const MAX_DRAFTS: i64 = 25;

struct Draft {
    id: i64,
    paper_id: Option<i64>,
    source: String,
    bib: String,
    updated_at: i64,
    /// When and why the administrators returned the submission this draft
    /// holds (see `papers::return_to_authors`).
    returned: Option<(i64, String)>,
}

#[derive(Serialize, Clone)]
struct FigureInfo {
    name: String,
    url: String,
    mime: String,
    size: i64,
    width: Option<i64>,
    height: Option<i64>,
}

fn load_draft(c: &Connection, id: i64, user_id: i64) -> Result<Draft, AppError> {
    c.query_row(
        "SELECT id, paper_id, source, bib, updated_at, returned_at, returned_reason FROM drafts WHERE id = ?1 AND user_id = ?2",
        params![id, user_id],
        |r| {
            let returned = match (r.get::<_, Option<i64>>(5)?, r.get::<_, Option<String>>(6)?) {
                (Some(at), Some(reason)) => Some((at, reason)),
                _ => None,
            };
            Ok(Draft { id: r.get(0)?, paper_id: r.get(1)?, source: r.get(2)?, bib: r.get(3)?, updated_at: r.get(4)?, returned })
        },
    )
    .optional()?
    .ok_or(AppError::NotFound)
}

fn draft_figures(c: &Connection, draft_id: i64) -> rusqlite::Result<Vec<FigureInfo>> {
    let mut st = c.prepare(
        "SELECT f.name, b.hash, b.mime, b.size, b.width, b.height FROM draft_figures f JOIN blobs b ON b.hash = f.blob_hash
         WHERE f.draft_id = ?1 ORDER BY f.name",
    )?;
    st.query_map([draft_id], |r| {
        let hash: String = r.get(1)?;
        let mime: String = r.get(2)?;
        Ok(FigureInfo {
            name: r.get(0)?,
            url: papers::media_url(&hash, &mime),
            mime,
            size: r.get(3)?,
            width: r.get(4)?,
            height: r.get(5)?,
        })
    })?
    .collect()
}

fn figure_map(figs: &[FigureInfo]) -> HashMap<String, FigureRef> {
    figs.iter().map(|f| (f.name.clone(), FigureRef { url: f.url.clone(), width: f.width, height: f.height })).collect()
}

/// For revisions: the author must still be listed on the paper.
fn check_revision_rights(c: &Connection, d: &Draft, s: &Session) -> Result<(), AppError> {
    if let Some(pid) = d.paper_id {
        papers::require_author(c, pid, s.user.id)?;
    }
    Ok(())
}

/// The latest version of the announcement a revision draft belongs to.
struct Base {
    paper: papers::Paper,
    version: papers::Version,
    figures: Vec<(String, String)>,
}

fn load_base(c: &Connection, d: &Draft) -> rusqlite::Result<Option<Base>> {
    let Some(pid) = d.paper_id else { return Ok(None) };
    let Some(paper) = papers::load(c, pid)? else { return Ok(None) };
    let Some(version) = papers::versions(c, pid)?.pop() else { return Ok(None) };
    let figures = papers::figure_pairs(c, version.id)?;
    Ok(Some(Base { paper, version, figures }))
}

/// Shown in the editor while the author is removing themselves.
#[derive(Serialize)]
pub struct Removal {
    /// The version that will be submitted.
    version: i64,
    /// Whether it replaces a version that is still pending.
    pending: bool,
    /// The author's entry and position, to put it back.
    me: doc::Author,
    index: usize,
}

/// A revision that drops the submitter from the author list is a removal: it
/// submits the latest version without them, and nothing else from the draft.
fn removal(base: Option<&Base>, front: &FrontMatter, byline: &str) -> Option<Removal> {
    let base = base?;
    base.paper.public_id.as_ref()?;
    let authors = &base.version.content.authors;
    let index = authors.iter().position(|a| a.name == byline)?;
    if front.authors.iter().any(|a| a.name == byline) || front.authors.len() >= authors.len() {
        return None;
    }
    let pending = base.version.announced_at.is_none();
    Some(Removal {
        version: base.version.version + if pending { 0 } else { 1 },
        pending,
        me: authors[index].clone(),
        index,
    })
}

/// The content submitted by a removal: the latest version without the author.
fn removal_content(base: &Base, byline: &str) -> Result<(VersionContent, String, Vec<Diag>), AppError> {
    let mut content = base.version.content.clone();
    content.authors.retain(|a| a.name != byline);
    let source = papers::source_without_byline(&base.version.source, byline)
        .ok_or_else(|| AppError::bad("The source of the latest version could not be read. Please contact the administrators."))?;
    let mut diags = Vec::new();
    if content.authors.is_empty() {
        diags.push(Diag::error("authors", "You are the only author. To withdraw the announcement, retract or delete it from its Edit page."));
    }
    Ok((content, source, diags))
}

// ---------------------------------------------------------------------------
// Pages

pub async fn submit_home(State(st): State<AppState>, AuthUser(s): AuthUser, Query(q): Query<NoticeQ>) -> AppResult<Html<String>> {
    let uid = s.user.id;
    let (drafts, pending) = db::run(&st.db, move |c| {
        let mut stmt =
            c.prepare("SELECT id, paper_id, source, updated_at, returned_at IS NOT NULL FROM drafts WHERE user_id = ?1 ORDER BY updated_at DESC")?;
        let drafts: Vec<(i64, Option<i64>, String, i64, bool)> =
            stmt.query_map([uid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<Result<_, _>>()?;
        // The authors' own submissions among all pending ones.
        let mut pending = Vec::new();
        for p in announce::pending(c)?.into_iter().rev() {
            if papers::is_author(c, p.paper_id, uid)? {
                pending.push(p);
            }
        }
        Ok((drafts, pending))
    })
    .await?;
    // When a submission made now would be announced.
    let (slot, deadline) = crate::announce::announcement_for(&st, now());
    let ctx = Ctx::new(&st, Some(s)).with_notice(q.notice.as_deref());
    let u = ctx.user().unwrap().clone();
    Ok(layout::page(
        &ctx,
        "Announce a result",
        html! {
            h1 { "Announce a result" }
            @if !u.endorsed() {
                div.banner {
                    "You can revise " a href="/account" { "your announcements" } " and save new drafts. "
                    "To submit a new announcement, accept a pilot invitation with this account."
                }
            }
            p {
                "Read the " a href="/rules" { "submission rules" } " before you start. "
                "You can use the form or write in Markdown with LaTeX math. "
                a href="/help#example" { "See an example" } "."
            }
            p {
                "Before you enter a co-author’s name, send them the "
                a href="/privacy#coauthors" { "privacy notice" } ". Get their agreement before submitting."
            }
            form method="post" action="/drafts" {
                (ctx.csrf_field())
                button.primary type="submit" { "New announcement" }
            }
            p.small.muted {
                "Submit by " (util::fmt_datetime(deadline)) " for publication on " (util::fmt_datetime(slot)) "."
                @if st.cfg.announce.review { " Publication also requires administrator approval." }
            }
            @if !drafts.is_empty() {
                h2 { "Drafts" }
                table.list {
                    tbody {
                        @for (id, paper_id, source, updated, returned) in &drafts {
                            @let title = doc::parse_source(source).front.map(|f| f.title).filter(|t| !t.is_empty()).unwrap_or_else(|| "(untitled)".into());
                            tr {
                                td { a href={ "/drafts/" (id) } { (title) } }
                                td.small.muted {
                                    @if paper_id.is_some() { "revision" } @else { "new" }
                                    @if *returned { ", " strong { "returned by the administrators" } }
                                }
                                td.small.muted { "edited " (util::fmt_datetime(*updated)) }
                            }
                        }
                    }
                }
            }
            @if !pending.is_empty() {
                h2 { "Awaiting announcement" }
                table.list {
                    tbody {
                        @for p in &pending {
                            tr {
                                td { a href={ "/s/" (p.paper_id) } { (widgets::title_math(&p.title, &p.macros)) } }
                                td.small.muted { @match &p.public_id { Some(id) => { (id) "v" (p.version) }, None => "new" } }
                                td.small.muted { "submitted " (util::fmt_datetime(p.submitted_at)) }
                                td.small.muted {
                                    @match p.status(st.cfg.announce.review) {
                                        announce::Status::AwaitingReview => "awaiting review",
                                        announce::Status::Held | announce::Status::SubmitterRevoked => "on hold",
                                        _ => "",
                                    }
                                }
                            }
                        }
                    }
                }
            }
        },
    ))
}

#[derive(Deserialize)]
pub struct CsrfForm {
    csrf: String,
}

pub async fn new_draft(State(st): State<AppState>, AuthUser(s): AuthUser, Form(f): Form<CsrfForm>) -> AppResult<Redirect> {
    s.check_csrf(&f.csrf)?;
    let source = doc::template(&s.user.name);
    let uid = s.user.id;
    let id = db::run(&st.db, move |c| {
        let n: i64 = c.query_row("SELECT COUNT(*) FROM drafts WHERE user_id = ?1", [uid], |r| r.get(0))?;
        if n >= MAX_DRAFTS {
            return Err(AppError::bad(format!("You have {n} drafts. Please discard some before starting a new one.")));
        }
        let t = now();
        c.execute(
            "INSERT INTO drafts (user_id, source, bib, created_at, updated_at) VALUES (?1, ?2, '', ?3, ?3)",
            params![uid, source, t],
        )?;
        Ok(c.last_insert_rowid())
    })
    .await?;
    Ok(Redirect::to(&format!("/drafts/{id}")))
}

#[derive(Serialize)]
struct EditorData<'a> {
    draft_id: i64,
    byline: &'a str,
    published: bool,
    source: &'a str,
    bib: &'a str,
    figures: &'a [FigureInfo],
    categories: Vec<(&'static str, &'static str, &'static str)>,
    vocab: serde_json::Value,
    limits: serde_json::Value,
    is_revision: bool,
}

pub async fn edit(State(st): State<AppState>, AuthUser(s): AuthUser, Path(id): Path<i64>) -> AppResult<Html<String>> {
    let uid = s.user.id;
    let s2 = s.clone();
    let (d, figs, public_id, byline) = db::run(&st.db, move |c| {
        let d = load_draft(c, id, uid)?;
        check_revision_rights(c, &d, &s2)?;
        let byline = account_byline(c, &d, &s2)?;
        let figs = draft_figures(c, d.id)?;
        let public_id = match d.paper_id {
            Some(p) => papers::load(c, p)?.and_then(|p| p.public_id),
            None => None,
        };
        Ok((d, figs, public_id, byline))
    })
    .await?;
    let categories: Vec<(&str, &str, &str)> =
        GROUPS.iter().flat_map(|g| g.categories.iter().map(move |(c, n)| (*c, *n, g.name))).collect();
    let data = EditorData {
        draft_id: d.id,
        byline: &byline,
        published: public_id.is_some(),
        source: &d.source,
        bib: &d.bib,
        figures: &figs,
        categories,
        vocab: serde_json::json!({
            "evidence": doc::EVIDENCE_KINDS,
            "ai": doc::AI_STATUSES,
            "manuscript": doc::MANUSCRIPT_STATUSES,
            "collaboration": doc::COLLAB_STATUSES,
            "related": doc::RELATED_KINDS,
        }),
        limits: serde_json::json!({
            "abstract_chars": st.cfg.limits.abstract_chars,
            "figure_bytes": st.cfg.limits.figure_bytes,
            "figures": st.cfg.limits.figures_per_announcement,
        }),
        is_revision: d.paper_id.is_some(),
    };
    // `</` must not appear inside the JSON script element.
    let json = serde_json::to_string(&data)?.replace("</", "<\\/");
    let heading = match &public_id {
        Some(p) => format!("Revise {p}"),
        None if d.paper_id.is_some() => "Edit pending submission".to_string(),
        None => "New announcement".to_string(),
    };
    // When a submission made now would be announced.
    let (slot, _) = crate::announce::announcement_for(&st, now());
    // The editor script keeps this up to date while the author list changes.
    let coauthors = doc::parse_source(&d.source).front.is_some_and(|f| f.authors.len() > 1);
    let submit_label = if d.paper_id.is_some() { "Submit revision" } else { "Submit for announcement" };
    let ctx = Ctx::new(&st, Some(s));
    Ok(layout::page_with(
        &ctx,
        &heading,
        Opts { scripts: &["editor.js"], wide: true, noindex: true, head: None },
        html! {
            script type="application/json" id="editor-data" { (PreEscaped(json)) }
            @if let Some((at, reason)) = &d.returned {
                div.banner.returned {
                    strong { "Returned for revision" } " on " (util::fmt_date(*at)) "."
                    div.reason { (reason) }
                    "You can revise and resubmit this draft or discard it."
                }
            }
            div.editor-head {
                h1 { (heading) }
                span #save-status.muted.small { "saved " (util::fmt_datetime(d.updated_at)) }
                div.editor-actions {
                    // The confirmations open under the button; editor.js hides
                    // them when the submission only removes the submitter.
                    details #submit-box.submit-box {
                        summary #submit-open.button.primary { (submit_label) "…" }
                        form #submit-form method="post" action={ "/drafts/" (d.id) "/submit" } {
                            (ctx.csrf_field())
                            div #confirms {
                                p {
                                    "Once published, this version will show all authors’ names and identify you as the submitter."
                                }
                                label.check {
                                    input type="checkbox" name="rules_ok" value="1" required;
                                    span { "I have read the " a href="/rules" target="_blank" { "rules" } ", and this announcement follows them." }
                                }
                                label.check #agree hidden[!coauthors] {
                                    input type="checkbox" name="authors_agreed" value="1" required[coauthors];
                                    span {
                                        "I confirm that all listed co-authors have agreed to this submission and that I have provided them with prepaper’s "
                                        a href="/privacy#coauthors" target="_blank" rel="noopener" { "privacy notice" } "."
                                    }
                                }
                                label.check {
                                    input type="checkbox" name="license_ok" value="1" required;
                                    span {
                                        "I have the right to publish this announcement, with its figures and files, under "
                                        a href=(doc::LICENSE_URL) target="_blank" { (doc::LICENSE_NAME) }
                                        ", and its metadata, including the abstract, under "
                                        a href=(doc::METADATA_LICENSE_URL) target="_blank" { (doc::METADATA_LICENSE_NAME) }
                                        " (as far as it is protected by copyright or related rights), and I publish them under these licenses."
                                    }
                                }
                                // Shown by editor.js; without JavaScript the browser's own check applies.
                                p #confirm-msg role="alert" hidden { "Please tick each required box before submitting." }
                            }
                            @if st.cfg.timestamps_enabled() {
                                label.check {
                                    input type="checkbox" name="timestamp" value="1" autocomplete="off";
                                    span { "Request an independent timestamp for this version (optional)." }
                                }
                                p.small.muted {
                                    "DFN only needs a randomized hash of the submission. "
                                    "The receipt includes the submitted files and author names. "
                                    "It becomes public when the version is announced. "
                                    a href="/privacy#timestamps" target="_blank" rel="noopener" { "How timestamps work" }
                                }
                            }
                            div.form-actions {
                                button #submit-btn.primary type="submit" { (submit_label) }
                                button type="button" data-cancel { "Cancel" }
                            }
                            p.small.muted {
                                @if st.cfg.announce.review {
                                    "If approved in time, this version will be published on " (util::fmt_datetime(slot))
                                    ". Otherwise it will appear in the next scheduled announcement after approval."
                                } @else {
                                    "It will be announced " (util::fmt_datetime(slot)) "."
                                }
                            }
                        }
                    }
                    form method="post" action={ "/drafts/" (d.id) "/delete" } data-confirm="Discard this draft? This cannot be undone." {
                        (ctx.csrf_field())
                        button.link type="submit" { "Discard draft" }
                    }
                }
            }
            p.small {
                "Drafts save automatically. Before adding a co-author’s name, send them the "
                a href="/privacy#coauthors" target="_blank" rel="noopener" { "privacy notice" } "."
            }
            details {
                summary { "Message to share with a co-author" }
                p {
                    "I’d like to announce our result on prepaper and list you as a co-author. "
                    "Your name would appear in the draft and become public when the announcement is published. "
                    @if st.cfg.timestamps_enabled() {
                        "I may request a timestamp. The public receipt would include your byline and the submitted files. "
                    }
                    "Here’s how prepaper uses your information. "
                    @let notice_url = format!("{}/privacy#coauthors", st.cfg.base_url);
                    a href=(notice_url) { (notice_url) }
                    " Please let me know whether you agree to this submission."
                }
                p {
                    "You can ask for a correction or object to publication of your name without an account. "
                    @let rights_url = format!("{}/privacy#object", st.cfg.base_url);
                    a href=(rights_url) { "See " (rights_url) " for details." }
                }
            }
            noscript {
                p.notice { "The live editor needs JavaScript. You can still edit the source below and submit it." }
            }
            div #editor.editor {
                div.pane.left {
                    nav.tabs #editor-tabs {
                        a href="#form" data-tab="form" { "Form" }
                        a href="#source" data-tab="source" { "Source (.md)" }
                        a href="#bib" data-tab="bib" { "References (.bib)" }
                        a href="#figures" data-tab="figures" { "Figures " span #fig-count.muted { "(" (figs.len()) ")" } }
                        a.mobile-only href="#preview" data-tab="preview" { "Preview" }
                    }
                    div #diagnostics hidden {}
                    div.tab #tab-form { div #form-root { p.muted { "Loading…" } } }
                    div.tab #tab-source {
                        p.small {
                            @if public_id.is_some() {
                                "Keep the published names in their original order. Your byline is " strong { (byline) } "."
                            } @else {
                                "List your name exactly once as " strong { (byline) } ". You can change the author order."
                            }
                        }
                        p.small.muted { "Write the announcement details in YAML, then the text in Markdown with " code { "$…$" } " math. " a href="/help" target="_blank" rel="noopener" { "Format reference" } }
                        textarea #source.code form="submit-form" name="source" spellcheck="false" rows="40" { (d.source) }
                    }
                    div.tab #tab-bib {
                        p.small.muted { "Paste your BibTeX entries here. Cite them in the text with " code { "[@key]" } ", " code { "[@a; @b, Thm. 2]" } ", or " code { "@key" } " in running text." }
                        textarea #bib.code form="submit-form" name="bib" spellcheck="false" rows="30" { (d.bib) }
                    }
                    div.tab #tab-figures {
                        p.small.muted { "SVG, PNG, JPEG or WebP, up to " (util::fmt_bytes(st.cfg.limits.figure_bytes as i64)) " each." }
                        input #fig-upload type="file" accept=".svg,.png,.jpg,.jpeg,.webp,image/svg+xml,image/png,image/jpeg,image/webp" multiple;
                        div #fig-list {}
                    }
                }
                div.pane.right #tab-preview {
                    div #preview.preview { p.muted { "Loading preview…" } }
                }
            }
        },
    ))
}

// ---------------------------------------------------------------------------
// Sync API

#[derive(Deserialize)]
pub struct SyncReq {
    source: Option<String>,
    front: Option<FrontMatter>,
    body: Option<String>,
    bib: String,
}

#[derive(Serialize)]
pub struct SyncResp {
    source: String,
    front: Option<FrontMatter>,
    body: String,
    diags: Vec<Diag>,
    preview: String,
    abstract_len: usize,
    saved_at: String,
    can_submit: bool,
    removal: Option<Removal>,
}

fn csrf_header(headers: &HeaderMap, s: &Session) -> AppResult<()> {
    let token = headers.get("x-csrf-token").and_then(|v| v.to_str().ok()).unwrap_or("");
    s.check_csrf(token)
}

fn reject_orcid_fields(source: &str) -> AppResult<()> {
    if doc::has_author_orcid_fields(source) {
        return Err(AppError::bad("Remove ORCID fields and iDs from the author list. Each author can verify an iD in Account."));
    }
    Ok(())
}

pub async fn sync(State(st): State<AppState>, AuthUser(s): AuthUser, Path(id): Path<i64>, headers: HeaderMap, Json(req): Json<SyncReq>) -> ApiResult<Json<SyncResp>> {
    csrf_header(&headers, &s)?;
    let source = match (req.front, req.source) {
        (Some(mut front), _) => {
            doc::normalize(&mut front);
            doc::yaml::emit_source(&front, req.body.as_deref().unwrap_or(""))
        }
        (None, Some(src)) => src,
        (None, None) => return Err(ApiError(AppError::bad("Nothing to sync."))),
    };
    if source.len() > 512 * 1024 || req.bib.len() > st.cfg.limits.bib_bytes * 2 {
        return Err(ApiError(AppError::TooLarge("The draft is too large.".into())));
    }
    reject_orcid_fields(&source)?;
    let uid = s.user.id;
    let s2 = s.clone();
    let bib = req.bib;
    let st2 = st.clone();
    let resp = db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        let d = load_draft(&tx, id, uid)?;
        check_revision_rights(&tx, &d, &s2)?;
        let t = now();
        tx.execute("UPDATE drafts SET source = ?2, bib = ?3, updated_at = ?4 WHERE id = ?1", params![id, source, bib, t])?;
        let figs = draft_figures(&tx, id)?;
        let base = load_base(&tx, &d)?;
        let base_figs = match &base {
            Some(b) => papers::figures(&tx, b.version.id)?,
            None => HashMap::new(),
        };
        let byline = account_byline(&tx, &d, &s2)?;
        tx.commit()?;
        Ok(build_sync(&st2, &s2, base.as_ref().map(|b| (b, &base_figs)), source, &bib, &figs, t, &byline))
    })
    .await?;
    Ok(Json(resp))
}

fn account_byline(c: &Connection, draft: &Draft, s: &Session) -> AppResult<String> {
    let uid = s.user.id;
    let name = match draft.paper_id {
        Some(pid) => papers::member_byline(c, pid, uid)?.ok_or(AppError::NotFound)?,
        None => c.query_row("SELECT name FROM users WHERE id = ?1", [uid], |r| r.get(0))?,
    };
    Ok(name)
}

fn check_byline(front: &FrontMatter, byline: &str, base: Option<&Base>, diags: &mut Vec<Diag>) {
    if base.is_some_and(|b| b.paper.public_id.is_some() && b.version.content.authors != front.authors) {
        diags.push(Diag::error("authors", "Keep published bylines in order. To correct your name, open Account and choose “Correct a published name”."));
    }
    if front.authors.iter().filter(|a| a.name == byline).count() != 1 {
        diags.push(Diag::error("authors", format!("List your byline ({byline}) exactly once.")));
    }
}

fn build_sync(
    st: &AppState,
    s: &Session,
    base: Option<(&Base, &HashMap<String, FigureRef>)>,
    source: String,
    bib: &str,
    figs: &[FigureInfo],
    t: i64,
    byline: &str,
) -> SyncResp {
    let is_new = base.is_none();
    let parsed = doc::parse_source(&source);
    if let (Some(front), Some((b, base_figs))) = (&parsed.front, base) {
        if let Some(r) = removal(Some(b), front, byline) {
            // Preview and check what will actually be submitted.
            let (diags, preview) = match removal_content(b, byline) {
                Ok((content, _, mut diags)) => {
                    let f = doc::assemble(&content, &b.paper.meta);
                    let checked = validate::check(&Input {
                        front: &f,
                        body: &content.body,
                        bib: &content.bib,
                        figures: base_figs,
                        limits: &st.cfg.limits,

                    });
                    if !doc::has_errors(&diags) {
                        // Leaving a legacy byline cannot add missing evidence.
                        diags.extend(checked.diags.iter().filter(|d| d.level == doc::Level::Error && d.field != "evidence").cloned());
                    }
                    (diags, preview_markup(&f, &checked).into_string())
                }
                Err(e) => (vec![Diag::error("source", e.to_string())], String::new()),
            };
            let can_submit = !doc::has_errors(&diags);
            return SyncResp {
                source,
                front: parsed.front,
                body: parsed.body,
                diags,
                preview,
                abstract_len: 0,
                saved_at: util::fmt_datetime(t),
                can_submit,
                removal: Some(r),
            };
        }
    }
    let mut diags = parsed.diags;
    let (preview, abstract_len) = match &parsed.front {
        Some(front) => {
            let figures = figure_map(figs);
            let checked = validate::check(&Input {
                front,
                body: &parsed.body,
                bib,
                figures: &figures,
                limits: &st.cfg.limits,

            });
            diags.extend(checked.diags.iter().cloned());
            check_byline(front, byline, base.map(|(b, _)| b), &mut diags);
            (preview_markup(front, &checked).into_string(), checked.abstract_len)
        }
        None => (String::new(), 0),
    };
    if is_new && !s.user.endorsed() {
        diags.push(Diag::warning("account", "You can save this draft. Accept a pilot invitation to submit a new announcement."));
    }
    let can_submit = parsed.front.is_some() && !doc::has_errors(&diags) && (!is_new || s.user.endorsed());
    SyncResp { source, front: parsed.front, body: parsed.body, diags, preview, abstract_len, saved_at: util::fmt_datetime(t), can_submit, removal: None }
}

fn preview_markup(f: &FrontMatter, c: &validate::Checked) -> maud::Markup {
    let math = crate::doc::render::Math::new(&f.macros);
    html! {
        article.paper.preview-doc {
            div.paper-meta {
                span.pid { "pp:YYYYMMDD:NNNN" }
                (widgets::categories(&f.categories.primary, &f.categories.secondary))
            }
            h1.paper-title { (PreEscaped(&c.title_html)) }
            div.paper-authors {
                // Rows still being filled in have no name yet.
                @for (i, a) in f.authors.iter().filter(|a| !a.name.trim().is_empty()).enumerate() {
                    @if i > 0 { ", " }
                    (a.name)
                }
            }
            // As on the announcement page.
            @let summary = widgets::Summary {
                evidence: &f.evidence,
                later_evidence: &f.additional_evidence,
                publications: &f.related_publications,
                collab_status: &f.collaboration.status,
                collab_text: f.collaboration.description.as_deref(),
            };
            (widgets::paper_summary(&math, &summary))
            div.paper-body {
                section.abstract { h2 { "Abstract" } (PreEscaped(&c.abstract_html)) }
                section.results { (PreEscaped(&c.body_html)) }
                section.paper-more {
                    dl.facts {
                        @if !f.evidence.is_empty() || !f.additional_evidence.is_empty() {
                            dt { "Evidence" } dd { (widgets::evidence_list(&math, &f.evidence, &f.additional_evidence)) }
                        }
                        @if !f.related_publications.is_empty() { dt { "Publications" } dd { (widgets::related_list(&f.related_publications)) } }
                        dt { "Manuscript" } dd { (doc::label(doc::MANUSCRIPT_STATUSES, &f.manuscript.status)) }
                        @if !f.msc.is_empty() {
                            dt { "MSC2020" }
                            dd { ul.msc { @for c in &f.msc { li { (c) " " span.muted { (widgets::msc_name(c)) } } } } }
                        }
                        @if !f.keywords.is_empty() { dt { "Keywords" } dd { (f.keywords.join(", ")) } }
                        dt { "AI use" } dd {
                            (doc::label(doc::AI_STATUSES, &f.ai_disclosure.status))
                            @if f.ai_disclosure.status == "disclosed" {
                                @if let Some(d) = &f.ai_disclosure.description { div { (widgets::inline_math(&math, d)) } }
                            }
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Figures

#[derive(Serialize)]
pub struct FiguresResp {
    figures: Vec<FigureInfo>,
    errors: Vec<String>,
}

pub async fn upload_figure(State(st): State<AppState>, AuthUser(s): AuthUser, Path(id): Path<i64>, headers: HeaderMap, mut mp: Multipart) -> ApiResult<Json<FiguresResp>> {
    csrf_header(&headers, &s)?;
    let limit = st.cfg.limits.figure_bytes;
    let mut processed = Vec::new();
    let mut errors = Vec::new();
    while let Some(field) = mp.next_field().await.map_err(|e| AppError::bad(format!("Upload failed: {e}")))? {
        let filename = field.file_name().unwrap_or("figure").to_string();
        let bytes = field.bytes().await.map_err(|e| AppError::TooLarge(format!("Upload failed: {e}")))?;
        match media::process(&bytes, limit) {
            Ok(p) => processed.push((filename, p)),
            Err(e) => errors.push(format!("{filename}: {e}")),
        }
    }
    let uid = s.user.id;
    let s2 = s.clone();
    let max = st.cfg.limits.figures_per_announcement;
    let figures = db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        let d = load_draft(&tx, id, uid)?;
        check_revision_rights(&tx, &d, &s2)?;
        for (filename, p) in processed {
            let count: i64 = tx.query_row("SELECT COUNT(*) FROM draft_figures WHERE draft_id = ?1", [id], |r| r.get(0))?;
            if count as usize >= max {
                errors.push(format!("{filename}: at most {max} figures are allowed."));
                continue;
            }
            let hash = util::sha256_hex(&p.data);
            tx.execute(
                "INSERT OR IGNORE INTO blobs (hash, mime, size, width, height, data, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![hash, p.mime, p.data.len() as i64, p.width, p.height, p.data, now()],
            )?;
            // Same content already present: keep the existing name.
            if tx.query_row("SELECT 1 FROM draft_figures WHERE draft_id = ?1 AND blob_hash = ?2", params![id, hash], |_| Ok(())).optional()?.is_some() {
                continue;
            }
            let base = media::figure_name(&filename, p.ext);
            let (stem, ext) = base.rsplit_once('.').unwrap();
            let mut name = base.clone();
            let mut n = 2;
            while tx.query_row("SELECT 1 FROM draft_figures WHERE draft_id = ?1 AND name = ?2", params![id, name], |_| Ok(())).optional()?.is_some() {
                name = format!("{stem}-{n}.{ext}");
                n += 1;
            }
            tx.execute("INSERT INTO draft_figures (draft_id, name, blob_hash) VALUES (?1, ?2, ?3)", params![id, name, hash])?;
        }
        tx.execute("UPDATE drafts SET updated_at = ?2 WHERE id = ?1", params![id, now()])?;
        tx.commit()?;
        Ok((draft_figures(c, id)?, errors))
    })
    .await?;
    Ok(Json(FiguresResp { figures: figures.0, errors: figures.1 }))
}

#[derive(Deserialize)]
pub struct DeleteFigure {
    name: String,
}

pub async fn delete_figure(State(st): State<AppState>, AuthUser(s): AuthUser, Path(id): Path<i64>, headers: HeaderMap, Json(req): Json<DeleteFigure>) -> ApiResult<Json<FiguresResp>> {
    csrf_header(&headers, &s)?;
    let uid = s.user.id;
    let s2 = s.clone();
    let figures = db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        let d = load_draft(&tx, id, uid)?;
        check_revision_rights(&tx, &d, &s2)?;
        tx.execute("DELETE FROM draft_figures WHERE draft_id = ?1 AND name = ?2", params![id, req.name])?;
        db::gc_blobs(&tx)?;
        tx.commit()?;
        Ok(draft_figures(c, id)?)
    })
    .await?;
    Ok(Json(FiguresResp { figures, errors: vec![] }))
}

// ---------------------------------------------------------------------------
// Submission

#[derive(Deserialize)]
pub struct SubmitForm {
    csrf: String,
    source: Option<String>,
    bib: Option<String>,
    authors_agreed: Option<String>,
    rules_ok: Option<String>,
    license_ok: Option<String>,
    timestamp: Option<String>,
}

pub async fn submit(State(st): State<AppState>, AuthUser(s): AuthUser, Path(id): Path<i64>, Form(f): Form<SubmitForm>) -> AppResult<Response> {
    s.check_csrf(&f.csrf)?;
    let uid = s.user.id;
    let s2 = s.clone();
    let st2 = st.clone();
    let agreed = f.authors_agreed.as_deref() == Some("1");
    let rules_ok = f.rules_ok.is_some();
    let license_ok = f.license_ok.is_some();
    let timestamp = f.timestamp.as_deref() == Some("1");
    let result = db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        let mut d = load_draft(&tx, id, uid)?;
        check_revision_rights(&tx, &d, &s2)?;
        if let Some(src) = f.source {
            d.source = src.replace("\r\n", "\n");
        }
        if let Some(b) = f.bib {
            d.bib = b.replace("\r\n", "\n");
        }
        reject_orcid_fields(&d.source)?;
        tx.execute("UPDATE drafts SET source = ?2, bib = ?3, updated_at = ?4 WHERE id = ?1", params![id, d.source, d.bib, now()])?;
        let figs = draft_figures(&tx, id)?;
        let parsed = doc::parse_source(&d.source);
        let Some(front) = parsed.front else {
            tx.commit()?;
            return Ok(Err(parsed.diags));
        };
        let base = load_base(&tx, &d)?;
        let byline = account_byline(&tx, &d, &s2)?;
        if let Some(b) = base.as_ref().filter(|b| removal(Some(b), &front, &byline).is_some()) {
            // Removing oneself: the latest version without the author, nothing else.
            let (content, source, diags) = removal_content(b, &byline)?;
            if doc::has_errors(&diags) {
                tx.commit()?;
                return Ok(Err(diags));
            }
            let outcome = papers::submit(
                &tx,
                uid,
                Some(b.paper.id),
                &papers::NewVersion { content: &content, source: &source, figures: &b.figures },
                b.paper.meta.clone(),
            )?;
            crate::timestamp::submitted(&tx, &outcome, timestamp, &st2.cfg)?;
            tx.execute("DELETE FROM drafts WHERE id = ?1", [id])?;
            db::gc_blobs(&tx)?;
            tx.commit()?;
            return Ok(Ok((outcome, b.paper.public_id.clone(), true)));
        }
        let checked = validate::check(&Input {
            front: &front,
            body: &parsed.body,
            bib: &d.bib,
            figures: &figure_map(&figs),
            limits: &st2.cfg.limits,

        });
        let mut diags: Vec<Diag> = checked.diags.into_iter().filter(|d| d.level == doc::Level::Error).collect();
        check_byline(&front, &byline, base.as_ref(), &mut diags);
        if d.paper_id.is_none() && !s2.user.endorsed() {
            diags.push(Diag::error("account", "Accept a pilot invitation to submit a new announcement."));
        }
        if !rules_ok {
            diags.push(Diag::error("rules", "Please confirm that you have read the rules and that the announcement follows them."));
        }
        if front.authors.len() > 1 && !agreed {
            diags.push(Diag::error("authors", "Please confirm that all co-authors agreed to this submission and that you provided them with the privacy notice."));
        }
        if !license_ok {
            diags.push(Diag::error(
                "license",
                format!(
                    "Please confirm that you have the right to publish the announcement under {} and its metadata under {}.",
                    doc::LICENSE_NAME,
                    doc::METADATA_LICENSE_NAME
                ),
            ));
        }
        if !diags.is_empty() {
            tx.commit()?;
            return Ok(Err(diags));
        }
        let content = VersionContent {
            title: front.title.clone(),
            authors: front.authors.clone(),
            abstract_: front.abstract_.clone(),
            body: parsed.body.clone(),
            evidence: front.evidence.clone(),
            ai_disclosure: front.ai_disclosure.clone(),
            macros: front.macros.clone(),
            bib: d.bib.clone(),
        };
        let figure_pairs: Vec<(String, String)> = {
            let mut stmt = tx.prepare("SELECT name, blob_hash FROM draft_figures WHERE draft_id = ?1")?;
            stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
        };
        let outcome = papers::submit(
            &tx,
            uid,
            d.paper_id,
            &papers::NewVersion { content: &content, source: &d.source, figures: &figure_pairs },
            PaperMeta::from_front(&front),
        )?;
        crate::timestamp::submitted(&tx, &outcome, timestamp, &st2.cfg)?;
        tx.execute("DELETE FROM drafts WHERE id = ?1", [id])?;
        db::gc_blobs(&tx)?;
        let public_id = match &outcome {
            SubmitOutcome::Created { .. } => None,
            SubmitOutcome::Versioned { paper_id } | SubmitOutcome::MetaOnly { paper_id } => {
                papers::load(&tx, *paper_id)?.and_then(|p| p.public_id)
            }
        };
        tx.commit()?;
        Ok(Ok((outcome, public_id, false)))
    })
    .await?;
    if result.is_ok() {
        st.timestamp_notify.notify_one();
    }
    match result {
        Ok((_, public_id, true)) => {
            // Without an announced version the author no longer has access to it.
            let to = match public_id {
                Some(p) => format!("/p/{p}?notice=removed_self"),
                None => "/account?notice=removed_self".to_string(),
            };
            Ok(Redirect::to(&to).into_response())
        }
        Ok((SubmitOutcome::Created { paper_id }, _, _)) => Ok(Redirect::to(&format!("/s/{paper_id}?notice=submitted")).into_response()),
        Ok((SubmitOutcome::Versioned { paper_id }, public_id, _)) => {
            let to = match public_id {
                Some(p) => format!("/p/{p}?notice=revised"),
                None => format!("/s/{paper_id}?notice=submitted"),
            };
            Ok(Redirect::to(&to).into_response())
        }
        Ok((SubmitOutcome::MetaOnly { paper_id }, public_id, _)) => {
            let to = match public_id {
                Some(p) => format!("/p/{p}?notice=meta"),
                None => format!("/s/{paper_id}?notice=meta"),
            };
            Ok(Redirect::to(&to).into_response())
        }
        Err(diags) => {
            let ctx = Ctx::new(&st, Some(s));
            Ok((
                axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                layout::page(
                    &ctx,
                    "Cannot submit yet",
                    html! {
                        h1 { "Cannot submit yet" }
                        p { "Please fix the following and submit again. Your draft has been saved." }
                        (widgets::diag_list(&diags))
                        p { a.button href={ "/drafts/" (id) } { "Back to the editor" } }
                    },
                ),
            )
                .into_response())
        }
    }
}

pub async fn delete(State(st): State<AppState>, AuthUser(s): AuthUser, Path(id): Path<i64>, Form(f): Form<CsrfForm>) -> AppResult<Redirect> {
    s.check_csrf(&f.csrf)?;
    let uid = s.user.id;
    db::run(&st.db, move |c| {
        let n = c.execute("DELETE FROM drafts WHERE id = ?1 AND user_id = ?2", params![id, uid])?;
        if n == 0 {
            return Err(AppError::NotFound);
        }
        db::gc_blobs(c)?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to("/submit?notice=draft_deleted"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use tower::ServiceExt;

    #[test]
    fn source_must_list_the_submitter_once_in_any_position() {
        for (names, valid) in [
            ("Ada, Grace", true),
            ("Grace, Ada", true),
            ("Grace, Ada Lovelace", false),
            ("Ada, Ada", false),
        ] {
            let authors = names.split(", ").map(|n| format!("  - name: {n}")).collect::<Vec<_>>().join("\n");
            let source = format!("---\nauthors:\n{authors}\n---\n\nOur claim.");
            let front = doc::parse_source(&source).front.unwrap();
            let mut diags = Vec::new();
            check_byline(&front, "Ada", None, &mut diags);
            assert_eq!(!doc::has_errors(&diags), valid, "{names}");
        }
    }

    fn editor_pool() -> db::Pool {
        let pool = db::Pool::builder().max_size(1).build(r2d2_sqlite::SqliteConnectionManager::memory()).unwrap();
        {
            let mut c = pool.get().unwrap();
            c.pragma_update(None, "foreign_keys", true).unwrap();
            db::initialize_schema(&mut c).unwrap();
            c.execute_batch(
                "INSERT INTO users (id,name,created_at,endorsed_at) VALUES (1,'Ada',0,1);
                 INSERT INTO local_accounts(user_id,username,salt,password_hash) VALUES(1,'ada',X'00',X'00');",
            ).unwrap();
            c.execute(
                "INSERT INTO sessions VALUES (?1,1,'csrf',0,?2)",
                params![crate::web::auth::token_hash("session"), db::now() + 600],
            ).unwrap();
        }
        pool
    }

    #[tokio::test]
    async fn evidence_is_required_on_submit_and_revision_but_not_to_save_a_draft() {
        let pool = editor_pool();
        pool.get().unwrap().execute(
            "INSERT INTO drafts (id,user_id,source,created_at,updated_at) VALUES (1,1,'',0,0)", [],
        ).unwrap();
        let app = crate::web::router(AppState::new(Default::default(), pool.clone()).unwrap());
        let submit = async || {
            let req = Request::post("/drafts/1/submit")
                .header(header::COOKIE, "pp_session=session")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("csrf=csrf&rules_ok=1&license_ok=1")).unwrap();
            app.clone().oneshot(req).await.unwrap().status()
        };
        let sync = async |evidence: &str| {
            let source = format!("---\ntitle: Result\nauthors:\n  - name: Ada\ncategories:\n  primary: math.CO\nabstract: Summary.\n{evidence}\n---\n\nOur claim.");
            let payload = serde_json::json!({ "source": source, "bib": "" });
            let req = Request::post("/api/drafts/1/sync")
                .header(header::COOKIE, "pp_session=session")
                .header("x-csrf-token", "csrf")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(payload.to_string())).unwrap();
            let res = app.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            let body = axum::body::to_bytes(res.into_body(), 100_000).await.unwrap();
            let data: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(load_draft(&pool.get().unwrap(), 1, 1).unwrap().source, source);
            data["can_submit"].as_bool().unwrap()
        };
        for missing in [
            "", "evidence: []",
            "evidence:\n  - type: other\n    title: Check\n    description: '   '",
            "additional_evidence:\n  - type: other\n    title: Notes\n    url: https://example.org/notes",
        ] {
            assert!(!sync(missing).await);
            assert_eq!(submit().await, StatusCode::UNPROCESSABLE_ENTITY);
        }
        assert!(sync("evidence:\n  - type: other\n    title: Check\n    description: We enumerated all graphs on four vertices.").await);
        assert_eq!(submit().await, StatusCode::SEE_OTHER);
        pool.get().unwrap().execute_batch(
            "UPDATE papers SET state = 'announced', public_id = 'pp:20261212:0001', announced_at = 1;
             UPDATE paper_versions SET announced_at = 1;
             INSERT INTO drafts (id,user_id,paper_id,source,created_at,updated_at) VALUES (1,1,1,'',0,0);",
        ).unwrap();
        assert!(!sync("evidence: []").await);
        assert_eq!(submit().await, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(sync("evidence:\n  - type: code\n    title: Check\n    url: https://example.org/code").await);
        assert_eq!(submit().await, StatusCode::SEE_OTHER);
    }

    #[tokio::test]
    async fn submission_requires_the_declaration_only_with_coauthors() {
        let pool = editor_pool();
        {
            let c = pool.get().unwrap();
            for (id, coauthor) in [(1, "  - name: Grace\n"), (2, "")] {
                let source = format!("---\ntitle: Result {id}\nauthors:\n{coauthor}  - name: Ada\ncategories:\n  primary: math.CO\nabstract: Our result.\nevidence:\n  - type: data\n    title: Results\n    url: https://example.org/data\n---\n\nOur claim.\n");
                c.execute("INSERT INTO drafts (id,user_id,source,created_at,updated_at) VALUES (?1,1,?2,0,0)", params![id, source]).unwrap();
            }
        }
        let app = crate::web::router(AppState::new(Default::default(), pool).unwrap());
        for (id, declaration, expected) in [
            (1, "", StatusCode::UNPROCESSABLE_ENTITY),
            (1, "&authors_agreed=0", StatusCode::UNPROCESSABLE_ENTITY),
            (1, "&authors_agreed=1", StatusCode::SEE_OTHER),
            (2, "", StatusCode::SEE_OTHER),
        ] {
            let req = Request::post(format!("/drafts/{id}/submit"))
                .header(header::COOKIE, "pp_session=session")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!("csrf=csrf&rules_ok=1&license_ok=1{declaration}")))
                .unwrap();
            let response = app.clone().oneshot(req).await.unwrap();
            assert_eq!(response.status(), expected, "draft {id}, declaration {declaration:?}");
            if expected == StatusCode::UNPROCESSABLE_ENTITY {
                let body = axum::body::to_bytes(response.into_body(), 100_000).await.unwrap();
                assert!(std::str::from_utf8(&body).unwrap().contains("provided them with the privacy notice"));
            }
        }
    }
}
