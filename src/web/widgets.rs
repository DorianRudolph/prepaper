//! Reusable pieces of markup.

use std::collections::HashSet;

use maud::{Markup, PreEscaped, html};

use super::layout::Ctx;
use crate::doc::render::{self, Math};
use crate::doc::{self, Evidence, RelatedPublication};
use crate::papers::{Byline, Item};
use crate::util;

pub fn categories(primary: &str, secondary: &[String]) -> Markup {
    html! {
        span.cats {
            a.cat.primary href={ "/feed?cat=" (primary) } title=(crate::categories::name(primary).unwrap_or("")) { (primary) }
            @for c in secondary {
                " " a.cat href={ "/feed?cat=" (c) } title=(crate::categories::name(c).unwrap_or("")) { (c) }
            }
        }
    }
}

pub fn orcid_icon() -> Markup {
    html! { img.orcid-icon src=(super::assets::url("orcid-id.svg")) width="16" height="16" alt="ORCID iD"; }
}

pub fn orcid_link(id: &str, dev: bool) -> Markup {
    if dev {
        return html! { span.orcid-link { (orcid_icon()) " " (id) " (demo)" } };
    }
    html! {
        a.orcid-link href={ "https://orcid.org/" (id) } rel="noreferrer nofollow"
            title="Verified ORCID iD · Open record on orcid.org" {
            (orcid_icon()) " " (id)
        }
    }
}

pub fn author(name: &str, researcher_id: Option<i64>) -> Markup {
    html! {
        @if let Some(id) = researcher_id {
            a.author-link href={ "/author/" (id) } { (name) }
        } @else { (name) }
    }
}

fn authors(list: &[Byline]) -> Markup {
    html! {
        span.authors {
            @for (i, a) in list.iter().enumerate() {
                @if i > 0 { ", " }
                (author(&a.name, a.researcher_id))
            }
        }
    }
}

/// Marks listed announcements whose authors are looking for collaborators.
/// The announcement page says it in `paper_summary` instead.
pub fn collab_note(status: &str) -> Markup {
    html! {
        @if status == "seeking" { span.collab { "seeking collaborators" } }
    }
}

/// What an announcement's page says under its title, in a few short lines:
/// its evidence and publications as links (listed in full at the end of the
/// page), and whether its authors welcome collaborators, with their note.
pub struct Summary<'a> {
    pub evidence: &'a [Evidence],
    pub later_evidence: &'a [Evidence],
    pub publications: &'a [RelatedPublication],
    pub collab_status: &'a str,
    pub collab_text: Option<&'a str>,
}

pub fn paper_summary(math: &Math, s: &Summary) -> Markup {
    let evidence: Vec<&Evidence> = s.evidence.iter().chain(s.later_evidence).collect();
    let collab = s.collab_status == "open" || s.collab_status == "seeking";
    let text = s.collab_text.filter(|t| !t.trim().is_empty());
    html! {
        @if !evidence.is_empty() || !s.publications.is_empty() || collab {
            div.paper-summary {
                @if !evidence.is_empty() {
                    p {
                        span.lbl { "Evidence: " }
                        @for (i, e) in evidence.iter().enumerate() {
                            @if i > 0 { " · " }
                            (link(e.url.as_deref(), evidence_title(e)))
                        }
                    }
                }
                @if !s.publications.is_empty() {
                    p {
                        span.lbl { "Publications: " }
                        @for (i, r) in s.publications.iter().enumerate() {
                            @if i > 0 { " · " }
                            (link(r.url.as_deref(), &related_label(r)))
                        }
                    }
                }
                @if collab {
                    p.collab-line {
                        strong { (doc::label(doc::COLLAB_STATUSES, s.collab_status)) @if text.is_some() { "." } }
                        @if let Some(t) = text { " " span.collab-text { (inline_math(math, t)) } }
                    }
                }
            }
        }
    }
}

/// A link to an outside page, or just the text when there is no usable URL.
fn link(url: Option<&str>, text: &str) -> Markup {
    html! {
        @match url.and_then(render::safe_href) {
            Some(u) => a href=(u) rel="nofollow noopener" { (text) },
            None => span { (text) },
        }
    }
}

