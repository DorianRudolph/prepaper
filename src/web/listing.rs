//! Front page, arXiv-style listings, the interest-ranked feed, search,
//! author pages, the personal updates feed and Atom feeds.

use std::collections::HashSet;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use chrono::Utc;
use maud::{Markup, PreEscaped, html};
use rusqlite::Connection;
use serde::Deserialize;

use super::AppState;
use super::auth::{AuthUser, MaybeUser};
use super::layout::{self, Ctx, Opts};
use super::widgets;
use crate::categories::{self, GROUPS};
use crate::db::{self, now};
use crate::doc::render::{self, Math};
use crate::error::{AppError, AppResult};
use crate::msc;
use crate::papers::{self, Filter, Item, Order};
use crate::util;

const PER_PAGE: i64 = 50;
/// How many of the newest announcements the home page shows, by day: the
/// latest day, filled up with earlier ones while few are announced.
const HOME_LATEST: i64 = 30;

#[derive(Deserialize, Default)]
pub struct NoticeQ {
    pub notice: Option<String>,
}

fn my_interests(conn: &Connection, user_id: Option<i64>, items: &[Item]) -> rusqlite::Result<HashSet<i64>> {
    let Some(uid) = user_id else { return Ok(HashSet::new()) };
    if items.is_empty() {
        return Ok(HashSet::new());
    }
    let ids: Vec<String> = items.iter().map(|i| i.paper_id.to_string()).collect();
    let mut st = conn.prepare(&format!("SELECT paper_id FROM interests WHERE user_id = ?1 AND paper_id IN ({})", ids.join(",")))?;
    st.query_map([uid], |r| r.get(0))?.collect()
}

/// Expand a category or group id into the list of categories it covers.
fn expand(cat: &str) -> Option<(Vec<String>, String)> {
    if let Some(g) = categories::group(cat) {
        return Some((g.categories.iter().map(|(c, _)| c.to_string()).collect(), g.name.to_string()));
    }
    categories::name(cat).map(|n| (vec![cat.to_string()], n.to_string()))
}

pub async fn home(State(st): State<AppState>, MaybeUser(s): MaybeUser, Query(q): Query<NoticeQ>) -> AppResult<Html<String>> {
    let uid = s.as_ref().map(|s| s.user.id);
    let (latest, total, mine) = db::run(&st.db, move |c| {
        let (latest, total) = papers::list(c, &Filter::default(), Order::Newest, HOME_LATEST, 0)?;
        let mine = my_interests(c, uid, &latest)?;
        Ok((latest, total, mine))
    })
    .await?;
    // Grouped by the (UTC) day of their latest version's announcement.
    let mut days: Vec<(i64, Vec<&Item>)> = Vec::new();
    for it in &latest {
        let day = util::ts(it.version_announced_at).date_naive();
        match days.last_mut() {
            Some((t, items)) if util::ts(*t).date_naive() == day => items.push(it),
            _ => days.push((it.version_announced_at, vec![it])),
        }
    }
    let ctx = Ctx::new(&st, s).with_notice(q.notice.as_deref());
    let next = crate::announce::next_announcement(&st);
    Ok(layout::page(
        &ctx,
        "",
        html! {
            div.listing {
                @if ctx.session.is_none() {
                    p.lede { "Announce a research result before you finish the paper. Get a dated record you can cite and find collaborators." }
                }
                div.page-head {
                    h2 { "Latest announcements" }
                    a.head-link href="/feed?range=all&collab=seeking" { "Seeking collaborators" }
                }
                @if latest.is_empty() {
                    p.muted { "Nothing has been announced yet." }
                }
                @for (at, items) in &days {
                    h3.day { (util::fmt_day(*at)) }
                    @for it in items {
                        (widgets::item(&ctx, it, &mine, true, None))
                    }
                }
                @if total > latest.len() as i64 {
                    p {
                        // The latest day alone fills the page.
                        @if days.len() == 1 { a href="/feed?range=day&sort=new" { "Show all from this day" } " · " }
                        a href="/feed?range=all&sort=new" { "All announcements" }
                    }
                }
                p.small.muted { "Next announcement: " (util::fmt_datetime(next)) "." }
            }
        },
    ))
}

