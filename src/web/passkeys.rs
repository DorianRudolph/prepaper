//! Discoverable WebAuthn credentials. Keep challenge state on this server only.
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::HeaderMap;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::{Cookie, SameSite};
use maud::{Markup, html};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::json;
use webauthn_rs::prelude::*;
use webauthn_rs_proto::ResidentKeyRequirement;

use super::AppState;
use super::auth::{self, AuthUser, MaybeUser, Session};
use super::layout::{self, Ctx};
use super::pilot::{Registration, check_origin};
use crate::config::Config;
use crate::db::{self, now};
use crate::error::{ApiResult, AppError, AppResult};
use crate::{local_accounts as local, util};

const BINDING: &str = "pp_passkey";
const TTL: Duration = Duration::from_secs(300);
const MAX_KEYS: usize = 12;

pub(super) fn script() -> Markup {
    html! { script src=(super::assets::url("passkeys.js")) defer {} }
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/passkeys/request", post(request))
        .route("/passkeys/login", post(login))
        .route("/passkeys/register", post(start_signup))
        .route("/account/passkeys", get(settings).post(finish_add))
        .route("/account/passkeys/add", post(start_add))
        .route("/account/passkeys/{id}/remove", post(remove))
        .layer(DefaultBodyLimit::max(64 * 1024))
}

pub(super) struct Passkeys {
    webauthn: Option<Webauthn>,
    pending: Mutex<HashMap<String, Pending>>,
}

struct Pending {
    expires: Instant,
    browser: String,
    operation: Operation,
}

enum Operation {
    // None is an anonymous sign-in. Account changes require the same session.
    Authenticate(Option<String>, DiscoverableAuthentication),
    Create(Owner, Uuid, PasskeyRegistration),
}

#[derive(PartialEq)]
enum Owner {
    Signup(Registration, String, String),
    Account(String),
}

fn invalid() -> AppError {
    AppError::forbidden("We couldn’t verify the passkey. Please try again.")
}

fn expired() -> AppError {
    AppError::forbidden("This passkey request expired or was already used. Please try again.")
}

impl Passkeys {
    pub fn new(cfg: &Config) -> anyhow::Result<Self> {
        // WebAuthn requires a domain, including for development on localhost.
        let webauthn = match Url::parse(&cfg.base_url) {
            Ok(url)
                if url.domain().is_some()
                    && (url.scheme() == "https" || url.domain() == Some("localhost")) =>
            {
                Some(
                    WebauthnBuilder::new(url.domain().unwrap(), &url)?
                        .rp_name("prepaper")
                        .timeout(TTL)
                        .build()?,
                )
            }
            _ => None,
        };
        Ok(Self {
            webauthn,
            pending: Mutex::default(),
        })
    }

    fn server(&self) -> AppResult<&Webauthn> {
        self.webauthn
            .as_ref()
            .ok_or_else(|| AppError::bad("Passkeys require a secure domain or localhost."))
    }

    fn start(
        &self,
        st: &AppState,
        jar: CookieJar,
        operation: Operation,
        options: impl serde::Serialize,
    ) -> AppResult<Response> {
        let options = serde_json::to_value(options)?;
        let flow = util::random_token();
        let browser = jar
            .get(BINDING)
            .filter(|c| c.value().len() == 43)
            .map(|c| c.value().to_owned())
            .unwrap_or_else(util::random_token);
        let cookie = Cookie::build((BINDING, browser.clone()))
            .path("/")
            .same_site(SameSite::Strict)
            .secure(st.cfg.secure_cookies())
            .http_only(true)
            .max_age(time::Duration::seconds(TTL.as_secs() as i64));
        let mut pending = self.pending.lock().unwrap();
        let now = Instant::now();
        pending.retain(|_, p| p.expires > now);
        if pending.len() >= 1024 {
            return Err(AppError::bad(
                "Too many pending requests. Please try again later.",
            ));
        }
        pending.insert(
            flow.clone(),
            Pending {
                expires: now + TTL,
                browser,
                operation,
            },
        );
        Ok((
            jar.add(cookie),
            Json(json!({"flow":flow,"publicKey":options["publicKey"]})),
        )
            .into_response())
    }

    fn take(&self, jar: &CookieJar, flow: &str) -> AppResult<Operation> {
        let browser = jar.get(BINDING).ok_or_else(expired)?.value();
        let mut pending = self.pending.lock().unwrap();
        let entry = pending.remove(flow).ok_or_else(expired)?;
        if entry.expires <= Instant::now() || entry.browser != browser {
            return Err(expired());
        }
        Ok(entry.operation)
    }

