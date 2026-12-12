use axum::extract::{MatchedPath, Request};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::Response;
use axum_extra::extract::CookieJar;

use super::auth::SESSION_COOKIE;

const EDGE: &str = "cloudflare-cdn-cache-control";

// Match route templates exactly so private subpaths never inherit a public policy.
pub(super) fn public_html_policy(req: &Request) -> Option<HeaderValue> {
    let policy = match req.extensions().get::<MatchedPath>()?.as_str() {
        "/" | "/categories" | "/feed" | "/p/{id}" | "/author/{id}" => "public, max-age=60",
        "/search" => "public, max-age=30",
        "/about" | "/rules" | "/privacy" | "/legal" | "/licenses" | "/help" => "public, max-age=3600",
        _ => return None,
    };
    if !matches!(*req.method(), Method::GET | Method::HEAD)
        || req.headers().contains_key(header::AUTHORIZATION)
        || CookieJar::from_headers(req.headers()).get(SESSION_COOKIE).is_some()
    {
        return None;
    }
    Some(HeaderValue::from_static(policy))
}

pub(super) fn set_headers(res: &mut Response, public_html: Option<HeaderValue>) {
    let ok = res.status() == StatusCode::OK;
    let h = res.headers_mut();
    // Preserve explicit handler policies, including private responses and public assets.
    if h.contains_key(header::CACHE_CONTROL) {
        return;
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    if let Some(policy) = public_html
        && ok
        && !h.contains_key(header::SET_COOKIE)
        && h.get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.split(';').next() == Some("text/html"))
    {
        h.insert(EDGE, policy);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db, doc, papers, web};
    use axum::body::Body;
    use axum::response::{Html, IntoResponse};
    use tower::ServiceExt;

    #[tokio::test]
    async fn anonymous_html_uses_route_specific_edge_ttls() {
        let pool = db::Pool::builder()
            .max_size(1)
            .build(r2d2_sqlite::SqliteConnectionManager::memory())
            .unwrap();
        {
            let mut c = pool.get().unwrap();
            db::initialize_schema(&mut c).unwrap();
            c.execute_batch(
                "INSERT INTO users (id,name,created_at) VALUES (1,'Ada',0);
                 INSERT INTO local_accounts(user_id,username,salt,password_hash) VALUES(1,'ada',X'00',X'00');",
            )
            .unwrap();
            let tx = c.transaction().unwrap();
            web::auth::store_session(&tx, 1, &web::auth::token_hash("valid"), None, 1).unwrap();
            let content = doc::VersionContent {
                title: "Test result".into(),
                authors: vec![doc::Author { name: "Ada".into() }],
                abstract_: "Abstract.".into(),
                body: "Claim.".into(),
                evidence: vec![],
                ai_disclosure: Default::default(),
                macros: Default::default(),
                bib: String::new(),
            };
            let version = papers::NewVersion {
                content: &content,
                source: "",
                figures: &[],
            };
            papers::submit(&tx, 1, None, &version, doc::PaperMeta::default()).unwrap();
            tx.execute_batch(
                "UPDATE papers SET state = 'announced', public_id = 'pp:20261212:0001', announced_at = 1;
                 UPDATE paper_versions SET announced_at = 1;",
            )
            .unwrap();
            tx.commit().unwrap();
        }
        let app = web::router(web::AppState::new(Default::default(), pool).unwrap());
        for (path, ttl) in [
            ("/", 60),
            ("/categories", 60),
            ("/feed?range=week", 60),
            ("/author/1", 60),
            ("/p/pp:20261212:0001", 60),
            ("/search?q=proof", 30),
            ("/about", 3600),
            ("/privacy", 3600),
        ] {
            let req = Request::get(path).body(Body::empty()).unwrap();
            let res = app.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK, "{path}");
            assert_eq!(res.headers()[EDGE], format!("public, max-age={ttl}"), "{path}");
            assert_eq!(res.headers()[header::CACHE_CONTROL], "private, no-store");
        }
        let req = Request::get("/p/pp:20261212:0001")
            .header(header::COOKIE, "other=1; pp_session=valid")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert!(!res.headers().contains_key(EDGE));
        assert_eq!(res.headers()[header::CACHE_CONTROL], "private, no-store");
        let body = axum::body::to_bytes(res.into_body(), 1_000_000).await.unwrap();
        assert!(std::str::from_utf8(&body).unwrap().contains("csrf-token"));

        for req in [
            Request::get("/about").header(header::COOKIE, "pp_session=expired"),
            Request::get("/feed").header(header::AUTHORIZATION, "Bearer token"),
            Request::get("/login"),
            Request::get("/p/invalid"),
            Request::get("/p/invalid/manage"),
            Request::get("/search?q=pp:20261212:0001"),
            Request::post("/"),
        ] {
            let res = app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
            assert!(!res.headers().contains_key(EDGE));
            assert_eq!(res.headers()[header::CACHE_CONTROL], "private, no-store");
        }
    }

    #[test]
    fn response_can_veto_public_caching() {
        for mut res in [
            ([(header::SET_COOKIE, "example=value")], Html("page")).into_response(),
            ([(header::CACHE_CONTROL, "no-store")], Html("page")).into_response(),
            (StatusCode::NOT_FOUND, Html("missing")).into_response(),
            "plain text".into_response(),
        ] {
            set_headers(&mut res, Some(HeaderValue::from_static("public, max-age=60")));
            assert!(!res.headers().contains_key(EDGE));
        }
    }
}
