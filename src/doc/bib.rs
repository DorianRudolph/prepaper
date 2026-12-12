//! BibTeX parsing (biblatex crate) and a compact reference formatter.

use biblatex::{Bibliography, Chunk, Entry, Spanned};
use indexmap::IndexMap;
use math_core::MathDisplay;

use super::Diag;
use super::render::Math;
use crate::util::escape_html;

pub struct BibEntry {
    pub html: String,
    /// "Smith", "Smith and Jones" or "Smith et al.", for in-text citations.
    pub short_authors: String,
    /// Alphabetic label before disambiguation: "Hås86" (one author),
    /// "SJ25" (two or three), "ABC+20" (more than three), year last.
    pub label: String,
    /// Orders entries that share a label: names, year, title.
    pub sort_key: String,
}

#[derive(Default)]
pub struct Bib {
    pub entries: IndexMap<String, BibEntry>,
    pub diags: Vec<Diag>,
}

pub fn parse(src: &str, math: &Math) -> Bib {
    if src.trim().is_empty() {
        return Bib::default();
    }
    match Bibliography::parse(src) {
        Ok(bib) => {
            let mut entries = IndexMap::new();
            for e in bib.iter() {
                entries.insert(e.key.clone(), format_entry(e, math));
            }
            Bib { entries, diags: vec![] }
        }
        Err(e) => {
            let line = src[..e.span.start.min(src.len())].matches('\n').count() + 1;
            Bib { entries: IndexMap::new(), diags: vec![Diag::error("bib", format!("references.bib line {line}: {e}"))] }
        }
    }
}

fn chunks_html(chunks: &[Spanned<Chunk>], math: &Math) -> String {
    let mut s = String::new();
    for c in chunks {
        match &c.v {
            Chunk::Normal(t) | Chunk::Verbatim(t) => s.push_str(&escape_html(&clean_tex(t))),
            Chunk::Math(t) => match math.convert(t, MathDisplay::Inline) {
                Ok(m) => s.push_str(&m),
                Err(_) => s.push_str(&escape_html(&format!("${t}$"))),
            },
        }
    }
    s
}

fn chunks_plain(chunks: &[Spanned<Chunk>]) -> String {
    chunks
        .iter()
        .map(|c| match &c.v {
            Chunk::Normal(t) | Chunk::Verbatim(t) => clean_tex(t),
            Chunk::Math(t) => format!("${t}$"),
        })
        .collect()
}

/// Remove leftover braces and the most common TeX spacing commands.
fn clean_tex(s: &str) -> String {
    s.replace(['{', '}'], "").replace("\\&", "&").replace('~', "\u{a0}").replace("--", "–")
}

fn field_html(e: &Entry, key: &str, math: &Math) -> Option<String> {
    e.get(key).map(|c| chunks_html(c, math)).filter(|s| !s.trim().is_empty())
}

