pub mod account;
pub mod admin;
pub mod assets;
pub mod auth;
mod cache;
mod contact_email;
pub mod editor;
pub mod layout;
pub mod listing;
#[cfg(feature = "orcid-linking")]
pub mod mock;
mod orcid_link;
mod passkeys;
mod pilot;
pub mod pages;
pub mod paper;
pub mod suggest;
pub mod widgets;

use std::ops::Deref;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{DefaultBodyLimit, MatchedPath, Request};
use axum::http::{HeaderValue, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{get, post};
use tokio::sync::Notify;
use tower_http::compression::CompressionLayer;
use tower_http::trace::TraceLayer;

use crate::announce::Schedule;
use crate::config::Config;
use crate::db::Pool;

pub struct Inner {
    pub cfg: Config,
    pub db: Pool,
    pub http: reqwest::Client,
    pub timestamp_notify: Notify,
    pub login_limits: crate::local_accounts::LoginLimits,
    pub announce_notify: Notify,
    pub schedule: Schedule,
    passkeys: passkeys::Passkeys,
}

#[derive(Clone)]
pub struct AppState(pub Arc<Inner>);

impl Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl AppState {
    pub fn new(cfg: Config, db: Pool) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let schedule = Schedule::parse(&cfg.announce)?;
        layout::set_source_url(&cfg.source_url);
        Ok(AppState(Arc::new(Inner {
            passkeys: passkeys::Passkeys::new(&cfg)?,
            cfg,
            db,
            http,
            timestamp_notify: Notify::new(),
            login_limits: Default::default(),
            announce_notify: Notify::new(),
            schedule,
        })))
    }
}

