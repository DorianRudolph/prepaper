//! Local development stand-in for the ORCID authorization, token and revocation endpoints.
struct DemoIdentity {
    name: &'static str,
    orcid: &'static str,
}
const DEMO_IDENTITIES: &[DemoIdentity] = &[
    DemoIdentity {
        name: "Alice Example",
        orcid: "0000-0000-0000-001X",
    },
    DemoIdentity {
        name: "Bob Example",
        orcid: "0000-0000-0000-0028",
    },
];
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use maud::html;
use serde::Deserialize;

use crate::error::{AppError, AppResult};
use crate::web::AppState;
use crate::web::layout::{self, Ctx};
use crate::{orcid, util};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/_mock/orcid/oauth/authorize", get(authorize_page).post(authorize_approve))
        .route("/_mock/orcid/oauth/token", post(token))
        .route("/_mock/orcid/oauth/revoke", post(revoke))
}

struct PendingCode {
    orcid: String,
    name: String,
    redirect_uri: String,
    created: Instant,
}

static CODES: LazyLock<Mutex<HashMap<String, PendingCode>>> = LazyLock::new(Default::default);

#[derive(Deserialize)]
pub struct AuthorizeQ {
    client_id: String,
    redirect_uri: String,
    state: Option<String>,
    scope: Option<String>,
    response_type: Option<String>,
}

pub async fn authorize_page(State(st): State<AppState>, Query(q): Query<AuthorizeQ>) -> AppResult<Html<String>> {
    if q.client_id != st.cfg.orcid.client_id || q.redirect_uri != orcid::redirect_uri(&st.cfg) {
        return Err(AppError::bad("Mock ORCID: unknown client_id or redirect_uri not registered."));
    }
    if q.response_type.as_deref() != Some("code") || q.scope.as_deref() != Some("/authenticate") {
        return Err(AppError::bad(
            "Mock ORCID: expected response_type=code and scope=/authenticate.",
        ));
    }
    let ctx = Ctx {
        session: None,
        dev: true,
        notice: None,
    };
    let state = q.state.unwrap_or_default();
    Ok(layout::page(
        &ctx,
        "Mock ORCID verification",
        html! {
            div.mock-orcid {
                h1 { "Mock ORCID" }
                p.muted { "Development stand-in for orcid.org. Choose an iD to connect to your local account. "
                    "The server exchanges the authorization code and immediately revokes the mock token." }
                div.table-scroll { table.list {
                    tbody {
                        @for d in DEMO_IDENTITIES {
                            tr {
                                td {
                                    form.inline method="post" action="/_mock/orcid/oauth/authorize" {
                                        input type="hidden" name="orcid" value=(d.orcid);
                                        input type="hidden" name="state" value=(state);
                                        input type="hidden" name="redirect_uri" value=(q.redirect_uri);
                                        button.primary type="submit" { (d.name) }
                                    }
                                }
                                td { span.id { (d.orcid) } }

                            }
                        }
                    }
                } }
                form.inline method="post" action="/_mock/orcid/oauth/authorize" {
                    input type="hidden" name="deny" value="1";
                    input type="hidden" name="orcid" value="";
                    input type="hidden" name="state" value=(state);
                    input type="hidden" name="redirect_uri" value=(q.redirect_uri);
                    button.link type="submit" { "Deny access" }
                }
            }
        },
    ))
}

#[derive(Deserialize)]
pub struct ApproveForm {
    orcid: String,
    state: String,
    redirect_uri: String,
    deny: Option<String>,
}

pub async fn authorize_approve(State(st): State<AppState>, Form(f): Form<ApproveForm>) -> AppResult<Redirect> {
    if f.redirect_uri != orcid::redirect_uri(&st.cfg) {
        return Err(AppError::bad("Mock ORCID: redirect_uri not registered."));
    }
    let mut target = url::Url::parse(&f.redirect_uri).map_err(|_| AppError::bad("bad redirect_uri"))?;
    if f.deny.is_some() {
        target
            .query_pairs_mut()
            .append_pair("error", "access_denied")
            .append_pair("state", &f.state);
        return Ok(Redirect::to(target.as_str()));
    }
    let demo = identity(&f.orcid).ok_or_else(|| AppError::bad("Choose one of the mock accounts."))?;
    let code = util::random_token();
    {
        let mut codes = CODES.lock().unwrap();
        codes.retain(|_, c| c.created.elapsed() < Duration::from_secs(600));
        codes.insert(
            code.clone(),
            PendingCode {
                orcid: demo.orcid.to_string(),
                name: demo.name.to_string(),
                redirect_uri: f.redirect_uri.clone(),
                created: Instant::now(),
            },
        );
    }
    target
        .query_pairs_mut()
        .append_pair("code", &code)
        .append_pair("state", &f.state);
    Ok(Redirect::to(target.as_str()))
}

#[derive(Deserialize)]
pub struct TokenForm {
    client_id: String,
    client_secret: String,
    grant_type: String,
    code: String,
    redirect_uri: String,
}

pub async fn token(State(st): State<AppState>, Form(f): Form<TokenForm>) -> Response {
    let err = |status: StatusCode, e: &str| (status, Json(serde_json::json!({ "error": e }))).into_response();
    if f.client_id != st.cfg.orcid.client_id || f.client_secret != st.cfg.orcid.client_secret {
        return err(StatusCode::UNAUTHORIZED, "invalid_client");
    }
    if f.grant_type != "authorization_code" {
        return err(StatusCode::BAD_REQUEST, "unsupported_grant_type");
    }
    let Some(c) = CODES.lock().unwrap().remove(&f.code) else {
        return err(StatusCode::BAD_REQUEST, "invalid_grant");
    };
    if c.redirect_uri != f.redirect_uri || c.created.elapsed() > Duration::from_secs(600) {
        return err(StatusCode::BAD_REQUEST, "invalid_grant");
    }
    Json(serde_json::json!({
        "access_token": util::random_token(),
        "token_type": "bearer",
        "refresh_token": util::random_token(),
        "expires_in": 631138518,
        "scope": "/authenticate",
        "name": c.name,
        "orcid": c.orcid,
    }))
    .into_response()
}

fn identity(orcid: &str) -> Option<&'static DemoIdentity> {
    DEMO_IDENTITIES.iter().find(|d| d.orcid == orcid)
}

#[derive(Deserialize)]
struct RevokeForm {
    client_id: String,
    client_secret: String,
    token: String,
}

async fn revoke(State(st): State<AppState>, Form(f): Form<RevokeForm>) -> StatusCode {
    if f.client_id != st.cfg.orcid.client_id || f.client_secret != st.cfg.orcid.client_secret {
        return StatusCode::UNAUTHORIZED;
    }
    if f.token.is_empty() {
        return StatusCode::BAD_REQUEST;
    }
    // Mock tokens confer no access and are never retained.
    StatusCode::OK
}
