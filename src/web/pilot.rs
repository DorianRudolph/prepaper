//! Pilot registration, sign-in and personalized paper claims.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Extension, Form, Router};
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::Cookie;
use maud::html;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;

use super::{AppState, contact_email, passkeys};
use super::auth::{self, AuthUser, CsrfForm, MaybeUser, NextQuery};
use super::layout::{self, Ctx, Opts};
use crate::db::{self, now};
use crate::error::{AppError, AppResult};
use crate::local_accounts as local;
use crate::{papers, util};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/claim", get(claim_page).post(claim))
        .route("/claim/register", post(register).layer(Extension(Registration::Coauthor)))
        .route("/p/{id}/claims", get(claims_page).post(issue_claim))
        .route("/login", get(login_page).post(login))
        .route("/invite", get(invite_page).post(register).layer(Extension(Registration::Invitation)))
        .route("/invite/accept", post(accept_invite))
        .route("/account/invites", post(issue_invite))
        .route("/reset-password", get(reset_page).post(reset_password))
        .route("/account/recovery", get(recovery_settings).post(replace_recovery))
}

async fn login_page(
    State(st): State<AppState>,
    MaybeUser(s): MaybeUser,
    Query(q): Query<NextQuery>,
) -> Response {
    let next = util::safe_next(q.next.as_deref());
    if s.is_some() {
        return Redirect::to(&next).into_response();
    }
    let show_demo = st.cfg.is_dev()
        && db::run(&st.db, |c| Ok(db::meta_get(c, "demo_data")?.is_some()))
            .await
            .unwrap_or(false);
    layout::page(&Ctx::new(&st, None), "Sign in", html! {
        (passkeys::script())
        h1 { "Sign in" }
        p { "You can register through an invitation or a co-author link. Everyone can read announcements." }
        form method="post" action="/passkeys/login" data-key-login hidden {
            input type="hidden" name="next" value=(next);
            button.primary type="button" { "Sign in with a passkey" }
            p.small role="status" data-key-status hidden {}
            p.small { "Or use your username and password." }
        }
        form.stack method="post" action="/login" {
            input type="hidden" name="next" value=(next);
            label { "Username " input name="username" required autocomplete="username webauthn" maxlength="32" autocapitalize="none" spellcheck="false"; }
            label { "Password " input type="password" name="password" required autocomplete="current-password"; }
            div { button.primary type="submit" { "Sign in" } }
        }
        p.small { a href="/reset-password" { "Lost your passkey or forgot your password?" } }
        @if show_demo {
            p.small { "Demo accounts: " code { "alice" } " (administrator and inviter), " code { "bob" } ", "
                code { "carol" } " and " code { "dan" } ". Password: " code { (crate::seed::DEMO_PASSWORD) } "." }
        }
        p.small { a href="/privacy#account" { "Account privacy" } }
    }).into_response()
}

/// Browsers send Origin on these form posts. This also protects sign-in
/// against a third-party page submitting someone else's credentials.
pub(super) fn check_origin(st: &AppState, headers: &HeaderMap) -> AppResult<()> {
    // Existing local bookmarks can still use password forms at the loopback IP.
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    if origin == Some(st.cfg.base_url.as_str())
        || (st.cfg.is_dev() && st.cfg.bind.starts_with("127.0.0.1:")
            && st.cfg.base_url == format!("http://{}", st.cfg.bind.replace("127.0.0.1", "localhost"))
            && origin == Some(format!("http://{}", st.cfg.bind).as_str()))
    {
        Ok(())
    } else {
        Err(AppError::forbidden(
            "Please submit the form from prepaper’s own site.",
        ))
    }
}

fn limited() -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        [(header::RETRY_AFTER, "60")],
        layout::error_page(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many attempts. Please wait a minute and try again.",
        ),
    )
        .into_response()
}

fn bad_login() -> AppError {
    AppError::forbidden("The username or password did not match.")
}

#[derive(Deserialize)]
struct LoginForm {
    username: String,
    password: String,
    next: Option<String>,
}

