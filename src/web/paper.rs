//! The announcement page and actions on an announcement.

use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::{Form, Json};
use maud::{PreEscaped, html};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;

use super::AppState;
use super::auth::{AuthUser, MaybeUser, Session};
use super::layout::{self, Ctx, Opts};
use super::listing::NoticeQ;
use super::widgets;
use crate::db::{self, now};
use crate::doc::render::{FigureRef, Math};
use crate::doc::validate::{self, Input};
use crate::doc::{self, Evidence, PaperMeta, RelatedPublication};
use crate::error::{AppError, AppResult};
use crate::papers::{self, Paper, Version};
use crate::util;

fn parse_id(s: &str) -> Option<(String, Option<i64>)> {
    crate::ids::parse(s)
}

struct LinkedByline {
    researcher_id: i64,
    orcid: Option<String>,
}

struct Loaded {
    timestamps: HashMap<i64, crate::timestamp::Status>,
    paper: Paper,
    versions: Vec<Version>,
    is_author: bool,
    /// The viewer is an administrator, who can read and review pending versions.
    is_admin: bool,
    /// A new announcement whose submitter's endorsement is revoked.
    submitter_revoked: bool,
    mine: bool,
    /// When authors had their names removed from every version.
    names_removed: Vec<i64>,
    public_bylines: HashMap<(i64, i64), LinkedByline>,
}

impl Loaded {
    /// Whether the viewer can see versions that are not announced yet.
    fn sees_pending(&self) -> bool {
        self.is_author || self.is_admin
    }
}

