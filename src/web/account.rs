//! Local account settings, data export and deletion.

use axum::extract::{Query, State};
use axum::http::{HeaderValue, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::Form;
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::Cookie;
use maud::html;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use super::AppState;
use super::auth::{self, AuthUser, User};
use super::layout::{self, Ctx};
use super::listing::NoticeQ;
use super::widgets;
use crate::categories::GROUPS;
use crate::db::{self, now};
use crate::error::{AppError, AppResult};
use crate::{papers, util};

type AnnouncementRow = (Option<String>, i64, String, i64, bool, String, String);

fn announcements(c: &Connection, u: &User) -> rusqlite::Result<Vec<AnnouncementRow>> {
    // Announcements listing the user (latest version, announced or pending).
    let mut stmt = c.prepare(
        &format!("SELECT p.public_id, p.id, v.title, v.version, v.announced_at IS NULL, p.state, v.macros
         FROM papers p JOIN paper_versions v ON v.paper_id = p.id AND v.version = (SELECT MAX(version) FROM paper_versions WHERE paper_id = p.id)
         WHERE EXISTS (
           SELECT 1 FROM paper_versions v JOIN version_authors va ON va.version_id = v.id
           WHERE v.paper_id = p.id AND ({}) AND v.version >=
             (SELECT COALESCE(MAX(version), 0) FROM paper_versions WHERE paper_id = p.id AND announced_at IS NOT NULL)
         )
         ORDER BY p.created_at DESC", papers::AUTHOR_MATCH),
    )?;
    let mine = stmt
        .query_map([u.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?
        .collect::<Result<_, _>>()?;
    Ok(mine)
}

pub async fn show(State(st): State<AppState>, AuthUser(s): AuthUser, Query(q): Query<NoticeQ>) -> AppResult<Html<String>> {
    let u = s.user.clone();
    let (mine, link, pending, researcher, bylines) = db::run(&st.db, move |c| {
        let link = c.query_row("SELECT orcid, show_byline, link_id FROM orcid_links WHERE user_id = ?1",
            [u.id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?, r.get::<_, i64>(2)?))).optional()?;
        let pending: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM orcid_requests r
            JOIN sessions s ON s.token_hash = r.session_hash WHERE s.user_id = ?1 AND r.expires_at > ?2)",
            params![u.id, now()], |r| r.get(0))?;
        let researcher: i64 = c.query_row("SELECT id FROM researchers WHERE user_id = ?1", [u.id], |r| r.get(0))?;
        let bylines = c.prepare("SELECT DISTINCT p.public_id, va.name FROM version_authors va
            JOIN paper_versions v ON v.id = va.version_id JOIN papers p ON p.id = v.paper_id
            WHERE va.researcher_id = ?1 AND v.announced_at IS NOT NULL ORDER BY p.public_id DESC")?
            .query_map([researcher], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok((announcements(c, &u)?, link, pending, researcher, bylines))
    }).await?;
    let u = s.user.clone();
    let can_link = st.cfg.orcid.enabled && u.can_link_orcid;
    let ctx = Ctx::new(&st, Some(s)).with_notice(q.notice.as_deref());
    Ok(layout::page(
        &ctx,
        "Account",
        html! {
            div.prose.settings {
                div.page-head {
                    h1 { "Account" }
                    div.form-actions {
                        a.small href={ "/author/" (researcher) } {
                            @if bylines.is_empty() { "Preview author profile" }
                            @else { "View public author profile" }
                        }
                        form method="post" action="/logout" { (ctx.csrf_field()) button type="submit" { "Sign out" } }
                    }
                }
                section {
                    form.row method="post" action="/account/profile" {
                        (ctx.csrf_field())
                        label.grow.label { span { "Name" } input type="text" name="name" value=(u.name) maxlength="200" required; }
                        button type="submit" { "Save" }
                    }
                    div.small.muted {
                        "Private username " span.id { (u.username) } " · Researcher ID " (researcher)
                    }
                    p.small { "Your profile name is used for new submissions. Existing bylines stay as published." }
                    @if !u.endorsed() {
                        p { "You can manage announcements you’ve claimed. To submit new ones, open a pilot invitation while signed in and choose “Accept invitation”." }
                    }
                    p.small {
                        a href="/account/contact-email" { "Contact email" } " · "
                        a href="/account/passkeys" { "Manage passkeys" } " · "
                        a href="/account/recovery" { "Manage recovery code" }
                    }
                }

                @if can_link || link.is_some() || pending {
                    section #orcid {
                        h2 { "ORCID™" }
                        @if let Some((id, public, key)) = &link {
                            p { "Connected iD " (widgets::orcid_link(id, ctx.dev)) }
                            @if can_link {
                                label.check {
                                    input type="checkbox" form="orcid-display" name="public" value="yes" checked[*public] aria-describedby="orcid-visibility";
                                    " Show my ORCID iD publicly on prepaper."
                                }
                                p.small #orcid-visibility {
                                    "Your iD will appear on your author page and next to your name on every published version that links to that page. "
                                    "This includes announcements you submit later or link to your account as a co-author."
                                }
                            }
                            div.orcid-actions {
                                @if can_link || *public {
                                    form #orcid-display method="post" action="/account/orcid/display" {
                                        (ctx.csrf_field())
                                        input type="hidden" name="link_id" value=(key);
                                        button type="submit" {
                                            @if can_link { "Save display preference" }
                                            @else { "Withdraw byline display permission" }
                                        }
                                    }
                                }
                                form method="post" action="/account/orcid/disconnect" {
                                    (ctx.csrf_field()) button type="submit" { "Disconnect ORCID" }
                                }
                            }
                            p.small { "Disconnecting removes your iD from prepaper. Your bylines, submissions and sign-in stay the same." }
                        } @else {
                            p.small { "Verification is optional and private by default. You can choose to show your iD on prepaper after connecting." }
                            div.form-actions {
                                @if can_link {
                                    a.button href="/account/orcid/connect" { (widgets::orcid_icon()) " Connect ORCID" }
                                }
                                @if pending {
                                    form method="post" action="/account/orcid/disconnect" {
                                        (ctx.csrf_field()) button type="submit" { "Cancel pending verification" }
                                    }
                                }
                            }
                        }
                    }
                }
                section {
                    h2 { "Your announcements" }
                    @if mine.is_empty() { p.muted { "None yet. " a href="/submit" { "Announce a result" } "." } }
                    ul.compact {
                        @for (public_id, pid, title, version, pending, state, macros) in &mine {
                            li {
                                @match public_id {
                                    Some(p) => a href={ "/p/" (p) } { (widgets::title_math(title, macros)) },
                                    None => a href={ "/s/" (pid) } { (widgets::title_math(title, macros)) },
                                }
                                div.small.muted {
                                    @match public_id { Some(p) => span.pid { (p) "v" (version) }, None => "not yet announced" }
                                    @if *pending && public_id.is_some() { " · new version pending" }
                                    @if state == "retracted" { " · retracted" }
                                }
                            }
                        }
                    }
                }

                @if !bylines.is_empty() {
                    section #correction {
                        details {
                            summary { "Correct a published name" }
                            p { "Change your own byline and submitter credit on one announcement. This updates all versions, including any pending revision, and records a correction without publishing your previous name in the change log. Copies already downloaded may still show it." }
                            @if st.cfg.timestamps_enabled() {
                                p { "Any timestamped version will get a new receipt dated when the corrected files are timestamped." }
                            }
                            form.stack method="post" action="/account/correct-name" {
                                (ctx.csrf_field())
                                label { "Published byline " select name="public_id" required {
                                    @for (id, name) in &bylines {
                                        option value=(id) { (id) " · " (name) }
                                    }
                                } }
                                label { "Corrected name " input type="text" name="name" maxlength="200" required; }
                                label.check { input type="checkbox" name="confirmed" value="yes" required; " Apply this correction to every version of the selected announcement." }
                                div { button type="submit" { "Correct my name" } }
                            }
                        }
                    }
                }
                @if u.can_invite {
                    section {
                        h2 { "Pilot invitations" }
                        p { "Invite a researcher to submit new announcements. They can register or accept with an existing account. The link works once and expires after " (crate::local_accounts::LINK_LIFETIME_DAYS) " days." }
                        form method="post" action="/account/invites" {
                            (ctx.csrf_field())
                            button type="submit" { "Create invitation" }
                        }
                    }
                }
                section #categories {
                    h2 { "Feed categories" }
                    form.row method="post" action="/account/categories" {
                        (ctx.csrf_field())
                        input.grow type="text" name="cats" value=(u.feed_categories.join(", ")) placeholder="e.g. cs.CC, quant-ph, math" aria-label="Feed categories";
                        button type="submit" { "Save" }
                    }
                    p.small.muted {
                        "Shown under " a href="/feed?cat=mine" { "My categories" } " in the feed. Use "
                        a href="/categories" { "arXiv category codes" } " or a whole field such as " code { "math" } "."
                    }
                }

                p.small {
                    a href="/account/export" { "Download your data (JSON)" }
                    " · " a href="/account/delete" { "Remove or delete data" }
                }
            }
        },
    ))
}