/// A star drawn as SVG rather than ☆/★, which text fonts often lack (the
/// outline one then falls back to another font at a different size).
/// CSS fills it when the button has the class "on".
fn star() -> Markup {
    PreEscaped(r#"<svg class="star" viewBox="1.5 1.6 21 20.1" aria-hidden="true"><path d="M12 2.6l2.9 6.1 6.6.8-4.9 4.6 1.3 6.6L12 17.4l-5.9 3.3 1.3-6.6-4.9-4.6 6.6-.8z"/></svg>"#.into())
}

pub fn interest_button(ctx: &Ctx, paper_id: i64, public_id: &str, count: i64, mine: bool) -> Markup {
    html! {
        @if ctx.session.is_some() {
            form.interest method="post" action={ "/p/" (public_id) "/interest" } data-paper=(paper_id) {
                (ctx.csrf_field())
                button type="submit" class={ "interest-btn" @if mine { " on" } }
                    title=(if mine { "You marked this as interesting. Click to undo." } else { "Mark as interesting and follow updates" })
                    aria-pressed=(if mine { "true" } else { "false" }) {
                    (star()) span.count { (count_text(count)) }
                }
            }
        } @else {
            a.interest-btn href={ "/login?next=/p/" (public_id) } title="Sign in to mark as interesting" {
                (star()) span.count { (count_text(count)) }
            }
        }
    }
}

/// The interest count next to the star; nothing when it is zero.
fn count_text(count: i64) -> String {
    if count > 0 { format!("\u{a0}{count}") } else { String::new() }
}

/// One entry in a listing.
pub fn item(ctx: &Ctx, it: &Item, mine: &HashSet<i64>, show_abstract: bool, note: Option<&str>) -> Markup {
    let math = Math::new(&it.macros);
    let mut d = Vec::new();
    let title = render::inline_text(&math, &it.title, "title", &mut d);
    let mut href = format!("/p/{}", it.public_id);
    if it.historical {
        href.push_str(&format!("v{}", it.version));
    }
    html! {
        article.item {
            div.meta {
                // Wraps on narrow screens; the star stays at the end of the first line.
                span.tags {
                    a.pid href=(href) title={ "Announced " (util::fmt_date(it.version_announced_at)) } {
                        (it.public_id) @if it.historical || it.version > 1 { "v" (it.version) }
                    }
                    (categories(&it.meta.primary_category, &it.meta.secondary_categories))
                    @if let Some(n) = note { span { (n) } }
                    (collab_note(&it.meta.collaboration_status))
                    @if it.state == "retracted" { span.retracted-mark { "retracted" } }
                }
                (interest_button(ctx, it.paper_id, &it.public_id, it.interest_count, mine.contains(&it.paper_id)))
            }
            h3.title { a href=(href) { (PreEscaped(title)) } }
            div.byline { (authors(&it.authors)) }
            // The first two lines; app.js adds "more" when the abstract is cut off.
            @if show_abstract && !it.abstract_.trim().is_empty() {
                div.abstract-preview id={ "abs-" (it.paper_id) } { (abstract_html(&math, &it.abstract_)) }
            }
        }
    }
}

/// A title with inline math, given the version's macros as stored (JSON).
pub fn title_math(title: &str, macros_json: &str) -> Markup {
    let macros: indexmap::IndexMap<String, String> = serde_json::from_str(macros_json).unwrap_or_default();
    let math = Math::new(&macros);
    PreEscaped(render::inline_text(&math, title, "title", &mut Vec::new()))
}

pub fn abstract_html(math: &Math, text: &str) -> Markup {
    let out = render::markdown(&render::MdCtx { math, bib: None, figures: None }, text, "abstract", &mut 0);
    PreEscaped(out.html)
}

/// The name of an MSC2020 code, with its math.
pub fn msc_name(code: &str) -> Markup {
    inline_math(&Math::plain(), &crate::msc::name_dollar(code).unwrap_or_default())
}

/// Short free text with inline `$...$` math: evidence descriptions, the AI
/// disclosure and the collaboration note.
pub fn inline_math(math: &Math, text: &str) -> Markup {
    PreEscaped(render::inline_text(math, text, "text", &mut Vec::new()))
}

/// Whether `text` mentions `word` at the start of one of its words, ignoring
/// case: "Experimental data" mentions "Data", "arXiv:2101.00001" mentions "arXiv".
fn mentions(text: &str, word: &str) -> bool {
    let (text, word) = (text.to_lowercase(), word.to_lowercase());
    text.match_indices(&word).any(|(i, _)| !text[..i].chars().next_back().is_some_and(char::is_alphanumeric))
}

/// The muted line under an item: its parts joined by " · ", each kept on one line.
fn kind_line(parts: Vec<Markup>) -> Markup {
    html! {
        @if !parts.is_empty() {
            div.kind {
                @for (i, p) in parts.into_iter().enumerate() {
                    @if i > 0 { " · " }
                    span.part { (p) }
                }
            }
        }
    }
}

/// The evidence for an announcement: the items given with it, then those its
/// authors added later, which show the date they were added.
pub fn evidence_list(math: &Math, given: &[Evidence], later: &[Evidence]) -> Markup {
    html! {
        ul.evidence {
            @for e in given { li { (evidence_item(math, e, false)) } }
            @for e in later { li { (evidence_item(math, e, true)) } }
        }
    }
}

/// One item of evidence: the title as a link, then one muted line with the
/// kind (unless the title already says it), the date it was added, and the
/// pinned commit or archive. A link without a pinned commit is only pointed
/// out to authors, in the editor's checks.
fn evidence_item(math: &Math, e: &Evidence, later: bool) -> Markup {
    let kind = doc::label(doc::EVIDENCE_KINDS, &e.kind);
    let title = evidence_title(e);
    let mut parts = Vec::new();
    let known = doc::EVIDENCE_KINDS.iter().any(|(k, _)| *k == e.kind);
    if known && e.kind != "other" && !mentions(title, kind) {
        parts.push(html! { (kind) });
    }
    if later && let Some(a) = &e.added {
        parts.push(html! { "added " (util::fmt_ymd(a)) });
    }
    if let Some(c) = &e.commit {
        parts.push(html! { "commit " span.id { (c.chars().take(12).collect::<String>()) } });
    }
    if let Some(s) = &e.swhid {
        parts.push(html! { a href={ "https://archive.softwareheritage.org/" (s) } rel="nofollow noopener" title=(s) { "Software Heritage" } });
    }
    html! {
        (link(e.url.as_deref(), title))
        (kind_line(parts))
        @if let Some(d) = &e.description {
            div.desc { (inline_math(math, d)) }
        }
    }
}

pub fn related_list(items: &[RelatedPublication]) -> Markup {
    html! {
        ul.related {
            @for r in items { li { (related_item(r)) } }
        }
    }
}

/// One related publication: the citation (or else the identifier) as a link,
/// then the kind, unless the text already says it, and the identifier.
/// An item's title, or its kind when it has none.
fn evidence_title(e: &Evidence) -> &str {
    if e.title.trim().is_empty() { doc::label(doc::EVIDENCE_KINDS, &e.kind) } else { &e.title }
}

/// A publication's citation, or else its identifier.
fn related_label(r: &RelatedPublication) -> String {
    if r.citation.is_empty() { r.identifier.clone().unwrap_or_else(|| "Link".into()) } else { r.citation.clone() }
}

fn related_item(r: &RelatedPublication) -> Markup {
    let label = related_label(r);
    let id = r.identifier.as_deref().filter(|_| !r.citation.is_empty());
    let kind = doc::label(doc::RELATED_KINDS, &r.kind);
    let mut parts = Vec::new();
    if r.kind != "other" && !mentions(&label, kind) && !id.is_some_and(|i| mentions(i, kind)) {
        parts.push(html! { (kind) });
    }
    if let Some(i) = id {
        parts.push(html! { span.id { (i) } });
    }
    html! {
        (link(r.url.as_deref(), &label))
        (kind_line(parts))
    }
}

/// Previous/next links preserving the query string.
pub fn pager(base: &str, query: &[(&str, String)], page: i64, per_page: i64, total: i64) -> Markup {
    let pages = (total + per_page - 1) / per_page;
    let link = |p: i64| {
        let mut parts: Vec<String> = query
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| format!("{k}={}", util::urlencode(v)))
            .collect();
        if p > 1 {
            parts.push(format!("page={p}"));
        }
        if parts.is_empty() { base.to_string() } else { format!("{base}?{}", parts.join("&")) }
    };
    html! {
        @if pages > 1 {
            nav.pager {
                @if page > 1 { a href=(link(page - 1)) rel="prev" { "Newer" } }
                span.muted { "page " (page) " of " (pages) }
                @if page < pages { a href=(link(page + 1)) rel="next" { "Older" } }
            }
        }
    }
}