fn load_full(c: &Connection, paper: Paper, viewer: Option<&Session>) -> rusqlite::Result<Loaded> {
    let versions = papers::versions(c, paper.id)?;
    let timestamps = crate::timestamp::for_paper(c, paper.id)?;
    let is_author = match viewer {
        Some(s) => papers::is_author(c, paper.id, s.user.id)?,
        None => false,
    };
    let mine = match viewer {
        Some(s) => c
            .query_row("SELECT 1 FROM interests WHERE user_id = ?1 AND paper_id = ?2", params![s.user.id, paper.id], |_| Ok(()))
            .optional()?
            .is_some(),
        None => false,
    };
    let mut st = c.prepare("SELECT created_at FROM paper_events WHERE paper_id = ?1 AND kind = 'author_removed' ORDER BY created_at")?;
    let names_removed = st.query_map([paper.id], |r| r.get(0))?.collect::<Result<_, _>>()?;
    let is_admin = viewer.is_some_and(|s| s.user.is_admin);
    let submitter_revoked = paper.public_id.is_none()
        && c.query_row(
            "SELECT 1 FROM users WHERE id = ?1 AND endorsement_revoked_at IS NOT NULL",
            [paper.submitter_id],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    let mut links = c.prepare(&format!(
        "SELECT v.id, va.position, va.researcher_id, {} FROM paper_versions v
         JOIN version_authors va ON va.version_id = v.id
         WHERE v.paper_id = ?1 AND v.announced_at IS NOT NULL AND va.researcher_id IS NOT NULL",
        papers::PUBLIC_ORCID))?;
    let public_bylines = links.query_map([paper.id], |r| {
        let byline = LinkedByline { researcher_id: r.get(2)?, orcid: r.get(3)? };
        Ok(((r.get(0)?, r.get(1)?), byline))
    })?.collect::<Result<_, _>>()?;
    Ok(Loaded { timestamps, public_bylines, paper, versions, is_author, is_admin, submitter_revoked, mine, names_removed })
}

fn require_author(l: &Loaded) -> AppResult<()> {
    if l.is_author { Ok(()) } else { Err(AppError::forbidden("Only authors linked to this announcement can do this.")) }
}

async fn load_by_public(st: &AppState, public_id: String, viewer: Option<Session>) -> AppResult<(Loaded, Option<Session>)> {
    let v2 = viewer.clone();
    let res = db::run(&st.db, move |c| {
        let tx = c.transaction()?;
        let Some(p) = papers::load_public(&tx, &public_id)? else {
            let gone: Option<(i64, bool)> = tx
                .query_row("SELECT deleted_at, by_admin FROM tombstones WHERE public_id = ?1", [&public_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            return Ok(Err(gone));
        };
        Ok(Ok(load_full(&tx, p, v2.as_ref())?))
    })
    .await?;
    match res {
        Ok(l) => Ok((l, viewer)),
        Err(Some((at, false))) => Err(AppError::Conflict(format!("This announcement was deleted by its authors on {}.", util::fmt_date(at)))),
        Err(Some((at, true))) => Err(AppError::Conflict(format!(
            "This announcement was deleted by the administrators on {} because it broke the rules.",
            util::fmt_date(at)
        ))),
        Err(None) => Err(AppError::NotFound),
    }
}

async fn load_by_internal(st: &AppState, paper_id: i64, viewer: Option<Session>) -> AppResult<(Loaded, Option<Session>)> {
    let v2 = viewer.clone();
    let l = db::run(&st.db, move |c| {
        let tx = c.transaction()?;
        let p = papers::load(&tx, paper_id)?.ok_or(AppError::NotFound)?;
        Ok(load_full(&tx, p, v2.as_ref())?)
    })
    .await?;
    Ok((l, viewer))
}

pub struct RenderedVersion {
    pub title_html: String,
    pub abstract_html: String,
    pub body_html: String,
}

pub fn render_version(st: &AppState, v: &Version, meta: &PaperMeta, figures: &HashMap<String, FigureRef>) -> RenderedVersion {
    let front = doc::assemble(&v.content, meta);
    let checked = validate::check(&Input {
        front: &front,
        body: &v.content.body,
        bib: &v.content.bib,
        figures,
        limits: &st.cfg.limits,
    });
    RenderedVersion { title_html: checked.title_html, abstract_html: checked.abstract_html, body_html: checked.body_html }
}

pub async fn show(State(st): State<AppState>, MaybeUser(s): MaybeUser, Path(id): Path<String>, axum::extract::Query(q): axum::extract::Query<NoticeQ>) -> AppResult<Response> {
    let (public_id, want) = parse_id(&id).ok_or(AppError::NotFound)?;
    // One address per announcement: lenient spellings redirect to the canonical one.
    let canonical = format!("{public_id}{}", want.map(|v| format!("v{v}")).unwrap_or_default());
    if id != canonical {
        return Ok(Redirect::permanent(&format!("/p/{canonical}")).into_response());
    }
    let (l, s) = match load_by_public(&st, public_id.clone(), s).await {
        Err(AppError::Conflict(msg)) => {
            return Ok((StatusCode::GONE, layout::error_page(StatusCode::GONE, &msg)).into_response());
        }
        other => other?,
    };
    let idx = match want {
        Some(n) => l.versions.iter().position(|v| v.version == n && (v.announced_at.is_some() || l.sees_pending())).ok_or(AppError::NotFound)?,
        None => l.versions.iter().rposition(|v| v.announced_at.is_some()).ok_or(AppError::NotFound)?,
    };
    let vid = l.versions[idx].id;
    let figures = db::run(&st.db, move |c| Ok(papers::figures(c, vid)?)).await?;
    let ctx = Ctx::new(&st, s).with_notice(q.notice.as_deref());
    Ok(paper_page(&st, &ctx, &l, idx, &figures).into_response())
}

pub async fn pending(State(st): State<AppState>, AuthUser(s): AuthUser, Path(paper_id): Path<i64>, axum::extract::Query(q): axum::extract::Query<NoticeQ>) -> AppResult<Html<String>> {
    let (l, s) = load_by_internal(&st, paper_id, Some(s)).await?;
    if !l.sees_pending() {
        require_author(&l)?;
    }
    let idx = l.versions.len().checked_sub(1).ok_or(AppError::NotFound)?;
    let vid = l.versions[idx].id;
    let figures = db::run(&st.db, move |c| Ok(papers::figures(c, vid)?)).await?;
    let ctx = Ctx::new(&st, s).with_notice(q.notice.as_deref());
    Ok(paper_page(&st, &ctx, &l, idx, &figures))
}

fn paper_page(st: &AppState, ctx: &Ctx, l: &Loaded, idx: usize, figures: &HashMap<String, FigureRef>) -> Html<String> {
    let p = &l.paper;
    let v = &l.versions[idx];
    let pending_meta = v.pending_meta.as_ref().map(|changes| changes.apply(&p.meta));
    let meta = pending_meta.as_ref().unwrap_or(&p.meta);
    let r = render_version(st, v, meta, figures);
    let math = Math::new(&v.content.macros);
    let latest = l.versions.last().unwrap();
    let pending = latest.announced_at.is_none();
    let latest_announced = l.versions.iter().rposition(|v| v.announced_at.is_some());
    let is_latest_announced = latest_announced == Some(idx);
    let display_id = match &p.public_id {
        Some(pid) => format!("{pid}v{}", v.version),
        None => "pending".to_string(),
    };
    let link_base = match &p.public_id {
        Some(pid) => format!("/p/{pid}"),
        None => format!("/s/{}", p.id),
    };
    let (slot, deadline) = crate::announce::announcement_for(st, latest.submitted_at);
    let status = crate::announce::Status::of(st.cfg.announce.review, latest.review.as_deref(), l.submitter_revoked);
    // As on arXiv, an edit after the deadline moves it to a later announcement.
    let held = matches!(status, crate::announce::Status::Held | crate::announce::Status::SubmitterRevoked);
    let edit_note = (deadline > now() && !held)
        .then(|| format!(" Editing it after {} moves it to a later announcement.", util::fmt_datetime(deadline)));
    let title_plain = doc::render::plain_text(&v.content.title);
    let summary = widgets::Summary {
        evidence: &v.content.evidence,
        later_evidence: &meta.additional_evidence,
        publications: &meta.related_publications,
        collab_status: &meta.collaboration_status,
        collab_text: Some(&meta.collaboration_text),
    };

    let body = html! {
        @if pending && l.is_admin {
            // Decisions are made on the pending version's own page.
            @if idx == l.versions.len() - 1 {
                (super::admin::review_box(ctx, latest.id, latest.submitted_at, latest.review_revision, status))
            } @else if !l.is_author {
                div.banner { "Version " (latest.version) " is pending (" (status.label()) "). " a href={ "/s/" (p.id) } { "Review it" } "." }
            }
        }
        @if p.state == "announced" && ctx.user().is_some_and(|u| u.is_admin || (l.is_author && p.submitter_id == Some(u.id))) {
            p.small { a href={ (link_base) "/claims" } { "Manage co-author links" } }
        }
        @if pending && l.is_author {
            div.banner.pending {
                @if p.public_id.is_none() {
                    strong { "Not yet announced." }
                    " Only the authors and the administrators can see this page. " (status.for_authors(slot)) (edit_note.clone().unwrap_or_default())
                } @else {
                    strong { "Version " (latest.version) " is pending." }
                    " " (status.for_authors(slot)) (edit_note.clone().unwrap_or_default()) " "
                    @if idx != l.versions.len() - 1 { a href={ "/s/" (p.id) } { "Preview it" } "." }
                }
                div.actions {
                    form.inline method="post" action={ "/s/" (p.id) "/revise" } { (ctx.csrf_field()) button type="submit" { "Edit pending version" } }
                    form.inline method="post" action={ "/s/" (p.id) "/cancel" } data-confirm="Withdraw the pending submission?" {
                        (ctx.csrf_field()) button.danger type="submit" { "Withdraw" }
                    }
                }
            }
        }
        @if p.state == "retracted" {
            div.banner.retracted {
                strong { "Retracted" } " on " (util::fmt_date(p.retracted_at.unwrap_or(0)))
                @if p.retracted_by_admin { " by the administrators." } @else { " by the authors." }
                @if let Some(reason) = &p.retraction_reason { div.reason { (reason) } }
            }
        }
        @if !is_latest_announced && v.announced_at.is_some() {
            div.banner { "You are viewing version " (v.version) ". " a href=(link_base) { "See the latest version" } "." }
        }
        article.paper {
            div.paper-meta {
                span.pid { (display_id) }
                (widgets::categories(&meta.primary_category, &meta.secondary_categories))
                @if let Some(pid) = &p.public_id {
                    span.right { (widgets::interest_button(ctx, p.id, pid, p.interest_count, l.mine)) }
                }
            }
            h1.paper-title { (PreEscaped(&r.title_html)) }
            div.paper-authors {
                @for (i, a) in v.content.authors.iter().enumerate() {
                    @if i > 0 { ", " }
                    @let linked = l.public_bylines.get(&(v.id, i as i64));
                    (widgets::author(&a.name, linked.map(|b| b.researcher_id)))
                    @if st.cfg.orcid.enabled {
                        @if let Some(id) = linked.and_then(|b| b.orcid.as_deref()) {
                            " " (widgets::orcid_link(id, ctx.dev))
                        }
                    }
                }
            }
            @match l.names_removed.as_slice() {
                [] => {},
                [at] => p.removed-note { "An author’s name was removed at their request on " (util::fmt_date(*at)) "." },
                many => p.removed-note { "The names of " (many.len()) " authors were removed at their request." },
            }
            div.paper-dates {
                @match v.announced_at {
                    Some(a) => span title=(util::fmt_datetime(a)) {
                        @if v.version > 1 { "Version " (v.version) ", announced " } @else { "Announced " }
                        (util::fmt_date(a))
                    },
                    None => span title=(util::fmt_datetime(v.submitted_at)) { "Submitted " (util::fmt_date(v.submitted_at)) },
                }
                @if let Some(pid) = &p.public_id { " · " a href={ "/p/" (pid) "/cite.bib" } title="BibTeX citation" { "Cite" } }
                @if l.is_author && p.public_id.is_some() { " · " a href={ (link_base) "/manage" } { "Edit" } }
            }
            (widgets::paper_summary(&math, &summary))
            // The abstract, the text, then the details.
            div.paper-body {
                section.abstract {
                    h2 { "Abstract" }
                    (PreEscaped(&r.abstract_html))
                }
                section.results {
                    (PreEscaped(&r.body_html))
                }
                section.paper-more aria-label="Details" {
                    dl.facts {
                        @if !summary.evidence.is_empty() || !summary.later_evidence.is_empty() {
                            dt { "Evidence" }
                            dd { (widgets::evidence_list(&math, summary.evidence, summary.later_evidence)) }
                        }
                        @if !summary.publications.is_empty() {
                            dt { "Publications" }
                            dd { (widgets::related_list(summary.publications)) }
                        }
                        @if doc::in_vocab(doc::MANUSCRIPT_STATUSES, &meta.manuscript_status) {
                            dt { "Manuscript" } dd { (doc::label(doc::MANUSCRIPT_STATUSES, &meta.manuscript_status)) }
                        }
                        dt { "Versions" }
                        dd.versions {
                            @for (i, ver) in l.versions.iter().filter(|ver| ver.announced_at.is_some() || l.sees_pending()).enumerate() {
                                @if i > 0 { " · " }
                                span.version.current[ver.id == v.id] title={ "SHA-256 " (ver.digest) } {
                                    @match &p.public_id {
                                        Some(pid) if ver.announced_at.is_some() => a href={ "/p/" (pid) "v" (ver.version) } { "v" (ver.version) },
                                        _ => span { "v" (ver.version) },
                                    }
                                    " "
                                    @match ver.announced_at {
                                        Some(a) => (util::fmt_date(a)),
                                        None => span.muted { "pending" },
                                    }
                                }
                            }
                        }
                        @if let Some(stamp) = l.timestamps.get(&v.id) {
                            dt { "Submitted" }
                            dd.submitted {
                                time datetime=(util::fmt_rfc3339(v.submitted_at)) { (util::fmt_datetime(v.submitted_at)) }
                                details.timestamp {
                                    summary.muted { "DFN timestamp" }
                                    @if let Some(at) = stamp.at {
                                        @let name = crate::timestamp::receipt_filename(p.public_id.as_deref(), p.id, v.version);
                                        "Signed " time datetime=(util::fmt_rfc3339(at)) { (util::fmt_datetime(at)) }
                                        " · " a href={ "/receipt/" (stamp.id) @if p.public_id.is_some() { "/" (name) } }
                                            download=(name) { "Download receipt (ZIP)" }
                                    } @else if stamp.blocked || !st.cfg.timestamps_enabled() {
                                        "Unavailable. The administrator can retry the request."
                                    } @else {
                                        "Pending"
                                    }
                                    @if l.is_author || l.is_admin {
                                        form method="post" action={ "/receipt/" (stamp.id) "/remove" }
                                            data-confirm="Remove the timestamp or pending request for this version? Downloaded copies will still exist." {
                                            (ctx.csrf_field())
                                            button.link.small type="submit" {
                                                @if stamp.at.is_some() { "Remove receipt" } @else { "Cancel request" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        @if let Some(name) = &v.submitter_name {
                            dt { "Submitted by" }
                            dd {
                                (widgets::author(name, v.submitter_researcher_id.filter(|_| v.announced_at.is_some())))
                                @if l.versions.iter().filter(|ver| ver.announced_at.is_some() || l.sees_pending()).count() > 1 {
                                    " " span.muted { "(version " (v.version) ")" }
                                }
                            }
                        }
                        @if !meta.msc.is_empty() {
                            dt { "MSC2020" }
                            dd {
                                ul.msc {
                                    @for c in &meta.msc {
                                        li {
                                            a href={ "/feed?range=all&msc=" (util::urlencode(c)) } { (c) }
                                            " " span.muted { (widgets::msc_name(c)) }
                                        }
                                    }
                                }
                            }
                        }
                        @if !meta.keywords.is_empty() {
                            dt { "Keywords" }
                            dd {
                                @for (i, k) in meta.keywords.iter().enumerate() {
                                    @if i > 0 { ", " }
                                    a href={ "/feed?range=all&keyword=" (util::urlencode(&papers::normalize_keyword(k))) } { (k) }
                                }
                            }
                        }
                        dt { "AI use" }
                        dd {
                            (doc::label(doc::AI_STATUSES, &v.content.ai_disclosure.status))
                            @if let Some(d) = &v.content.ai_disclosure.description { div { (widgets::inline_math(&math, d)) } }
                        }
                        @if let Some(pid) = &p.public_id {
                            dt { "License" }
                            dd {
                                a href=(doc::LICENSE_URL) rel="license" { (doc::LICENSE_NAME) }
                                "; metadata " a href=(doc::METADATA_LICENSE_URL) { (doc::METADATA_LICENSE_NAME) }
                            }
                            dt { "Source" }
                            dd {
                                a href={ "/p/" (pid) "v" (v.version) "/source.md" } { "source.md" }
                                @if !v.content.bib.trim().is_empty() {
                                    " · " a href={ "/p/" (pid) "v" (v.version) "/references.bib" } { "references.bib" }
                                }
                            }
                            @if ctx.user().is_some_and(|u| u.is_admin) {
                                dt { "Admin" }
                                dd { a href={ "/admin?p=" (pid) "#announcements" } { "Retract or delete" } }
                            }
                        }
                    }
                }
            }
        }
    };
    layout::page_with(
        ctx,
        &title_plain,
        Opts { noindex: p.public_id.is_none() || p.state == "retracted", ..Default::default() },
        body,
    )
}

// ---------------------------------------------------------------------------
// Source downloads

async fn version_for_download(st: &AppState, id: &str) -> AppResult<(Paper, Version)> {
    let (public_id, want) = parse_id(id).ok_or(AppError::NotFound)?;
    db::run(&st.db, move |c| {
        let p = papers::load_public(c, &public_id)?.ok_or(AppError::NotFound)?;
        let vs = papers::versions(c, p.id)?;
        let v = match want {
            Some(n) => vs.into_iter().find(|v| v.version == n && v.announced_at.is_some()),
            None => vs.into_iter().rev().find(|v| v.announced_at.is_some()),
        }
        .ok_or(AppError::NotFound)?;
        Ok((p, v))
    })
    .await
}

fn text_response(body: String, mime: &'static str, filename: &str) -> Response {
    let mut res = body.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    if let Ok(v) = HeaderValue::from_str(&format!("inline; filename=\"{filename}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=300"));
    res
}

pub async fn source_md(State(st): State<AppState>, Path(id): Path<String>) -> AppResult<Response> {
    let (p, v) = version_for_download(&st, &id).await?;
    if doc::has_author_orcid_fields(&v.source) {
        return Err(AppError::NotFound);
    }
    Ok(text_response(v.source, "text/markdown; charset=utf-8", &format!("{}v{}.md", crate::ids::file_stem(&p.public_id.unwrap_or_default()), v.version)))
}

pub async fn source_bib(State(st): State<AppState>, Path(id): Path<String>) -> AppResult<Response> {
    let (_, v) = version_for_download(&st, &id).await?;
    Ok(text_response(v.content.bib, "text/plain; charset=utf-8", "references.bib"))
}

/// Prepares text for a braced BibTeX field: keeps balanced braces (as in
/// `$\mathsf{AC}^0$`), drops unbalanced ones, and escapes LaTeX specials
/// outside math.
fn bib_escape(s: &str) -> String {
    let mut depth = 0i32;
    let balanced = s.chars().all(|c| {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        depth >= 0
    }) && depth == 0;
    let mut out = String::with_capacity(s.len());
    let (mut in_math, mut escaped) = (false, false);
    for c in s.chars() {
        if escaped {
            out.push(c);
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '$' => in_math = !in_math,
            '{' | '}' if !balanced => continue,
            '%' | '&' | '#' if !in_math => out.push('\\'),
            _ => {}
        }
        out.push(c);
    }
    out
}

pub async fn cite_bib(State(st): State<AppState>, Path(id): Path<String>) -> AppResult<Response> {
    let (p, v) = version_for_download(&st, &id).await?;
    let pid = p.public_id.unwrap_or_default();
    let authors: Vec<String> = v
        .content
        .authors
        .iter()
        .map(|a| match a.name.rsplit_once(' ') {
            Some((given, last)) => format!("{}, {}", bib_escape(last), bib_escape(given)),
            None => bib_escape(&a.name),
        })
        .collect();
    let year = util::ts(p.announced_at.unwrap_or(0)).format("%Y");
    let bib = format!(
        "@misc{{{pid},\n  title        = {{{}}},\n  author       = {{{}}},\n  year         = {{{year}}},\n  howpublished = {{prepaper.org, {pid}v{}}},\n  url          = {{{}/p/{pid}}},\n  note         = {{Research announcement, {}}}\n}}\n",
        bib_escape(&v.content.title),
        authors.join(" and "),
        v.version,
        st.cfg.base_url,
        util::fmt_date(p.announced_at.unwrap_or(0)),
    );
    Ok(text_response(bib, "text/plain; charset=utf-8", &format!("{}.bib", crate::ids::file_stem(&pid))))
}

// ---------------------------------------------------------------------------
// Interest

#[derive(Deserialize)]
pub struct CsrfForm {
    csrf: String,
}

pub async fn remove_receipt(
    State(st): State<AppState>, AuthUser(s): AuthUser, Path(id): Path<String>, Form(f): Form<CsrfForm>,
) -> AppResult<Redirect> {
    s.check_csrf(&f.csrf)?;
    let back = db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        let (pid, public, version) = tx.query_row(
            "SELECT p.id, CASE WHEN v.announced_at IS NOT NULL THEN p.public_id END, v.version
             FROM timestamps t JOIN paper_versions v ON v.id=t.version_id JOIN papers p ON p.id=v.paper_id
             WHERE t.receipt_id=?1", [&id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, i64>(2)?))
        ).optional()?.ok_or(AppError::NotFound)?;
        if !s.user.is_admin { papers::require_author(&tx, pid, s.user.id)?; }
        tx.execute("DELETE FROM timestamps WHERE receipt_id = ?1", [&id])?;
        tx.commit()?;
        Ok(public.map_or_else(|| format!("/s/{pid}"), |p| format!("/p/{p}v{version}")))
    }).await?;
    Ok(Redirect::to(&back))
}

pub async fn interest(
    State(st): State<AppState>,
    AuthUser(s): AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(f): Form<CsrfForm>,
) -> AppResult<Response> {
    s.check_csrf(&f.csrf)?;
    let (public_id, _) = parse_id(&id).ok_or(AppError::NotFound)?;
    let uid = s.user.id;
    let pid2 = public_id.clone();
    let (on, count) = db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        let p = papers::load_public(&tx, &pid2)?.ok_or(AppError::NotFound)?;
        let removed = tx.execute("DELETE FROM interests WHERE user_id = ?1 AND paper_id = ?2", params![uid, p.id])?;
        if removed == 0 {
            tx.execute("INSERT INTO interests (user_id, paper_id, created_at) VALUES (?1, ?2, ?3)", params![uid, p.id, now()])?;
        }
        let count: i64 = tx.query_row("SELECT interest_count FROM papers WHERE id = ?1", [p.id], |r| r.get(0))?;
        tx.commit()?;
        Ok((removed == 0, count))
    })
    .await?;
    let wants_json = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).is_some_and(|a| a.contains("application/json"));
    if wants_json {
        return Ok(Json(serde_json::json!({ "on": on, "count": count })).into_response());
    }
    let back = headers
        .get(header::REFERER)
        .and_then(|v| v.to_str().ok())
        .and_then(|r| url::Url::parse(r).ok())
        .filter(|u| st.cfg.base_url.starts_with(&format!("{}://{}", u.scheme(), u.host_str().unwrap_or(""))))
        .map(|u| format!("{}{}", u.path(), u.query().map(|q| format!("?{q}")).unwrap_or_default()))
        .unwrap_or_else(|| format!("/p/{public_id}"));
    Ok(Redirect::to(&util::safe_next(Some(&back))).into_response())
}

// ---------------------------------------------------------------------------
// Author actions

async fn resolve_for_author(st: &AppState, key: PaperKey, s: Session) -> AppResult<(Loaded, Session)> {
    let (l, s) = match key {
        PaperKey::Public(id) => {
            let (public_id, _) = parse_id(&id).ok_or(AppError::NotFound)?;
            load_by_public(st, public_id, Some(s)).await?
        }
        PaperKey::Internal(id) => load_by_internal(st, id, Some(s)).await?,
    };
    require_author(&l)?;
    Ok((l, s.unwrap()))
}

enum PaperKey {
    Public(String),
    Internal(i64),
}

fn paper_link(p: &Paper) -> String {
    match &p.public_id {
        Some(pid) => format!("/p/{pid}"),
        None => format!("/s/{}", p.id),
    }
}

pub async fn revise(State(st): State<AppState>, AuthUser(s): AuthUser, Path(id): Path<String>, Form(f): Form<CsrfForm>) -> AppResult<Redirect> {
    s.check_csrf(&f.csrf)?;
    let key = match id.parse::<i64>() {
        Ok(n) => PaperKey::Internal(n),
        Err(_) => PaperKey::Public(id),
    };
    let (l, s) = resolve_for_author(&st, key, s).await?;
    if l.paper.state == "retracted" {
        return Err(AppError::bad("A retracted announcement cannot be revised."));
    }
    let uid = s.user.id;
    let draft_id = db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        papers::require_author(&tx, l.paper.id, uid)?;
        if let Some(id) = tx
            .query_row("SELECT id FROM drafts WHERE user_id = ?1 AND paper_id = ?2", params![uid, l.paper.id], |r| r.get::<_, i64>(0))
            .optional()?
        {
            return Ok(id);
        }
        let paper = papers::load(&tx, l.paper.id)?.ok_or(AppError::NotFound)?;
        if paper.state == "retracted" {
            return Err(AppError::bad("A retracted announcement cannot be revised."));
        }
        let v = papers::versions(&tx, paper.id)?.pop().ok_or(AppError::NotFound)?;
        let did = papers::draft_from_version(&tx, uid, &paper, &v)?;
        tx.commit()?;
        Ok(did)
    })
    .await?;
    Ok(Redirect::to(&format!("/drafts/{draft_id}")))
}

pub async fn cancel_pending(State(st): State<AppState>, AuthUser(s): AuthUser, Path(paper_id): Path<i64>, Form(f): Form<CsrfForm>) -> AppResult<Redirect> {
    s.check_csrf(&f.csrf)?;
    let (l, s) = resolve_for_author(&st, PaperKey::Internal(paper_id), s).await?;
    let uid = s.user.id;
    let link = l.paper.public_id.as_ref().map(|p| format!("/p/{p}?notice=cancelled"));
    db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        papers::require_author(&tx, paper_id, uid)?;
        if !papers::cancel_pending(&tx, paper_id)? {
            return Err(AppError::bad("There is no pending version to withdraw."));
        }
        db::activity(&tx, uid, "withdrew_pending", &format!("paper {paper_id}"))?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to(&link.unwrap_or_else(|| "/account?notice=cancelled".into())))
}

#[derive(Deserialize)]
pub struct RetractForm {
    csrf: String,
    reason: String,
    confirm: Option<String>,
}

pub async fn retract(State(st): State<AppState>, AuthUser(s): AuthUser, Path(id): Path<String>, Form(f): Form<RetractForm>) -> AppResult<Redirect> {
    s.check_csrf(&f.csrf)?;
    let reason = f.reason.trim().to_string();
    if reason.is_empty() || reason.chars().count() > 1000 {
        return Err(AppError::bad("Please give a reason for the retraction (up to 1000 characters)."));
    }
    if f.confirm.is_none() {
        return Err(AppError::bad("Please tick the confirmation box."));
    }
    let (l, s) = resolve_for_author(&st, PaperKey::Public(id), s).await?;
    if l.paper.public_id.is_none() {
        return Err(AppError::bad("Pending submissions can be withdrawn instead."));
    }
    let pid = l.paper.id;
    let uid = s.user.id;
    db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        papers::require_author(&tx, pid, uid)?;
        papers::retract(&tx, pid, &reason, false)?;
        db::activity(&tx, uid, "retracted", &format!("paper {pid}"))?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to(&format!("{}?notice=retracted", paper_link(&l.paper))))
}

// ---------------------------------------------------------------------------
// Managing unversioned metadata

pub async fn manage(State(st): State<AppState>, AuthUser(s): AuthUser, Path(id): Path<String>, axum::extract::Query(q): axum::extract::Query<NoticeQ>) -> AppResult<Html<String>> {
    let (l, s) = resolve_for_author(&st, PaperKey::Public(id), s).await?;
    let ctx = Ctx::new(&st, Some(s)).with_notice(q.notice.as_deref());
    let e = EditState::from_meta(&l.paper.meta);
    Ok(manage_page(&ctx, &l, &e, &[]))
}

/// What the Edit form holds: the stored metadata on first view, or what
/// was submitted when it has to be shown again with errors.
#[derive(Default)]
struct EditState {
    manuscript_status: String,
    collaboration_status: String,
    collaboration_text: String,
    keywords: String,
    msc: String,
    /// Cross-list categories, one menu each.
    secondary: Vec<String>,
    /// The stored items as edited, in stored order.
    evidence: Vec<Evidence>,
    related: Vec<RelatedPublication>,
    /// Indexes of stored items to remove on save.
    remove_evidence: Vec<usize>,
    remove_related: Vec<usize>,
    /// A new item; added on save if any of its text fields is filled in.
    new_evidence: Evidence,
    new_related: RelatedPublication,
}

const NEW_EVIDENCE_KIND: &str = "verification";
const NEW_RELATED_KIND: &str = "arxiv";

fn blank_evidence() -> Evidence {
    Evidence { kind: NEW_EVIDENCE_KIND.into(), ..Default::default() }
}

fn blank_related() -> RelatedPublication {
    RelatedPublication { kind: NEW_RELATED_KIND.into(), ..Default::default() }
}

/// Identifies the stored metadata the form was made from, so that a save
/// cannot apply item edits and removals to items someone else has changed.
fn meta_stamp(m: &PaperMeta) -> String {
    let json = serde_json::to_string(m).unwrap_or_default();
    util::sha256_hex(json.as_bytes())[..16].to_string()
}

impl EditState {
    fn from_meta(m: &PaperMeta) -> Self {
        EditState {
            manuscript_status: m.manuscript_status.clone(),
            collaboration_status: m.collaboration_status.clone(),
            collaboration_text: m.collaboration_text.clone(),
            keywords: m.keywords.join(", "),
            msc: m.msc.join(", "),
            secondary: m.secondary_categories.clone(),
            evidence: m.additional_evidence.clone(),
            related: m.related_publications.clone(),
            new_evidence: blank_evidence(),
            new_related: blank_related(),
            ..Default::default()
        }
    }

    /// From the submitted fields. A stored item's fields are named
    /// `evidence_{i}_title` and so on, the new item's `evidence_title`; the
    /// checkboxes repeat their name.
    fn from_form(fields: &[(String, String)], stored: &PaperMeta) -> Self {
        let get = |k: &str| fields.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let text = |k: &str| get(k).unwrap_or_default();
        let opt = |k: &str| get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let indexes = |k: &str| fields.iter().filter(|(n, _)| n == k).filter_map(|(_, v)| v.parse().ok()).collect();
        // An item whose fields were not sent stays as it was.
        let evidence = |p: &str, was: &Evidence| {
            if get(&format!("{p}_title")).is_none() {
                return was.clone();
            }
            Evidence {
                kind: get(&format!("{p}_type")).unwrap_or_else(|| was.kind.clone()),
                title: text(&format!("{p}_title")).trim().to_string(),
                url: opt(&format!("{p}_url")),
                commit: opt(&format!("{p}_commit")),
                swhid: opt(&format!("{p}_swhid")),
                description: opt(&format!("{p}_description")),
                added: was.added.clone(),
            }
        };
        let related = |p: &str, was: &RelatedPublication| {
            if get(&format!("{p}_citation")).is_none() {
                return was.clone();
            }
            RelatedPublication {
                kind: get(&format!("{p}_type")).unwrap_or_else(|| was.kind.clone()),
                citation: text(&format!("{p}_citation")).trim().to_string(),
                url: opt(&format!("{p}_url")),
                identifier: opt(&format!("{p}_identifier")),
            }
        };
        EditState {
            manuscript_status: text("manuscript_status"),
            collaboration_status: text("collaboration_status"),
            collaboration_text: text("collaboration_text"),
            keywords: text("keywords"),
            msc: text("msc"),
            secondary: fields.iter().filter(|(n, x)| n == "secondary" && !x.is_empty()).fold(Vec::new(), |mut v, (_, x)| {
                if !v.contains(x) {
                    v.push(x.clone());
                }
                v
            }),
            evidence: stored.additional_evidence.iter().enumerate().map(|(i, e)| evidence(&format!("evidence_{i}"), e)).collect(),
            related: stored.related_publications.iter().enumerate().map(|(i, r)| related(&format!("related_{i}"), r)).collect(),
            remove_evidence: indexes("remove_evidence"),
            remove_related: indexes("remove_related"),
            new_evidence: evidence("evidence", &blank_evidence()),
            new_related: related("related", &blank_related()),
        }
    }

    fn has_new_evidence(&self) -> bool {
        let e = &self.new_evidence;
        !e.title.is_empty() || e.url.is_some() || e.commit.is_some() || e.swhid.is_some() || e.description.is_some()
    }

    fn has_new_related(&self) -> bool {
        let r = &self.new_related;
        !r.citation.is_empty() || r.url.is_some() || r.identifier.is_some()
    }

    /// The metadata after saving.
    fn apply(&self, old: &PaperMeta) -> PaperMeta {
        let mut m = old.clone();
        if !self.manuscript_status.is_empty() {
            m.manuscript_status = self.manuscript_status.clone();
        }
        if !self.collaboration_status.is_empty() {
            m.collaboration_status = self.collaboration_status.clone();
        }
        m.collaboration_text = self.collaboration_text.trim().to_string();
        m.keywords = split_list(&self.keywords);
        m.msc = crate::msc::split(&self.msc);
        m.secondary_categories = self.secondary.clone();
        m.additional_evidence = kept(&self.evidence, &self.remove_evidence);
        if self.has_new_evidence() {
            m.additional_evidence.push(self.new_evidence.clone());
        }
        m.related_publications = kept(&self.related, &self.remove_related);
        if self.has_new_related() {
            m.related_publications.push(self.new_related.clone());
        }
        m
    }
}

fn kept<T: Clone>(items: &[T], removed: &[usize]) -> Vec<T> {
    items.iter().enumerate().filter(|(i, _)| !removed.contains(i)).map(|(_, x)| x.clone()).collect()
}

fn split_list(s: &str) -> Vec<String> {
    s.split([',', ';']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
}

/// The most cross-list categories an announcement can have (as validated).
const MAX_SECONDARY: usize = 4;

/// A menu of the categories an announcement can be cross-listed in, each
/// with its name. `first` is the label of the empty choice.
fn cross_list_select(current: &str, primary: &str, first: &str) -> maud::Markup {
    html! {
        select name="secondary" aria-label="Cross-list category" {
            option value="" { (first) }
            @for g in crate::categories::GROUPS {
                optgroup label=(g.name) {
                    @for (c, n) in g.categories.iter().filter(|(c, _)| *c != primary) {
                        option value=(c) selected[*c == current] { (c) " – " (n) }
                    }
                }
            }
        }
    }
}

/// A type menu that "Cancel" sets back to `reset`.
fn kind_select(name: &str, vocab: &[(&str, &str)], current: &str, reset: &str) -> maud::Markup {
    html! {
        select name=(name) data-reset=(reset) {
            @for (k, label) in vocab { option value=(k) selected[*k == current] { (label) } }
        }
    }
}

/// The fields of one item of evidence, named `{p}_title` and so on, filled
/// with `e`. "Cancel" sets them back to `reset`: the stored item, or blank.
/// A commit and an archive ID matter only for repositories whose URL does
/// not name the commit, so they wait behind a disclosure.
fn evidence_fields(p: &str, e: &Evidence, reset: &Evidence) -> maud::Markup {
    let o = |v: &Option<String>| v.clone().unwrap_or_default();
    html! {
        div.row {
            label { span { "Type" } (kind_select(&format!("{p}_type"), doc::EVIDENCE_KINDS, &e.kind, &reset.kind)) }
            label.grow { span { "Title" } input type="text" name={ (p) "_title" } value=(e.title) data-reset=(reset.title); }
        }
        label { span { "URL" } input type="url" name={ (p) "_url" } value=(o(&e.url)) data-reset=(o(&reset.url)) placeholder="https://…"; }
        label { span { "Description (optional)" } textarea name={ (p) "_description" } rows="2" data-reset=(o(&reset.description)) { (o(&e.description)) } }
        details.pin open[e.commit.is_some() || e.swhid.is_some()] {
            summary { "Commit and archive ID" }
            p.small.muted { "For a repository, link to a specific commit, or give its hash here. A Software Heritage ID keeps it available if the repository goes away." }
            div.row {
                label.grow { span { "Commit hash" } input type="text" name={ (p) "_commit" } value=(o(&e.commit)) data-reset=(o(&reset.commit)); }
                label.grow { span { "Software Heritage ID" } input type="text" name={ (p) "_swhid" } value=(o(&e.swhid)) data-reset=(o(&reset.swhid)) placeholder="swh:1:dir:…"; }
            }
        }
    }
}

/// The fields of one related publication; see `evidence_fields`.
fn related_fields(p: &str, r: &RelatedPublication, reset: &RelatedPublication) -> maud::Markup {
    let o = |v: &Option<String>| v.clone().unwrap_or_default();
    html! {
        div.row {
            label { span { "Type" } (kind_select(&format!("{p}_type"), doc::RELATED_KINDS, &r.kind, &reset.kind)) }
            label.grow { span { "Identifier" } input type="text" name={ (p) "_identifier" } value=(o(&r.identifier)) data-reset=(o(&reset.identifier)) placeholder="arXiv:2612.01234, doi:10.…"; }
        }
        label { span { "Citation" } input type="text" name={ (p) "_citation" } value=(r.citation) data-reset=(reset.citation) placeholder="Authors. Title. Venue, year."; }
        label { span { "URL" } input type="url" name={ (p) "_url" } value=(o(&r.url)) data-reset=(o(&reset.url)) placeholder="https://…"; }
    }
}

/// Errors on the Edit page, named as the page names the fields.
fn edit_errors(items: &[(&str, &doc::Diag)]) -> maud::Markup {
    html! {
        @if !items.is_empty() {
            ul.diags {
                @for (what, d) in items {
                    li.error { @if !what.is_empty() { span.what { (what) ": " } } (widgets::diag_message(&d.message)) }
                }
            }
        }
    }
}

fn manage_page(ctx: &Ctx, l: &Loaded, e: &EditState, diags: &[doc::Diag]) -> Html<String> {
    let p = &l.paper;
    let m = &p.meta;
    // Items are validated as they would be saved: the kept stored items, then
    // the new one. Their errors go into the item's own box, the rest to the top.
    let positions = |n: usize, removed: &[usize]| {
        let (mut at, mut k) = (Vec::with_capacity(n), 0);
        for i in 0..n {
            if removed.contains(&i) {
                at.push(None);
            } else {
                at.push(Some(k));
                k += 1;
            }
        }
        (at, k)
    };
    let (ev_at, new_ev_at) = positions(e.evidence.len(), &e.remove_evidence);
    let (rel_at, new_rel_at) = positions(e.related.len(), &e.remove_related);
    let errors_of = |list: &str, k: Option<usize>| -> Vec<(&str, &doc::Diag)> {
        let Some(k) = k else { return Vec::new() };
        let item = format!("{list}[{k}]");
        let field = format!("{item}.");
        diags.iter().filter(|d| d.field == item || d.field.starts_with(&field)).map(|d| ("", d)).collect()
    };
    let at_top: Vec<(&str, &doc::Diag)> = diags
        .iter()
        .filter(|d| !d.field.starts_with("additional_evidence[") && !d.field.starts_with("related_publications["))
        .map(|d| {
            let f = d.field.as_str();
            let what = if f.starts_with("keywords") {
                "Keywords"
            } else if f.starts_with("msc") {
                "MSC2020 codes"
            } else if f.starts_with("categories") {
                "Cross-list categories"
            } else if f.starts_with("collaboration") {
                "Collaboration"
            } else if f.starts_with("manuscript") {
                "Manuscript"
            } else {
                ""
            };
            (what, d)
        })
        .collect();
    let pid = p.public_id.clone().unwrap_or_default();
    let v = l.versions.iter().rev().find(|v| v.announced_at.is_some()).unwrap_or(l.versions.last().unwrap());
    let math = Math::new(&v.content.macros);
    layout::page(
        ctx,
        "Edit announcement",
        html! {
            div.prose.settings {
                h1 { "Edit " a href={ "/p/" (pid) } { span.pid { (pid) } } }
                p.muted { (PreEscaped(doc::render::inline_text(&math, &v.content.title, "title", &mut Vec::new()))) }
                @if p.state != "retracted" {
                    div.row {
                        form.inline method="post" action={ "/p/" (pid) "/revise" } { (ctx.csrf_field()) button type="submit" { "Draft a new version" } }
                        span.small.muted { "Change the title, abstract, main text or original evidence, or remove yourself from the author list." }
                    }
                }
                p.small {
                    "Changes you save below appear immediately without creating a new version. "
                    "To correct your name on all versions, use " a href="/account#correction" { "Correct a published name" } " in Account."
                }
                @if !diags.is_empty() {
                    p.not-saved { "Nothing was saved. Please fix the problems marked below and save again." }
                }
                (edit_errors(&at_top))

                // One form, saved as a whole by the button at its end.
                form.stack.edit method="post" action={ "/p/" (pid) "/manage" } {
                    (ctx.csrf_field())
                    input type="hidden" name="stamp" value=(meta_stamp(m));
                    section {
                        h2 { "Status" }
                        label { span { "Manuscript" } (widgets::select("manuscript_status", doc::MANUSCRIPT_STATUSES, &e.manuscript_status)) }
                        label { span { "Collaboration" } (widgets::select("collaboration_status", doc::COLLAB_STATUSES, &e.collaboration_status)) }
                        label { span { "What kind of collaboration, and how to reach you" }
                            textarea name="collaboration_text" rows="3" { (e.collaboration_text) }
                        }
                    }
                    section {
                        h2 { "Keywords and categories" }
                        label { span { "Keywords" } input type="text" name="keywords" value=(e.keywords) placeholder="comma-separated" data-suggest="keywords" data-multi; }
                        label { span { "MSC2020 codes (optional)" } input type="text" name="msc" value=(e.msc) placeholder="e.g. 05C15, 68Q17" data-suggest="msc" data-multi; }
                        // One menu per cross-list, and one to add another
                        // (app.js turns a choice there into a row of its own).
                        div.label.cross-lists data-max=(MAX_SECONDARY) {
                            span { "Cross-list categories (primary: " (m.primary_category) ")" }
                            @for c in &e.secondary {
                                div.cross-row {
                                    (cross_list_select(c, &m.primary_category, "None"))
                                    button.link type="button" data-remove-row { "remove" }
                                }
                            }
                            div.cross-add hidden[e.secondary.len() >= MAX_SECONDARY] {
                                (cross_list_select("", &m.primary_category, "Add a cross-list…"))
                            }
                        }
                    }
                    section {
                        h2 { "Evidence" }
                        @if !v.content.evidence.is_empty() {
                            p.small.muted.hint {
                                "Submit a new version to change items marked “in v" (v.version) "”. "
                                "Readers can see when you added each new item here."
                            }
                        }
                        @if !v.content.evidence.is_empty() || !e.evidence.is_empty() {
                            ul.edit-items {
                                @for ev in &v.content.evidence {
                                    li {
                                        div.item { (widgets::evidence_list(&math, std::slice::from_ref(ev), &[])) }
                                        span.fixed { "in v" (v.version) }
                                    }
                                }
                                @for (i, stored) in m.additional_evidence.iter().enumerate() {
                                    @let errors = errors_of("additional_evidence", ev_at.get(i).copied().flatten());
                                    @let now = e.evidence.get(i).unwrap_or(stored);
                                    li {
                                        div.item { (widgets::evidence_list(&math, &[], std::slice::from_ref(stored))) }
                                        details.add-item.edit-item open[now != stored || !errors.is_empty()] {
                                            summary.button { "Edit" }
                                            div.add-box role="group" aria-label={ "Edit “" (stored.title) "”" } {
                                                (edit_errors(&errors))
                                                (evidence_fields(&format!("evidence_{i}"), now, stored))
                                                div { button type="button" data-cancel { "Cancel" } }
                                            }
                                        }
                                        label.check.remove { input type="checkbox" name="remove_evidence" value=(i) checked[e.remove_evidence.contains(&i)]; "Remove" }
                                    }
                                }
                            }
                        }
                        details.add-item open[e.has_new_evidence()] {
                            summary.button { "+ Add evidence" }
                            div.add-box role="group" aria-label="New evidence" {
                                p.add-title { "New evidence" }
                                (edit_errors(&errors_of("additional_evidence", e.has_new_evidence().then_some(new_ev_at))))
                                (evidence_fields("evidence", &e.new_evidence, &blank_evidence()))
                                div { button type="button" data-cancel { "Cancel" } }
                            }
                        }
                    }
                    section {
                        h2 { "Related publications" }
                        @if !e.related.is_empty() {
                            ul.edit-items {
                                @for (i, stored) in m.related_publications.iter().enumerate() {
                                    @let errors = errors_of("related_publications", rel_at.get(i).copied().flatten());
                                    @let now = e.related.get(i).unwrap_or(stored);
                                    li {
                                        div.item { (widgets::related_list(std::slice::from_ref(stored))) }
                                        details.add-item.edit-item open[now != stored || !errors.is_empty()] {
                                            summary.button { "Edit" }
                                            div.add-box role="group" aria-label="Edit publication" {
                                                (edit_errors(&errors))
                                                (related_fields(&format!("related_{i}"), now, stored))
                                                div { button type="button" data-cancel { "Cancel" } }
                                            }
                                        }
                                        label.check.remove { input type="checkbox" name="remove_related" value=(i) checked[e.remove_related.contains(&i)]; "Remove" }
                                    }
                                }
                            }
                        }
                        details.add-item open[e.has_new_related()] {
                            summary.button { "+ Add publication" }
                            div.add-box role="group" aria-label="New publication" {
                                p.add-title { "New publication" }
                                (edit_errors(&errors_of("related_publications", e.has_new_related().then_some(new_rel_at))))
                                (related_fields("related", &e.new_related, &blank_related()))
                                div { button type="button" data-cancel { "Cancel" } }
                            }
                        }
                    }
                    div.form-actions {
                        button.primary type="submit" { "Save changes" }
                        a.button href={ "/p/" (pid) } { "Cancel" }
                    }
                }

                @if p.state != "retracted" {
                    section.retract {
                        h2 { "Retract" }
                        p { "If the result turns out to be wrong, retract the announcement and explain why. Readers will still see the announcement, marked as retracted, along with your explanation." }
                        details.add-item {
                            summary.button.danger { "Retract…" }
                            form.stack.add-box method="post" action={ "/p/" (pid) "/retract" } {
                                (ctx.csrf_field())
                                label { span { "Reason (shown publicly)" } textarea name="reason" rows="2" required {} }
                                label.check { input type="checkbox" name="confirm" value="1" required; " I want to retract this announcement." }
                                div.form-actions {
                                    button.danger type="submit" { "Retract" }
                                    button type="button" data-cancel { "Cancel" }
                                }
                            }
                        }
                        p.small.muted { "You can also " a href="/account/delete#announcement" { "delete all versions" } " if the announcement needs to come down." }
                    }
                }
            }
        },
    )
}

pub async fn manage_save(
    State(st): State<AppState>,
    AuthUser(s): AuthUser,
    Path(id): Path<String>,
    Form(fields): Form<Vec<(String, String)>>,
) -> AppResult<Response> {
    let csrf = fields.iter().find(|(n, _)| n == "csrf").map(|(_, v)| v.as_str()).unwrap_or_default();
    s.check_csrf(csrf)?;
    let (l, s) = resolve_for_author(&st, PaperKey::Public(id), s).await?;
    let stamp = fields.iter().find(|(n, _)| n == "stamp").map(|(_, v)| v.as_str()).unwrap_or_default();
    if stamp != meta_stamp(&l.paper.meta) {
        // Item indexes in the form may no longer match the stored items.
        let ctx = Ctx::new(&st, Some(s));
        let e = EditState::from_meta(&l.paper.meta);
        let d = doc::Diag::error("", "This announcement was changed (by a co-author, or in another tab) while you were editing. The form now shows the current state; please make your changes again.");
        return Ok((StatusCode::CONFLICT, manage_page(&ctx, &l, &e, &[d])).into_response());
    }
    let e = EditState::from_form(&fields, &l.paper.meta);
    let meta = e.apply(&l.paper.meta);
    // Validate the changed fields with the same rules as the editor.
    let v = l.versions.iter().rev().find(|v| v.announced_at.is_some()).unwrap_or(l.versions.last().unwrap()).clone();
    let front = doc::assemble(&v.content, &meta);
    let checked = validate::check(&Input {
        front: &front,
        body: &v.content.body,
        bib: &v.content.bib,
        figures: &HashMap::new(),
        limits: &st.cfg.limits,
    });
    const FIELDS: &[&str] = &["keywords", "msc", "categories", "additional_evidence", "related_publications", "collaboration", "manuscript"];
    let errors: Vec<doc::Diag> = checked
        .diags
        .into_iter()
        .filter(|d| d.level == doc::Level::Error && FIELDS.iter().any(|f| d.field.starts_with(f)))
        .collect();
    if !errors.is_empty() {
        let ctx = Ctx::new(&st, Some(s));
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, manage_page(&ctx, &l, &e, &errors)).into_response());
    }
    let pid = l.paper.id;
    let uid = s.user.id;
    let old = l.paper.meta.clone();
    db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        papers::require_author(&tx, pid, uid)?;
        let current = papers::load(&tx, pid)?.ok_or(AppError::NotFound)?;
        if meta_stamp(&current.meta) != meta_stamp(&old) {
            return Err(AppError::Conflict("This announcement changed while you were editing. Reload and try again.".into()));
        }
        let mut meta = meta;
        let events = papers::meta_changes(&old, &mut meta);
        papers::save_meta(&tx, pid, &meta)?;
        let t = now();
        for (k, d) in events {
            papers::add_event(&tx, pid, k, &d, t)?;
        }
        papers::update_fts(&tx, pid)?;
        db::activity(&tx, uid, "updated_metadata", &format!("paper {pid}"))?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to(&format!("{}/manage?notice=meta", paper_link(&l.paper))).into_response())
}

#[cfg(test)]
mod tests {
    use super::bib_escape;

    #[test]
    fn bib_escaping() {
        assert_eq!(bib_escape(r"Lower bounds for $\mathsf{AC}^0$"), r"Lower bounds for $\mathsf{AC}^0$");
        assert_eq!(bib_escape("a } b {"), "a  b ");
        assert_eq!(bib_escape("P & NP, 50% off"), r"P \& NP, 50\% off");
        assert_eq!(bib_escape(r"already \& escaped"), r"already \& escaped");
    }
}