#[derive(Deserialize)]
pub struct ProfileForm {
    csrf: String,
    name: String,
}

pub async fn save_profile(State(st): State<AppState>, AuthUser(s): AuthUser, Form(f): Form<ProfileForm>) -> AppResult<Redirect> {
    s.check_csrf(&f.csrf)?;
    let name = validated_name(&f.name)?;
    let uid = s.user.id;
    db::run(&st.db, move |c| {
        c.execute("UPDATE users SET name = ?2 WHERE id = ?1", params![uid, name])?;
        db::activity(c, uid, "profile_updated", "")?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to("/account?notice=profile"))
}

pub(super) fn validated_name(input: &str) -> AppResult<String> {
    let name = input.trim();
    if crate::doc::contains_orcid(name) {
        return Err(AppError::bad("Leave ORCID iDs out of names. You can connect an iD separately in Account."));
    }
    if name.is_empty() || name.chars().count() > 200 || name.chars().any(char::is_control) {
        return Err(AppError::bad("Please enter a name (up to 200 characters)."));
    }
    Ok(name.to_owned())
}

#[derive(Deserialize)]
pub struct CorrectionForm {
    csrf: String,
    public_id: String,
    name: String,
    confirmed: Option<String>,
}

pub async fn correct_name(State(st): State<AppState>, AuthUser(s): AuthUser, Form(f): Form<CorrectionForm>) -> AppResult<Redirect> {
    s.check_csrf(&f.csrf)?;
    if f.confirmed.as_deref() != Some("yes") {
        return Err(AppError::bad("Please confirm the correction across all versions."));
    }
    let name = validated_name(&f.name)?;
    let uid = s.user.id;
    db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        let paper = papers::load_public(&tx, &f.public_id)?.ok_or(AppError::NotFound)?;
        papers::change_byline(&tx, paper.id, uid, Some(&name))?;
        db::activity(&tx, uid, "name_corrected", &f.public_id)?;
        tx.commit()?;
        Ok(())
    }).await?;
    st.timestamp_notify.notify_one();
    Ok(Redirect::to("/account?notice=name_corrected"))
}