fn category_counts(c: &Connection) -> rusqlite::Result<Vec<(String, i64)>> {
    let mut st = c.prepare(
        "SELECT pc.category, COUNT(*) FROM paper_categories pc JOIN papers p ON p.id = pc.paper_id
         WHERE p.public_id IS NOT NULL GROUP BY pc.category",
    )?;
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
}

pub async fn categories(State(st): State<AppState>, MaybeUser(s): MaybeUser) -> AppResult<Html<String>> {
    let counts = db::run(&st.db, |c| Ok(category_counts(c)?)).await?;
    let ctx = Ctx::new(&st, s);
    Ok(layout::page(
        &ctx,
        "Categories",
        html! {
            h1 { "Categories" }
            @for g in GROUPS {
                section {
                    h2 { a href={ "/feed?cat=" (g.id) } { (g.name) } }
                    ul.catlist {
                        @for (c, n) in g.categories {
                            @let k = counts.iter().find(|(cc, _)| cc == c).map(|(_, k)| *k).unwrap_or(0);
                            li {
                                a href={ "/feed?cat=" (c) } { span.id { (c) } " " (n) }
                                @if k > 0 { " " span.muted { "(" (k) ")" } }
                            }
                        }
                    }
                }
            }
        },
    ))
}

// The arXiv-style category listings are views of the feed.
pub async fn list_new(Path(cat): Path<String>) -> AppResult<Redirect> {
    expand(&cat).ok_or(AppError::NotFound)?;
    Ok(Redirect::permanent(&format!("/feed?cat={}&range=day", util::urlencode(&cat))))
}

pub async fn list_recent(Path(cat): Path<String>) -> AppResult<Redirect> {
    expand(&cat).ok_or(AppError::NotFound)?;
    Ok(Redirect::permanent(&format!("/feed?cat={}&range=week&sort=new", util::urlencode(&cat))))
}

fn atom_link(cat: &str) -> Markup {
    html! { link rel="alternate" type="application/atom+xml" title={ "prepaper " (cat) } href={ "/atom/" (cat) }; }
}

#[derive(Deserialize, Default)]
pub struct FeedQ {
    range: Option<String>,
    sort: Option<String>,
    cat: Option<String>,
    keyword: Option<String>,
    msc: Option<String>,
    collab: Option<String>,
    page: Option<i64>,
}

const RANGES: &[(&str, &str)] = &[("day", "Latest"), ("week", "Week"), ("month", "Month"), ("all", "All time")];

