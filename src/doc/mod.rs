//! The announcement source format: a Markdown file with YAML frontmatter,
//! plus a BibTeX file and figures.

pub mod bib;
pub mod render;
pub mod validate;
pub mod yaml;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

pub const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FrontMatter {
    #[serde(default = "default_format_version")]
    pub format_version: u32,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub authors: Vec<Author>,
    #[serde(default)]
    pub categories: Categories,
    #[serde(default)]
    pub keywords: Vec<String>,
    /// MSC2020 codes (optional). Unquoted codes such as `11E12` read as
    /// numbers in YAML; those are kept as text and flagged by validation.
    #[serde(default, deserialize_with = "codes", skip_serializing_if = "Vec::is_empty")]
    pub msc: Vec<String>,
    #[serde(default)]
    pub macros: IndexMap<String, String>,
    #[serde(default, rename = "abstract")]
    pub abstract_: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bibliography: Option<String>,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    #[serde(default)]
    pub ai_disclosure: AiDisclosure,
    #[serde(default)]
    pub manuscript: ManuscriptInfo,
    #[serde(default)]
    pub collaboration: Collaboration,
    #[serde(default)]
    pub related_publications: Vec<RelatedPublication>,
    #[serde(default)]
    pub additional_evidence: Vec<Evidence>,
}

fn default_format_version() -> u32 {
    FORMAT_VERSION
}

