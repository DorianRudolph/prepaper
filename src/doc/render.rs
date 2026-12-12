//! Rendering of titles, abstracts and the main-results Markdown to HTML, with
//! LaTeX math converted to MathML by math-core, pandoc-style citations and
//! uploaded figures. Raw HTML in the source is never passed through.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};
use math_core::{LatexToMathML, MathCoreConfig, MathDisplay};
use pulldown_cmark::{CowStr, Event, HeadingLevel, Options, Parser, Tag, TagEnd, TextMergeStream};
use regex::Regex;

use super::bib::Bib;
use super::{Diag, Evidence};
use crate::util::escape_html;

// ---------------------------------------------------------------------------
// Math

pub struct Math {
    conv: LatexToMathML,
    pub diags: Vec<Diag>,
}

fn math_config() -> MathCoreConfig {
    MathCoreConfig { annotation: true, ..Default::default() }
}

impl Math {
    /// Build a converter with the document's macros. Macros that fail to
    /// parse are reported and left out.
    pub fn new(macros: &IndexMap<String, String>) -> Math {
        let mut list: Vec<(String, String)> = Vec::new();
        let mut diags = Vec::new();
        for (name, def) in macros {
            let bare = name.trim().trim_start_matches('\\').to_string();
            if bare.is_empty() || !bare.chars().all(|c| c.is_ascii_alphabetic()) {
                diags.push(Diag::error(
                    "macros",
                    format!("Macro name `{name}` must be a backslash followed by letters, e.g. `\\eps`."),
                ));
                continue;
            }
            list.push((bare, def.clone()));
        }
        loop {
            match LatexToMathML::new(math_config(), list.clone()) {
                Ok(conv) => return Math { conv, diags },
                Err((err, idx, _)) => {
                    let name = list.get(idx).map(|(n, _)| n.clone()).unwrap_or_default();
                    diags.push(Diag::error("macros", format!("Macro `\\{name}`: {}", err.error_message())));
                    if idx < list.len() {
                        list.remove(idx);
                    } else {
                        list.clear();
                    }
                }
            }
        }
    }

    /// A converter without macros.
    pub fn plain() -> Math {
        Math::new(&IndexMap::new())
    }

    pub fn convert(&self, tex: &str, display: MathDisplay) -> Result<String, String> {
        self.conv
            .convert_with_local_state(tex, display)
            .map(|r| r.mathml)
            .map_err(|e| e.error_message())
    }

    fn convert_all(&self, snippets: &[(String, MathDisplay)]) -> Vec<Result<String, String>> {
        self.conv
            .convert_all(snippets)
            .into_iter()
            .map(|r| r.map(|r| r.mathml).map_err(|e| e.error_message()))
            .collect()
    }
}

fn math_error_html(tex: &str, display: MathDisplay, msg: &str) -> String {
    let (open, close) = if display == MathDisplay::Block { ("$$", "$$") } else { ("$", "$") };
    format!(
        "<code class=\"math-error\" title=\"{}\">{}{}{}</code>",
        escape_html(msg),
        open,
        escape_html(tex),
        close
    )
}

fn math_html(math: &Math, tex: &str, display: MathDisplay, field: &str, diags: &mut Vec<Diag>) -> String {
    match math.convert(tex, display) {
        Ok(m) => m,
        Err(msg) => {
            diags.push(Diag::error(field, format!("Math `{}`: {msg}", short(tex))));
            math_error_html(tex, display, &msg)
        }
    }
}

fn short(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() > 40 { format!("{}…", s.chars().take(40).collect::<String>()) } else { s.to_string() }
}

// ---------------------------------------------------------------------------
// Inline text with math (titles, captions, short fields)