/// The one listing page: all announcements, or one category or group, over a
/// period, ranked by interest or date. `range=day` is the latest
/// announcement (of the chosen category), as in arXiv's daily listings.
pub async fn feed(State(st): State<AppState>, MaybeUser(s): MaybeUser, Query(q): Query<FeedQ>) -> AppResult<Html<String>> {
    let range = q.range.clone().filter(|r| RANGES.iter().any(|(k, _)| k == r)).unwrap_or_else(|| "week".into());
    let sort = if q.sort.as_deref() == Some("new") { "new" } else { "interest" };
    let page = q.page.unwrap_or(1).max(1);
    let cat = q.cat.clone().filter(|c| !c.is_empty());
    let keyword = q.keyword.clone().map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
    let msc_q = q.msc.clone().map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
    let msc_prefix = msc_q.as_deref().and_then(msc::prefix);
    let collab = q.collab.clone().filter(|c| c == "seeking" || c == "open");
    let user_cats = s.as_ref().map(|s| s.user.feed_categories.clone()).unwrap_or_default();
    let (cats, heading): (Option<Vec<String>>, Option<(String, String)>) = match cat.as_deref() {
        Some("mine") => (if user_cats.is_empty() { None } else { Some(expand_all(&user_cats)) }, Some(("My categories".into(), String::new()))),
        Some(c) => {
            let (list, name) = expand(c).ok_or(AppError::NotFound)?;
            (Some(list), Some((name, c.to_string())))
        }
        None => (None, None),
    };
    let uid = s.as_ref().map(|s| s.user.id);
    let range2 = range.clone();
    let cats2 = cats.clone();
    let msc_prefix2 = msc_prefix.clone();
    let (items, total, mine, day) = db::run(&st.db, move |c| {
        let msc_prefix = msc_prefix2;
        let day = match range2.as_str() {
            "day" => match &cats2 {
                Some(list) => papers::last_announcement_for(c, list)?,
                None => papers::last_announcement(c)?,
            },
            _ => None,
        };
        let since = match range2.as_str() {
            "day" => day.map(|t| t - 1),
            "week" => Some(now() - 7 * 86400),
            "month" => Some(now() - 31 * 86400),
            _ => None,
        };
        let f = Filter { categories: cats2, keyword, msc: msc_prefix.clone(), since, collaboration: collab, ..Default::default() };
        let order = if sort == "new" { Order::Newest } else { Order::Interest };
        let (items, total) = papers::list(c, &f, order, PER_PAGE, (page - 1) * PER_PAGE)?;
        let mine = my_interests(c, uid, &items)?;
        Ok((items, total, mine, day))
    })
    .await?;
    let ctx = Ctx::new(&st, s);
    let query = |r: &str, so: &str| -> String {
        let mut parts = vec![format!("range={r}"), format!("sort={so}")];
        if let Some(c) = &q.cat { if !c.is_empty() { parts.push(format!("cat={}", util::urlencode(c))); } }
        if let Some(k) = &q.keyword { if !k.is_empty() { parts.push(format!("keyword={}", util::urlencode(k))); } }
        if let Some(m) = &q.msc { if !m.is_empty() { parts.push(format!("msc={}", util::urlencode(m))); } }
        if let Some(c) = &q.collab { if !c.is_empty() { parts.push(format!("collab={}", util::urlencode(c))); } }
        format!("/feed?{}", parts.join("&"))
    };
    let title = heading.as_ref().map(|(n, _)| n.clone()).unwrap_or_else(|| "Feed".into());
    // Announcements listed in a category they are only cross-listed to.
    let cross = |it: &Item| cats.as_ref().is_some_and(|list| cat.as_deref() != Some("mine") && !list.contains(&it.meta.primary_category));
    let atom = cat.as_deref().filter(|c| *c != "mine").map(atom_link);
    Ok(layout::page_with(
        &ctx,
        &title,
        Opts { head: atom, ..Default::default() },
        html! { div.listing {
            h1 {
                (title)
                @if let Some((_, code)) = &heading { @if categories::is_valid(code) { " " span.muted { "(" (code) ")" } } }
            }
            nav.tabs {
                @for (k, l) in RANGES {
                    a class={ @if *k == range { "active" } } href=(query(k, sort)) { (l) }
                }
                span.sep { "|" }
                a class={ @if sort == "interest" { "active" } } href=(query(&range, "interest")) { "Most interest" }
                a class={ @if sort == "new" { "active" } } href=(query(&range, "new")) { "Newest" }
            }
            form.filters method="get" action="/feed" {
                input type="hidden" name="range" value=(range);
                input type="hidden" name="sort" value=(sort);
                (widgets::category_select(q.cat.as_deref(), ctx.session.is_some()))
                input.grow type="text" name="keyword" value=(q.keyword.clone().unwrap_or_default()) size="15" placeholder="Keyword" aria-label="Keyword" data-suggest="keywords";
                input type="text" name="msc" value=(q.msc.clone().unwrap_or_default()) size="8" placeholder="MSC2020" aria-label="MSC2020 code" data-suggest="msc-filter";
                select name="collab" aria-label="Collaboration" {
                    option value="" { "Any collaboration" }
                    option value="open" selected[q.collab.as_deref() == Some("open")] { "Open to collaboration" }
                    option value="seeking" selected[q.collab.as_deref() == Some("seeking")] { "Seeking collaborators" }
                }
                button type="submit" { "Filter" }
            }
            @if let Some(m) = &msc_q {
                @match &msc_prefix {
                    Some(p) => p.msc-filter.small {
                        "MSC2020 "
                        @match msc::heading(p) {
                            Some(code) => {
                                (code) " · "
                                (widgets::msc_name(&code))
                            }
                            None => { "codes starting with " (p) }
                        }
                    },
                    None => p.notice { "“" (m) "” is not an MSC2020 code. Codes look like 05C15, 05Cxx or 05-XX." },
                }
            }
            @if q.cat.as_deref() == Some("mine") && user_cats_empty(&ctx) {
                p.notice { "You have not chosen any categories yet. " a href="/account#categories" { "Choose categories" } "." }
            }
            p.muted.small {
                (util::plural(total, "announcement", "announcements"))
                @if let Some(d) = day { " · " (util::fmt_day(d)) }
            }
            @if items.is_empty() && range != "all" {
                p.muted { "Nothing in this period. " a href=(query("all", sort)) { "Show all time" } "." }
            }
            @for it in &items { (widgets::item(&ctx, it, &mine, true, if cross(it) { Some("cross-list") } else { None })) }
            (widgets::pager("/feed", &[
                ("range", range.clone()), ("sort", sort.to_string()),
                ("cat", q.cat.clone().unwrap_or_default()), ("keyword", q.keyword.clone().unwrap_or_default()),
                ("msc", q.msc.clone().unwrap_or_default()),
                ("collab", q.collab.clone().unwrap_or_default())
            ], page, PER_PAGE, total))
        } },
    ))
}

