//! Checking and rendering a complete announcement.

use std::collections::{HashMap, HashSet};

use super::render::{self, FigureRef, MdCtx, Math, Pinning};
use super::*;
use crate::categories;
use crate::msc;
use crate::config::Limits;

pub const MAX_MSC: usize = 8;

pub struct Input<'a> {
    pub front: &'a FrontMatter,
    pub body: &'a str,
    pub bib: &'a str,
    pub figures: &'a HashMap<String, FigureRef>,
    pub limits: &'a Limits,
}

pub struct Checked {
    pub title_html: String,
    pub abstract_html: String,
    /// The text followed by the reference list.
    pub body_html: String,
    pub diags: Vec<Diag>,
    pub abstract_len: usize,
}

pub fn check(input: &Input) -> Checked {
    let f = input.front;
    let lim = input.limits;
    let mut d: Vec<Diag> = Vec::new();

    let math = Math::new(&f.macros);
    d.extend(math.diags.iter().cloned());
    if f.macros.len() > lim.macros {
        d.push(Diag::error("macros", format!("At most {} macros are allowed.", lim.macros)));
    }

    if f.format_version != FORMAT_VERSION {
        d.push(Diag::error("format_version", format!("Unsupported format_version {}; use {FORMAT_VERSION}.", f.format_version)));
    }

    // Title
    if f.title.is_empty() {
        d.push(Diag::error("title", "Title is required."));
    } else {
        if f.title.contains('\n') {
            d.push(Diag::error("title", "Title must be a single line."));
        }
        if effective_len(&f.title) > lim.title_chars {
            d.push(Diag::error("title", format!("Title is longer than {} characters.", lim.title_chars)));
        }
    }
    let title_html = render::inline_text(&math, &f.title, "title", &mut d);

    // Authors
    if f.authors.is_empty() {
        d.push(Diag::error("authors", "At least one author is required."));
    }
    if f.authors.len() > lim.authors {
        d.push(Diag::error("authors", format!("At most {} authors are allowed.", lim.authors)));
    }
    for (i, a) in f.authors.iter().enumerate() {
        let p = format!("authors[{i}]");
        if a.name.is_empty() {
            d.push(Diag::error(format!("{p}.name"), format!("Author {} needs a name.", i + 1)));
        }
    }

    // Categories
    let cats = &f.categories;
    if cats.primary.is_empty() {
        d.push(Diag::error("categories.primary", "A primary category is required."));
    } else if !categories::is_valid(&cats.primary) {
        d.push(Diag::error("categories.primary", format!("Unknown category `{}` (use arXiv identifiers such as cs.CC or math.CO).", cats.primary)));
    }
    let mut seen_cat = HashSet::new();
    for c in &cats.secondary {
        if !categories::is_valid(c) {
            d.push(Diag::error("categories.secondary", format!("Unknown category `{c}`.")));
        } else if c == &cats.primary {
            d.push(Diag::warning("categories.secondary", format!("`{c}` is already the primary category.")));
        } else if !seen_cat.insert(c.clone()) {
            d.push(Diag::warning("categories.secondary", format!("`{c}` is listed twice.")));
        }
    }
    if cats.secondary.len() > 4 {
        d.push(Diag::error("categories.secondary", "At most 4 cross-list categories are allowed."));
    }

    // Keywords
    if f.keywords.len() > lim.keywords {
        d.push(Diag::error("keywords", format!("At most {} keywords are allowed.", lim.keywords)));
    }
    for k in &f.keywords {
        if k.chars().count() > 60 {
            d.push(Diag::error("keywords", format!("Keyword `{}` is too long (60 characters max).", k)));
        }
        if k.contains(['\n', ',', ';']) {
            d.push(Diag::warning("keywords", format!("Keyword `{k}` contains a separator; list keywords separately.")));
        }
    }
    if f.keywords.is_empty() {
        d.push(Diag::warning("keywords", "Keywords help others find your announcement."));
    }

    // MSC2020 codes
    if f.msc.len() > MAX_MSC {
        d.push(Diag::error("msc", format!("At most {MAX_MSC} MSC2020 codes are allowed.")));
    }
    let mut seen_msc = HashSet::new();
    for c in &f.msc {
        if !msc::is_valid(c) {
            let msg = if msc::name(c).is_some() {
                let example = msc::prefix(c).and_then(|p| msc::search(&p, 1, false).first().map(|(code, _)| *code));
                format!("`{c}` is a heading; use one of the codes under it, such as {}.", example.unwrap_or("05C15"))
            } else if c.parse::<f64>().is_ok() {
                format!("`{c}` is a number, not an MSC2020 code: write codes in quotes, e.g. '11E12', so YAML reads them as text.")
            } else {
                format!("`{c}` is not an MSC2020 code (codes look like 05C15 or 68Q12).")
            };
            d.push(Diag::error("msc", msg));
        } else if !seen_msc.insert(c) {
            d.push(Diag::warning("msc", format!("`{c}` is listed twice.")));
        }
    }

    // Abstract
    let abstract_len = effective_len(&f.abstract_);
    if f.abstract_.is_empty() {
        d.push(Diag::error("abstract", "An abstract is required."));
    }
    if abstract_len > lim.abstract_chars {
        d.push(Diag::error("abstract", format!("Abstract has {abstract_len} characters (LaTeX markup discounted); the limit is {}.", lim.abstract_chars)));
    }
    if f.abstract_.chars().count() > lim.abstract_raw_chars {
        d.push(Diag::error("abstract", format!("Abstract source exceeds {} characters.", lim.abstract_raw_chars)));
    }
    let abs = render::markdown(&MdCtx { math: &math, bib: None, figures: None }, &f.abstract_, "abstract", &mut 0);
    d.extend(abs.diags);
    if render::has_bracket_citation(&f.abstract_) {
        d.push(Diag::warning(
            "abstract",
            "Citations are not resolved in the abstract, because it is shown on its own in listings. Name the cited work in words instead.",
        ));
    }

    // Bibliography and body
    if input.bib.len() > lim.bib_bytes {
        d.push(Diag::error("bib", format!("references.bib exceeds {} KiB.", lim.bib_bytes / 1024)));
    }
    let bib = bib::parse(input.bib, &math);
    d.extend(bib.diags.iter().cloned());
    if input.body.trim().is_empty() {
        d.push(Diag::error("body", "After the abstract, give the background and state what you proved."));
    }
    // Keep headings reusable and flag any complete prompt the author left behind.
    if TEMPLATE_BODY.lines().filter(|line| !line.is_empty() && !line.starts_with('#')).any(|prompt| input.body.contains(prompt)) {
        d.push(Diag::warning("body", "Some instructions from the template are still in your announcement. Replace them with your own text before submitting."));
    }
    if input.body.chars().count() > lim.body_chars {
        d.push(Diag::error("body", format!("The text after the abstract exceeds {} characters.", lim.body_chars)));
    }
    let body = render::markdown(&MdCtx { math: &math, bib: Some(&bib), figures: Some(input.figures) }, input.body, "body", &mut 0);
    d.extend(body.diags);
    let mut body_html = body.html;
    body_html.push_str(&render::references_html(&bib, &body.citations));
    for name in input.figures.keys() {
        if !body.used_figures.contains(name) {
            d.push(Diag::warning("figures", format!("Figure `{name}` is uploaded but not used (reference it as `![caption](figures/{name})`).")));
        }
    }
    if input.figures.len() > lim.figures_per_announcement {
        d.push(Diag::error("figures", format!("At most {} figures are allowed.", lim.figures_per_announcement)));
    }

    // Later additions can be removed without a revision. Each submitted
    // version needs at least one piece of evidence of its own.
    if f.evidence.is_empty() {
        d.push(Diag::error("evidence", "Add at least one item under Supporting evidence. You can describe how you checked the result or link to supporting material."));
    }
    check_evidence(&f.evidence, "evidence", &mut d);
    check_evidence(&f.additional_evidence, "additional_evidence", &mut d);

    // AI disclosure, manuscript, collaboration
    if !in_vocab(AI_STATUSES, &f.ai_disclosure.status) {
        d.push(Diag::error("ai_disclosure.status", vocab_msg("ai_disclosure.status", &f.ai_disclosure.status, AI_STATUSES)));
    } else if f.ai_disclosure.status == "disclosed" && f.ai_disclosure.description.is_none() {
        d.push(Diag::error("ai_disclosure.description", "Describe how AI was used."));
    } else if f.ai_disclosure.status == "unspecified" {
        d.push(Diag::warning("ai_disclosure.status", "Consider stating whether AI tools were used (status `none` or `disclosed`)."));
    }
    if !in_vocab(MANUSCRIPT_STATUSES, &f.manuscript.status) {
        d.push(Diag::error("manuscript.status", vocab_msg("manuscript.status", &f.manuscript.status, MANUSCRIPT_STATUSES)));
    }
    if !in_vocab(COLLAB_STATUSES, &f.collaboration.status) {
        d.push(Diag::error("collaboration.status", vocab_msg("collaboration.status", &f.collaboration.status, COLLAB_STATUSES)));
    } else if f.collaboration.status != "closed" && f.collaboration.description.is_none() {
        d.push(Diag::warning(
            "collaboration.description",
            "Describe what kind of collaboration you are looking for and how to reach you.",
        ));
    }
    if f.collaboration.description.as_ref().is_some_and(|s| s.chars().count() > 2000) {
        d.push(Diag::error("collaboration.description", "Collaboration description exceeds 2000 characters."));
    }

    for (i, r) in f.related_publications.iter().enumerate() {
        let p = format!("related_publications[{i}]");
        if !in_vocab(RELATED_KINDS, &r.kind) {
            d.push(Diag::error(format!("{p}.type"), vocab_msg("type", &r.kind, RELATED_KINDS)));
        }
        if r.citation.is_empty() && r.url.is_none() && r.identifier.is_none() {
            d.push(Diag::error(p.clone(), "Give a citation, URL or identifier."));
        }
        if let Some(u) = &r.url {
            if render::safe_href(u).is_none() || u.starts_with("mailto:") {
                d.push(Diag::error(format!("{p}.url"), format!("`{u}` is not a valid http(s) URL.")));
            }
        }
    }

    Checked { title_html, abstract_html: abs.html, body_html, diags: d, abstract_len }
}