fn field_plain(e: &Entry, key: &str) -> Option<String> {
    e.get(key).map(chunks_plain).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn person_name(p: &biblatex::Person) -> String {
    [p.given_name.as_str(), p.prefix.as_str(), p.name.as_str(), p.suffix.as_str()]
        .iter()
        .filter(|s| !s.is_empty())
        .map(|s| clean_tex(s))
        .collect::<Vec<_>>()
        .join(" ")
}

fn join_names(names: &[String]) -> String {
    match names.len() {
        0 => String::new(),
        1 => names[0].clone(),
        2 => format!("{} and {}", names[0], names[1]),
        n => format!("{}, and {}", names[..n - 1].join(", "), names[n - 1]),
    }
}

/// `and others` in a BibTeX name list.
fn is_others(p: &biblatex::Person) -> bool {
    p.name == "others" && p.given_name.is_empty() && p.prefix.is_empty()
}

/// Family name with its "von" part, for running text.
fn family(p: &biblatex::Person) -> String {
    if p.prefix.is_empty() { clean_tex(&p.name) } else { clean_tex(&format!("{} {}", p.prefix, p.name)) }
}

/// The first `n` letters or digits of a name, skipping punctuation.
fn letters(s: &str, n: usize) -> String {
    clean_tex(s).chars().filter(|c| c.is_alphanumeric()).take(n).collect()
}

/// Alphabetic citation label. Family names only (no "von" part), like
/// biblatex's alphabetic style; more than three authors are cut to three
/// initials and a "+".
fn alpha_label(key: &str, people: &[biblatex::Person], year: Option<&str>) -> String {
    let truncated = people.last().is_some_and(is_others);
    let names: Vec<&biblatex::Person> = people.iter().filter(|p| !is_others(p)).collect();
    let mut label = match names.len() {
        0 => {
            let mut k = letters(key, 3);
            if let Some(first) = k.get(..1) {
                k = first.to_uppercase() + &k[1..];
            }
            k
        }
        1 => letters(&names[0].name, 3),
        _ => names.iter().take(3).map(|p| letters(&p.name, 1)).collect(),
    };
    if names.len() > 3 || (truncated && !names.is_empty()) {
        label.push('+');
    }
    if let Some(y) = year {
        let digits: String = y.chars().filter(|c| c.is_ascii_digit()).take(4).collect();
        if digits.len() == 4 {
            label.push_str(&digits[2..]);
        }
    }
    if label.is_empty() { "?".to_string() } else { label }
}

/// "2" → "2nd ed."; anything else ("Revised") is kept with "ed." appended.
fn edition(ed: &str) -> String {
    match ed.parse::<u32>() {
        Ok(n) => {
            let suffix = match (n % 10, n % 100) {
                (_, 11..=13) => "th",
                (1, _) => "st",
                (2, _) => "nd",
                (3, _) => "rd",
                _ => "th",
            };
            format!("{n}{suffix} ed.")
        }
        Err(_) => format!("{ed} ed."),
    }
}

fn format_entry(e: &Entry, math: &Math) -> BibEntry {
    let people = e.author().ok().filter(|a| !a.is_empty()).or_else(|| {
        e.editors().ok().and_then(|eds| eds.into_iter().next().map(|(p, _)| p)).filter(|p| !p.is_empty())
    });
    let people = people.unwrap_or_default();
    let year = field_plain(e, "year").or_else(|| field_plain(e, "date").map(|d| d.chars().take(4).collect()));
    let label = alpha_label(&e.key, &people, year.as_deref());
    let sort_key = format!(
        "{} {} {}",
        people.iter().map(|p| clean_tex(&p.name).to_lowercase()).collect::<Vec<_>>().join(" "),
        year.as_deref().unwrap_or(""),
        field_plain(e, "title").unwrap_or_default().to_lowercase()
    );
    let truncated = people.last().is_some_and(is_others);
    let people: Vec<biblatex::Person> = people.into_iter().filter(|p| !is_others(p)).collect();
    let names: Vec<String> = people.iter().map(person_name).collect();
    let short_authors = match people.len() {
        0 => String::new(),
        1 if !truncated => family(&people[0]),
        2 if !truncated => format!("{} and {}", family(&people[0]), family(&people[1])),
        _ => format!("{} et al.", family(&people[0])),
    };

    let mut parts: Vec<String> = Vec::new();
    if !names.is_empty() {
        let mut authors = join_names(&names);
        if truncated {
            authors = format!("{}, et al", names.join(", "));
        }
        parts.push(escape_html(&authors));
    }
    if let Some(t) = field_html(e, "title", math) {
        parts.push(format!("<span class=\"ref-title\">{t}</span>"));
    }
    let journal = field_html(e, "journal", math).or_else(|| field_html(e, "journaltitle", math));
    let is_journal = journal.is_some();
    let container = journal
        .map(|j| format!("<i>{j}</i>"))
        .or_else(|| field_html(e, "booktitle", math).map(|b| format!("In <i>{b}</i>")));
    let mut venue = Vec::new();
    if let Some(c) = container {
        venue.push(c);
    }
    if let Some(ed) = field_plain(e, "edition") {
        venue.push(escape_html(&edition(&ed)));
    }
    let series = field_html(e, "series", math);
    match (field_plain(e, "volume"), field_plain(e, "number")) {
        // A volume in a series (LIPIcs 137, LNCS 1234) rather than a journal volume.
        (Some(v), _) if series.is_some() && !is_journal => venue.push(format!("{}\u{a0}{}", series.unwrap(), escape_html(&v))),
        (Some(v), Some(n)) => venue.push(format!("{}({})", escape_html(&v), escape_html(&n))),
        (Some(v), None) => venue.push(escape_html(&v)),
        (None, _) => venue.extend(series),
    }
    if let Some(p) = field_plain(e, "pages") {
        // "pp." only for a range: article numbers ("e15", "112367") stand alone.
        if p.contains(['-', '–']) {
            venue.push(format!("pp.\u{a0}{}", escape_html(&p)));
        } else {
            venue.push(escape_html(&p));
        }
    }
    for k in ["publisher", "school", "institution", "organization", "howpublished"] {
        if let Some(v) = field_html(e, k, math) {
            venue.push(v);
        }
    }
    if let Some(y) = &year {
        venue.push(escape_html(y));
    }
    if !venue.is_empty() {
        parts.push(venue.join(", "));
    }
    if let Some(n) = field_html(e, "note", math) {
        parts.push(n);
    }
    let mut links = Vec::new();
    let arxiv = field_plain(e, "eprint").filter(|_| {
        let archive = field_plain(e, "archiveprefix").or_else(|| field_plain(e, "eprinttype")).unwrap_or_default();
        archive.eq_ignore_ascii_case("arxiv") || archive.is_empty()
    });
    // arXiv and dblp exports repeat the arXiv link as a DataCite DOI
    // (10.48550/arXiv.ID) and a URL; the arXiv link alone is enough.
    let duplicates_arxiv = |s: &str| {
        arxiv.as_deref().is_some_and(|id| {
            let s = s.to_ascii_lowercase();
            let id = id.to_ascii_lowercase();
            s.ends_with(&format!("10.48550/arxiv.{id}")) || s.ends_with(&format!("arxiv.org/abs/{id}"))
        })
    };
    if let Some(doi) = field_plain(e, "doi").filter(|d| !duplicates_arxiv(d)) {
        let doi = doi.trim_start_matches("https://doi.org/").to_string();
        links.push(format!(
            "<a href=\"https://doi.org/{}\" rel=\"nofollow noopener\">doi:{}</a>",
            escape_html(&doi),
            escape_html(&doi)
        ));
    }
    if let Some(ep) = &arxiv {
        let mut link = format!(
            "<a href=\"https://arxiv.org/abs/{}\" rel=\"nofollow noopener\">arXiv:{}</a>",
            escape_html(ep),
            escape_html(ep)
        );
        // Old-style identifiers (math/0601001) already contain the archive.
        if let Some(class) = field_plain(e, "primaryclass").or_else(|| field_plain(e, "eprintclass")).filter(|_| !ep.contains('/')) {
            link.push_str(&format!(" [{}]", escape_html(&class)));
        }
        links.push(link);
    }
    if let Some(u) = field_plain(e, "url").filter(|u| !duplicates_arxiv(u)).and_then(|u| super::render::safe_href(&u)) {
        links.push(format!("<a href=\"{}\" rel=\"nofollow noopener\">link</a>", escape_html(&u)));
    }
    let mut html = parts.join(". ");
    if !html.is_empty() && !html.ends_with('.') {
        html.push('.');
    }
    if !links.is_empty() {
        html.push(' ');
        html.push_str(&links.join(" "));
    }
    BibEntry { html, short_authors, label, sort_key }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(src: &str) -> Vec<(String, String, String)> {
        let b = parse(src, &Math::new(&IndexMap::new()));
        assert!(b.diags.is_empty(), "{:?}", b.diags);
        b.entries.iter().map(|(k, e)| (k.clone(), e.label.clone(), e.short_authors.clone())).collect()
    }

    #[test]
    fn alphabetic_labels() {
        let got = labels(
            r"@inproceedings{h, author={Johan H{\aa}stad}, title={Almost optimal}, year={1986}}
              @article{two, author={Smith, Alice and Jones, Bob}, title={T}, year={2025}}
              @article{three, author={Doe, Jane and Roe, Richard and Poe, Edgar}, title={T}, date={2024-05-01}}
              @article{four, author={Alpha, A. and Beta, B. and Gamma, C. and Delta, D.}, title={T}, year={2020}}
              @article{others, author={Smith, Alice and others}, title={T}, year={2019}}
              @article{von, author={von Neumann, John}, title={T}, year={1945}}
              @book{ed, editor={Graham, Ron and Knuth, Donald}, title={T}, year={1994}}
              @misc{anon, title={Anonymous note}}",
        );
        let expect = [
            ("h", "Hås86", "Håstad"),
            ("two", "SJ25", "Smith and Jones"),
            ("three", "DRP24", "Doe et al."),
            ("four", "ABG+20", "Alpha et al."),
            ("others", "Smi+19", "Smith et al."),
            ("von", "Neu45", "von Neumann"),
            ("ed", "GK94", "Graham and Knuth"),
            ("anon", "Ano", ""),
        ];
        for ((k, l, s), (ek, el, es)) in got.iter().zip(expect) {
            assert_eq!((k.as_str(), l.as_str(), s.as_str()), (ek, el, es));
        }
    }
}