async fn login(
    State(st): State<AppState>,
    jar: CookieJar,
    headers: HeaderMap,
    Form(f): Form<LoginForm>,
) -> AppResult<Response> {
    check_origin(&st, &headers)?;
    let username = local::username(&f.username).ok_or_else(bad_login)?;
    if f.password.len() > 1024 {
        return Err(bad_login());
    }
    let Ok(permit) = st.login_limits.hashes.clone().try_acquire_owned() else {
        return Ok(limited());
    };
    if !st.login_limits.allow(&username) {
        return Ok(limited());
    }
    let token = util::random_token();
    let hash = auth::token_hash(&token);
    let old = jar
        .get(auth::SESSION_COOKIE)
        .map(|c| auth::token_hash(c.value()));
    let days = st.cfg.retention.session_days;
    let next = util::safe_next(f.next.as_deref());
    db::run(&st.db, move |c| {
        let _permit = permit;
        let credentials: Option<(i64, Vec<u8>, Vec<u8>)> = c.query_row(
            "SELECT user_id, salt, password_hash FROM local_accounts WHERE username = ?1", [&username],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).optional()?;
        // Do the same password work for unknown usernames and passkey-only accounts.
        let (uid, salt, expected) = credentials
            .filter(|(_, _, hash)| !hash.is_empty())
            .unwrap_or_else(|| (0, vec![0; 16], vec![0; 32]));
        if !local::password_matches(&f.password, &salt, &expected) || uid == 0 {
            return Err(bad_login());
        }
        let tx = db::write_tx(c)?;
        let still_exists = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM local_accounts WHERE user_id = ?1 AND username = ?2 AND password_hash = ?3)",
            params![uid, username, expected], |r| r.get::<_, bool>(0),
        )?;
        if !still_exists {
            return Err(bad_login());
        }
        auth::store_session(&tx, uid, &hash, old.as_deref(), days)?;
        tx.commit()?;
        Ok(())
    }).await?;
    Ok((
        jar.add(auth::session_cookie(&st, token, days)),
        Redirect::to(&next),
    )
        .into_response())
}

const USERNAME_HINT: &str = "Use 3–32 characters. Letters (A–Z, a–z), digits, periods, hyphens and underscores are allowed. Include at least one letter or digit.";

pub(super) fn signup_username(value: &str) -> AppResult<String> {
    // Keep existing usernames usable for sign-in and recovery.
    local::username(value)
        .filter(|name| name.bytes().any(|b| b.is_ascii_alphanumeric()))
        .ok_or_else(|| AppError::bad(format!("Invalid username. {USERNAME_HINT}")))
}

fn registration_fields(name: &str, coauthor: bool) -> maud::Markup {
    html! {
        (passkeys::script())
        label { "Username "
            input name="username" required autocomplete="username" autocapitalize="none" spellcheck="false" placeholder="first.last"
                minlength="3" maxlength="32" pattern=r"(?=.*[A-Za-z0-9])[A-Za-z0-9._\-]{3,32}" title=(USERNAME_HINT) aria-describedby="username-help";
        }
        div.small.muted #username-help { "Your username is private. " (USERNAME_HINT) }
        label { "Display name " input name="name" value=(name) required autocomplete="name" maxlength="200"; }
        @if coauthor {
            label.check { input type="checkbox" name="confirm" value="yes" required; " This is my byline." }
        }
        (contact_email::field(None))
        div data-key-signup=(if coauthor {"coauthor"} else {"invitation"}) hidden {
            p { "Use a passkey to sign in with your fingerprint, face, device PIN or security key." }
            button.primary type="button" { @if coauthor { "Create account and claim byline with a passkey" } @else { "Create account with a passkey" } }
            p.small role="status" data-key-status hidden {}
            p { "Or use a password instead." }
        }
        label { "Password " input type="password" name="password" required autocomplete="new-password" minlength="12" maxlength="256" aria-describedby="password-help"; }
        div.small.muted #password-help { "Use 12–256 characters. Spaces are allowed." }
        p { "After registration, save your recovery code in case you lose access to your account." }
    }
}