    fn create(
        &self,
        st: &AppState,
        jar: CookieJar,
        owner: Owner,
        username: &str,
        existing: Vec<(Uuid, Vec<u8>)>,
    ) -> AppResult<Response> {
        if existing.len() >= MAX_KEYS {
            return Err(AppError::bad("Remove a passkey before adding another."));
        }
        let handle = existing
            .first()
            .map(|(h, _)| *h)
            .unwrap_or_else(|| Uuid::from_bytes(util::random_bytes()));
        let exclude = existing.into_iter().map(|(_, id)| id).collect();
        let (mut options, state) = self
            .server()?
            .start_passkey_registration(handle, username, username, Some(exclude))
            .map_err(|_| invalid())?;
        // The general passkey API also supports non-discoverable credentials.
        // Our passwordless account picker needs a resident key on every device.
        let selection = options
            .public_key
            .authenticator_selection
            .as_mut()
            .ok_or_else(invalid)?;
        selection.resident_key = Some(ResidentKeyRequirement::Required);
        selection.require_resident_key = true;
        self.start(st, jar, Operation::Create(owner, handle, state), options)
    }

    fn finish_create(&self, jar: &CookieJar, owner: Owner, payload: &str) -> AppResult<NewKey> {
        let reply: Reply<RegisterPublicKeyCredential> =
            serde_json::from_str(payload).map_err(|_| invalid())?;
        let Operation::Create(expected, handle, state) = self.take(jar, &reply.flow)? else {
            return Err(invalid());
        };
        let reg = reply.credential;
        if expected != owner
            || reg.type_ != "public-key"
            || reg.extensions.cred_props.as_ref().and_then(|p| p.rk) == Some(false)
        {
            return Err(invalid());
        }
        let key = self
            .server()?
            .finish_passkey_registration(&reg, &state)
            .map_err(|_| invalid())?;
        if key.cred_id() != &reg.raw_id || reg.raw_id.is_empty() || reg.raw_id.len() > 1023 {
            return Err(invalid());
        }
        Ok(NewKey { handle, key })
    }
}

#[derive(Deserialize)]
struct Reply<T> {
    flow: String,
    credential: T,
}

pub(super) struct NewKey {
    handle: Uuid,
    key: Passkey,
}

impl NewKey {
    pub fn insert(self, tx: &Transaction<'_>, uid: i64, label: &str) -> AppResult<()> {
        let inserted = tx.execute(
            "INSERT INTO passkeys (user_id,user_handle,credential_id,credential,label,created_at)
             SELECT ?1,?2,?3,?4,?5,?6 WHERE
                 (SELECT count(*) FROM passkeys WHERE user_id=?1) < ?7
                 AND NOT EXISTS (SELECT 1 FROM passkeys WHERE user_id=?1 AND user_handle<>?2)
             ON CONFLICT(credential_id) DO NOTHING",
            params![
                uid,
                self.handle.as_bytes().as_slice(),
                self.key.cred_id(),
                serde_json::to_string(&self.key)?,
                label,
                now(),
                MAX_KEYS as i64
            ],
        )?;
        if inserted != 1 {
            return Err(AppError::bad(
                "This passkey could not be added. Check your saved passkeys and try again.",
            ));
        }
        db::activity(tx, uid, "passkey_added", "")?;
        Ok(())
    }
}

#[derive(Deserialize)]
struct SignupForm {
    token: String,
    username: String,
    name: String,
    contact_email: Option<String>,
    via: Registration,
    confirm: Option<String>,
}

async fn start_signup(
    State(st): State<AppState>,
    MaybeUser(s): MaybeUser,
    jar: CookieJar,
    headers: HeaderMap,
    Form(f): Form<SignupForm>,
) -> ApiResult<Response> {
    check_origin(&st, &headers)?;
    if s.is_some() {
        return Err(AppError::bad("Sign out before registering another account.").into());
    }
    let username = super::pilot::signup_username(&f.username)?;
    super::account::validated_name(&f.name)?;
    super::contact_email::validate(f.contact_email.as_deref().unwrap_or_default())?;
    f.via.check_confirmation(f.confirm.as_deref())?;
    let hash = local::secret_hash(&f.token);
    let owner = Owner::Signup(f.via, hash.clone(), username.clone());
    let check = username.clone();
    db::run(&st.db, move |c| {
        f.via.check_link(c, &hash)?;
        if c.query_row(
            "SELECT EXISTS(SELECT 1 FROM local_accounts WHERE username=?1)",
            [check],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(AppError::bad(
                "That username is unavailable. Choose another one.",
            ));
        }
        Ok(())
    })
    .await?;
    Ok(st.passkeys.create(&st, jar, owner, &username, vec![])?)
}