fn vocab_msg(field: &str, value: &str, vocab: &[(&str, &str)]) -> String {
    let allowed: Vec<&str> = vocab.iter().map(|(k, _)| *k).collect();
    format!("Unknown {field} `{value}`; expected one of: {}.", allowed.join(", "))
}

fn check_evidence(items: &[Evidence], field: &str, d: &mut Vec<Diag>) {
    for (i, e) in items.iter().enumerate() {
        let p = format!("{field}[{i}]");
        if !in_vocab(EVIDENCE_KINDS, &e.kind) {
            d.push(Diag::error(format!("{p}.type"), vocab_msg("evidence type", &e.kind, EVIDENCE_KINDS)));
        }
        if e.title.is_empty() {
            d.push(Diag::error(format!("{p}.title"), "Evidence needs a title."));
        }
        if e.url.is_none() && e.description.is_none() && e.swhid.is_none() {
            d.push(Diag::error(p.clone(), "Add a description, a URL or a Software Heritage ID."));
        }
        if let Some(u) = &e.url {
            if render::safe_href(u).is_none() || u.starts_with("mailto:") {
                d.push(Diag::error(format!("{p}.url"), format!("`{u}` is not a valid http(s) URL.")));
            }
        }
        if let Some(c) = &e.commit {
            if !render::valid_commit(c) {
                d.push(Diag::error(format!("{p}.commit"), format!("`{c}` is not a commit hash (7–64 hex digits).")));
            }
        }
        if let Some(s) = &e.swhid {
            if !render::valid_swhid(s) {
                d.push(Diag::error(format!("{p}.swhid"), format!("`{s}` is not a valid SWHID (swh:1:dir:<40 hex>…).")));
            }
        }
        if let Pinning::Unpinned = render::pinning(e) {
            d.push(Diag::warning(
                format!("{p}.commit"),
                format!(
                    "`{}` links to a repository without a pinned commit. Add the commit hash (in the URL or as `commit:`), and ideally a Software Heritage identifier (`swhid:`) so the evidence stays available.",
                    e.title
                ),
            ));
        }
    }
}