#[derive(Deserialize)]
pub struct CategoriesForm {
    csrf: String,
    cats: String,
}

/// The canonical spelling of an arXiv category or field (group) code.
fn canonical_category(code: &str) -> Option<&'static str> {
    GROUPS.iter().find(|g| g.id.eq_ignore_ascii_case(code)).map(|g| g.id).or_else(|| {
        GROUPS.iter().flat_map(|g| g.categories.iter()).find(|(c, _)| c.eq_ignore_ascii_case(code)).map(|(c, _)| *c)
    })
}

pub async fn save_categories(State(st): State<AppState>, AuthUser(s): AuthUser, Form(f): Form<CategoriesForm>) -> AppResult<Redirect> {
    s.check_csrf(&f.csrf)?;
    let mut cats: Vec<String> = Vec::new();
    for code in f.cats.split([',', ';', ' ', '\n', '\t']).map(str::trim).filter(|c| !c.is_empty()) {
        let c = canonical_category(code)
            .ok_or_else(|| AppError::bad(format!("Unknown category “{code}”. Use arXiv codes such as cs.CC, or a field such as math.")))?;
        if !cats.iter().any(|x| x == c) {
            cats.push(c.to_string());
        }
    }
    let uid = s.user.id;
    let json = serde_json::to_string(&cats)?;
    db::run(&st.db, move |c| Ok(c.execute("UPDATE users SET feed_categories = ?2 WHERE id = ?1", params![uid, json])?)).await?;
    Ok(Redirect::to("/account?notice=categories#categories"))
}