async fn invite_page(State(st): State<AppState>, MaybeUser(s): MaybeUser) -> Html<String> {
    let ctx = Ctx::new(&st, s);
    layout::page(
        &ctx,
        "Invitation",
        html! {
            h1 { "Invitation to submit announcements" }
            @if let Some(user) = ctx.user() {
                @if user.endorsed() {
                    p { "You can already submit announcements. Opening this page doesn’t use the invitation." }
                } @else {
                    p { "Accept this invitation to submit new announcements as " strong { (user.username) } ". Your existing bylines will stay the same." }
                }
                (link_privacy_notice())
                @if !user.endorsed() {
                    form.stack method="post" action="/invite/accept" {
                        (ctx.csrf_field())
                        input type="hidden" name="token" data-link-token;
                        div { button.primary type="submit" { "Accept invitation" } }
                    }
                }
            } @else {
                p { "Invitations can be used once and are valid for up to " (local::LINK_LIFETIME_DAYS) " days." }
                h2 { "Already have a prepaper account?" }
                p {
                    "If you’ve claimed a co-author byline, you already have an account. "
                    "Sign in with your existing account, then choose “Accept invitation” to submit new announcements. "
                    "You’ll keep your bylines and researcher ID."
                }
                a.button.primary href="/login?next=%2Finvite" data-link-sign-in { "Sign in to accept this invitation" }
                h2 { "New to prepaper?" }
                (link_privacy_notice())
                details.add-item {
                    summary.button { "Create an account" }
                    form.stack.add-box method="post" action="/invite" {
                        input type="hidden" name="token" data-link-token;
                        p { "Your byline becomes public when an announcement is published." }
                        (registration_fields("", false))
                        div.form-actions {
                            button.primary type="submit" { "Create account with a password" }
                            button type="button" data-cancel { "Cancel" }
                        }
                    }
                }
            }
            noscript { p { "Enable JavaScript to use this invitation." } }
        },
    )
}

#[derive(Deserialize)]
struct AcceptInvite {
    csrf: String,
    token: String,
}

async fn accept_invite(
    State(st): State<AppState>,
    AuthUser(s): AuthUser,
    Form(f): Form<AcceptInvite>,
) -> AppResult<Redirect> {
    s.check_csrf(&f.csrf)?;
    let hash = local::secret_hash(&f.token);
    db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        local::accept_invite(&tx, &hash, s.user.id, now())?;
        tx.commit()?;
        Ok(())
    }).await?;
    Ok(Redirect::to("/account?notice=invitation_accepted"))
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Registration {
    Invitation,
    Coauthor,
}

impl Registration {
    pub(super) fn check_confirmation(self, confirm: Option<&str>) -> AppResult<()> {
        if self == Self::Coauthor && confirm != Some("yes") {
            return Err(AppError::bad("Confirm that this is your byline before registering."));
        }
        Ok(())
    }

