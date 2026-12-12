//! Suggestions for form fields (autocomplete in static/app.js): keywords
//! already used on announcements, and MSC2020 codes.

use std::collections::HashMap;

use axum::extract::{Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::AppState;
use crate::db;
use crate::error::AppResult;
use crate::papers::normalize_keyword;

const LIMIT: usize = 10;

#[derive(Deserialize)]
pub struct SuggestQ {
    #[serde(default)]
    q: String,
}

/// One suggestion: `value` goes into the field, `label` is shown, `hint`
/// is shown after it in muted text.
#[derive(Serialize, Debug, PartialEq)]
pub struct Suggestion {
    pub value: String,
    pub label: String,
    pub hint: String,
}

fn json(list: Vec<Suggestion>) -> Response {
    // Short caching: the lists change only when announcements do.
    ([(header::CACHE_CONTROL, "public, max-age=300")], axum::Json(list)).into_response()
}

/// Whether `needle` starts a word of `hay` (after a space, hyphen, slash or
/// opening parenthesis), or `hay` itself.
fn starts_word(hay: &str, needle: &str) -> bool {
    hay.match_indices(needle).any(|(i, _)| i == 0 || hay[..i].ends_with([' ', '-', '/', '(']))
}

/// Keywords of public announcements matching `q` at the start of a word,
/// whole-keyword prefixes first, then by how often they are used. Each is
/// offered in its most used spelling.
pub fn keywords(conn: &Connection, q: &str) -> rusqlite::Result<Vec<Suggestion>> {
    let q = normalize_keyword(q);
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT k.keyword, COALESCE(k.label, k.keyword), COUNT(*) FROM paper_keywords k
         JOIN papers p ON p.id = k.paper_id
         WHERE p.public_id IS NOT NULL AND instr(k.keyword, ?1) > 0
         GROUP BY 1, 2",
    )?;
    // keyword -> (uses, (best spelling, its uses))
    let mut found: HashMap<String, (i64, (String, i64))> = HashMap::new();
    for row in stmt.query_map([&q], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))? {
        let (keyword, label, n) = row?;
        if !starts_word(&keyword, &q) {
            continue;
        }
        let e = found.entry(keyword).or_insert((0, (String::new(), 0)));
        e.0 += n;
        if n > e.1.1 || (n == e.1.1 && label < e.1.0) {
            e.1 = (label, n);
        }
    }
    let mut list: Vec<(String, i64, String)> = found.into_iter().map(|(k, (n, (label, _)))| (k, n, label)).collect();
    list.sort_by(|a, b| (!a.0.starts_with(&q), -a.1, &a.0).cmp(&(!b.0.starts_with(&q), -b.1, &b.0)));
    Ok(list
        .into_iter()
        .take(LIMIT)
        .map(|(_, n, label)| Suggestion { value: label.clone(), label, hint: crate::util::plural(n, "announcement", "announcements") })
        .collect())
}

pub async fn keywords_api(State(st): State<AppState>, Query(q): Query<SuggestQ>) -> AppResult<Response> {
    let list = db::run(&st.db, move |c| Ok(keywords(c, &q.q)?)).await?;
    Ok(json(list))
}

/// MSC2020 codes by code or name; with `headings`, also areas and sections.
pub fn msc(q: &str, headings: bool) -> Vec<Suggestion> {
    crate::msc::search(q, LIMIT, headings)
        .into_iter()
        .map(|(code, _)| Suggestion {
            value: code.to_string(),
            label: code.to_string(),
            hint: crate::msc::name_plain(code).unwrap_or_default(),
        })
        .collect()
}

/// Codes an announcement can carry.
pub async fn msc_api(Query(q): Query<SuggestQ>) -> Response {
    json(msc(&q.q, false))
}

/// Codes and headings, for filtering.
pub async fn msc_filter_api(Query(q): Query<SuggestQ>) -> Response {
    json(msc(&q.q, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_word_starts_only() {
        assert!(starts_word("quantum walks", "walk"));
        assert!(starts_word("quantum walks", "quantum w"));
        assert!(starts_word("low-degree testing", "degree"));
        assert!(!starts_word("sidewalks", "walk"));
    }

    #[test]
    fn suggests_public_keywords_by_use() {
        let mut c = Connection::open_in_memory().unwrap();
        crate::db::initialize_schema(&mut c).unwrap();
        let add = |c: &Connection, id: i64, public: bool, kws: &[&str]| {
            c.execute(
                "INSERT INTO papers (id, public_id, state, created_at, meta, meta_updated_at) VALUES (?1, ?2, ?3, 0, '{}', 0)",
                rusqlite::params![id, public.then(|| format!("pp:20260101:{id:04}")), if public { "announced" } else { "pending" }],
            )
            .unwrap();
            for k in kws {
                c.execute(
                    "INSERT INTO paper_keywords (paper_id, keyword, label) VALUES (?1, ?2, ?3)",
                    rusqlite::params![id, normalize_keyword(k), k],
                )
                .unwrap();
            }
        };
        add(&c, 1, true, &["Quantum walks", "graph isomorphism"]);
        add(&c, 2, true, &["quantum walks", "random walks"]);
        add(&c, 3, true, &["Quantum walks"]);
        add(&c, 4, false, &["walkable secret"]);
        let got = keywords(&c, "Walk").unwrap();
        let labels: Vec<&str> = got.iter().map(|s| s.label.as_str()).collect();
        // Not the unannounced one; the most used spelling; then by use.
        assert_eq!(labels, ["Quantum walks", "random walks"]);
        assert_eq!(got[0].hint, "3 announcements");
        let got = keywords(&c, "gr").unwrap();
        assert_eq!(got[0].value, "graph isomorphism");
        assert!(keywords(&c, "  ").unwrap().is_empty());
    }
}
