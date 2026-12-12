//! Canonical YAML emitter for the frontmatter. The output mirrors the layout
//! of the documented example (field order, block scalars, blank lines).

use std::sync::LazyLock;

use regex::Regex;

use super::{Evidence, FrontMatter};

static DATE_LIKE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{4}-\d{1,2}-\d{1,2}").unwrap());
static NUMBER_LIKE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([-+]?[0-9_]+(\.[0-9_]*)?([eE][-+]?[0-9]+)?|[-+]?\.[0-9]+([eE][-+]?[0-9]+)?|0x[0-9a-fA-F_]+|0o[0-7_]+|[-+]?\.(inf|Inf|INF)|\.(nan|NaN|NAN))$")
        .unwrap()
});

fn is_plain_safe(s: &str) -> bool {
    let Some(first) = s.chars().next() else { return false };
    if s.trim() != s {
        return false;
    }
    if "-?:,[]{}#&*!|>'\"%@`".contains(first) {
        return false;
    }
    if s.contains(": ") || s.ends_with(':') || s.contains(" #") || s.chars().any(|c| c.is_control()) {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if matches!(lower.as_str(), "true" | "false" | "null" | "~" | "yes" | "no" | "on" | "off" | "y" | "n") {
        return false;
    }
    !(NUMBER_LIKE.is_match(s) || DATE_LIKE.is_match(s))
}

fn quoted(s: &str) -> String {
    if s.chars().any(|c| c.is_control()) {
        // JSON strings are valid YAML double-quoted scalars.
        serde_json::to_string(s).unwrap()
    } else {
        format!("'{}'", s.replace('\'', "''"))
    }
}

fn inline_scalar(s: &str) -> String {
    if is_plain_safe(s) { s.to_string() } else { quoted(s) }
}

struct W {
    out: String,
}

impl W {
    fn ind(&mut self, n: usize) {
        for _ in 0..n {
            self.out.push(' ');
        }
    }

    /// `key: value` at the given indentation (the caller has already written
    /// the indentation or list marker when `pre_indented`).
    fn field(&mut self, indent: usize, pre_indented: bool, key: &str, value: &str) {
        if !pre_indented {
            self.ind(indent);
        }
        self.out.push_str(key);
        self.out.push(':');
        if value.contains('\n') {
            let indicator = if value.starts_with(' ') { "|2" } else { "|" };
            self.out.push(' ');
            self.out.push_str(indicator);
            self.out.push('\n');
            for line in value.trim_end_matches('\n').split('\n') {
                if !line.is_empty() {
                    self.ind(indent + 2);
                    self.out.push_str(line);
                }
                self.out.push('\n');
            }
        } else {
            self.out.push(' ');
            self.out.push_str(&inline_scalar(value));
            self.out.push('\n');
        }
    }

    fn opt(&mut self, indent: usize, key: &str, value: &Option<String>) {
        if let Some(v) = value {
            self.field(indent, false, key, v);
        }
    }

    /// A list item made of `key: value` pairs; `None` values are skipped.
    fn item(&mut self, indent: usize, fields: &[(&str, Option<&str>)]) {
        let mut first = true;
        for (k, v) in fields {
            let Some(v) = v else { continue };
            if first {
                self.ind(indent);
                self.out.push_str("- ");
                self.field(indent + 2, true, k, v);
                first = false;
            } else {
                self.field(indent + 2, false, k, v);
            }
        }
        if first {
            self.ind(indent);
            self.out.push_str("- {}\n");
        }
    }

    fn string_list(&mut self, indent: usize, key: &str, items: &[String]) {
        self.ind(indent);
        if items.is_empty() {
            self.out.push_str(key);
            self.out.push_str(": []\n");
            return;
        }
        self.out.push_str(key);
        self.out.push_str(":\n");
        for it in items {
            self.ind(indent + 2);
            self.out.push_str("- ");
            self.out.push_str(&inline_scalar(it));
            self.out.push('\n');
        }
    }

    fn evidence_list(&mut self, key: &str, items: &[Evidence]) {
        if items.is_empty() {
            self.out.push_str(key);
            self.out.push_str(": []\n");
            return;
        }
        self.out.push_str(key);
        self.out.push_str(":\n");
        for e in items {
            self.item(
                2,
                &[
                    ("type", Some(e.kind.as_str())),
                    ("title", Some(e.title.as_str())),
                    ("url", e.url.as_deref()),
                    ("commit", e.commit.as_deref()),
                    ("swhid", e.swhid.as_deref()),
                    ("description", e.description.as_deref()),
                    ("added", e.added.as_deref()),
                ],
            );
        }
    }

    fn blank(&mut self) {
        self.out.push('\n');
    }
}

pub fn emit_frontmatter(f: &FrontMatter) -> String {
    let mut w = W { out: String::new() };
    w.out.push_str(&format!("format_version: {}\n", f.format_version));
    w.blank();
    w.field(0, false, "title", &f.title);
    w.blank();

    if f.authors.is_empty() {
        w.out.push_str("authors: []\n");
    } else {
        w.out.push_str("authors:\n");
        for a in &f.authors {
            w.item(
                2,
                &[
                    ("name", Some(a.name.as_str())),
                ],
            );
        }
    }
    w.blank();

    w.out.push_str("categories:\n");
    w.field(2, false, "primary", &f.categories.primary);
    w.string_list(2, "secondary", &f.categories.secondary);
    w.blank();

    w.string_list(0, "keywords", &f.keywords);
    w.blank();

    if !f.msc.is_empty() {
        w.string_list(0, "msc", &f.msc);
        w.blank();
    }

    if f.macros.is_empty() {
        w.out.push_str("macros: {}\n");
    } else {
        w.out.push_str("macros:\n");
        for (k, v) in &f.macros {
            w.ind(2);
            w.out.push_str(&quoted(k));
            w.out.push_str(": ");
            w.out.push_str(&quoted(v));
            w.out.push('\n');
        }
    }
    w.blank();

    // The abstract is always a block scalar, as in the documented example.
    if f.abstract_.is_empty() {
        w.out.push_str("abstract: ''\n");
    } else {
        let mut a = f.abstract_.clone();
        if !a.contains('\n') {
            a.push('\n');
        }
        w.field(0, false, "abstract", &a);
    }
    w.blank();

    if let Some(b) = &f.bibliography {
        w.field(0, false, "bibliography", b);
        w.blank();
    }

    w.evidence_list("evidence", &f.evidence);
    w.blank();

    w.out.push_str("ai_disclosure:\n");
    w.field(2, false, "status", &f.ai_disclosure.status);
    w.opt(2, "description", &f.ai_disclosure.description);
    w.blank();

    w.out.push_str("manuscript:\n");
    w.field(2, false, "status", &f.manuscript.status);
    w.blank();

    w.out.push_str("collaboration:\n");
    w.field(2, false, "status", &f.collaboration.status);
    w.opt(2, "description", &f.collaboration.description);
    w.blank();

    if f.related_publications.is_empty() {
        w.out.push_str("related_publications: []\n");
    } else {
        w.out.push_str("related_publications:\n");
        for r in &f.related_publications {
            w.item(
                2,
                &[
                    ("type", Some(r.kind.as_str())),
                    ("citation", Some(r.citation.as_str())),
                    ("url", r.url.as_deref()),
                    ("identifier", r.identifier.as_deref()),
                ],
            );
        }
    }

    if !f.additional_evidence.is_empty() {
        w.blank();
        w.evidence_list("additional_evidence", &f.additional_evidence);
    }
    w.out
}

pub fn emit_source(f: &FrontMatter, body: &str) -> String {
    let mut s = String::from("---\n");
    s.push_str(&emit_frontmatter(f));
    s.push_str("---\n\n");
    s.push_str(body.trim_start_matches('\n'));
    if !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_and_quoted_scalars() {
        assert_eq!(inline_scalar("cs.CC"), "cs.CC");
        assert_eq!(inline_scalar("0000-0002-1825-0097"), "0000-0002-1825-0097");
        assert_eq!(inline_scalar("2026-12-05"), "'2026-12-05'");
        assert_eq!(inline_scalar("yes"), "'yes'");
        assert_eq!(inline_scalar("A: B"), "'A: B'");
        assert_eq!(inline_scalar("it's"), "it's");
        assert_eq!(inline_scalar("'q'"), "'''q'''");
        assert_eq!(inline_scalar("12"), "'12'");
        assert_eq!(inline_scalar("Bounds for $k$-SAT"), "Bounds for $k$-SAT");
    }
}