    pub(super) fn check_link(self, c: &Connection, hash: &str) -> AppResult<()> {
        match self {
            Self::Invitation if !local::invite_valid(c, hash, now())? => return Err(local::invalid_invite()),
            Self::Coauthor => { checked_claim(c, hash)?; }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct RegisterForm {
    token: String,
    confirm: Option<String>,
    username: String,
    name: String,
    contact_email: Option<String>,
    password: Option<String>,
    passkey: Option<String>,
}

async fn register(
    State(st): State<AppState>,
    Extension(via): Extension<Registration>,
    MaybeUser(s): MaybeUser,
    jar: CookieJar,
    headers: HeaderMap,
    Form(f): Form<RegisterForm>,
) -> AppResult<Response> {
    check_origin(&st, &headers)?;
    if s.is_some() {
        return Err(AppError::bad(
            "Sign out before registering another account.",
        ));
    }
    let username = signup_username(&f.username)?;
    let name = super::account::validated_name(&f.name)?;
    let email = contact_email::validate(f.contact_email.as_deref().unwrap_or_default())?;
    via.check_confirmation(f.confirm.as_deref())?;
    let link_hash = local::secret_hash(&f.token);
    let key = match (&f.password, &f.passkey) {
        (Some(password), None) => { check_new_password(password)?; None }
        (None, Some(payload)) => Some(passkeys::signup(&st, &jar, via, &link_hash, &username, payload)?),
        _ => return Err(AppError::bad("Choose either a passkey or a password.")),
    };
    let Ok(permit) = st.login_limits.hashes.clone().try_acquire_owned() else {
        return Ok(limited());
    };
    let token = util::random_token();
    let hash = auth::token_hash(&token);
    let days = st.cfg.retention.session_days;
    let (recovery, paper, username) = db::run(&st.db, move |c| {
        let _permit = permit;
        // Reject invalid links before hashing a password, then recheck under the write lock.
        via.check_link(c, &link_hash)?;
        let credentials = f.password.as_deref().map(local::password_hash);
        let tx = db::write_tx(c)?;
        let (uid, recovery, paper) = match via {
            Registration::Invitation => {
                let (uid, code) = local::register(&tx, &link_hash, &username, &name, credentials.as_ref(), now())?;
                (uid, code, None)
            }
            Registration::Coauthor => {
                let claim = checked_claim(&tx, &link_hash)?;
                let (uid, code) = local::register_coauthor(&tx, &username, &name, credentials.as_ref(), now())?;
                redeem_claim(&tx, &claim, &link_hash, uid)?;
                (uid, code, Some(claim.public_id))
            }
        };
        if let Some(key) = key {
            key.insert(&tx, uid, "First passkey")?;
        }
        if email.is_some() {
            local::set_contact_email(&tx, uid, email.as_deref())?;
        }
        auth::store_session(&tx, uid, &hash, None, days)?;
        tx.commit()?;
        Ok((recovery, paper, username))
    }).await?;
    let ctx = Ctx::new(&st, None);
    let page = match paper {
        Some(id) => recovery_saved(&ctx, &username, &recovery, &format!("/p/{id}"), "Go to your announcement",
            "Your account is ready and your byline is linked. You can now manage this announcement."),
        None => recovery_saved(&ctx, &username, &recovery, "/account", "Continue to your account", "Your account is ready."),
    };
    Ok((jar.add(auth::session_cookie(&st, token, days)), page).into_response())
}

fn check_new_password(password: &str) -> AppResult<()> {
    if password.len() <= 1024 && (12..=256).contains(&password.chars().count()) {
        Ok(())
    } else {
        Err(AppError::bad("Choose a password with 12–256 characters."))
    }
}

fn copyable(id: &str, text: &str, label: &str) -> maud::Markup {
    html! {
        div.copyable {
            code id=(id) translate="no" { (text) }
            button id={ "copy-" (id) } type="button" hidden { (label) }
            span.small.muted role="status" {}
        }
    }
}

fn recovery_saved(ctx: &Ctx, username: &str, code: &str, next: &str, action: &str, status: &str) -> Html<String> {
    layout::page_with(
        ctx,
        "Save your recovery code",
        Opts {
            noindex: true,
            ..Default::default()
        },
        html! {
            h1 { "Save your recovery code" }
            p { (status) }
            p { "If you lose access, you can use this code with your username " code translate="no" { (username) } " to set a new password." }
            p { strong { "We show this code only once. " } "Keep it somewhere you can access if you lose your device." }
            (copyable("recovery-code", code, "Copy code"))
            p { a.button.primary href=(next) { (action) } }
        },
    )
}

async fn reset_page(State(st): State<AppState>, MaybeUser(s): MaybeUser) -> Html<String> {
    layout::page_with(
        &Ctx::new(&st, s),
        "Reset your password",
        Opts {
            noindex: true,
            ..Default::default()
        },
        html! {
            h1 { "Reset your password" }
            p { "Enter your username and recovery code to set a password. This removes all passkeys from your account and signs you out on every device." }
            form.stack method="post" action="/reset-password" {
                label { "Username " input name="username" required autocomplete="username" maxlength="32"; }
                label { "Recovery code " input type="password" name="code" required autocomplete="off" spellcheck="false"; }
                label { "New password (12–256 characters) " input type="password" name="password" required autocomplete="new-password" minlength="12" maxlength="256"; }
                div { button.primary type="submit" { "Reset password" } }
            }
            p.small {
                "If you also lost your recovery code, contact "
                @if st.cfg.contact_email.is_empty() { a href="/legal" { "the operator" } }
                @else { a href={ "mailto:" (st.cfg.contact_email) } { "the operator" } }
                " from an address they know, if possible."
            }
        },
    )
}

#[derive(Deserialize)]
struct ResetForm {
    username: String,
    code: String,
    password: String,
}

async fn reset_password(
    State(st): State<AppState>,
    jar: CookieJar,
    headers: HeaderMap,
    Form(f): Form<ResetForm>,
) -> AppResult<Response> {
    check_origin(&st, &headers)?;
    let username = local::username(&f.username).ok_or_else(local::invalid_recovery)?;
    check_new_password(&f.password)?;
    if !st.login_limits.allow(&username) {
        return Ok(limited());
    }
    let code = f.code.trim();
    if code.len() != 43
        || !code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(local::invalid_recovery());
    }
    let Ok(permit) = st.login_limits.hashes.clone().try_acquire_owned() else {
        return Ok(limited());
    };
    let code_hash = local::secret_hash(code);
    let (replacement, username) = db::run(&st.db, move |c| {
        let _permit = permit;
        if !local::recovery_valid(c, &username, &code_hash, now())? {
            return Err(local::invalid_recovery());
        }
        let credentials = local::password_hash(&f.password);
        let tx = db::write_tx(c)?;
        let replacement = local::reset_password(&tx, &username, &code_hash, &credentials, now())?;
        tx.commit()?;
        Ok((replacement, username))
    })
    .await?;
    let jar = jar.remove(Cookie::build(auth::SESSION_COOKIE).path("/"));
    Ok((
        jar,
        recovery_saved(
            &Ctx::new(&st, None),
            &username,
            &replacement,
            "/login",
            "Sign in",
            "Your new password is set. All passkeys were removed and all sessions were signed out.",
        ),
    )
        .into_response())
}

async fn recovery_settings(State(st): State<AppState>, AuthUser(s): AuthUser) -> AppResult<Html<String>> {
    let uid = s.user.id;
    let (password, keys) = db::run(&st.db, move |c| passkeys::methods(c, uid)).await?;
    let ctx = Ctx::new(&st, Some(s));
    Ok(layout::page_with(
        &ctx, "Recovery code", Opts { noindex: true, ..Default::default() },
        html! {
            (passkeys::script())
            h1 { "Recovery code" }
            p { "Create a recovery code if you don’t have one, or replace a code you lost. Creating a code invalidates any previous one." }
            form.stack method="post" action="/account/recovery" {
                (ctx.csrf_field())
                (passkeys::confirmation(password, keys > 0, "Create recovery code"))
            }
        },
    ))
}

async fn replace_recovery(
    State(st): State<AppState>,
    AuthUser(s): AuthUser,
    jar: CookieJar,
    Form(f): Form<passkeys::Confirmation>,
) -> AppResult<Response> {
    let code = passkeys::confirmed(&st, &s, &jar, f, local::replace_recovery_code).await?;
    let username = s.user.username.clone();
    Ok(recovery_saved(
        &Ctx::new(&st, Some(s)), &username, &code, "/account", "Back to your account",
        "This code replaces any previous recovery code.",
    ).into_response())
}

fn link_privacy_notice() -> maud::Markup {
    html! {
        p {
            "Our " a href="/privacy#account" target="_blank" rel="noopener" { "privacy notice" }
            " explains what we store and what readers can see."
        }
    }
}

fn share_link(
    st: &AppState,
    ctx: &Ctx,
    path: &str,
    token: &str,
    title: &str,
    help: &str,
) -> Html<String> {
    layout::page(
        ctx,
        title,
        html! {
            h1 { (title) }
            p { (help) " The link works once and expires in " (local::LINK_LIFETIME_DAYS) " days." }
            (copyable("share-link", &format!("{}{path}#{token}", st.cfg.base_url), "Copy link"))
        },
    )
}

async fn issue_invite(
    State(st): State<AppState>,
    AuthUser(s): AuthUser,
    Form(f): Form<CsrfForm>,
) -> AppResult<Html<String>> {
    s.check_csrf(&f.csrf)?;
    let uid = s.user.id;
    let token = db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        let token = local::issue_invite(&tx, Some(uid), now())?;
        tx.commit()?;
        Ok(token)
    })
    .await?;
    Ok(share_link(
        &st,
        &Ctx::new(&st, Some(s)),
        "/invite",
        &token,
        "Invitation link",
        "Send this link privately to the researcher you want to invite.",
    ))
}