pub(super) fn signup(
    st: &AppState,
    jar: &CookieJar,
    via: Registration,
    hash: &str,
    username: &str,
    payload: &str,
) -> AppResult<NewKey> {
    st.passkeys.finish_create(
        jar,
        Owner::Signup(via, hash.to_owned(), username.to_owned()),
        payload,
    )
}

#[derive(Deserialize)]
struct RequestForm {
    csrf: Option<String>,
}

async fn request(
    State(st): State<AppState>,
    MaybeUser(s): MaybeUser,
    jar: CookieJar,
    headers: HeaderMap,
    Form(f): Form<RequestForm>,
) -> ApiResult<Response> {
    check_origin(&st, &headers)?;
    let session = match s {
        Some(s) => {
            s.check_csrf(f.csrf.as_deref().unwrap_or_default())?;
            Some(s.csrf)
        }
        None if f.csrf.is_none() => None,
        None => return Err(expired().into()),
    };
    let (options, state) = st
        .passkeys
        .server()?
        .start_discoverable_authentication()
        .map_err(|_| invalid())?;
    Ok(st
        .passkeys
        .start(&st, jar, Operation::Authenticate(session, state), options)?)
}

struct Assertion {
    credential: PublicKeyCredential,
    state: DiscoverableAuthentication,
}

impl Assertion {
    fn parse(st: &AppState, jar: &CookieJar, csrf: Option<&str>, payload: &str) -> AppResult<Self> {
        let reply: Reply<PublicKeyCredential> =
            serde_json::from_str(payload).map_err(|_| invalid())?;
        let Operation::Authenticate(expected, state) = st.passkeys.take(jar, &reply.flow)? else {
            return Err(invalid());
        };
        if expected.as_deref() != csrf || reply.credential.type_ != "public-key" {
            return Err(invalid());
        }
        Ok(Self {
            credential: reply.credential,
            state,
        })
    }

    // Read, validate and update the same credential under one write lock.
    fn verify(self, tx: &Transaction<'_>, st: &AppState, expected: Option<i64>) -> AppResult<i64> {
        let server = st.passkeys.server()?;
        let (handle, id) = server
            .identify_discoverable_authentication(&self.credential)
            .map_err(|_| invalid())?;
        let (uid, encoded): (i64, String) = tx
            .query_row(
                "SELECT user_id,credential FROM passkeys WHERE credential_id=?1 AND user_handle=?2",
                params![id, handle.as_bytes().as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(invalid)?;
        if expected.is_some_and(|user| user != uid) {
            return Err(invalid());
        }
        let mut key: Passkey = serde_json::from_str(&encoded)?;
        let result = server
            .finish_discoverable_authentication_v2(&self.credential, self.state, &key)
            .map_err(|_| invalid())?;
        if !result.user_verified() || key.update_credential(&result).is_none() {
            return Err(invalid());
        }
        tx.execute(
            "UPDATE passkeys SET last_used_at=?2,credential=?3 WHERE credential_id=?1",
            params![id, now(), serde_json::to_string(&key)?],
        )?;
        Ok(uid)
    }
}

#[derive(Deserialize)]
struct Login {
    passkey: String,
    next: Option<String>,
}

async fn login(
    State(st): State<AppState>,
    MaybeUser(s): MaybeUser,
    jar: CookieJar,
    headers: HeaderMap,
    Form(f): Form<Login>,
) -> AppResult<Response> {
    check_origin(&st, &headers)?;
    if s.is_some() {
        return Err(AppError::bad("Sign out before switching accounts."));
    }
    let assertion = Assertion::parse(&st, &jar, None, &f.passkey)?;
    let token = util::random_token();
    let hash = auth::token_hash(&token);
    let old = jar
        .get(auth::SESSION_COOKIE)
        .map(|c| auth::token_hash(c.value()));
    let days = st.cfg.retention.session_days;
    let state = st.clone();
    db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        let uid = assertion.verify(&tx, &state, None)?;
        auth::store_session(&tx, uid, &hash, old.as_deref(), days)?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok((
        jar.add(auth::session_cookie(&st, token, days)),
        Redirect::to(&util::safe_next(f.next.as_deref())),
    )
        .into_response())
}

#[derive(Deserialize)]
pub(super) struct Confirmation {
    csrf: String,
    password: Option<String>,
    assertion: Option<String>,
}

fn current_session(tx: &Transaction<'_>, uid: i64, csrf: &str) -> AppResult<()> {
    if !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE user_id=?1 AND csrf=?2 AND expires_at>?3)",
        params![uid, csrf, now()],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(expired());
    }
    Ok(())
}