/// A list of strings that also takes numbers, as their text.
fn codes<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Item {
        Text(String),
        Int(i64),
        Float(f64),
    }
    let items = Option::<Vec<Item>>::deserialize(d)?.unwrap_or_default();
    Ok(items
        .into_iter()
        .map(|i| match i {
            Item::Text(s) => s,
            Item::Int(n) => n.to_string(),
            Item::Float(x) => x.to_string(),
        })
        .collect())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Author {
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Categories {
    #[serde(default)]
    pub primary: String,
    #[serde(default)]
    pub secondary: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swhid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Date (YYYY-MM-DD) an item of additional evidence was added; set by the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AiDisclosure {
    #[serde(default = "default_ai_status")]
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

fn default_ai_status() -> String {
    "unspecified".into()
}

impl Default for AiDisclosure {
    fn default() -> Self {
        Self { status: default_ai_status(), description: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ManuscriptInfo {
    #[serde(default = "default_manuscript_status")]
    pub status: String,
}

fn default_manuscript_status() -> String {
    "in_preparation".into()
}

impl Default for ManuscriptInfo {
    fn default() -> Self {
        Self { status: default_manuscript_status() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Collaboration {
    #[serde(default = "default_collab_status")]
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

fn default_collab_status() -> String {
    "closed".into()
}

impl Default for Collaboration {
    fn default() -> Self {
        Self { status: default_collab_status(), description: None }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RelatedPublication {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub citation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
}

// ---------------------------------------------------------------------------
// Vocabularies

/// The license under which announcements (text, figures, bibliography and
/// other files) are published; submitters confirm that they may grant it.
pub const LICENSE_NAME: &str = "CC BY 4.0";
pub const LICENSE_URL: &str = "https://creativecommons.org/licenses/by/4.0/";
/// Metadata (see `METADATA_ITEMS`) is released under CC0, as far as it is
/// protected at all, so that listings, feeds and indexes can reuse it freely
/// (arXiv does the same, abstracts included). Submitters grant this, since
/// abstracts are copyrightable text. Where copyright cannot be waived, as in
/// Germany, CC0's fallback license applies; so the wording never promises a
/// "public domain dedication".
pub const METADATA_LICENSE_NAME: &str = "CC0 1.0";
pub const METADATA_LICENSE_URL: &str = "https://creativecommons.org/publicdomain/zero/1.0/";
pub const METADATA_ITEMS: &str = "titles, author names, abstracts, categories, keywords, MSC codes, dates and announcement identifiers";

/// Kinds of supporting evidence: material others can check the result
/// against. Code covers computer-assisted proofs and searches; data covers
/// their output, such as certificates.
pub const EVIDENCE_KINDS: &[(&str, &str)] = &[
    ("formal_proof", "Formal proof"),
    ("code", "Code"),
    ("data", "Data"),
    ("verification", "Independent verification"),
    ("other", "Other"),
];

pub const AI_STATUSES: &[(&str, &str)] = &[
    ("unspecified", "Not stated"),
    ("none", "No AI assistance"),
    ("disclosed", "AI assistance disclosed"),
];

pub const MANUSCRIPT_STATUSES: &[(&str, &str)] = &[
    ("not_started", "Not started"),
    ("in_preparation", "In preparation"),
    ("preprint", "Preprint available"),
    ("submitted", "Submitted"),
    ("published", "Published"),
];

pub const COLLAB_STATUSES: &[(&str, &str)] = &[
    ("closed", "Not open to collaboration"),
    ("open", "Open to collaboration"),
    ("seeking", "Seeking collaborators"),
];

pub const RELATED_KINDS: &[(&str, &str)] = &[
    ("arxiv", "arXiv"),
    ("preprint", "Preprint"),
    ("conference", "Conference"),
    ("journal", "Journal"),
    ("book", "Book"),
    ("thesis", "Thesis"),
    ("talk", "Talk"),
    ("other", "Other"),
];

pub fn label(vocab: &[(&str, &'static str)], key: &str) -> &'static str {
    vocab.iter().find(|(k, _)| *k == key).map(|(_, l)| *l).unwrap_or("Unknown")
}

pub fn in_vocab(vocab: &[(&str, &str)], key: &str) -> bool {
    vocab.iter().any(|(k, _)| *k == key)
}

// ---------------------------------------------------------------------------
// Diagnostics

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Error,
    Warning,
}

#[derive(Debug, Clone, Serialize)]
pub struct Diag {
    pub level: Level,
    /// Field path such as `authors[1].name`, `body`, `bib`, or `source`.
    pub field: String,
    pub message: String,
}

impl Diag {
    pub fn error(field: impl Into<String>, message: impl Into<String>) -> Self {
        Diag { level: Level::Error, field: field.into(), message: message.into() }
    }
    pub fn warning(field: impl Into<String>, message: impl Into<String>) -> Self {
        Diag { level: Level::Warning, field: field.into(), message: message.into() }
    }
}

pub fn has_errors(diags: &[Diag]) -> bool {
    diags.iter().any(|d| d.level == Level::Error)
}

// ---------------------------------------------------------------------------
// Parsing the source file

pub struct Parsed {
    pub front: Option<FrontMatter>,
    pub body: String,
    pub diags: Vec<Diag>,
}

/// Split a source file into frontmatter text, the line number where the
/// frontmatter starts, and the body.
fn split_frontmatter(src: &str) -> Option<(&str, usize, &str)> {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    // Allow blank lines before the opening delimiter.
    let mut offset = 0;
    let mut line = 1;
    for l in src.split_inclusive('\n') {
        if l.trim().is_empty() {
            offset += l.len();
            line += 1;
        } else {
            break;
        }
    }
    let rest = &src[offset..];
    let first_end = rest.find('\n')?;
    if rest[..first_end].trim_end() != "---" {
        return None;
    }
    let fm_start = offset + first_end + 1;
    let mut pos = fm_start;
    for l in src[fm_start..].split_inclusive('\n') {
        let t = l.trim_end();
        if t == "---" || t == "..." {
            let fm = &src[fm_start..pos];
            let body = &src[pos + l.len()..];
            return Some((fm, line + 1, body));
        }
        pos += l.len();
    }
    None
}

/// Prevent a pasted iD from being distributed as part of a name in feeds
/// and citations. This check is local even in builds without an OAuth client.
pub fn contains_orcid(name: &str) -> bool {
    static ID: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)orcid\.org/|(?:[0-9]{4}[- ]?){3}[0-9]{3}[0-9X]").unwrap()
    });
    ID.is_match(name)
}

/// Detect obsolete byline fields and pasted identifiers before saving raw editor input.
pub fn has_author_orcid_fields(source: &str) -> bool {
    let Some((front, _, _)) = split_frontmatter(source) else { return false };
    let Ok(value) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(front) else { return false };
    value.get("authors").and_then(|a| a.as_sequence()).is_some_and(|authors| {
        authors.iter().any(|a| {
            a.get("orcid").is_some() || a.get("no_orcid").is_some()
                || a.get("name").and_then(|n| n.as_str()).is_some_and(contains_orcid)
        })
    })
}

pub fn parse_source(src: &str) -> Parsed {
    let Some((fm, fm_line, body)) = split_frontmatter(src) else {
        return Parsed {
            front: None,
            body: String::new(),
            diags: vec![Diag::error(
                "source",
                "The file must start with YAML frontmatter between two `---` lines.",
            )],
        };
    };
    let body = body.strip_prefix('\n').unwrap_or(body).to_string();
    match serde_yaml_ng::from_str::<FrontMatter>(fm) {
        Ok(mut front) => {
            normalize(&mut front);
            Parsed { front: Some(front), body, diags: vec![] }
        }
        Err(e) => {
            let msg = e.to_string();
            let msg = match e.location() {
                Some(loc) => {
                    // serde_yaml_ng appends "at line X column Y"; restate it in file coordinates.
                    let base = msg.split(" at line ").next().unwrap_or(&msg).to_string();
                    format!("line {}: {}", loc.line() + fm_line - 1, base)
                }
                None => msg,
            };
            let msg = if fm.trim().is_empty() { "The frontmatter is empty.".to_string() } else { msg };
            Parsed { front: None, body, diags: vec![Diag::error("source", format!("Frontmatter: {msg}"))] }
        }
    }
}

/// Trim whitespace and drop empty optional strings, so that the form and the
/// source view agree on what is present.
pub fn normalize(f: &mut FrontMatter) {
    fn opt(o: &mut Option<String>) {
        if let Some(s) = o {
            let t = s.trim();
            if t.is_empty() {
                *o = None;
            } else if t.len() != s.len() {
                *o = Some(t.to_string());
            }
        }
    }
    f.title = f.title.trim().to_string();
    f.abstract_ = f.abstract_.trim().to_string();
    for a in &mut f.authors {
        a.name = a.name.trim().to_string();
    }
    f.categories.primary = f.categories.primary.trim().to_string();
    f.categories.secondary = f.categories.secondary.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    f.keywords = f.keywords.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    f.msc = crate::msc::split(&f.msc.join(","));
    for e in f.evidence.iter_mut().chain(f.additional_evidence.iter_mut()) {
        e.kind = e.kind.trim().to_string();
        e.title = e.title.trim().to_string();
        opt(&mut e.url);
        opt(&mut e.commit);
        opt(&mut e.swhid);
        opt(&mut e.description);
        opt(&mut e.added);
    }
    opt(&mut f.ai_disclosure.description);
    opt(&mut f.collaboration.description);
    opt(&mut f.bibliography);
    for r in &mut f.related_publications {
        r.citation = r.citation.trim().to_string();
        opt(&mut r.url);
        opt(&mut r.identifier);
    }
}

const TEMPLATE_BODY: &str = r#"# Background

What problem are you solving? Explain what was known and why the result matters. Define any terms readers need.

# Main result

State exactly what you proved, under which assumptions and where the result applies. Label any conjectures clearly.

A short proof sketch is welcome. Save the full paper for a separate manuscript.
"#;

/// A new, mostly empty announcement for the given submitter.
pub fn template(name: &str) -> String {
    let front = FrontMatter {
        format_version: FORMAT_VERSION,
        title: String::new(),
        authors: vec![Author { name: name.to_string() }],
        categories: Categories { primary: "cs.CC".into(), secondary: vec![] },
        keywords: vec![],
        msc: vec![],
        macros: IndexMap::new(),
        abstract_: String::new(),
        bibliography: Some("references.bib".into()),
        evidence: vec![],
        ai_disclosure: AiDisclosure::default(),
        manuscript: ManuscriptInfo::default(),
        collaboration: Collaboration::default(),
        related_publications: vec![],
        additional_evidence: vec![],
    };
    yaml::emit_source(&front, TEMPLATE_BODY)
}

// ---------------------------------------------------------------------------
// Unversioned metadata of a paper, stored as JSON in papers.meta.

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PaperMeta {
    pub primary_category: String,
    #[serde(default)]
    pub secondary_categories: Vec<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub msc: Vec<String>,
    pub manuscript_status: String,
    pub collaboration_status: String,
    #[serde(default)]
    pub collaboration_text: String,
    #[serde(default)]
    pub related_publications: Vec<RelatedPublication>,
    #[serde(default)]
    pub additional_evidence: Vec<Evidence>,
}

impl PaperMeta {
    pub fn from_front(f: &FrontMatter) -> Self {
        PaperMeta {
            primary_category: f.categories.primary.clone(),
            secondary_categories: f.categories.secondary.clone(),
            keywords: f.keywords.clone(),
            msc: f.msc.clone(),
            manuscript_status: f.manuscript.status.clone(),
            collaboration_status: f.collaboration.status.clone(),
            collaboration_text: f.collaboration.description.clone().unwrap_or_default(),
            related_publications: f.related_publications.clone(),
            additional_evidence: f.additional_evidence.clone(),
        }
    }
}

/// Versioned content of one version, as stored in paper_versions.
#[derive(Debug, Clone)]
pub struct VersionContent {
    pub title: String,
    pub authors: Vec<Author>,
    pub abstract_: String,
    pub body: String,
    pub evidence: Vec<Evidence>,
    pub ai_disclosure: AiDisclosure,
    pub macros: IndexMap<String, String>,
    pub bib: String,
}

/// Reassemble a full frontmatter from versioned content and current metadata.
pub fn assemble(v: &VersionContent, m: &PaperMeta) -> FrontMatter {
    FrontMatter {
        format_version: FORMAT_VERSION,
        title: v.title.clone(),
        authors: v.authors.clone(),
        categories: Categories { primary: m.primary_category.clone(), secondary: m.secondary_categories.clone() },
        keywords: m.keywords.clone(),
        msc: m.msc.clone(),
        macros: v.macros.clone(),
        abstract_: v.abstract_.clone(),
        bibliography: if v.bib.trim().is_empty() { None } else { Some("references.bib".into()) },
        evidence: v.evidence.clone(),
        ai_disclosure: v.ai_disclosure.clone(),
        manuscript: ManuscriptInfo { status: m.manuscript_status.clone() },
        collaboration: Collaboration {
            status: m.collaboration_status.clone(),
            description: if m.collaboration_text.is_empty() { None } else { Some(m.collaboration_text.clone()) },
        },
        related_publications: m.related_publications.clone(),
        additional_evidence: m.additional_evidence.clone(),
    }
}

// ---------------------------------------------------------------------------
// Length accounting

/// Length of a text with LaTeX markup discounted: inside `$...$`, a control
/// sequence such as `\alpha` counts as one character, and braces, `^`, `_`
/// and whitespace count nothing. Outside math, runs of whitespace count once.
pub fn effective_len(s: &str) -> usize {
    let mut n = 0;
    let mut in_math = false;
    let mut prev_space = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.peek() {
                Some('$') if !in_math => {
                    chars.next();
                    n += 1;
                    prev_space = false;
                    continue;
                }
                Some(d) if d.is_ascii_alphabetic() => {
                    while chars.peek().is_some_and(|d| d.is_ascii_alphabetic()) {
                        chars.next();
                    }
                    n += 1;
                    prev_space = false;
                    continue;
                }
                _ => {}
            }
        }
        if c == '$' {
            in_math = !in_math;
            continue;
        }
        if in_math {
            if !(c == '{' || c == '}' || c == '^' || c == '_' || c.is_whitespace()) {
                n += 1;
            }
        } else if c.is_whitespace() {
            if !prev_space {
                n += 1;
            }
            prev_space = true;
            continue;
        } else {
            n += 1;
        }
        prev_space = false;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_prompts_warn_but_section_headings_are_reusable() {
        let parsed = parse_source(&template("Alice"));
        let front = parsed.front.as_ref().unwrap();
        let has_warning = |body: &str| {
            validate::check(&validate::Input {
                front,
                body,
                bib: "",
                figures: &Default::default(),
                limits: &crate::config::Config::default().limits,
            })
            .diags.iter().any(|d| d.field == "body" && d.level == Level::Warning)
        };
        assert!(has_warning(&parsed.body));
        assert!(has_warning(parsed.body.trim().lines().last().unwrap()));
        assert!(!has_warning("# Background\n\nOur motivation.\n\n# Main result\n\nOur claim."));
    }

    #[test]
    fn bylines_accept_names_only() {
        for field in ["orcid: 0000-0002-1825-0097", "no_orcid: true"] {
            let source = format!("---\nauthors:\n  - name: Alice\n    {field}\n---\n\nText.\n");
            assert!(has_author_orcid_fields(&source));
            assert!(parse_source(&source).front.is_none());
        }
        for name in ["Alice (0000-0002-1825-0097)", "Alice 000000000000001X", "https://orcid.org/0000-0002-1825-0097"] {
            assert!(has_author_orcid_fields(&template(name)));
        }
        let source = template("Alice");
        assert!(!has_author_orcid_fields(&source));
        assert_eq!(parse_source(&source).front.unwrap().authors[0].name, "Alice");
    }

    #[test]
    fn effective_length_discounts_markup() {
        assert_eq!(effective_len("abc"), 3);
        assert_eq!(effective_len("a  b"), 3);
        assert_eq!(effective_len("$\\mathsf{BQP}$"), 4);
        assert_eq!(effective_len("$x^{2}_{i}$"), 3);
    }

    #[test]
    fn parses_example_frontmatter() {
        let src = "---\nformat_version: 1\ntitle: A $\\sqrt{n}$ bound\nauthors:\n  - name: Alice\ncategories:\n  primary: cs.CC\n  secondary: [quant-ph]\nmacros:\n  '\\eps': '\\varepsilon'\nabstract: |\n  Hello\n  world.\n---\n\n## Main\n";
        let p = parse_source(src);
        assert!(p.diags.is_empty(), "{:?}", p.diags);
        let f = p.front.unwrap();
        assert_eq!(f.authors[0].name, "Alice");
        assert_eq!(f.abstract_, "Hello\nworld.");
        assert_eq!(f.macros.get("\\eps").map(String::as_str), Some("\\varepsilon"));
        assert_eq!(p.body, "## Main\n");
        // Round trip through the emitter.
        let again = parse_source(&yaml::emit_source(&f, &p.body));
        assert_eq!(again.front.unwrap(), f);
        assert_eq!(again.body, p.body);
    }

    #[test]
    fn msc_codes_survive_yaml() {
        // Unquoted, `11E12` is a YAML float; it is kept as text so that
        // validation can say what went wrong.
        let src = "---\ntitle: T\nmsc: [05c15, '11E12', 11E12, 68Q12 81P68]\nabstract: A\n---\n";
        let p = parse_source(src);
        assert!(p.diags.is_empty(), "{:?}", p.diags);
        let f = p.front.unwrap();
        assert_eq!(f.msc, ["05C15", "11E12", "11000000000000", "68Q12", "81P68"]);
        let lim = crate::config::Limits::default();
        let checked = validate::check(&validate::Input {
            front: &f,
            body: "",
            bib: "",
            figures: &Default::default(),
            limits: &lim,
        });
        let msc: Vec<&str> = checked.diags.iter().filter(|d| d.field == "msc").map(|d| d.message.as_str()).collect();
        assert_eq!(msc.len(), 1, "{msc:?}");
        assert!(msc[0].contains("in quotes"), "{}", msc[0]);
        // The emitter quotes what YAML would read as a number.
        let emitted = yaml::emit_source(&f, "");
        assert!(emitted.contains("msc:\n  - 05C15\n  - '11E12'\n"), "{emitted}");
        assert_eq!(parse_source(&emitted).front.unwrap().msc, f.msc);
        // No `msc` key when there are none.
        let none = FrontMatter { msc: vec![], ..f };
        assert!(!yaml::emit_source(&none, "").contains("msc"));
    }

    #[test]
    fn manuscript_can_be_not_started_but_must_be_planned() {
        for (status, valid) in [("not_started", true), ("not_planned", false)] {
            let source = format!("---\ntitle: Result\nauthors:\n  - name: Alice\ncategories:\n  primary: math.CO\nabstract: Summary.\nevidence:\n  - type: code\n    title: Code\n    url: https://example.org/code\nmanuscript:\n  status: {status}\n---\n\nOur result.");
            let parsed = parse_source(&source);
            let checked = validate::check(&validate::Input {
                front: parsed.front.as_ref().unwrap(),
                body: &parsed.body,
                bib: "",
                figures: &Default::default(),
                limits: &crate::config::Config::default().limits,
            });
            assert_eq!(!has_errors(&checked.diags), valid, "{:?}", checked.diags);
            if !valid {
                assert!(checked.diags.iter().any(|d| d.field == "manuscript.status" && d.level == Level::Error));
            }
        }
    }

    #[test]
    fn reports_yaml_errors_with_file_lines() {
        let p = parse_source("---\ntitle: x\nauthors: [\n---\nbody");
        assert!(p.front.is_none());
        assert!(p.diags[0].message.contains("line"), "{}", p.diags[0].message);
    }
}