// ---------------------------------------------------------------------------
// Data export (GDPR Art. 15/20)

fn rows(c: &Connection, sql: &str, p: impl rusqlite::Params, cols: &[&str]) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare(sql)?;
    let out = st.query_map(p, |r| {
        let mut m = serde_json::Map::new();
        for (i, name) in cols.iter().enumerate() {
            let v: rusqlite::types::Value = r.get(i)?;
            let j = match v {
                rusqlite::types::Value::Null => Value::Null,
                rusqlite::types::Value::Integer(n) if name.ends_with("_at") => json!(util::fmt_rfc3339(n)),
                rusqlite::types::Value::Integer(n) => json!(n),
                rusqlite::types::Value::Real(f) => json!(f),
                rusqlite::types::Value::Text(t) => json!(t),
                rusqlite::types::Value::Blob(b) => json!(format!("<{} bytes>", b.len())),
            };
            m.insert(name.to_string(), j);
        }
        Ok(Value::Object(m))
    })?;
    out.collect()
}

fn export_drafts(c: &Connection, uid: i64) -> rusqlite::Result<Vec<Value>> {
    rows(c, "SELECT id, source, bib, created_at, updated_at, returned_at, returned_reason FROM drafts WHERE user_id = ?1", [uid], &["id", "source", "bib", "created_at", "updated_at", "returned_at", "returned_reason"])
}

fn export_figure_index(c: &Connection, uid: i64) -> rusqlite::Result<Vec<Value>> {
    rows(c, "SELECT f.draft_id, f.name, f.blob_hash FROM draft_figures f JOIN drafts d ON d.id = f.draft_id WHERE d.user_id = ?1", [uid], &["draft_id", "name", "sha256"])
}

fn export_submissions(c: &Connection, uid: i64) -> rusqlite::Result<Vec<Value>> {
    rows(c, "SELECT p.public_id, v.version, v.submitted_at, v.announced_at, v.submitter_name FROM paper_versions v JOIN papers p ON p.id = v.paper_id WHERE v.submitter_id = ?1", [uid], &["public_id", "version", "submitted_at", "announced_at", "submitter_name"])
}