// All changes to sign-in methods or recovery codes require fresh proof of identity.
pub(super) async fn confirmed<T: Send + 'static>(
    st: &AppState,
    session: &Session,
    jar: &CookieJar,
    form: Confirmation,
    change: impl FnOnce(&Transaction<'_>, i64) -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    session.check_csrf(&form.csrf)?;
    let uid = session.user.id;
    let assertion = form
        .assertion
        .as_deref()
        .map(|value| Assertion::parse(st, jar, Some(&session.csrf), value))
        .transpose()?;
    let permit = if assertion.is_none() {
        if form
            .password
            .as_ref()
            .is_none_or(|p| p.is_empty() || p.len() > 1024)
        {
            return Err(AppError::bad(
                "Confirm with your current password or a passkey.",
            ));
        }
        if !st.login_limits.allow(&session.user.username) {
            return Err(AppError::forbidden("Please try again in a minute."));
        }
        Some(
            st.login_limits
                .hashes
                .clone()
                .try_acquire_owned()
                .map_err(|_| AppError::forbidden("Please try again in a minute."))?,
        )
    } else {
        None
    };
    let state = st.clone();
    db::run(&st.db, move |c| {
        let _permit = permit;
        // Don't hold a write lock during password hashing.
        let password = if assertion.is_none() {
            let (salt, expected): (Vec<u8>, Vec<u8>) = c.query_row(
                "SELECT salt,password_hash FROM local_accounts WHERE user_id=?1",
                [uid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if !local::password_matches(
                form.password.as_deref().unwrap_or_default(),
                &salt,
                &expected,
            ) {
                return Err(AppError::forbidden("The current password did not match."));
            }
            Some(expected)
        } else {
            None
        };
        let tx = db::write_tx(c)?;
        current_session(&tx, uid, &form.csrf)?;
        if let Some(assertion) = assertion {
            assertion.verify(&tx, &state, Some(uid))?;
        } else if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM local_accounts WHERE user_id=?1 AND password_hash=?2)",
            params![uid, password],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(expired());
        }
        let result = change(&tx, uid)?;
        tx.commit()?;
        Ok(result)
    })
    .await
}