/// Escape `text` and convert `$...$` spans to inline MathML. `\$` is a literal dollar.
pub fn inline_text(math: &Math, text: &str, field: &str, diags: &mut Vec<Diag>) -> String {
    let mut out = String::new();
    let mut buf = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'$') => {
                chars.next();
                buf.push('$');
            }
            '$' => {
                if chars.peek() == Some(&'$') {
                    diags.push(Diag::error(field, "Display math (`$$`) is not allowed here; use `$...$`."));
                    chars.next();
                }
                let mut tex = String::new();
                let mut closed = false;
                while let Some(d) = chars.next() {
                    if d == '\\' {
                        tex.push(d);
                        if let Some(e) = chars.next() {
                            tex.push(e);
                        }
                        continue;
                    }
                    if d == '$' {
                        closed = true;
                        break;
                    }
                    tex.push(d);
                }
                out.push_str(&escape_html(&buf));
                buf.clear();
                if closed {
                    out.push_str(&math_html(math, &tex, MathDisplay::Inline, field, diags));
                } else {
                    diags.push(Diag::warning(field, "Unmatched `$`."));
                    out.push_str(&escape_html(&format!("${tex}")));
                }
            }
            c => buf.push(c),
        }
    }
    out.push_str(&escape_html(&buf));
    out
}

/// Plain-text version of a title (math left as TeX), for `<title>` and feeds.
pub fn plain_text(text: &str) -> String {
    text.replace("\\$", "$")
}

// ---------------------------------------------------------------------------
// Markdown

#[derive(Debug, Clone)]
pub struct FigureRef {
    pub url: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
}

/// A cited reference with its final label, e.g. "SJ25" or "Knu84a".
#[derive(Debug, Clone)]
pub struct Citation {
    pub key: String,
    pub label: String,
}

/// Labels depend on everything cited in the document (works that share a
/// label get a, b, …), so citations are rendered as placeholders first and
/// filled in once the whole document has been seen.
const PH_OPEN: char = '\u{E000}';
const PH_CLOSE: char = '\u{E001}';
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| Regex::new("\u{E000}(\\d+)\u{E001}").unwrap());

#[derive(Default)]
struct CiteState {
    /// Cited keys in order of first citation; the index goes in the placeholder.
    order: IndexSet<String>,
    warned: HashSet<String>,
}

impl CiteState {
    fn placeholder(&mut self, key: &str) -> String {
        let (i, _) = self.order.insert_full(key.to_string());
        format!("{PH_OPEN}{i}{PH_CLOSE}")
    }

    /// Final labels, in reference-list order (sorted by label, then names,
    /// year and title), and the label for each placeholder index.
    fn resolve(&self, bib: &Bib) -> (Vec<Citation>, Vec<String>) {
        let mut cited: Vec<(usize, &str, &super::bib::BibEntry)> =
            self.order.iter().enumerate().filter_map(|(i, k)| bib.entries.get(k).map(|e| (i, k.as_str(), e))).collect();
        cited.sort_by(|a, b| {
            (a.2.label.to_lowercase(), &a.2.sort_key, a.1).cmp(&(b.2.label.to_lowercase(), &b.2.sort_key, b.1))
        });
        let mut totals: HashMap<&str, usize> = HashMap::new();
        for (_, _, e) in &cited {
            *totals.entry(e.label.as_str()).or_default() += 1;
        }
        let mut seen: HashMap<&str, u8> = HashMap::new();
        let mut by_index = vec![String::new(); self.order.len()];
        let mut list = Vec::with_capacity(cited.len());
        for (i, key, e) in cited {
            let mut label = e.label.clone();
            if totals[e.label.as_str()] > 1 {
                let n = seen.entry(e.label.as_str()).or_default();
                label.push(char::from(b'a' + (*n).min(25)));
                *n += 1;
            }
            by_index[i] = label.clone();
            list.push(Citation { key: key.to_string(), label });
        }
        (list, by_index)
    }
}

pub struct MdCtx<'a> {
    pub math: &'a Math,
    pub bib: Option<&'a Bib>,
    pub figures: Option<&'a HashMap<String, FigureRef>>,
}

pub struct MdOut {
    pub html: String,
    pub used_figures: HashSet<String>,
    pub diags: Vec<Diag>,
    /// Cited references in reference-list order (empty without a bibliography).
    pub citations: Vec<Citation>,
}

fn md_options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_MATH
        | Options::ENABLE_SMART_PUNCTUATION
}