/// Expands a list of categories and groups (as chosen for "My categories").
fn expand_all(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in list {
        for x in expand(c).map(|(l, _)| l).unwrap_or_default() {
            if !out.contains(&x) {
                out.push(x);
            }
        }
    }
    out
}

fn user_cats_empty(ctx: &Ctx) -> bool {
    ctx.user().map(|u| u.feed_categories.is_empty()).unwrap_or(true)
}

#[derive(Deserialize, Default)]
pub struct SearchQ {
    q: Option<String>,
    cat: Option<String>,
    sort: Option<String>,
    page: Option<i64>,
}

pub async fn search(State(st): State<AppState>, MaybeUser(s): MaybeUser, Query(q): Query<SearchQ>) -> AppResult<Response> {
    let text = q.q.clone().unwrap_or_default();
    // Searching for an identifier jumps straight to it.
    if let Some((id, version)) = crate::ids::parse(&text) {
        let to = format!("/p/{id}{}", version.map(|v| format!("v{v}")).unwrap_or_default());
        return Ok(Redirect::to(&to).into_response());
    }
    let fts = papers::fts_query(&text);
    let sort = match q.sort.as_deref() {
        Some("new") => Order::Newest,
        Some("interest") => Order::Interest,
        _ => Order::Relevance,
    };
    let page = q.page.unwrap_or(1).max(1);
    let cats = match q.cat.as_deref().filter(|c| !c.is_empty()) {
        Some(c) => Some(expand(c).ok_or(AppError::NotFound)?.0),
        None => None,
    };
    let uid = s.as_ref().map(|s| s.user.id);
    let has_query = fts.is_some();
    let (items, total, mine) = if has_query {
        db::run(&st.db, move |c| {
            let f = Filter { fts, categories: cats, ..Default::default() };
            let (items, total) = papers::list(c, &f, sort, PER_PAGE, (page - 1) * PER_PAGE)?;
            let mine = my_interests(c, uid, &items)?;
            Ok((items, total, mine))
        })
        .await?
    } else {
        (vec![], 0, HashSet::new())
    };
    let ctx = Ctx::new(&st, s);
    let sort_s = match sort {
        Order::Newest => "new",
        Order::Interest => "interest",
        Order::Relevance => "relevance",
    };
    Ok(layout::page(
        &ctx,
        if text.is_empty() { "Search" } else { &text },
        html! { div.listing {
            h1 { "Search" }
            form.filters method="get" action="/search" {
                input type="search" name="q" value=(text) size="40" placeholder="Title, author, abstract, keyword…" autofocus[text.is_empty()];
                (widgets::category_select(q.cat.as_deref(), false))
                select name="sort" {
                    option value="relevance" selected[sort_s == "relevance"] { "Relevance" }
                    option value="new" selected[sort_s == "new"] { "Newest" }
                    option value="interest" selected[sort_s == "interest"] { "Most interest" }
                }
                button type="submit" { "Search" }
            }
            @if has_query {
                p.muted.small { (util::plural(total, "result", "results")) }
                @for it in &items { (widgets::item(&ctx, it, &mine, true, None)) }
                (widgets::pager("/search", &[("q", text.clone()), ("cat", q.cat.clone().unwrap_or_default()), ("sort", sort_s.to_string())], page, PER_PAGE, total))
            }
        } },
    )
    .into_response())
}

#[derive(Deserialize)]
pub struct AuthorQ {
    page: Option<i64>,
}