pub fn router(state: AppState) -> Router {
    let figure_limit = state.cfg.limits.figure_bytes * 4 + 64 * 1024;
    let mut app = Router::new()
        .route("/", get(listing::home))
        .route("/categories", get(listing::categories))
        .route("/list/{cat}", get(listing::list_new))
        .route("/list/{cat}/recent", get(listing::list_recent))
        .route("/feed", get(listing::feed))
        .route("/search", get(listing::search))
        .route("/author/{id}", get(listing::author))
        .route("/receipt/{id}", get(crate::timestamp::download))
        .route("/receipt/{id}/{filename}", get(crate::timestamp::download))
        .route("/receipt/{id}/remove", post(paper::remove_receipt))
        .route("/admin/timestamps/retry", post(admin::retry_timestamps))
        .route("/atom/{cat}", get(listing::atom))
        .route("/updates", get(listing::updates))
        .route("/p/{id}", get(paper::show))
        .route("/p/{id}/source.md", get(paper::source_md))
        .route("/p/{id}/references.bib", get(paper::source_bib))
        .route("/p/{id}/cite.bib", get(paper::cite_bib))
        .route("/p/{id}/interest", post(paper::interest))
        .route("/p/{id}/manage", get(paper::manage).post(paper::manage_save))
        .route("/p/{id}/revise", post(paper::revise))
        .route("/p/{id}/retract", post(paper::retract))
        .route("/s/{paper_id}", get(paper::pending))
        .route("/s/{paper_id}/cancel", post(paper::cancel_pending))
        .route("/s/{paper_id}/revise", post(paper::revise))
        .route("/submit", get(editor::submit_home))
        .route("/drafts", post(editor::new_draft))
        .route("/drafts/{id}", get(editor::edit))
        .route("/drafts/{id}/submit", post(editor::submit))
        .route("/drafts/{id}/delete", post(editor::delete))
        .route("/api/drafts/{id}/sync", post(editor::sync))
        .route("/api/suggest/keywords", get(suggest::keywords_api))
        .route("/api/suggest/msc", get(suggest::msc_api))
        .route("/api/suggest/msc-filter", get(suggest::msc_filter_api))
        .route(
            "/api/drafts/{id}/figures",
            post(editor::upload_figure).layer(DefaultBodyLimit::max(figure_limit)),
        )
        .route("/api/drafts/{id}/figures/delete", post(editor::delete_figure))
        .route("/media/{file}", get(assets::media))
        .route("/static/{*path}", get(assets::static_file))
        .route("/logout", post(auth::logout))
        .route("/account", get(account::show))
        .route("/account/profile", post(account::save_profile))
        .route("/account/contact-email", get(contact_email::settings).post(contact_email::save))
        .route("/account/categories", post(account::save_categories))
        .route("/account/export", get(account::export))
        .route("/account/delete", get(account::delete_page).post(account::delete_account))
        .route("/account/delete-announcement", post(account::delete_announcement))
        .route("/account/correct-name", post(account::correct_name))
        .route("/account/remove-name", post(account::remove_name))
        .route("/admin", get(admin::show))
        .route("/admin/retract", post(admin::retract))
        .route("/admin/delete", post(admin::delete))
        .route("/admin/announce", post(admin::announce_ready))
        .route("/admin/versions/{id}/review", post(admin::review))
        .route("/admin/versions/{id}/return", post(admin::return_submission))
        .route("/about", get(pages::about))
        .route("/rules", get(pages::rules))
        .route("/privacy", get(pages::privacy))
        .route("/legal", get(pages::legal))
        .route("/licenses", get(pages::licenses))
        .route("/help", get(pages::help))
        .route("/robots.txt", get(pages::robots));
    app = app
        .route("/account/orcid/disconnect", post(orcid_link::disconnect))
        .route("/account/orcid/display", post(orcid_link::display));
    #[cfg(feature = "orcid-linking")]
    if state.cfg.orcid.enabled {
        app = app
            .route("/account/orcid/connect", get(orcid_link::confirm).post(orcid_link::start))
            .route("/auth/orcid/callback", get(orcid_link::callback));
        if state.cfg.is_dev() {
            app = app.merge(mock::routes());
        }
    }
    app.merge(pilot::routes())
        .merge(passkeys::routes())
        .fallback(pages::not_found)
        .layer(middleware::from_fn(security_headers))
        .layer(CompressionLayer::new())
        .layer(
            // Request logs carry the route template, status and latency only:
            // no IP addresses, user agents, query strings or identifiers.
            TraceLayer::new_for_http()
                .make_span_with(|req: &Request| {
                    let route = req.extensions().get::<MatchedPath>().map(|m| m.as_str().to_string()).unwrap_or_else(|| "-".into());
                    tracing::info_span!("http", method = %req.method(), route = %route)
                })
                .on_request(())
                .on_response(|res: &Response, latency: Duration, _span: &tracing::Span| {
                    tracing::info!(status = res.status().as_u16(), ms = latency.as_millis() as u64, "response");
                })
                .on_failure(()),
        )
        .with_state(state)
}

async fn security_headers(req: Request, next: Next) -> Response {
    // Some browsers apply form-action to redirects after a form submission.
    let consent_page = req.uri().path() == "/account/orcid/connect";
    let public_html = cache::public_html_policy(&req);
    let mut res = next.run(req).await;
    cache::set_headers(&mut res, public_html);
    let h = res.headers_mut();
    const CSP: &str = "default-src 'self'; img-src 'self' data:; style-src 'self'; style-src-attr 'unsafe-inline'; \
         script-src 'self'; font-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; \
         frame-ancestors 'none'; form-action 'self'";
    h.entry(header::CONTENT_SECURITY_POLICY).or_insert_with(|| {
        if consent_page {
            HeaderValue::from_str(&format!("{CSP} https://orcid.org")).expect("static consent policy")
        } else {
            HeaderValue::from_static(CSP)
        }
    });
    h.insert("x-dns-prefetch-control", HeaderValue::from_static("off"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    // Browsers refuse to load our figures, fonts and other files into pages of
    // other sites (no hotlinking); opening a URL directly still works.
    h.insert("cross-origin-resource-policy", HeaderValue::from_static("same-origin"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("same-origin"));
    h.insert("permissions-policy", HeaderValue::from_static("camera=(), microphone=(), geolocation=()"));
    res
}
