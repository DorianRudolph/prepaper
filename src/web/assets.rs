//! Static assets (embedded in the binary, fingerprinted for long-lived caching
//! at Cloudflare and in browsers) and content-addressed figure media.

use std::collections::HashMap;
use std::sync::LazyLock;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;

use super::AppState;
use super::auth::MaybeUser;
use crate::papers;
use crate::db;
use crate::error::AppError;

struct Asset {
    bytes: &'static [u8],
    mime: &'static str,
    hash: String,
}

macro_rules! asset {
    ($path:literal, $mime:literal) => {
        ($path, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/static/", $path)) as &'static [u8], $mime)
    };
}

static ASSETS: LazyLock<HashMap<&'static str, Asset>> = LazyLock::new(|| {
    let list: &[(&str, &[u8], &str)] = &[
        asset!("app.css", "text/css; charset=utf-8"),
        asset!("mathmlfixes.css", "text/css; charset=utf-8"),
        asset!("passkeys.js", "text/javascript; charset=utf-8"),
        asset!("app.js", "text/javascript; charset=utf-8"),
        asset!("editor.js", "text/javascript; charset=utf-8"),
        asset!("orcid-id.svg", "image/svg+xml"),
        asset!("favicon.svg", "image/svg+xml"),
        asset!("fonts/IBMPlexSerif-Regular.woff2", "font/woff2"),
        asset!("fonts/IBMPlexSerif-Italic.woff2", "font/woff2"),
        asset!("fonts/IBMPlexSerif-SemiBold.woff2", "font/woff2"),
        asset!("fonts/IBMPlexSerif-Bold.woff2", "font/woff2"),
        asset!("fonts/IBMPlexSerif-BoldItalic.woff2", "font/woff2"),
        asset!("fonts/IBMPlexSans-Regular.woff2", "font/woff2"),
        asset!("fonts/IBMPlexSans-Italic.woff2", "font/woff2"),
        asset!("fonts/IBMPlexSans-Bold.woff2", "font/woff2"),
        asset!("fonts/IBMPlexMono-Regular.woff2", "font/woff2"),
        asset!("fonts/IBMPlexMath-Regular.woff2", "font/woff2"),
        asset!("fonts/OFL-Plex.txt", "text/plain; charset=utf-8"),
        ("LICENSE.txt", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/LICENSE")), "text/plain; charset=utf-8"),
    ];
    list.iter()
        .map(|(p, b, m)| (*p, Asset { bytes: b, mime: m, hash: crate::util::sha256_hex(b)[..10].to_string() }))
        .collect()
});

/// URL of a static asset including its content hash.
pub fn url(path: &str) -> String {
    match ASSETS.get(path) {
        Some(a) => format!("/static/{path}?v={}", a.hash),
        None => format!("/static/{path}"),
    }
}

#[derive(Deserialize)]
pub struct V {
    v: Option<String>,
}

pub async fn static_file(Path(path): Path<String>, Query(q): Query<V>) -> Response {
    let Some(a) = ASSETS.get(path.as_str()) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    // Fonts never change under a given name; other files are immutable when
    // requested with their current fingerprint.
    let immutable = path.starts_with("fonts/") || q.v.as_deref() == Some(a.hash.as_str());
    let cache = if immutable { "public, max-age=31536000, immutable" } else { "public, max-age=300" };
    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(a.mime)),
            (header::CACHE_CONTROL, HeaderValue::from_static(cache)),
            (header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*")),
        ],
        a.bytes,
    )
        .into_response()
}

/// Figures, addressed by the SHA-256 of their (sanitised) bytes.
pub async fn media(State(st): State<AppState>, MaybeUser(viewer): MaybeUser, Path(file): Path<String>) -> Result<Response, AppError> {
    let hash = file.split('.').next().unwrap_or("").to_string();
    if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(AppError::NotFound);
    }
    let row = db::run(&st.db, move |c| {
        let tx = c.transaction()?;
        let public: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM version_figures f JOIN paper_versions v ON v.id = f.version_id
                           WHERE f.blob_hash = ?1 AND v.announced_at IS NOT NULL)",
            [&hash], |r| r.get(0),
        )?;
        if !public {
            let Some(s) = &viewer else { return Err(AppError::NotFound) };
            let uid = s.user.id;
            let mut drafts = tx.prepare(
                "SELECT d.paper_id FROM draft_figures f JOIN drafts d ON d.id = f.draft_id
                 WHERE f.blob_hash = ?1 AND d.user_id = ?2",
            )?;
            let mut allowed = false;
            for pid in drafts.query_map(params![hash, uid], |r| r.get::<_, Option<i64>>(0))? {
                if match pid? { Some(pid) => papers::is_author(&tx, pid, uid)?, None => true } {
                    allowed = true;
                    break;
                }
            }
            if !allowed {
                let mut pending = tx.prepare(
                    "SELECT v.paper_id FROM version_figures f JOIN paper_versions v ON v.id = f.version_id
                     WHERE f.blob_hash = ?1 AND v.announced_at IS NULL",
                )?;
                for pid in pending.query_map([&hash], |r| r.get::<_, i64>(0))? {
                    if s.user.is_admin || papers::is_author(&tx, pid?, uid)? {
                        allowed = true;
                        break;
                    }
                }
            }
            if !allowed {
                return Err(AppError::NotFound);
            }
        }
        let (mime, data): (String, Vec<u8>) = tx.query_row(
            "SELECT mime, data FROM blobs WHERE hash = ?1", [&hash], |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional()?.ok_or(AppError::NotFound)?;
        Ok((mime, data, public))
    }).await?;
    let (mime, data, public) = row;
    let mut res = data.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_str(&mime).unwrap_or(HeaderValue::from_static("application/octet-stream")));
    if public {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
        h.insert("cdn-cache-control", HeaderValue::from_static("public, max-age=3600"));
    } else {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    }
    // Even though SVGs are sanitised, never let them run anything when opened
    // directly, and never let another site show them in a frame.
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; img-src data:; sandbox; frame-ancestors 'none'"),
    );
    h.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("inline"));
    Ok(res)
}