pub async fn author(
    State(st): State<AppState>, MaybeUser(s): MaybeUser, Path(id): Path<i64>, Query(q): Query<AuthorQ>,
) -> AppResult<Html<String>> {
    let page = q.page.unwrap_or(1).max(1);
    let offset = (page - 1).checked_mul(PER_PAGE).ok_or(AppError::NotFound)?;
    let uid = s.as_ref().map(|s| s.user.id);
    let (author, items, total, mine) = db::run(&st.db, move |c| {
        let tx = c.transaction()?;
        let Some(author) = papers::public_author(&tx, id)? else {
            let owner = uid.filter(|_| page == 1).ok_or(AppError::NotFound)?;
            let preview = papers::author_preview(&tx, id, owner)?.ok_or(AppError::NotFound)?;
            return Ok((preview, Vec::new(), 0, HashSet::new()));
        };
        let filter = Filter { researcher_id: Some(id), ..Default::default() };
        let (items, total) = papers::list(&tx, &filter, Order::Newest, PER_PAGE, offset)?;
        if items.is_empty() {
            return Err(AppError::NotFound);
        }
        let mine = my_interests(&tx, uid, &items)?;
        tx.commit()?;
        Ok((author, items, total, mine))
    }).await?;
    let ctx = Ctx::new(&st, s);
    Ok(layout::page_with(
        &ctx, &author.name, Opts { noindex: true, ..Default::default() },
        html! { div.listing {
            @if total == 0 {
                p.notice {
                    strong { "Private preview. " }
                    "Only you can see this page until you publish an announcement or claim a published byline. "
                    a href="/account" { "Back to Account" }
                }
            }
            h1 { (author.name) }
            @if st.cfg.orcid.enabled {
                @if let Some(orcid) = &author.orcid {
                    p { (widgets::orcid_link(orcid, ctx.dev)) }
                }
            }
            p.muted.small { (util::plural(total, "announcement", "announcements")) }
            @for it in &items {
                (widgets::item(&ctx, it, &mine, true, Some(&util::fmt_date(it.version_announced_at))))
            }
            (widgets::pager(&format!("/author/{id}"), &[], page, PER_PAGE, total))
        } },
    ))
}

