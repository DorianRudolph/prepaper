use super::transfer_notice;
use crate::local_accounts::clear_orcid_requests;
use axum::Form;
use axum::extract::{Query, State};
use axum::response::{Html, Redirect};
use axum_extra::extract::CookieJar;
use maud::html;
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;

use crate::error::{AppError, AppResult};
use crate::web::{
    AppState,
    auth::{AuthUser, MaybeUser, SESSION_COOKIE, token_hash},
    layout::{self, Ctx},
    widgets,
};
use crate::{db, orcid, util};

// Change the version when the purpose, recipient or risks described here change.
const NOTICE_VERSION: &str = "3";
pub async fn confirm(State(st): State<AppState>, AuthUser(s): AuthUser) -> AppResult<Html<String>> {
    if !s.user.can_link_orcid {
        return Err(AppError::NotFound);
    }
    let ctx = Ctx::new(&st, Some(s));
    Ok(layout::page(
        &ctx,
        "Connect ORCID",
        html! {
            div.prose {
                h1 { "Connect ORCID" }
                p {
                    "You can sign in and publish without ORCID. Your iD stays private unless you choose to display it. "
                    "You can disconnect it at any time in " a href="/account#orcid" { "Account" } "."
                }
                (transfer_notice(st.cfg.is_dev()))
                p { a href="/privacy#orcid" { "Privacy details" } }
                form.stack method="post" action="/account/orcid/connect" {
                    (ctx.csrf_field())
                    input type="hidden" name="version" value=(NOTICE_VERSION);
                    label.check {
                        input type="checkbox" name="consent" value="yes" required;
                        @if st.cfg.is_dev() {
                            "I agree to simulate verification and save the example iD on this account."
                        } @else {
                            "I explicitly consent to this one-time transfer to ORCID in the United States and to prepaper storing my verified iD until I disconnect it."
                        }
                    }
                    div.form-actions {
                        button.primary type="submit" {
                            (widgets::orcid_icon())
                            @if st.cfg.is_dev() { " Continue to demo" } @else { " Continue to ORCID" }
                        }
                        a href="/account#orcid" { "Cancel" }
                    }
                }
            }
        },
    ))
}

#[derive(Deserialize)]
pub struct ConsentForm {
    csrf: String,
    consent: Option<String>,
    version: String,
}

fn session_hash(jar: &CookieJar) -> AppResult<String> {
    jar.get(SESSION_COOKIE)
        .map(|c| token_hash(c.value()))
        .ok_or_else(expired)
}

fn expired() -> AppError {
    AppError::bad("This ORCID connection request has expired. Start again from Account.")
}

pub async fn start(
    State(st): State<AppState>,
    AuthUser(s): AuthUser,
    jar: CookieJar,
    Form(f): Form<ConsentForm>,
) -> AppResult<Redirect> {
    if !s.user.can_link_orcid {
        return Err(AppError::NotFound);
    }
    s.check_csrf(&f.csrf)?;
    if f.consent.as_deref() != Some("yes") || f.version != NOTICE_VERSION {
        return Err(AppError::bad(
            "Review the current notice and confirm the transfer to continue.",
        ));
    }
    let session = session_hash(&jar)?;
    let mock = st.cfg.is_dev();
    let state = util::random_token();
    let hash = token_hash(&state);
    db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        let uid = s.user.id;
        let linked: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM orcid_links WHERE user_id = ?1)",
            [uid],
            |r| r.get(0),
        )?;
        if linked {
            return Err(AppError::Conflict(
                "Disconnect the existing iD before connecting another.".into(),
            ));
        }
        let t = db::now();
        let saved = tx.execute(
            "INSERT INTO orcid_requests (session_hash, state_hash, consent_at, expires_at, notice_version)
                    SELECT ?1, ?2, ?3, ?4, ?5 FROM local_accounts WHERE user_id = ?6 AND can_link_orcid = 1
                    ON CONFLICT(session_hash) DO UPDATE SET
                    state_hash = excluded.state_hash, consent_at = excluded.consent_at,
                    expires_at = excluded.expires_at, notice_version = excluded.notice_version, exchanging = 0",
            params![session, hash, t, t + 600, NOTICE_VERSION, uid],
        )?;
        if saved == 0 {
            return Err(AppError::NotFound);
        }
        if mock {
            // Prevent production from trusting simulated grants or callbacks.
            db::meta_set(&tx, "mock_orcid", "1")?;
        }
        db::activity(&tx, uid, "orcid_transfer_accepted", NOTICE_VERSION)?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to(&orcid::authorize_url(&st.cfg, &state)))
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
}