static BRACKET_CITE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\[\]]*@[^\[\]]*)\]").unwrap());
static CITE_ITEM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)^(?P<pre>(?:.*\s)?)(?P<sup>-)?@(?P<key>[A-Za-z0-9_][A-Za-z0-9_:.#$%&+?<>~/-]*)(?P<loc>.*)$").unwrap()
});
static BARE_CITE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(^|[\s(])(-?)@([A-Za-z0-9_][A-Za-z0-9_:.#$%&+?<>~/-]*)").unwrap());

/// Whether `text` contains a bracketed citation such as `[@key]`.
pub fn has_bracket_citation(text: &str) -> bool {
    BRACKET_CITE
        .captures_iter(text)
        .any(|c| c[1].split(';').any(|item| CITE_ITEM.is_match(item.trim())))
}

const KEY_TRAILING: &[char] = &['.', ':', '#', '$', '%', '&', '+', '?', '<', '>', '~', '/', '-'];

fn split_key(key: &str) -> (&str, &str) {
    let trimmed = key.trim_end_matches(KEY_TRAILING);
    (trimmed, &key[trimmed.len()..])
}

enum Piece {
    Text(String),
    Html(String),
}

struct CiteItem {
    pre: String,
    key: String,
    loc: String,
}

fn parse_cite_group(inner: &str) -> Option<Vec<CiteItem>> {
    let mut items = Vec::new();
    for part in inner.split(';') {
        let caps = CITE_ITEM.captures(part)?;
        let (key, rest) = split_key(&caps["key"]);
        items.push(CiteItem {
            pre: caps["pre"].trim().to_string(),
            key: key.to_string(),
            loc: format!("{rest}{}", &caps["loc"]),
        });
    }
    Some(items)
}

fn cite_link(ph: &str) -> String {
    format!("<a class=\"cite\" href=\"#ref-{ph}\">{ph}</a>")
}

fn render_cites(text: &str, bib: &Bib, cites: &mut CiteState, field: &str, diags: &mut Vec<Diag>) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut last = 0;
    for m in BRACKET_CITE.captures_iter(text) {
        let whole = m.get(0).unwrap();
        let Some(items) = parse_cite_group(&m[1]) else { continue };
        render_bare(&text[last..whole.start()], bib, cites, &mut pieces);
        let detailed = items.iter().any(|i| !i.pre.is_empty() || !i.loc.trim().is_empty());
        let parts: Vec<String> = items
            .iter()
            .map(|it| {
                let mut s = String::new();
                if !it.pre.is_empty() {
                    s.push_str(&escape_html(&it.pre));
                    s.push(' ');
                }
                if bib.entries.contains_key(&it.key) {
                    s.push_str(&cite_link(&cites.placeholder(&it.key)));
                } else {
                    if cites.warned.insert(it.key.clone()) {
                        diags.push(Diag::warning(field, format!("Unknown citation key `{}`.", it.key)));
                    }
                    s.push_str(&format!("<span class=\"cite-missing\">?{}</span>", escape_html(&it.key)));
                }
                let loc = it.loc.trim().trim_start_matches(',').trim();
                if !loc.is_empty() {
                    s.push_str(", ");
                    s.push_str(&escape_html(loc));
                }
                s
            })
            .collect();
        pieces.push(Piece::Html(format!("[{}]", parts.join(if detailed { "; " } else { ", " }))));
        last = whole.end();
    }
    render_bare(&text[last..], bib, cites, &mut pieces);
    pieces
}

/// In-text citations `@key` (only for keys present in the bibliography).
fn render_bare(text: &str, bib: &Bib, cites: &mut CiteState, pieces: &mut Vec<Piece>) {
    let mut last = 0;
    for m in BARE_CITE.captures_iter(text) {
        let (key, rest) = split_key(&m[3]);
        let Some(entry) = bib.entries.get(key) else { continue };
        let start = m.get(2).unwrap().start();
        if start > last {
            pieces.push(Piece::Text(text[last..start].to_string()));
        }
        let ph = cites.placeholder(key);
        let suppress = &m[2] == "-";
        let html = if suppress || entry.short_authors.is_empty() {
            format!("[{}]", cite_link(&ph))
        } else {
            format!("{} [{}]", escape_html(&entry.short_authors), cite_link(&ph))
        };
        pieces.push(Piece::Html(html));
        if !rest.is_empty() {
            pieces.push(Piece::Text(rest.to_string()));
        }
        last = m.get(0).unwrap().end();
    }
    if last < text.len() {
        pieces.push(Piece::Text(text[last..].to_string()));
    }
}

/// Only http(s), mailto and in-page anchors are allowed as link targets.
pub fn safe_href(url: &str) -> Option<String> {
    let u = url.trim();
    if u.starts_with('#') {
        return Some(u.to_string());
    }
    let parsed = url::Url::parse(u).ok()?;
    match parsed.scheme() {
        "http" | "https" | "mailto" => Some(parsed.to_string()),
        _ => None,
    }
}

pub fn markdown(ctx: &MdCtx, md: &str, field: &str, figure_counter: &mut usize) -> MdOut {
    let mut diags = Vec::new();
    let mut used_figures = HashSet::new();
    let mut cites = CiteState::default();
    // The placeholder characters must not come from the author.
    let md = md.replace([PH_OPEN, PH_CLOSE], "");
    let events: Vec<Event> = TextMergeStream::new(Parser::new_ext(&md, md_options())).collect();
    let mut out: Vec<Event> = Vec::with_capacity(events.len());
    let mut snippets: Vec<(String, MathDisplay)> = Vec::new();
    let mut slots: Vec<usize> = Vec::new();
    let mut in_link_dropped = false;

    let mut i = 0;
    while i < events.len() {
        match &events[i] {
            Event::InlineMath(t) | Event::DisplayMath(t) => {
                let display = if matches!(events[i], Event::DisplayMath(_)) { MathDisplay::Block } else { MathDisplay::Inline };
                slots.push(out.len());
                snippets.push((t.to_string(), display));
                out.push(Event::Html(CowStr::Borrowed("")));
            }
            Event::Html(h) => {
                out.push(Event::Html(format!("<p class=\"raw\">{}</p>", escape_html(h)).into()));
            }
            Event::InlineHtml(h) => out.push(Event::Text(h.clone())),
            Event::Text(t) => match ctx.bib {
                Some(bib) if t.contains('@') => {
                    for p in render_cites(t, bib, &mut cites, field, &mut diags) {
                        out.push(match p {
                            Piece::Text(s) => Event::Text(s.into()),
                            Piece::Html(s) => Event::InlineHtml(s.into()),
                        });
                    }
                }
                _ => out.push(Event::Text(t.clone())),
            },
            Event::Start(Tag::Link { dest_url, title, .. }) => match safe_href(dest_url) {
                Some(href) => {
                    let title = if title.is_empty() { String::new() } else { format!(" title=\"{}\"", escape_html(title)) };
                    out.push(Event::InlineHtml(
                        format!("<a href=\"{}\" rel=\"nofollow ugc noopener\"{title}>", escape_html(&href)).into(),
                    ));
                }
                None => {
                    diags.push(Diag::warning(field, format!("Link target `{}` is not allowed (use http, https or mailto).", short(dest_url))));
                    in_link_dropped = true;
                }
            },
            Event::End(TagEnd::Link) => {
                if in_link_dropped {
                    in_link_dropped = false;
                } else {
                    out.push(Event::InlineHtml(CowStr::Borrowed("</a>")));
                }
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                let mut alt = String::new();
                let mut j = i + 1;
                let mut depth = 1;
                while j < events.len() {
                    match &events[j] {
                        Event::Start(Tag::Image { .. }) => depth += 1,
                        Event::End(TagEnd::Image) => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        Event::Text(t) | Event::Code(t) => alt.push_str(t),
                        Event::InlineMath(t) => {
                            alt.push('$');
                            alt.push_str(t);
                            alt.push('$');
                        }
                        Event::SoftBreak | Event::HardBreak => alt.push(' '),
                        _ => {}
                    }
                    j += 1;
                }
                let standalone = matches!(out.last(), Some(Event::Start(Tag::Paragraph)))
                    && matches!(events.get(j + 1), Some(Event::End(TagEnd::Paragraph)));
                let html = image_html(ctx, dest_url, &alt, standalone, field, &mut diags, &mut used_figures, figure_counter);
                if standalone {
                    out.pop();
                    out.push(Event::Html(html.into()));
                    i = j + 2;
                } else {
                    out.push(Event::InlineHtml(html.into()));
                    i = j + 1;
                }
                continue;
            }
            // Headings sit below the page's title (the only <h1>): `#` is a
            // section (<h2>, like "Abstract"), `##` a subsection, and so on.
            Event::Start(Tag::Heading { level, id, classes, attrs }) => out.push(Event::Start(Tag::Heading {
                level: demote(*level),
                id: id.clone(),
                classes: classes.clone(),
                attrs: attrs.clone(),
            })),
            Event::End(TagEnd::Heading(level)) => out.push(Event::End(TagEnd::Heading(demote(*level)))),
            // Wide tables scroll inside their own box instead of widening the page.
            Event::Start(Tag::Table(_)) => {
                out.push(Event::Html(CowStr::Borrowed("<div class=\"table-scroll\">")));
                out.push(events[i].clone());
            }
            Event::End(TagEnd::Table) => {
                out.push(events[i].clone());
                out.push(Event::Html(CowStr::Borrowed("</div>")));
            }
            other => out.push(other.clone()),
        }
        i += 1;
    }

    for (slot, (res, (tex, display))) in slots.iter().zip(ctx.math.convert_all(&snippets).into_iter().zip(snippets.iter())) {
        let html = match res {
            Ok(m) if *display == MathDisplay::Block => format!("<span class=\"math-block\">{m}</span>"),
            Ok(m) => m,
            Err(msg) => {
                diags.push(Diag::error(field, format!("Math `{}`: {msg}", short(tex))));
                math_error_html(tex, *display, &msg)
            }
        };
        out[*slot] = Event::InlineHtml(html.into());
    }

    let mut html = String::new();
    pulldown_cmark::html::push_html(&mut html, out.into_iter());
    let citations = match ctx.bib {
        Some(bib) if !cites.order.is_empty() => {
            let (list, by_index) = cites.resolve(bib);
            html = PLACEHOLDER
                .replace_all(&html, |c: &regex::Captures| {
                    c[1].parse::<usize>().ok().and_then(|i| by_index.get(i)).map(|l| escape_html(l)).unwrap_or_default()
                })
                .into_owned();
            list
        }
        _ => Vec::new(),
    };
    MdOut { html, used_figures, diags, citations }
}

fn demote(level: HeadingLevel) -> HeadingLevel {
    match level {
        HeadingLevel::H1 => HeadingLevel::H2,
        HeadingLevel::H2 => HeadingLevel::H3,
        HeadingLevel::H3 => HeadingLevel::H4,
        HeadingLevel::H4 => HeadingLevel::H5,
        HeadingLevel::H5 | HeadingLevel::H6 => HeadingLevel::H6,
    }
}

#[allow(clippy::too_many_arguments)]
fn image_html(
    ctx: &MdCtx,
    dest: &str,
    alt: &str,
    standalone: bool,
    field: &str,
    diags: &mut Vec<Diag>,
    used: &mut HashSet<String>,
    counter: &mut usize,
) -> String {
    let name = dest.trim().trim_start_matches("./").strip_prefix("figures/");
    let fig = match (name, ctx.figures) {
        (Some(n), Some(figs)) => figs.get(n).map(|f| (n, f)),
        _ => None,
    };
    let Some((name, fig)) = fig else {
        let msg = if ctx.figures.is_none() {
            "Figures are not allowed here.".to_string()
        } else if name.is_none() {
            format!("Image `{}`: only uploaded figures (`figures/NAME`) can be shown; external images are not loaded.", short(dest))
        } else {
            format!("Figure `{}` has not been uploaded.", short(dest))
        };
        diags.push(Diag::error(field, msg));
        return format!("<span class=\"missing\">[missing figure: {}]</span>", escape_html(dest));
    };
    used.insert(name.to_string());
    let dims = match (fig.width, fig.height) {
        (Some(w), Some(h)) => format!(" width=\"{w}\" height=\"{h}\""),
        _ => String::new(),
    };
    let alt_plain = escape_html(&plain_text(alt));
    let img = format!("<img src=\"{}\" alt=\"{alt_plain}\" loading=\"lazy\"{dims}>", escape_html(&fig.url));
    if standalone {
        *counter += 1;
        let mut cap_diags = Vec::new();
        let caption = inline_text(ctx.math, alt, field, &mut cap_diags);
        diags.extend(cap_diags);
        format!("<figure>{img}<figcaption><span class=\"fignum\">Figure {}.</span> {caption}</figcaption></figure>", *counter)
    } else {
        img
    }
}

/// The list of cited references, sorted by label.
pub fn references_html(bib: &Bib, citations: &[Citation]) -> String {
    if citations.is_empty() {
        return String::new();
    }
    let mut s = String::from("<section class=\"refs\"><h2>References</h2><ol>");
    for c in citations {
        if let Some(e) = bib.entries.get(&c.key) {
            let label = escape_html(&c.label);
            s.push_str(&format!(
                "<li id=\"ref-{label}\"><span class=\"ref-label\">[{label}]</span><span class=\"ref\">{}</span></li>",
                e.html
            ));
        }
    }
    s.push_str("</ol></section>");
    s
}

// ---------------------------------------------------------------------------
// Evidence links

static GIT_HOSTS: &[&str] = &["github.com", "gitlab.com", "codeberg.org", "bitbucket.org", "sr.ht", "git.sr.ht"];
static HEX_SHA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(^|/)[0-9a-f]{7,40}($|/|#)").unwrap());
static COMMIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?i)[0-9a-f]{7,64}$").unwrap());
static SWHID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^swh:1:(cnt|dir|rev|rel|snp):[0-9a-f]{40}(;[a-z_]+=[^;\s]+)*$").unwrap());

pub fn is_git_host(url: &str) -> bool {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string()))
        .is_some_and(|h| GIT_HOSTS.contains(&h.as_str()))
}