pub fn export_json(c: &Connection, uid: i64) -> rusqlite::Result<Value> {
    let account = rows(
        c,
        "SELECT u.id, a.username, u.name, u.is_admin, a.can_invite, a.can_link_orcid, u.created_at, u.last_login_at, u.endorsed_at, u.feed_categories, r.id, e.email, e.saved_at
         FROM users u JOIN researchers r ON r.user_id = u.id JOIN local_accounts a ON a.user_id = u.id
         LEFT JOIN contact_emails e ON e.user_id = u.id WHERE u.id = ?1",
        [uid],
        &["id", "username", "name", "is_admin", "can_invite", "can_link_orcid", "created_at", "last_login_at", "endorsed_at", "feed_categories", "researcher_id", "unverified_contact_email", "contact_email_saved_at"],
    )?;
    Ok(json!({
        "generated_at": util::fmt_rfc3339(now()),
        "account": account.into_iter().next(),
        "passkeys": rows(c, "SELECT label, created_at, last_used_at FROM passkeys WHERE user_id = ?1 ORDER BY id", [uid], &["label", "created_at", "last_used_at"])?,
        "sessions": rows(c, "SELECT created_at, expires_at FROM sessions WHERE user_id = ?1", [uid], &["created_at", "expires_at"])?,
        "activity": rows(c, "SELECT action, detail, created_at FROM activity WHERE user_id = ?1 ORDER BY created_at", [uid], &["action", "detail", "created_at"])?,
        "orcid_connection": rows(c, "SELECT orcid, verified_at, consent_at, notice_version, show_byline FROM orcid_links WHERE user_id = ?1", [uid], &["orcid", "verified_at", "consent_at", "notice_version", "show_byline"])?.into_iter().next(),
        "outstanding_invitations": rows(c, "SELECT expires_at FROM invites WHERE issuer_id = ?1", [uid], &["expires_at"])?,
        "outstanding_claim_links": rows(c, "SELECT p.public_id, v.version, pc.byline, pc.expires_at FROM paper_claims pc JOIN paper_versions v ON v.id = pc.version_id JOIN papers p ON p.id = v.paper_id WHERE pc.issuer_id = ?1", [uid], &["public_id", "version", "byline", "expires_at"])?,
        "drafts": export_drafts(c, uid)?,
        "draft_figures": export_figure_index(c, uid)?,
        "interests": rows(c, "SELECT p.public_id, i.created_at FROM interests i JOIN papers p ON p.id = i.paper_id WHERE i.user_id = ?1", [uid], &["public_id", "created_at"])?,
        "versions_submitted": export_submissions(c, uid)?,
        "linked_bylines": rows(c, "SELECT DISTINCT p.public_id, v.paper_id, va.name FROM version_authors va
            JOIN researchers r ON r.id = va.researcher_id JOIN paper_versions v ON v.id = va.version_id
            JOIN papers p ON p.id = v.paper_id WHERE r.user_id = ?1", [uid], &["public_id", "paper_id", "byline"])?,
    }))
}

pub async fn export(State(st): State<AppState>, AuthUser(s): AuthUser) -> AppResult<Response> {
    let uid = s.user.id;
    let data = db::run(&st.db, move |c| {
        db::activity(c, uid, "data_exported", "")?;
        Ok(export_json(c, uid)?)
    })
    .await?;
    let body = serde_json::to_string_pretty(&data)?;
    let mut res = body.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
    h.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment; filename=\"prepaper-data.json\""));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}

// ---------------------------------------------------------------------------
// Deleting an announcement

#[derive(Deserialize)]
pub struct DeleteAnnouncementForm {
    csrf: String,
    public_id: String,
    considered_retraction: Option<String>,
}

pub async fn delete_announcement(State(st): State<AppState>, AuthUser(s): AuthUser, Form(f): Form<DeleteAnnouncementForm>) -> AppResult<Redirect> {
    s.check_csrf(&f.csrf)?;
    if f.considered_retraction.is_none() {
        return Err(AppError::bad("Please confirm that you have considered retracting instead."));
    }
    let Some((public_id, _)) = crate::ids::parse(&f.public_id) else {
        return Err(AppError::bad(format!("`{}` is not an announcement identifier (pp:YYYYMMDD:NNNN).", f.public_id.trim())));
    };
    let uid = s.user.id;
    db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        let p = papers::load_public(&tx, &public_id)?.ok_or_else(|| AppError::bad(format!("There is no announcement {public_id}.")))?;
        papers::require_author(&tx, p.id, uid)?;
        papers::delete(&tx, p.id, false)?;
        db::activity(&tx, uid, "deleted_announcement", &public_id)?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to("/account?notice=deleted"))
}

// ---------------------------------------------------------------------------
// Removing your name from every version of an announcement

#[derive(Deserialize)]
pub struct RemoveNameForm {
    csrf: String,
    public_id: String,
    understood: Option<String>,
}