async fn start_add(
    State(st): State<AppState>,
    AuthUser(s): AuthUser,
    jar: CookieJar,
    headers: HeaderMap,
    Form(f): Form<Confirmation>,
) -> ApiResult<Response> {
    check_origin(&st, &headers)?;
    let existing = confirmed(&st, &s, &jar, f, |tx, uid| {
        let mut stmt =
            tx.prepare("SELECT user_handle,credential_id FROM passkeys WHERE user_id=?1")?;
        let rows = stmt.query_map([uid], |r| Ok((Uuid::from_bytes(r.get(0)?), r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    })
    .await?;
    Ok(st
        .passkeys
        .create(&st, jar, Owner::Account(s.csrf), &s.user.username, existing)?)
}

#[derive(Deserialize)]
struct Addition {
    csrf: String,
    passkey: String,
    label: String,
}

async fn finish_add(
    State(st): State<AppState>,
    AuthUser(s): AuthUser,
    jar: CookieJar,
    headers: HeaderMap,
    Form(f): Form<Addition>,
) -> AppResult<Redirect> {
    check_origin(&st, &headers)?;
    s.check_csrf(&f.csrf)?;
    let label = f.label.trim().to_owned();
    if label.is_empty() || label.chars().count() > 64 || label.chars().any(char::is_control) {
        return Err(AppError::bad(
            "Give the passkey a name of up to 64 characters.",
        ));
    }
    let key = st
        .passkeys
        .finish_create(&jar, Owner::Account(s.csrf), &f.passkey)?;
    db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        current_session(&tx, s.user.id, &f.csrf)?;
        key.insert(&tx, s.user.id, &label)?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to("/account/passkeys?notice=passkey_added"))
}

async fn remove(
    State(st): State<AppState>,
    AuthUser(s): AuthUser,
    jar: CookieJar,
    Path(id): Path<i64>,
    Form(f): Form<Confirmation>,
) -> AppResult<Redirect> {
    let csrf = s.csrf.clone();
    confirmed(&st, &s, &jar, f, move |tx, uid| {
        remove_key(tx, uid, id)?;
        // A removed device may also have an open session or an outstanding enrollment.
        tx.execute(
            "DELETE FROM sessions WHERE user_id=?1 AND csrf<>?2",
            params![uid, csrf],
        )?;
        db::activity(tx, uid, "passkey_removed", "")?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to("/account/passkeys?notice=passkey_removed"))
}

fn remove_key(tx: &Transaction<'_>, uid: i64, id: i64) -> AppResult<()> {
    if tx.execute(
        "DELETE FROM passkeys WHERE id=?1 AND user_id=?2",
        params![id, uid],
    )? != 1
    {
        return Err(AppError::NotFound);
    }
    let (password, keys) = methods(tx, uid)?;
    if !password && keys == 0 {
        return Err(AppError::bad(
            "Add another passkey before removing your only sign-in method.",
        ));
    }
    Ok(())
}

pub(super) fn methods(c: &Connection, uid: i64) -> AppResult<(bool, i64)> {
    Ok(c.query_row(
        "SELECT length(password_hash)>0,(SELECT count(*) FROM passkeys WHERE user_id=?1)
        FROM local_accounts WHERE user_id=?1",
        [uid],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}

pub(super) fn confirmation(password: bool, has_passkey: bool, action: &str) -> Markup {
    html! {
        @if password {
            label { "Current password " input name="password" type="password" required autocomplete="current-password"; }
        }
        div.form-actions {
            @if password {
                button.primary type="submit" { (action) }
            }
            @if has_passkey {
                button type="button" class=[(!password).then_some("primary")] data-verify-key hidden {
                    @if password {"Confirm with a passkey"} @else {(action)}
                }
            }
        }
        @if !password {
            p.small data-no-passkeys { "Use a browser that supports passkeys with JavaScript enabled." }
        }
        p.small role="status" data-key-status hidden {}
    }
}

#[derive(Deserialize)]
struct Notice {
    notice: Option<String>,
}

async fn settings(
    State(st): State<AppState>,
    AuthUser(s): AuthUser,
    axum::extract::Query(q): axum::extract::Query<Notice>,
) -> AppResult<Html<String>> {
    let uid = s.user.id;
    let (password, keys) = db::run(&st.db, move |c| {
        let (password, _) = methods(c, uid)?;
        let mut stmt = c.prepare(
            "SELECT id,label,created_at,last_used_at FROM passkeys WHERE user_id=?1 ORDER BY id",
        )?;
        let keys = stmt
            .query_map([uid], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok((password, keys))
    })
    .await?;
    let ctx = Ctx::new(&st, Some(s)).with_notice(q.notice.as_deref());
    Ok(layout::page(
        &ctx,
        "Passkeys",
        html! {
            (script())
            h1 {"Passkeys"}
            p {"Sign in with your fingerprint, face, device PIN or security key. Your password manager may sync a passkey across devices."}
            @if keys.is_empty() { p {"You haven’t added a passkey yet."} }
            @for (id,label,created,used) in &keys {
                h2 {(label)}
                p.small {
                    "Added " (util::fmt_datetime(*created)) ". "
                    @if let Some(date)=used { "Last used " (util::fmt_datetime(*date)) "." } @else {"Not used yet."}
                }
                @if password || keys.len() > 1 {
                    details.add-item {
                        summary.button { "Remove passkey" }
                        form.stack.add-box method="post" action={ "/account/passkeys/" (id) "/remove" } {
                            (ctx.csrf_field())
                            p {"Removing this passkey also signs you out on other devices. You may still need to delete it from your password manager."}
                            (confirmation(password, true, "Remove passkey"))
                        }
                    }
                } @else { p.small {"Add another passkey before removing this one."} }
            }
            @if keys.len() < MAX_KEYS {
                h2 {"Add a passkey"}
                p {"Confirm your identity, then choose where to save your new passkey."}
                p.small data-no-passkeys { "Use a browser that supports passkeys with JavaScript enabled." }
                form.stack method="post" action="/account/passkeys" data-add-passkey hidden {
                    (ctx.csrf_field())
                    label { "Passkey name " input name="label" required maxlength="64" autocomplete="off" placeholder="e.g. Work laptop"; }
                    (confirmation(password, !keys.is_empty(), "Add passkey"))
                }
            }
            p {a href="/account" {"Back to your account"}}
        },
    ))
}

#[cfg(test)]
mod tests;
