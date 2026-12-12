//! Local sessions and CSRF protection.

use axum::extract::{FromRequestParts, State};
use axum::http::request::Parts;
use axum::response::{IntoResponse, Redirect, Response};
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::{Cookie, SameSite};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;

use super::AppState;
use crate::db::{self, now};
use crate::error::{AppError, AppResult};
use crate::util;

pub const SESSION_COOKIE: &str = "pp_session";

#[derive(Debug, Clone)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub can_invite: bool,
    pub can_link_orcid: bool,
    pub name: String,
    pub is_admin: bool,
    pub endorsed_at: Option<i64>,
    pub feed_categories: Vec<String>,
}

impl User {
    pub fn endorsed(&self) -> bool {
        self.endorsed_at.is_some()
    }
}

#[derive(Debug, Clone)]
pub struct Session {
    pub user: User,
    pub csrf: String,
}

impl Session {
    pub fn check_csrf(&self, token: &str) -> AppResult<()> {
        let a = self.csrf.as_bytes();
        let b = token.as_bytes();
        let same = a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0;
        if same { Ok(()) } else { Err(AppError::forbidden("The form has expired. Please reload the page and try again.")) }
    }
}

pub(super) fn token_hash(token: &str) -> String {
    util::sha256_hex(token.as_bytes())
}

async fn session_from_parts(parts: &mut Parts, state: &AppState) -> Option<Session> {
    let jar = CookieJar::from_headers(&parts.headers);
    let token = jar.get(SESSION_COOKIE)?.value().to_string();
    let hash = token_hash(&token);
    db::run(&state.db, move |c| {
        Ok(c.query_row(
            "SELECT u.id, a.username, a.can_invite, u.name, u.is_admin, u.endorsed_at, u.feed_categories, s.csrf, a.can_link_orcid
             FROM sessions s JOIN users u ON u.id = s.user_id JOIN local_accounts a ON a.user_id = u.id
             WHERE s.token_hash = ?1 AND s.expires_at > ?2",
            params![hash, now()], |r| {
                let cats: String = r.get(6)?;
                Ok(Session { user: User { id: r.get(0)?, username: r.get(1)?, can_invite: r.get(2)?, can_link_orcid: r.get(8)?,
                    name: r.get(3)?, is_admin: r.get(4)?, endorsed_at: r.get(5)?,
                    feed_categories: serde_json::from_str(&cats).unwrap_or_default() }, csrf: r.get(7)? })
            },
        )
        .optional()?)
    }).await.ok().flatten()
}

/// The signed-in user, if any.
pub struct MaybeUser(pub Option<Session>);

impl FromRequestParts<AppState> for MaybeUser {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        Ok(MaybeUser(session_from_parts(parts, state).await))
    }
}

/// A signed-in user; otherwise redirects to the sign-in page.
pub struct AuthUser(pub Session);

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        match session_from_parts(parts, state).await {
            Some(s) => Ok(AuthUser(s)),
            None => {
                let next = parts.uri.path_and_query().map(|p| p.as_str().to_string()).unwrap_or_else(|| "/".into());
                let next = if parts.method == axum::http::Method::GET { next } else { "/".into() };
                Err(AppError::LoginRequired(next))
            }
        }
    }
}

pub(super) fn session_cookie(state: &AppState, token: String, max_age_days: i64) -> Cookie<'static> {
    Cookie::build((SESSION_COOKIE, token))
        .path("/")
        .http_only(true)
        .secure(state.cfg.secure_cookies())
        .same_site(SameSite::Lax)
        .max_age(time_duration(max_age_days * 86400))
        .build()
}

fn time_duration(secs: i64) -> time::Duration {
    time::Duration::seconds(secs)
}

#[derive(Deserialize)]
pub struct NextQuery {
    pub next: Option<String>,
}
pub(super) fn store_session(
    tx: &rusqlite::Transaction<'_>,
    uid: i64,
    hash: &str,
    old_hash: Option<&str>,
    session_days: i64,
) -> AppResult<()> {
    if let Some(old) = old_hash {
        tx.execute("DELETE FROM sessions WHERE token_hash = ?1", [old])?;
    }
    let t = now();
    tx.execute("UPDATE users SET last_login_at = ?2 WHERE id = ?1", params![uid, t])?;
    tx.execute(
        "INSERT INTO sessions (token_hash, user_id, csrf, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![hash, uid, util::random_token(), t, t + session_days * 86400],
    )?;
    db::activity(tx, uid, "signed_in", "")?;
    Ok(())
}

#[derive(Deserialize)]
pub struct CsrfForm {
    pub csrf: String,
}

pub async fn logout(State(st): State<AppState>, jar: CookieJar, AuthUser(s): AuthUser, axum::Form(f): axum::Form<CsrfForm>) -> AppResult<Response> {
    s.check_csrf(&f.csrf)?;
    if let Some(c) = jar.get(SESSION_COOKIE) {
        let hash = token_hash(c.value());
        db::run(&st.db, move |c| Ok(c.execute("DELETE FROM sessions WHERE token_hash = ?1", [hash])?)).await?;
    }
    let jar = jar.remove(Cookie::build(SESSION_COOKIE).path("/"));
    Ok((jar, Redirect::to("/")).into_response())
}