pub async fn remove_name(State(st): State<AppState>, AuthUser(s): AuthUser, Form(f): Form<RemoveNameForm>) -> AppResult<Redirect> {
    s.check_csrf(&f.csrf)?;
    if f.understood.is_none() {
        return Err(AppError::bad("Please tick the box to confirm that you want to change every version."));
    }
    let Some((public_id, _)) = crate::ids::parse(&f.public_id) else {
        return Err(AppError::bad(format!("`{}` is not an announcement identifier (pp:YYYYMMDD:NNNN).", f.public_id.trim())));
    };
    let uid = s.user.id;
    db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        let p = papers::load_public(&tx, &public_id)?.ok_or_else(|| AppError::bad(format!("There is no announcement {public_id}.")))?;
        let listed: bool = tx.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM version_authors va JOIN paper_versions v ON v.id = va.version_id
                                     WHERE v.paper_id = ?2 AND ({}))", papers::AUTHOR_MATCH),
            params![uid, p.id],
            |r| r.get(0),
        )?;
        if !listed {
            return Err(AppError::bad(format!("Your account is not linked to any byline on {public_id}.")));
        }
        papers::remove_author_everywhere(&tx, p.id, uid)?;
        db::activity(&tx, uid, "removed_name", &public_id)?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    st.timestamp_notify.notify_one();
    Ok(Redirect::to("/account?notice=name_removed"))
}

// ---------------------------------------------------------------------------
// Account deletion (GDPR Art. 17)