/// Whether a repository URL pins a specific commit (e.g. `/commit/<sha>` or `/tree/<sha>`).
pub fn url_pins_commit(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        let path = u.path();
        path.split('/').any(|seg| seg.len() >= 7 && seg.len() <= 64 && seg.chars().all(|c| c.is_ascii_hexdigit()))
            || HEX_SHA.is_match(u.fragment().unwrap_or(""))
    })
}

pub fn valid_commit(s: &str) -> bool {
    COMMIT.is_match(s)
}

pub fn valid_swhid(s: &str) -> bool {
    SWHID.is_match(s)
}

/// Pinning status of an evidence item that links to a repository.
pub enum Pinning {
    NotRepository,
    Archived,
    Pinned,
    Unpinned,
}

pub fn pinning(e: &Evidence) -> Pinning {
    if e.swhid.is_some() {
        return Pinning::Archived;
    }
    match &e.url {
        Some(u) if is_git_host(u) => {
            if e.commit.is_some() || url_pins_commit(u) { Pinning::Pinned } else { Pinning::Unpinned }
        }
        _ => {
            if e.commit.is_some() { Pinning::Pinned } else { Pinning::NotRepository }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bib() -> Bib {
        super::super::bib::parse(
            "@article{smith2025, author={Smith, Alice and Jones, Bob}, title={On $k$-things}, journal={J. Ex.}, year={2025}}
             @book{knuth84a, author={Knuth, Donald}, title={The {\\TeX}book}, year={1984}}
             @article{knuth84b, author={Knuth, Donald}, title={Literate programming}, year={1984}}
             @misc{many, author={Alpha, A. and Beta, B. and Gamma, C. and Delta, D.}, title={Many}, year={2020}}",
            &Math::plain(),
        )
    }

    #[test]
    fn citations() {
        let b = bib();
        assert!(b.diags.is_empty(), "{:?}", b.diags);
        let math = Math::plain();
        let ctx = MdCtx { math: &math, bib: Some(&b), figures: None };
        let out = markdown(&ctx, "As shown [@smith2025, Thm. 2] and by @smith2025. Mail a@b.org [@nope]", "body", &mut 0);
        assert!(out.html.contains("[<a class=\"cite\" href=\"#ref-SJ25\">SJ25</a>, Thm. 2]"), "{}", out.html);
        assert!(out.html.contains("Smith and Jones [<a"), "{}", out.html);
        assert!(out.html.contains("a@b.org"), "{}", out.html);
        assert!(out.html.contains("cite-missing"));
        assert_eq!(out.diags.len(), 1);
        let refs = references_html(&b, &out.citations);
        assert!(refs.contains("id=\"ref-SJ25\"") && refs.contains("[SJ25]") && refs.contains("<math"), "{refs}");
    }

    #[test]
    fn alphabetic_labels_are_disambiguated_and_sorted() {
        let b = bib();
        let math = Math::plain();
        let ctx = MdCtx { math: &math, bib: Some(&b), figures: None };
        // Only one Knuth 1984 entry cited: no suffix.
        let out = markdown(&ctx, "See [@knuth84b; @many].", "body", &mut 0);
        assert!(out.html.contains(">Knu84</a>") && out.html.contains(">ABG+20</a>"), "{}", out.html);
        // Both cited: suffixes follow the reference order (by title), not citation order.
        let out = markdown(&ctx, "See [@knuth84b] and [@knuth84a], then [@smith2025].", "body", &mut 0);
        let labels: Vec<&str> = out.citations.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["Knu84a", "Knu84b", "SJ25"]);
        assert_eq!(out.citations[0].key, "knuth84b", "Literate programming sorts before The TeXbook");
        assert!(out.html.contains(">Knu84a</a>] and [<a class=\"cite\" href=\"#ref-Knu84b\">Knu84b</a>]"), "{}", out.html);
        // Placeholder characters typed by the author are dropped.
        let out = markdown(&ctx, "x \u{E000}0\u{E001} [@smith2025]", "body", &mut 0);
        assert!(out.html.contains("x 0 ["), "{}", out.html);
    }

    #[test]
    fn math_and_raw_html() {
        let math = Math::new(&[("\\eps".to_string(), "\\varepsilon".to_string())].into_iter().collect());
        assert!(math.diags.is_empty());
        let ctx = MdCtx { math: &math, bib: None, figures: None };
        let out = markdown(&ctx, "Let $\\eps > 0$.\n\n$$x^2$$\n\n<script>alert(1)</script>", "body", &mut 0);
        assert!(out.html.contains("<math"), "{}", out.html);
        assert!(out.html.contains("display=\"block\""), "{}", out.html);
        assert!(!out.html.contains("<script>"), "{}", out.html);
        assert!(out.diags.is_empty(), "{:?}", out.diags);
    }

    #[test]
    fn headings_start_below_the_title() {
        let math = Math::plain();
        let ctx = MdCtx { math: &math, bib: None, figures: None };
        let out = markdown(&ctx, "# Approach\n\n## Step 1\n\n###### Deep\n\nSetext\n======\n", "body", &mut 0);
        assert!(!out.html.contains("<h1"), "{}", out.html);
        assert!(out.html.contains("<h2>Approach</h2>"), "{}", out.html);
        assert!(out.html.contains("<h3>Step 1</h3>"), "{}", out.html);
        assert!(out.html.contains("<h6>Deep</h6>"), "{}", out.html);
        assert!(out.html.contains("<h2>Setext</h2>"), "{}", out.html);
    }

    #[test]
    fn title_math() {
        let mut d = Vec::new();
        let html = inline_text(&Math::plain(), "A $\\sqrt{n}$ bound for <b> \\$5", "title", &mut d);
        assert!(html.contains("<math") && html.contains("&lt;b&gt;") && html.contains("$5"), "{html}");
        assert!(d.is_empty());
    }

    #[test]
    fn pinning_detection() {
        assert!(url_pins_commit("https://github.com/a/b/tree/0123456789abcdef0123456789abcdef01234567"));
        assert!(!url_pins_commit("https://github.com/a/b"));
        assert!(valid_swhid("swh:1:dir:0123456789abcdef0123456789abcdef01234567"));
    }
}