fn claimable_version(c: &Connection, public_id: &str, uid: i64) -> AppResult<(i64, i64)> {
    c.query_row(
        "SELECT p.id, v.id FROM papers p JOIN paper_versions v ON v.paper_id = p.id
         WHERE p.public_id = ?1 AND p.state = 'announced'
           AND v.version = (SELECT MAX(version) FROM paper_versions WHERE paper_id = p.id AND announced_at IS NOT NULL)
           AND (EXISTS (SELECT 1 FROM users WHERE id = ?2 AND is_admin = 1)
                OR (p.submitter_id = ?2 AND EXISTS (
                    SELECT 1 FROM version_authors va JOIN researchers r ON r.id = va.researcher_id
                    WHERE va.version_id = v.id AND r.user_id = ?2
                )))",
        params![public_id, uid], |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?.ok_or(AppError::NotFound)
}

fn available_bylines(
    c: &Connection,
    version_id: i64,
) -> rusqlite::Result<Vec<String>> {
    let mut stmt = c.prepare(
        "SELECT va.name FROM version_authors va WHERE va.version_id = ?1
           AND (SELECT COUNT(*) FROM version_authors WHERE version_id = ?1 AND name = va.name) = 1
           AND va.researcher_id IS NULL
         ORDER BY va.position",
    )?;
    stmt.query_map([version_id], |r| r.get(0))?
        .collect()
}

async fn claims_page(
    State(st): State<AppState>,
    AuthUser(s): AuthUser,
    Path(id): Path<String>,
) -> AppResult<Html<String>> {
    let uid = s.user.id;
    let pid = id.clone();
    let authors = db::run(&st.db, move |c| {
        let (_, version) = claimable_version(c, &pid, uid)?;
        Ok(available_bylines(c, version)?)
    })
    .await?;
    let ctx = Ctx::new(&st, Some(s));
    Ok(layout::page(
        &ctx,
        "Co-author links",
        html! {
            h1 { "Co-author links" }
            p { a href={ "/p/" (id) } { (id) } }
            @if authors.is_empty() {
                p { "No bylines are available to claim. You can only create a link for an unclaimed name that appears once in the author list." }
            } @else {
                p { "Send each link privately to the named co-author. Once they claim their byline, they can see pending revisions, edit, retract or delete this announcement." }
                form.stack method="post" action={ "/p/" (id) "/claims" } {
                    (ctx.csrf_field())
                    label { "Byline " select name="byline" required {
                        @for author in &authors { option value=(author) { (author) } }
                    } }
                    div { button.primary type="submit" { "Create claim link" } }
                }
                p.small { "Creating a new link replaces any previous link for the same byline and version." }
            }
        },
    ))
}

#[derive(Deserialize)]
struct IssueClaimForm {
    csrf: String,
    byline: String,
}

async fn issue_claim(
    State(st): State<AppState>,
    AuthUser(s): AuthUser,
    Path(id): Path<String>,
    Form(f): Form<IssueClaimForm>,
) -> AppResult<Html<String>> {
    s.check_csrf(&f.csrf)?;
    let uid = s.user.id;
    let token = db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        let (_, vid) = claimable_version(&tx, &id, uid)?;
        if !available_bylines(&tx, vid)?.contains(&f.byline) {
            return Err(AppError::bad("This byline is unavailable for claiming."));
        }
        let token = util::random_token();
        tx.execute(
            "INSERT INTO paper_claims (token_hash, version_id, byline, issuer_id, expires_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(version_id, byline) DO UPDATE SET token_hash = excluded.token_hash,
               issuer_id = excluded.issuer_id, expires_at = excluded.expires_at",
            params![local::secret_hash(&token), vid, f.byline, uid, now() + local::LINK_LIFETIME],
        )?;
        tx.commit()?;
        Ok(token)
    }).await?;
    Ok(share_link(
        &st,
        &Ctx::new(&st, Some(s)),
        "/claim",
        &token,
        "Byline claim link",
        "Send this link privately to the co-author whose byline you selected.",
    ))
}