fn sole_authored(c: &Connection, uid: i64) -> rusqlite::Result<Vec<(i64, Option<String>, String)>> {
    let mut st = c.prepare(
        &format!("SELECT p.id, p.public_id, v.title FROM papers p
         JOIN paper_versions v ON v.paper_id = p.id AND v.version = (SELECT MAX(version) FROM paper_versions WHERE paper_id = p.id)
         WHERE (SELECT COUNT(*) FROM version_authors WHERE version_id = v.id) = 1
           AND EXISTS (SELECT 1 FROM version_authors va WHERE va.version_id = v.id AND ({}))", papers::AUTHOR_MATCH),
    )?;
    st.query_map([uid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect()
}

fn coauthored(c: &Connection, uid: i64) -> rusqlite::Result<i64> {
    c.query_row(
        &format!("SELECT COUNT(DISTINCT v.paper_id) FROM paper_versions v JOIN version_authors va ON va.version_id = v.id
         WHERE ({}) AND (SELECT COUNT(*) FROM version_authors WHERE version_id = v.id) > 1", papers::AUTHOR_MATCH),
        [uid],
        |r| r.get(0),
    )
}

pub async fn delete_page(State(st): State<AppState>, AuthUser(s): AuthUser) -> AppResult<Html<String>> {
    let uid = s.user.id;
    let (sole, co) = db::run(&st.db, move |c| Ok((sole_authored(c, uid)?, coauthored(c, uid)?))).await?;
    let confirmation = &s.user.username;
    let ctx = Ctx::new(&st, Some(s.clone()));
    Ok(layout::page(
        &ctx,
        "Remove or delete data",
        html! {
            div.prose.settings {
                h1 { "Remove or delete data" }
                section #remove-name {
                    h2 { "Remove your name from an announcement" }
                    p {
                        "Use this form if your name should never have appeared, for example if you were listed without permission. "
                        "It permanently removes your byline and submitter credit from every version. "
                        "Readers will see that an author requested removal, without seeing who. You’ll lose access to edit the announcement. "
                        "You can’t use this form if you’re the only author of any version."
                    }
                    p { "To leave the author list from the next version onward, submit a revision without your name instead. Earlier bylines and your submitter credit will stay as they are." }
                    p.small.muted {
                        "If your name also appears in the text, "
                        @if st.cfg.contact_email.is_empty() {
                            "please contact the site’s administrators."
                        } @else {
                            "please write to " a href={ "mailto:" (st.cfg.contact_email) } { (st.cfg.contact_email) } "."
                        }
                    }
                    form.stack method="post" action="/account/remove-name" {
                        (ctx.csrf_field())
                        label { span { "Identifier of the announcement" } input type="text" name="public_id" placeholder="pp:YYYYMMDD:NNNN" required; }
                        label.check { input type="checkbox" name="understood" value="1" required; " Remove my name from every version of this announcement." }
                        div { button.danger type="submit" { "Remove my name" } }
                    }
                }
                section #announcement {
                    h2 { "Delete an announcement" }
                    p {
                        "If the result is wrong, consider retracting it from the Edit page so readers can see what happened. "
                        "Deleting an announcement permanently removes all versions, figures and history for everyone. "
                        "The identifier stays reserved."
                    }
                    form.stack method="post" action="/account/delete-announcement" {
                        (ctx.csrf_field())
                        label { span { "Identifier of the announcement" } input type="text" name="public_id" placeholder="pp:YYYYMMDD:NNNN" required; }
                        label.check { input type="checkbox" name="considered_retraction" value="1" required; " I have considered retracting instead, and want to delete it permanently." }
                        div { button.danger type="submit" { "Delete announcement" } }
                    }
                }
                section #account {
                    h2 { "Delete your account" }
                    p { "Deleting your account signs you out on all devices and removes your contact email, drafts, activity and stars. "
                        "It also withdraws your pending submissions and cancels unused links you created. "
                        a href="/privacy#retention" { "How long we keep backups" } "."
                    }
                    p {
                        "Your name stays on published announcements, including any submitter credits. Any ORCID connection is removed. "
                        @if co > 0 {
                            "You have " (util::plural(co, "announcement", "announcements")) " with co-authors. "
                            "If you want to " a href="#remove-name" { "remove your name" } ", do so before deleting your account."
                        }
                    }
                    form.stack method="post" action="/account/delete" {
                        (ctx.csrf_field())
                        @if !sole.is_empty() {
                            p { "You are the only author on these announcements." }
                            ul.compact {
                                @for (_, pid, title) in &sole {
                                    li { @if let Some(p) = pid { span.pid { (p) } " " } (crate::doc::render::plain_text(title)) }
                                }
                            }
                            label.check { input type="checkbox" name="delete_sole" value="1"; " Also permanently delete these announcements." }
                        }
                        label { span { "Type your username (" (confirmation) ") to confirm" } input type="text" name="confirm" required autocomplete="off"; }
                        div { button.danger type="submit" { "Delete my account" } }
                    }
                }
            }
        },
    ))
}

#[derive(Deserialize)]
pub struct DeleteAccountForm {
    csrf: String,
    confirm: String,
    delete_sole: Option<String>,
}

pub fn delete_user(c: &mut Connection, uid: i64, delete_sole: bool) -> Result<(), AppError> {
    let tx = db::write_tx(c)?;
    remove_account(&tx, uid, delete_sole)?;
    tx.commit()?;
    Ok(())
}

/// Deletes an account and everything that belongs to it, except the
/// announcements it is listed on (unless `delete_sole`, for those it alone
/// authored). Used for account deletion and for bans.
pub fn remove_account(tx: &Connection, uid: i64, delete_sole: bool) -> Result<(), AppError> {
    if delete_sole {
        for (pid, _, _) in sole_authored(tx, uid)? {
            papers::delete(tx, pid, false)?;
        }
    }
    {
        let mut stmt = tx.prepare("SELECT paper_id FROM paper_versions WHERE submitter_id = ?1 AND announced_at IS NULL")?;
        let ids = stmt.query_map([uid], |r| r.get::<_, i64>(0))?.collect::<Result<Vec<_>, _>>()?;
        for pid in ids {
            papers::cancel_pending(tx, pid)?;
        }
    }
    // Explicit deletes keep the interest counters right; the rest cascades.
    tx.execute("DELETE FROM interests WHERE user_id = ?1", [uid])?;
    tx.execute("DELETE FROM users WHERE id = ?1", [uid])?;
    db::gc_blobs(tx)?;
    Ok(())
}

pub async fn delete_account(State(st): State<AppState>, jar: CookieJar, AuthUser(s): AuthUser, Form(f): Form<DeleteAccountForm>) -> AppResult<Response> {
    s.check_csrf(&f.csrf)?;
    if f.confirm.trim() != s.user.username {
        return Err(AppError::bad("The confirmation does not match your account."));
    }
    let uid = s.user.id;
    let delete_sole = f.delete_sole.is_some();
    db::run(&st.db, move |c| delete_user(c, uid, delete_sole)).await?;
    let jar = jar.remove(Cookie::build(auth::SESSION_COOKIE).path("/"));
    Ok((jar, Redirect::to("/?notice=account_deleted")).into_response())
}
