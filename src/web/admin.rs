//! Minimal administration: pending submissions, work queue, endorsements,
//! announcements that break the rules, and bans.

use axum::Form;
use axum::extract::{Path, Query, State};
use axum::response::{Html, Redirect};
use maud::{Markup, html};
use rusqlite::OptionalExtension;
use serde::Deserialize;

use super::AppState;
use super::auth::AuthUser;
use super::layout::{self, Ctx};
use super::widgets;
use crate::announce::{self, Status};
use crate::{db, papers, util};
use crate::error::{AppError, AppResult};

#[derive(Deserialize)]
pub struct AdminQuery {
    /// Announcement to fill in, from its page's "Retract or delete" link.
    p: Option<String>,
    notice: Option<String>,
}

pub async fn show(State(st): State<AppState>, AuthUser(s): AuthUser, Query(q): Query<AdminQuery>) -> AppResult<Html<String>> {
    if !s.user.is_admin {
        return Err(AppError::forbidden("Administrators only."));
    }
    let queue = db::run(&st.db, |c| Ok(announce::pending(c)?)).await?;
    let alerts = db::run(&st.db, |c| Ok(crate::timestamp::alerts(c, db::now())?)).await?;
    let review = st.cfg.announce.review;
    let ready = queue.iter().filter(|p| p.status(review).goes_out()).count() as i64;
    let next = announce::next_announcement(&st);
    let is_admin = s.user.is_admin;
    let prefill = q.p.as_deref().and_then(crate::ids::parse).map(|(p, _)| p).unwrap_or_default();
    let ctx = Ctx::new(&st, Some(s)).with_notice(q.notice.as_deref());
    Ok(layout::page(
        &ctx,
        "Administration",
        html! {
            h1 { "Administration" }
            @if !alerts.is_empty() {
                section.notice {
                    h2 { "Independent timestamps need attention" }
                    @for (reason, count) in &alerts {
                        p { (reason) " · " (util::plural(*count, "request", "requests")) }
                    }
                    @if st.cfg.timestamps_enabled() {
                        @if st.cfg.is_dev() {
                            p { "Dev mode simulates timestamps locally." }
                        } @else {
                            p { "Temporary failures retry automatically. Check the DFN service and certificate chain before retrying blocked requests." }
                        }
                        form method="post" action="/admin/timestamps/retry" {
                            (ctx.csrf_field())
                            button type="submit" { "Retry failed timestamps" }
                        }
                    } @else { p { "Timestamping is disabled." } }
                }
            }
            h2 #queue { "Pending submissions" }
            p.small.muted {
                "The next announcement is " (util::fmt_datetime(next)) ". "
                @if st.cfg.announce.cutoff_hours > 0 {
                    "Each includes what was submitted or last edited at least " (util::plural(st.cfg.announce.cutoff_hours.into(), "hour", "hours"))
                    " before it, as on arXiv: later edits move a submission to a later announcement. "
                }
                @if review {
                    "Only submissions you approve are announced. "
                } @else {
                    "Every submission is announced unless you hold it; approving one only records that you checked it. "
                }
                "Announcing one now gives it its identifier at once. An edit by its authors undoes an approval, but not a hold. "
                "Open a submission to read it, or to return it to its authors with a reason."
            }
            @if queue.is_empty() {
                p.muted { "No submissions are pending." }
            } @else {
                div.table-scroll { table.list.small {
                    tbody {
                        @for q in &queue {
                            @let status = q.status(review);
                            tr {
                                td {
                                    a href={ "/s/" (q.paper_id) } { (widgets::title_math(&q.title, &q.macros)) }
                                    div.muted { (q.authors.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")) }
                                }
                                td.nowrap { @match &q.public_id { Some(p) => { (p) "v" (q.version) }, None => "new" } }
                                td { "submitted " (util::fmt_datetime(q.submitted_at)) }
                                td {
                                    @if status.goes_out() { (status.label()) } @else { strong { (status.label()) } }
                                    @if !matches!(status, Status::Held | Status::SubmitterRevoked) {
                                        div.muted { "for " (util::fmt_datetime(announce::announcement_for(&st, q.submitted_at).0)) }
                                    }
                                }
                                td { @if is_admin { (review_buttons(&ctx, q.version_id, q.submitted_at, q.review_revision, status)) } }
                            }
                        }
                    }
                } }
                @if is_admin && ready > 0 {
                    form method="post" action="/admin/announce" data-confirm="Announce every submission that is ready now, instead of at the next announcement?" {
                        (ctx.csrf_field())
                        button type="submit" { "Announce " (util::plural(ready, "ready submission", "ready submissions")) " now" }
                    }
                }
            }
            h2 #announcements { "Announcements" }
            p.small.muted {
                "Retract an announcement whose wrong claim its authors have not retracted; the reason is shown on it. "
                "Delete one that was posted knowingly or without sufficient checking, or that is spam: only its identifier is kept, "
                "marked as deleted by the administrators. See the " a href="/rules" { "rules" } "."
            }
            @if is_admin {
                form.stack method="post" action="/admin/retract" {
                    (ctx.csrf_field())
                    label { span { "Identifier" } input type="text" name="public_id" value=(prefill) placeholder="pp:YYYYMMDD:NNNN" required; }
                    label { span { "Reason (shown on the announcement; needed to retract)" } textarea name="reason" rows="2" {} }
                    div.form-actions {
                        button.danger type="submit" { "Retract" }
                        button.danger type="submit" formaction="/admin/delete"
                            data-confirm="Delete this announcement permanently? Only its identifier is kept." { "Delete" }
                    }
                }
            }
        },
    ))
}

/// An administrator's buttons for a pending version. `seen` is its
/// submission time, so that a decision is not applied to a later edit.
pub fn review_buttons(ctx: &Ctx, version_id: i64, seen: i64, revision: i64, status: Status) -> Markup {
    html! {
        form.inline method="post" action={ "/admin/versions/" (version_id) "/review" } {
            (ctx.csrf_field())
            input type="hidden" name="seen" value=(seen);
            input type="hidden" name="revision" value=(revision);
            @if status != Status::Approved {
                button.link type="submit" name="action" value="approve" { @if status == Status::Held { "release" } @else { "approve" } }
                " · "
            }
            @if status != Status::Held {
                button.link type="submit" name="action" value="hold" { "hold" }
                " · "
            }
            button.link type="submit" name="action" value="announce" data-confirm="Announce this submission now?" { "announce now" }
        }
    }
}

/// The review box on a pending submission's page, for administrators.
pub fn review_box(ctx: &Ctx, version_id: i64, seen: i64, revision: i64, status: Status) -> Markup {
    html! {
        div.banner.review {
            strong { "Review: " } (status.label()) ". "
            (review_buttons(ctx, version_id, seen, revision, status))
            details {
                summary { "Return to the authors…" }
                form.stack method="post" action={ "/admin/versions/" (version_id) "/return" } {
                    (ctx.csrf_field())
                    input type="hidden" name="seen" value=(seen);
                    input type="hidden" name="revision" value=(revision);
                    label {
                        span { "Reason (the submitter gets the submission back as a draft, with this reason)" }
                        textarea name="reason" rows="3" required {}
                    }
                    div.form-actions { button.danger type="submit" { "Return to the authors" } }
                }
            }
        }
    }
}

#[derive(Deserialize)]
pub struct ReviewForm {
    csrf: String,
    seen: i64,
    revision: i64,
    action: String,
}

/// Approve, hold or announce a pending version now.
pub async fn review(State(st): State<AppState>, AuthUser(s): AuthUser, Path(vid): Path<i64>, Form(f): Form<ReviewForm>) -> AppResult<Redirect> {
    admin_only(&s, &f.csrf)?;
    let admin = s.user.id;
    let action = f.action.clone();
    let done = db::run(&st.db, move |c| {
        let (done, logged) = match f.action.as_str() {
            "approve" => (announce::set_review(c, vid, f.seen, f.revision, "approved")?, "admin_approved"),
            "hold" => (announce::set_review(c, vid, f.seen, f.revision, "held")?, "admin_held"),
            "announce" => (announce::announce_now(c, vid, f.seen, f.revision, db::now())?, "admin_announced"),
            _ => return Err(AppError::bad("Unknown action.")),
        };
        if done {
            db::activity(c, admin, logged, &format!("version {vid}"))?;
        }
        Ok(done)
    })
    .await?;
    if !done {
        return Err(AppError::Conflict(
            "The submission was edited, withdrawn or announced since you opened the page. Please check it again.".into(),
        ));
    }
    Ok(Redirect::to(if action == "announce" { "/admin?notice=announced_one#queue" } else { "/admin#queue" }))
}

#[derive(Deserialize)]
pub struct ReturnForm {
    csrf: String,
    seen: i64,
    revision: i64,
    reason: String,
}

/// Return a pending version to its authors instead of announcing it.
pub async fn return_submission(State(st): State<AppState>, AuthUser(s): AuthUser, Path(vid): Path<i64>, Form(f): Form<ReturnForm>) -> AppResult<Redirect> {
    admin_only(&s, &f.csrf)?;
    let reason = f.reason.trim().to_string();
    if reason.is_empty() || reason.chars().count() > 1000 {
        return Err(AppError::bad("Please give a reason (up to 1000 characters); the authors see it with their draft."));
    }
    let admin = s.user.id;
    db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        let pid: i64 = tx
            .query_row("SELECT paper_id FROM paper_versions WHERE id = ?1 AND announced_at IS NULL AND submitted_at = ?2 AND review_revision = ?3", rusqlite::params![vid, f.seen, f.revision], |r| r.get(0))
            .optional()?
            .ok_or_else(|| AppError::bad("This submission is no longer pending."))?;
        papers::return_to_authors(&tx, pid, &reason)?;
        db::activity(&tx, admin, "admin_returned", &format!("paper {pid}"))?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to("/admin?notice=returned#queue"))
}

pub async fn retry_timestamps(State(st): State<AppState>, AuthUser(s): AuthUser, Form(f): Form<CsrfForm>) -> AppResult<Redirect> {
    admin_only(&s, &f.csrf)?;
    if !st.cfg.timestamps_enabled() { return Err(AppError::NotFound); }
    db::run(&st.db, |c| {
        c.execute("UPDATE timestamps SET next_attempt = unixepoch(), failure = NULL
                   WHERE response IS NULL AND failure IS NOT NULL", [])?;
        Ok(())
    }).await?;
    st.timestamp_notify.notify_one();
    Ok(Redirect::to("/admin"))
}

/// Announce every ready submission now instead of at the next time.
pub async fn announce_ready(State(st): State<AppState>, AuthUser(s): AuthUser, Form(f): Form<CsrfForm>) -> AppResult<Redirect> {
    admin_only(&s, &f.csrf)?;
    let review = st.cfg.announce.review;
    let admin = s.user.id;
    let summary = db::run(&st.db, move |c| {
        // Everything ready, also what was submitted after the next deadline.
        let t = db::now();
        let summary = announce::run(c, t, t, review)?;
        db::activity(c, admin, "admin_announced", &format!("{} new, {} revised", summary.new, summary.revised))?;
        Ok(summary)
    })
    .await?;
    tracing::info!(new = summary.new, revised = summary.revised, "announcement by an administrator");
    Ok(Redirect::to("/?notice=announced"))
}

#[derive(Deserialize)]
pub struct PaperForm {
    csrf: String,
    public_id: String,
    #[serde(default)]
    reason: String,
}

fn admin_only(s: &crate::web::auth::Session, csrf: &str) -> AppResult<()> {
    s.check_csrf(csrf)?;
    if s.user.is_admin { Ok(()) } else { Err(AppError::forbidden("Administrators only.")) }
}

fn parse_public_id(s: &str) -> AppResult<String> {
    crate::ids::parse(s)
        .map(|(p, _)| p)
        .ok_or_else(|| AppError::bad(format!("`{}` is not an announcement identifier (pp:YYYYMMDD:NNNN).", s.trim())))
}

/// Retracts an announcement whose authors have not retracted a wrong claim.
pub async fn retract(State(st): State<AppState>, AuthUser(s): AuthUser, Form(f): Form<PaperForm>) -> AppResult<Redirect> {
    admin_only(&s, &f.csrf)?;
    let public_id = parse_public_id(&f.public_id)?;
    let reason = f.reason.trim().to_string();
    if reason.is_empty() || reason.chars().count() > 1000 {
        return Err(AppError::bad("Please give a reason for the retraction (up to 1000 characters); it is shown on the announcement."));
    }
    let admin = s.user.id;
    let pid = public_id.clone();
    db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        let p = papers::load_public(&tx, &pid)?.ok_or_else(|| AppError::bad(format!("There is no announcement {pid}.")))?;
        if !papers::retract(&tx, p.id, &reason, true)? {
            return Err(AppError::bad(format!("{pid} is already retracted.")));
        }
        db::activity(&tx, admin, "admin_retracted", &pid)?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to(&format!("/p/{public_id}?notice=retracted")))
}

/// Deletes an announcement that breaks the rules, keeping a tombstone that
/// says the administrators deleted it.
pub async fn delete(State(st): State<AppState>, AuthUser(s): AuthUser, Form(f): Form<PaperForm>) -> AppResult<Redirect> {
    admin_only(&s, &f.csrf)?;
    let public_id = parse_public_id(&f.public_id)?;
    let admin = s.user.id;
    db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        let p = papers::load_public(&tx, &public_id)?.ok_or_else(|| AppError::bad(format!("There is no announcement {public_id}.")))?;
        papers::delete(&tx, p.id, true)?;
        db::activity(&tx, admin, "admin_deleted", &public_id)?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to("/admin?notice=deleted#announcements"))
}

#[derive(Deserialize)]
pub struct CsrfForm {
    csrf: String,
}