pub async fn callback(
    State(st): State<AppState>,
    MaybeUser(s): MaybeUser,
    jar: CookieJar,
    Query(q): Query<CallbackQuery>,
) -> AppResult<Redirect> {
    let user = s.ok_or_else(expired)?.user;
    if !user.can_link_orcid {
        return Err(AppError::NotFound);
    }
    let uid = user.id;
    let session = session_hash(&jar)?;
    let state = token_hash(&q.state.ok_or_else(expired)?);
    let request = state.clone();
    db::run(&st.db, move |c| {
        let changed = c.execute(
            "UPDATE orcid_requests SET exchanging = 1 WHERE state_hash = ?1 AND session_hash = ?2
                                 AND expires_at > ?3 AND exchanging = 0 AND notice_version = ?4",
            params![request, session, db::now(), NOTICE_VERSION],
        )?;
        if changed != 1 {
            return Err(expired());
        }
        Ok(())
    })
    .await?;
    let verified = match (q.error.as_deref(), q.code.filter(|code| !code.is_empty())) {
        (None, Some(code)) => {
            // A browser closing mid-callback must not cancel token revocation.
            // Keep response bodies and provider errors out of request logs.
            let client = st.clone();
            tokio::spawn(
                async move { orcid::exchange_code(&client.http, &client.cfg, &code).await },
            )
            .await
            .ok()
            .and_then(Result::ok)
        }
        _ => None,
    };
    let Some(verified) = verified else {
        db::run(&st.db, move |c| {
            c.execute("DELETE FROM orcid_requests WHERE state_hash = ?1", [state])?;
            Ok(())
        })
        .await?;
        return match q.error.as_deref() {
            Some("access_denied") => Ok(Redirect::to("/account?notice=orcid_cancelled#orcid")),
            Some(_) => Err(AppError::bad(
                "ORCID could not authorize this connection. Try again from Account.",
            )),
            None => Err(AppError::bad(
                "We could not confirm ORCID verification and token revocation. No connection was saved. Check Trusted parties in your ORCID account and remove prepaper if listed.",
            )),
        };
    };
    db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        let t = db::now();
        // Recheck the session after the network call. Signing out, resetting a password
        // or disconnecting during the exchange invalidates the outstanding request.
        let consent: Option<i64> = tx
            .query_row(
                "SELECT r.consent_at FROM orcid_requests r
                JOIN sessions s ON s.token_hash = r.session_hash WHERE r.state_hash = ?1
                AND s.user_id = ?2 AND s.expires_at > ?3 AND r.expires_at > ?3",
                params![state, uid, t],
                |r| r.get(0),
            )
            .optional()?;
        let accepted_at = consent.ok_or_else(expired)?;
        if tx.execute(
            "INSERT INTO orcid_links (user_id, orcid, consent_at, notice_version, verified_at)
                       VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING",
            params![uid, verified, accepted_at, NOTICE_VERSION, t],
        )? == 0
        {
            tx.execute("DELETE FROM orcid_requests WHERE state_hash = ?1", [state])?;
            tx.commit()?;
            return Err(AppError::Conflict(
                "This account or iD already has an ORCID connection.".into(),
            ));
        }
        clear_orcid_requests(&tx, uid)?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to("/account?notice=orcid_connected#orcid"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use tower::ServiceExt;

    fn test_pool() -> db::Pool {
        let pool = db::Pool::builder()
            .max_size(1)
            .build(r2d2_sqlite::SqliteConnectionManager::memory())
            .unwrap();
        {
            let mut c = pool.get().unwrap();
            c.pragma_update(None, "foreign_keys", true).unwrap();
            db::initialize_schema(&mut c).unwrap();
            c.execute_batch(
                "INSERT INTO users (id,name,created_at) VALUES (1,'Ada',0);
                INSERT INTO local_accounts(user_id,username,salt,password_hash) VALUES(1,'ada',X'00',X'00');",
            )
            .unwrap();
            for cookie in ["first", "second"] {
                c.execute(
                    "INSERT INTO sessions VALUES (?1,1,'form-token',0,?2)",
                    params![token_hash(cookie), db::now() + 600],
                )
                .unwrap();
            }
        }
        pool
    }

    #[tokio::test]
    async fn consent_page_distinguishes_local_simulation_from_real_transfers() {
        let pool = test_pool();
        for mode in [crate::config::Mode::Dev, crate::config::Mode::Prod] {
            let mut cfg = crate::config::Config {
                mode,
                ..Default::default()
            };
            cfg.orcid.enabled = true;
            let dev = cfg.is_dev();
            let app = crate::web::router(AppState::new(cfg, pool.clone()).unwrap());
            let request = Request::get("/account/orcid/connect")
                .header(header::COOKIE, "pp_session=first")
                .body(Body::empty())
                .unwrap();
            let res = app.oneshot(request).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            let body = axum::body::to_bytes(res.into_body(), 100_000)
                .await
                .unwrap();
            let page = std::str::from_utf8(&body).unwrap();
            assert!(page.contains(&transfer_notice(dev).into_string()));
            assert!(page.contains(r#"<a href="/account#orcid">Account</a>"#));
            assert_eq!(page.contains("United States"), !dev);
            assert_eq!(page.contains("Continue to demo"), dev);
            assert!(page.contains("name=\"consent\""));
        }
    }

    #[tokio::test]
    async fn transfer_requires_current_consent_and_the_initiating_session() {
        let pool = test_pool();
        let mut cfg = crate::config::Config::default();
        cfg.orcid.enabled = true;
        cfg.orcid.authorize_url = "https://orcid.org/oauth/authorize".into();
        let app = crate::web::router(AppState::new(cfg, pool.clone()).unwrap());
        let post = |consent: &str| {
            Request::post("/account/orcid/connect")
                .header(header::COOKIE, "pp_session=first")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "csrf=form-token&version={NOTICE_VERSION}{consent}"
                )))
                .unwrap()
        };
        let callback = |state: &str, cookie: &str| {
            Request::get(format!(
                "/auth/orcid/callback?state={state}&error=access_denied"
            ))
            .header(header::COOKIE, format!("pp_session={cookie}"))
            .body(Body::empty())
            .unwrap()
        };
        let set_access = |enabled| {
            crate::local_accounts::set_orcid_access(&mut pool.get().unwrap(), "ada", enabled)
                .unwrap();
        };
        set_access(false);
        assert_eq!(
            app.clone()
                .oneshot(post("&consent=yes"))
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        set_access(true);
        for (consent, expected) in [
            ("", StatusCode::BAD_REQUEST),
            ("&consent=yes", StatusCode::SEE_OTHER),
        ] {
            let response = app.clone().oneshot(post(consent)).await.unwrap();
            assert_eq!(response.status(), expected);
            if consent.is_empty() {
                let pending: i64 = pool
                    .get()
                    .unwrap()
                    .query_row("SELECT COUNT(*) FROM orcid_requests", [], |r| r.get(0))
                    .unwrap();
                assert_eq!(pending, 0);
                continue;
            }
            let url =
                url::Url::parse(response.headers()[header::LOCATION].to_str().unwrap()).unwrap();
            let state = url.query_pairs().find(|(k, _)| k == "state").unwrap().1;
            for (cookie, status) in [
                ("second", StatusCode::BAD_REQUEST),
                ("first", StatusCode::SEE_OTHER),
                ("first", StatusCode::BAD_REQUEST),
            ] {
                assert_eq!(
                    app.clone()
                        .oneshot(callback(&state, cookie))
                        .await
                        .unwrap()
                        .status(),
                    status
                );
            }
        }

        let pending = app.clone().oneshot(post("&consent=yes")).await.unwrap();
        let url = url::Url::parse(pending.headers()[header::LOCATION].to_str().unwrap()).unwrap();
        let state = url.query_pairs().find(|(k, _)| k == "state").unwrap().1;
        set_access(false);
        assert_eq!(
            app.clone()
                .oneshot(callback(&state, "first"))
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        set_access(true);
        assert_eq!(
            app.oneshot(callback(&state, "first"))
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
    }

    #[tokio::test]
    async fn revoke_before_linking_and_allow_offline_withdrawal() {
        use axum::{Json, Router, routing::post};
        use std::collections::HashMap;
        use tokio::net::TcpListener;

        type Fields = HashMap<String, String>;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let (log, mut calls) = tokio::sync::mpsc::unbounded_channel();
        let provider = Router::new()
            .route("/token", post(|Form(f): Form<Fields>| async move {
                assert_eq!(f["grant_type"], "authorization_code");
                let code = &f["code"];
                Json(serde_json::json!({
                    "access_token": format!("access-{code}"), "refresh_token": "private-refresh",
                    "orcid": if code == "invalid" { "bad-id" } else { "0000-0002-1825-0097" },
                    "name": "Do not import"
                }))
            }))
            .route("/revoke", post(move |Form(f): Form<Fields>| {
                let log = log.clone();
                async move {
                    assert_eq!(f["client_id"], "client");
                    assert_eq!(f["client_secret"], "secret");
                    log.send(f["token"].clone()).unwrap();
                    if f["token"] == "access-fail" {
                        StatusCode::SERVICE_UNAVAILABLE
                    } else {
                        StatusCode::OK
                    }
                }
            }));
        let server = tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });
        let pool = test_pool();
        let mut cfg = crate::config::Config::default();
        cfg.orcid.enabled = true;
        cfg.orcid.client_id = "client".into();
        cfg.orcid.client_secret = "secret".into();
        cfg.orcid.authorize_url = format!("{origin}/authorize");
        cfg.orcid.token_url = format!("{origin}/token");
        cfg.orcid.revoke_url = format!("{origin}/revoke");
        let app = crate::web::router(AppState::new(cfg, pool.clone()).unwrap());
        let form = |path: &str, data: &str| {
            Request::post(path)
                .header(header::COOKIE, "pp_session=first")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!("csrf=form-token{data}")))
                .unwrap()
        };
        let export = || crate::web::account::export_json(&pool.get().unwrap(), 1).unwrap();
        let before = export()["account"].clone();
        for code in ["fail", "invalid", "ok"] {
            let start = form(
                "/account/orcid/connect",
                &format!("&version={NOTICE_VERSION}&consent=yes"),
            );
            let res = app.clone().oneshot(start).await.unwrap();
            let url = url::Url::parse(res.headers()[header::LOCATION].to_str().unwrap()).unwrap();
            let query: HashMap<_, _> = url.query_pairs().collect();
            assert_eq!(query["scope"], "/authenticate");
            let callback = Request::get(format!(
                "/auth/orcid/callback?state={}&code={code}",
                query["state"]
            ))
            .header(header::COOKIE, "pp_session=first")
            .body(Body::empty())
            .unwrap();
            let res = app.clone().oneshot(callback).await.unwrap();
            assert_eq!(calls.try_recv().unwrap(), format!("access-{code}"));
            if code == "ok" {
                assert_eq!(res.status(), StatusCode::SEE_OTHER);
                assert_eq!(export()["orcid_connection"]["show_byline"], 0);
            } else {
                assert_eq!(res.status(), StatusCode::BAD_REQUEST);
                assert!(export()["orcid_connection"].is_null());
            }
        }
        server.abort();
        let data = export();
        assert_eq!(data["account"], before);
        for secret in ["access-ok", "private-refresh", "Do not import"] {
            assert!(!data.to_string().contains(secret));
        }
        let stale = form("/account/orcid/display", "&public=yes&link_id=42");
        assert_eq!(
            app.clone().oneshot(stale).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(export()["orcid_connection"]["show_byline"], 0);
        let display = form("/account/orcid/display", "&public=yes&link_id=1");
        assert_eq!(
            app.oneshot(display).await.unwrap().status(),
            StatusCode::SEE_OTHER
        );
        assert_eq!(export()["orcid_connection"]["show_byline"], 1);
        let offline = crate::web::router(AppState::new(Default::default(), pool.clone()).unwrap());
        let disconnect = form("/account/orcid/disconnect", "");
        assert_eq!(
            offline.oneshot(disconnect).await.unwrap().status(),
            StatusCode::SEE_OTHER
        );
        assert!(export()["orcid_connection"].is_null());
        assert!(!export().to_string().contains("0000-0002-1825-0097"));
        assert_eq!(export()["account"], before);
    }
}