#[cfg(test)]
#[tokio::test]
async fn author_pages_require_published_credits_and_respect_orcid_visibility() {
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use crate::doc::{Author, PaperMeta, VersionContent};
    use tower::ServiceExt;

    let pool = db::Pool::builder().max_size(1).build(r2d2_sqlite::SqliteConnectionManager::memory()).unwrap();
    {
        let mut c = pool.get().unwrap();
        db::initialize_schema(&mut c).unwrap();
        c.execute_batch(
            "INSERT INTO users (id,name,created_at) VALUES (10,'Ada',0),(20,'Grace',0);
             INSERT INTO local_accounts (user_id,username,salt,password_hash,can_link_orcid)
                VALUES (20,'private_login',X'00',X'00',1),(10,'ada',X'00',X'00',1);
             INSERT INTO contact_emails (user_id,email,saved_at) VALUES (20,'private@example.org',1);
             INSERT INTO orcid_links (user_id,orcid,verified_at,consent_at,notice_version)
                VALUES (20,'0000-0002-1825-0097',1,1,'test');"
        ).unwrap();
        let tx = db::write_tx(&mut c).unwrap();
        for (uid, token) in [(10, "reader"), (20, "owner")] {
            super::auth::store_session(&tx, uid, &super::auth::token_hash(token), None, 1).unwrap();
        }
        tx.commit().unwrap();
        let content = VersionContent {
            title: "Test result".into(),
            authors: vec![Author { name: "Grace".into() }, Author { name: "Ada".into() }],
            abstract_: "Abstract.".into(), body: "Claim.".into(), evidence: vec![],
            ai_disclosure: Default::default(), macros: Default::default(), bib: String::new(),
        };
        let version = papers::NewVersion { content: &content, source: "", figures: &[] };
        papers::submit(&c, 10, None, &version, PaperMeta::default()).unwrap();
        c.execute_batch("UPDATE papers SET state = 'announced', public_id = 'pp:20261212:0001', announced_at = 1;
                         UPDATE paper_versions SET announced_at = 1;").unwrap();
    }
    let mut cfg = crate::config::Config::default();
    cfg.orcid.enabled = true;
    let app = crate::web::router(AppState::new(cfg, pool.clone()).unwrap());
    let get = async |url: &str, status| {
        let res = app.clone().oneshot(Request::get(url).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(res.status(), status);
        String::from_utf8(to_bytes(res.into_body(), 1_000_000).await.unwrap().to_vec()).unwrap()
    };
    let ok = StatusCode::OK;
    let signed_in = async |url: &str, token: &str, status| {
        let req = Request::get(url).header(header::COOKIE, format!("pp_session={token}")).body(Body::empty()).unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), status);
        assert_eq!(res.headers()[header::CACHE_CONTROL], "private, no-store");
        assert!(!res.headers().contains_key("cloudflare-cdn-cache-control"));
        String::from_utf8(to_bytes(res.into_body(), 1_000_000).await.unwrap().to_vec()).unwrap()
    };
    let home = get("/", ok).await;
    assert!(home.contains(r#"href="/author/1">Ada</a>"#));
    assert!(home.contains("Grace") && !home.contains("/author/2"));
    get("/author/2", StatusCode::NOT_FOUND).await;
    signed_in("/author/2", "reader", StatusCode::NOT_FOUND).await;
    signed_in("/author/2?page=2", "owner", StatusCode::NOT_FOUND).await;
    assert!(signed_in("/account", "owner", ok).await.contains(r#"href="/author/2">Preview author profile</a>"#));
    assert!(signed_in("/account/contact-email", "owner", ok).await.contains("private@example.org"));
    assert!(!signed_in("/account/contact-email", "reader", ok).await.contains("private@example.org"));
    let preview = signed_in("/author/2", "owner", ok).await;
    assert!(preview.contains("Private preview") && preview.contains("Grace"));
    assert!(!preview.contains("Test result") && !preview.contains("0000-0002-1825-0097"));
    pool.get().unwrap().execute("UPDATE orcid_links SET show_byline = 1", []).unwrap();
    assert!(signed_in("/author/2", "owner", ok).await.contains("0000-0002-1825-0097"));
    get("/author/2", StatusCode::NOT_FOUND).await;
    pool.get().unwrap().execute("UPDATE orcid_links SET show_byline = 0", []).unwrap();
    papers::add_member(&pool.get().unwrap(), 1, 20, "Grace").unwrap();
    assert!(signed_in("/account", "owner", ok).await.contains(r#"href="/author/2">View public author profile</a>"#));
    assert!(!signed_in("/author/2", "owner", ok).await.contains("Private preview"));
    let page = get("/author/2", ok).await;
    assert!(page.contains("Test result") && page.contains(r#"href="/author/2">Grace</a>"#));
    assert!(!page.contains("private_login") && !page.contains("0000-0002-1825-0097"));
    pool.get().unwrap().execute("UPDATE orcid_links SET show_byline = 1", []).unwrap();
    let public = get("/author/2", ok).await;
    assert!(public.contains("0000-0002-1825-0097"));
    assert!(!public.contains("private@example.org"));
    assert!(!get("/p/pp:20261212:0001", ok).await.contains("private@example.org"));
    pool.get().unwrap().execute("UPDATE local_accounts SET can_link_orcid = 0", []).unwrap();
    assert!(!get("/author/2", ok).await.contains("0000-0002-1825-0097"));
}

pub async fn updates(State(st): State<AppState>, AuthUser(s): AuthUser) -> AppResult<Html<String>> {
    let uid = s.user.id;
    let events = db::run(&st.db, move |c| {
        let mut stmt = c.prepare(
            &format!("SELECT e.kind, e.detail, e.created_at, p.public_id, v.title, v.macros,
                    EXISTS (SELECT 1 FROM interests i WHERE i.user_id = ?1 AND i.paper_id = p.id)
             FROM paper_events e
             JOIN papers p ON p.id = e.paper_id AND p.public_id IS NOT NULL
             JOIN paper_versions v ON v.paper_id = p.id AND v.version =
               (SELECT MAX(version) FROM paper_versions WHERE paper_id = p.id AND announced_at IS NOT NULL)
             WHERE e.paper_id IN (SELECT paper_id FROM interests WHERE user_id = ?1)
                OR EXISTS (SELECT 1 FROM version_authors va WHERE va.version_id = v.id AND ({}))
             ORDER BY e.created_at DESC, e.id DESC LIMIT 200", papers::AUTHOR_MATCH),
        )?;
        let rows = stmt.query_map([uid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, bool>(6)?,
            ))
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    })
    .await?;
    let ctx = Ctx::new(&st, Some(s));
    Ok(layout::page(
        &ctx,
        "Updates",
        html! {
            h1 { "Updates" }
            @if events.is_empty() {
                p.muted { "No updates yet. You’ll see updates to your own announcements and any you star." }
            }
            table.events {
                tbody {
                    @for (kind, detail, at, pid, title, macros, _) in &events {
                        @let math = Math::new(&serde_json::from_str(macros).unwrap_or_default());
                        tr {
                            td.date.small.muted { (util::fmt_date(*at)) }
                            td {
                                a href={ "/p/" (pid) } { (PreEscaped(render::inline_text(&math, title, "title", &mut Vec::new()))) }
                                div.small.muted {
                                    (event_label(kind))
                                    @if !detail.is_empty() { ": " (detail) }
                                    " · " span.pid { (pid) }
                                }
                            }
                        }
                    }
                }
            }
        },
    ))
}

pub fn event_label(kind: &str) -> &'static str {
    match kind {
        "announced" => "Announced",
        "revised" => "New version",
        "retracted" => "Retracted",
        "manuscript" => "Manuscript status",
        "collaboration" => "Collaboration",
        "evidence_added" => "Evidence added",
        "publication_added" => "Publication added",
        "metadata" => "Metadata updated",
        "name_corrected" => "Author’s name corrected",
        "author_removed" => "Author’s name removed",
        _ => "Updated",
    }
}

pub async fn atom(State(st): State<AppState>, Path(cat): Path<String>) -> AppResult<Response> {
    let cat = cat.trim_end_matches(".atom").to_string();
    let (cats, name) = expand(&cat).ok_or(AppError::NotFound)?;
    let items = db::run(&st.db, move |c| {
        Ok(papers::list(c, &Filter { categories: Some(cats), ..Default::default() }, Order::Newest, 50, 0)?.0)
    })
    .await?;
    let base = &st.cfg.base_url;
    let updated = items.first().map(|i| i.version_announced_at).unwrap_or_else(|| Utc::now().timestamp());
    let mut x = String::new();
    x.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\">\n");
    x.push_str(&format!("<title>prepaper: {}</title>\n", util::escape_html(&name)));
    x.push_str(&format!("<id>{base}/feed?cat={cat}</id>\n<link rel=\"alternate\" href=\"{base}/feed?cat={cat}\"/>\n<link rel=\"self\" href=\"{base}/atom/{cat}\"/>\n"));
    x.push_str(&format!("<updated>{}</updated>\n", util::fmt_rfc3339(updated)));
    // Titles, authors and abstracts are metadata, released under CC0.
    x.push_str(&format!(
        "<rights>Metadata released under {}: {}</rights>\n",
        crate::doc::METADATA_LICENSE_NAME,
        crate::doc::METADATA_LICENSE_URL
    ));
    for it in &items {
        x.push_str("<entry>\n");
        x.push_str(&format!("<id>{base}/p/{}</id>\n", it.public_id));
        x.push_str(&format!("<title>{}</title>\n", util::escape_html(&render::plain_text(&it.title))));
        x.push_str(&format!("<link rel=\"alternate\" href=\"{base}/p/{}\"/>\n", it.public_id));
        x.push_str(&format!("<published>{}</published>\n", util::fmt_rfc3339(it.first_announced_at)));
        x.push_str(&format!("<updated>{}</updated>\n", util::fmt_rfc3339(it.version_announced_at)));
        for a in &it.authors {
            x.push_str(&format!("<author><name>{}</name></author>\n", util::escape_html(&a.name)));
        }
        x.push_str(&format!("<category term=\"{}\"/>\n", util::escape_html(&it.meta.primary_category)));
        x.push_str(&format!("<summary>{}</summary>\n", util::escape_html(&it.abstract_)));
        x.push_str("</entry>\n");
    }
    x.push_str("</feed>\n");
    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("application/atom+xml; charset=utf-8")),
            (header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=600")),
        ],
        x,
    )
        .into_response())
}