async fn claim_page(State(st): State<AppState>, MaybeUser(s): MaybeUser) -> Html<String> {
    let ctx = Ctx::new(&st, s);
    layout::page(&ctx, "Claim your byline", html! {
        h1 { "Claim your byline" }
        @if ctx.user().is_none() {
            p { "Already have an account? " a href="/login?next=%2Fclaim" data-link-sign-in { "Sign in to claim your byline" } "." }
            p { "New to prepaper? Review the announcement and your name before creating an account. No separate invitation is needed." }
        } @else {
            p { "Review the announcement and byline before linking them to your account." }
        }
        (link_privacy_notice())
        form.stack method="post" action="/claim" {
            @if ctx.user().is_some() { (ctx.csrf_field()) }
            input type="hidden" name="token" data-link-token;
            div { button.primary type="submit" { "Review byline" } }
        }
        noscript { p { "Enable JavaScript to claim your byline." } }
    })
}

struct BylineClaim {
    paper_id: i64,
    public_id: String,
    title: String,
    byline: String,
}

fn checked_claim(c: &Connection, hash: &str) -> AppResult<BylineClaim> {
    let invalid = || AppError::bad("This claim link is invalid, expired, superseded or already used.");
    let (claim, vid, issuer): (BylineClaim, i64, i64) = c.query_row(
        "SELECT p.id, p.public_id, v.title, pc.byline, v.id, pc.issuer_id
         FROM paper_claims pc JOIN paper_versions v ON v.id = pc.version_id JOIN papers p ON p.id = v.paper_id
         WHERE pc.token_hash = ?1 AND pc.expires_at > ?2",
        params![hash, now()], |r| {
            let claim = BylineClaim { paper_id: r.get(0)?, public_id: r.get(1)?, title: r.get(2)?, byline: r.get(3)? };
            Ok((claim, r.get(4)?, r.get(5)?))
        },
    ).optional()?.ok_or_else(invalid)?;
    match claimable_version(c, &claim.public_id, issuer) {
        Ok((_, current)) if current == vid => {}
        Ok(_) | Err(AppError::NotFound) => return Err(invalid()),
        Err(e) => return Err(e),
    }
    if !available_bylines(c, vid)?.contains(&claim.byline) {
        return Err(invalid());
    }
    Ok(claim)
}