pub fn diag_list(diags: &[doc::Diag]) -> Markup {
    html! {
        @if !diags.is_empty() {
            ul.diags {
                @for d in diags {
                    li class=(if d.level == doc::Level::Error { "error" } else { "warning" }) {
                        span.field { (d.field) } " " (diag_message(&d.message))
                    }
                }
            }
        }
    }
}

/// The category menu of the feed and search filters. Closed, it shows just
/// the code ("quant-ph"); open, each code with its name. The menu shown is a
/// copy holding only the short label, under the real one, which is
/// transparent and opens the full list (app.js keeps the copy current).
pub fn category_select(current: Option<&str>, mine: bool) -> Markup {
    let current = current.unwrap_or("");
    let mut options: Vec<(String, String, String)> = vec![(String::new(), "All categories".into(), "All categories".into())];
    if mine {
        options.push(("mine".into(), "My categories".into(), "My categories".into()));
    }
    let mut groups = Vec::new();
    for g in crate::categories::GROUPS {
        let mut items = vec![(g.id.to_string(), format!("{} (all)", g.id), format!("All of {}", g.name))];
        items.extend(g.categories.iter().map(|(c, n)| (c.to_string(), c.to_string(), format!("{c} – {n}"))));
        groups.push((g.name, items));
    }
    let shown = options
        .iter()
        .chain(groups.iter().flat_map(|(_, items)| items))
        .find(|(v, _, _)| v == current)
        .map(|(_, short, _)| short.clone())
        .unwrap_or_else(|| "All categories".into());
    html! {
        span.short-select {
            select.shown aria-hidden="true" tabindex="-1" { option { (shown) } }
            select name="cat" aria-label="Category" {
                @for (v, short, long) in &options {
                    option value=(v) data-short=(short) selected[v == current] { (long) }
                }
                @for (name, items) in &groups {
                    optgroup label=(name) {
                        @for (v, short, long) in items {
                            option value=(v) data-short=(short) selected[v == current] { (long) }
                        }
                    }
                }
            }
        }
    }
}

pub fn select(name: &str, vocab: &[(&str, &str)], current: &str) -> Markup {
    html! {
        select name=(name) {
            @if !doc::in_vocab(vocab, current) {
                option value="" disabled selected { "Choose a status" }
            }
            @for (k, l) in vocab {
                option value=(k) selected[*k == current] { (l) }
            }
        }
    }
}

/// A diagnostic message, with `backticked` parts shown as code.
pub fn diag_message(msg: &str) -> Markup {
    html! {
        @for (i, part) in msg.split('`').enumerate() {
            @if i % 2 == 1 { code { (part) } } @else { (part) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::mentions;

    #[test]
    fn kind_is_left_out_when_the_text_says_it() {
        assert!(mentions("Experimental data", "Data"));
        assert!(mentions("arXiv:2101.00001", "arXiv"));
        assert!(mentions("Code on GitHub", "Code"));
        assert!(mentions("Computations in SageMath", "Computation"));
        assert!(!mentions("Encoded tables", "Code"));
        assert!(!mentions("Lean 4 development", "Formal proof"));
    }
}