fn redeem_claim(tx: &rusqlite::Transaction<'_>, claim: &BylineClaim, hash: &str, uid: i64) -> AppResult<()> {
    if papers::add_member(tx, claim.paper_id, uid, &claim.byline)? == 0 {
        return Err(AppError::bad("This account already has an authorship link for the announcement."));
    }
    tx.execute("DELETE FROM paper_claims WHERE token_hash = ?1", [hash])?;
    db::activity(tx, uid, "claimed_announcement", &claim.public_id)?;
    Ok(())
}

#[derive(Deserialize)]
struct ClaimForm {
    csrf: Option<String>,
    token: String,
    confirm: Option<String>,
}

async fn claim(
    State(st): State<AppState>,
    MaybeUser(s): MaybeUser,
    headers: HeaderMap,
    Form(f): Form<ClaimForm>,
) -> AppResult<Response> {
    let confirmed = f.confirm.as_deref() == Some("yes");
    if let Some(session) = &s {
        session.check_csrf(f.csrf.as_deref().unwrap_or_default())?;
    } else {
        check_origin(&st, &headers)?;
        if confirmed {
            return Err(AppError::bad("Sign in or register to claim your byline."));
        }
    }
    let hash = local::secret_hash(&f.token);
    let uid = s.as_ref().map(|session| session.user.id);
    let claim = db::run(&st.db, move |c| {
        if let Some(uid) = uid.filter(|_| confirmed) {
            let tx = db::write_tx(c)?;
            let claim = checked_claim(&tx, &hash)?;
            redeem_claim(&tx, &claim, &hash, uid)?;
            tx.commit()?;
            Ok(claim)
        } else {
            checked_claim(c, &hash)
        }
    }).await?;
    if confirmed {
        return Ok(Redirect::to(&format!("/p/{}", claim.public_id)).into_response());
    }
    let ctx = Ctx::new(&st, s);
    Ok(layout::page(&ctx, "Confirm your byline", html! {
        h1 { "Confirm your byline" }
        p {
            "You are claiming " strong { (claim.byline) } " on "
            a href={ "/p/" (claim.public_id) } target="_blank" rel="noopener" { (crate::doc::render::plain_text(&claim.title)) }
            " (" (claim.public_id) ")."
        }
        p {
            "Your name will link to your public author page across versions. The page lists the announcements you’ve submitted or claimed. "
            "You’ll be able to view pending revisions, edit, retract or delete this announcement."
        }
        @if let Some(user) = ctx.user() {
            p {
                "You’re signed in as " strong { (user.username) } "."
                @if st.cfg.orcid.enabled { " If you enabled public ORCID display, your verified iD will also appear beside this byline." }
            }
            form.stack method="post" action="/claim" {
                (ctx.csrf_field())
                input type="hidden" name="token" value=(f.token);
                div.form-actions {
                    button.primary type="submit" name="confirm" value="yes" { "This is my byline" }
                    a href="/account" { "Cancel" }
                }
            }
        } @else {
            h2 { "Create a co-author account" }
            p {
                "This link gives you access to this announcement only. To submit new announcements, you can accept a separate invitation later. "
                "Read the " a href="/privacy#account" target="_blank" rel="noopener" { "privacy notice" } " before registering."
            }
            p { "Already registered? " a href="/login?next=%2Fclaim" data-link-sign-in { "Sign in to use your existing account" } "." }
            form.stack method="post" action="/claim/register" {
                input type="hidden" name="token" value=(f.token) data-link-token;
                (registration_fields(&claim.byline, true))
                div { button.primary type="submit" { "Create account and claim byline" } }
            }
        }
    }).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    #[test]
    fn new_usernames_need_a_letter_or_digit_anywhere() {
        for name in ["first.last", "first..last", ".alice", "alice_", "-7.", "..A"] {
            assert_eq!(signup_username(name).unwrap(), name.to_ascii_lowercase());
        }
        for name in ["...", "_-_", ".-_"] {
            assert!(signup_username(name).is_err());
            assert_eq!(local::username(name).as_deref(), Some(name));
        }
    }

    #[tokio::test]
    async fn claim_registration_only_grants_authorship_until_a_separate_invitation() {
        let pool = db::Pool::builder().max_size(1).build(r2d2_sqlite::SqliteConnectionManager::memory()).unwrap();
        let token = util::random_token();
        let hash = local::secret_hash(&token);
        let invite = {
            let mut c = pool.get().unwrap();
            c.pragma_update(None, "foreign_keys", true).unwrap();
            db::initialize_schema(&mut c).unwrap();
            c.execute_batch(
                "INSERT INTO users (id,name,is_admin,created_at) VALUES (1,'Ada',1,0);
                 INSERT INTO local_accounts(user_id,username,salt,password_hash) VALUES(1,'ada',X'00',X'00');
                 INSERT INTO papers (id,public_id,state,created_at,meta,meta_updated_at)
                   VALUES (1,'pp:20261212:0001','announced',0,'{}',0);
                 INSERT INTO paper_versions (id,paper_id,version,title,authors,abstract,body,evidence,ai_disclosure,macros,bib,source,digest,submitted_at,announced_at)
                   VALUES (1,1,1,'Example','[]','','','[]','{}','{}','','','',0,1);
                 INSERT INTO version_authors (version_id,position,name) VALUES (1,0,'Grace');",
            ).unwrap();
            c.execute(
                "INSERT INTO paper_claims VALUES (?1,1,'Grace',1,?2)",
                params![hash, now() + 600],
            ).unwrap();
            local::issue_invite(&c, None, now()).unwrap()
        };
        let state = AppState::new(Default::default(), pool.clone()).unwrap();
        let origin = state.cfg.base_url.clone();
        let app = crate::web::router(state);
        let post = |path: &str, body: String, cookie: &str| {
            let request = Request::post(path)
                .header(header::ORIGIN, &origin)
                .header(header::COOKIE, cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(body)).unwrap();
            app.clone().oneshot(request)
        };
        let signup = |username: &str, confirm: &str| {
            post("/claim/register", format!("token={token}&username={username}&name=Grace&password=example-password&confirm={confirm}&contact_email=grace%40example.org"), "")
        };
        assert_eq!(post("/claim", format!("token={token}"), "").await.unwrap().status(), StatusCode::OK);
        assert_eq!(signup("grace", "no").await.unwrap().status(), StatusCode::BAD_REQUEST);
        assert_eq!(signup("ada", "yes").await.unwrap().status(), StatusCode::BAD_REQUEST);
        let response = signup("grace", "yes").await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap();
        assert_eq!(signup("again", "yes").await.unwrap().status(), StatusCode::BAD_REQUEST);

        let (uid, csrf) = {
            let c = pool.get().unwrap();
            assert!(checked_claim(&c, &hash).is_err());
            assert_eq!(c.query_row("SELECT COUNT(*) FROM users", [], |r| r.get::<_, i64>(0)).unwrap(), 2);
            let (uid, csrf): (i64, String) = c.query_row(
                "SELECT u.id, s.csrf FROM users u JOIN sessions s ON s.user_id = u.id
                 JOIN local_accounts a ON a.user_id = u.id
                 WHERE u.endorsed_at IS NULL AND NOT u.is_admin AND NOT a.can_invite AND a.can_link_orcid", [], |r| Ok((r.get(0)?, r.get(1)?)),
            ).unwrap();
            assert!(papers::is_author(&c, 1, uid).unwrap());
            assert!(!papers::is_author(&c, 2, uid).unwrap());
            assert_eq!(local::contact_email(&c, uid).unwrap().as_deref(), Some("grace@example.org"));
            (uid, csrf)
        };
        let accept = |csrf: &str| post("/invite/accept", format!("csrf={csrf}&token={invite}"), cookie);
        assert_eq!(accept("wrong").await.unwrap().status(), StatusCode::FORBIDDEN);
        assert_eq!(accept(&csrf).await.unwrap().status(), StatusCode::SEE_OTHER);
        assert_eq!(accept(&csrf).await.unwrap().status(), StatusCode::BAD_REQUEST);
        let c = pool.get().unwrap();
        assert!(papers::is_author(&c, 1, uid).unwrap());
        assert!(c.query_row(
            "SELECT endorsed_at IS NOT NULL AND NOT is_admin AND NOT can_invite AND can_link_orcid
             FROM users u JOIN local_accounts a ON a.user_id=u.id WHERE u.id=?1", [uid], |r| r.get::<_, bool>(0),
        ).unwrap());
        assert!(!local::invite_valid(&c, &local::secret_hash(&invite), now()).unwrap());
    }
}
