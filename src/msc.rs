//! The Mathematics Subject Classification 2020 (MSC2020), by Mathematical
//! Reviews and zbMATH Open, CC BY-NC-SA 4.0: `data/msc2020/MSC_2020.csv`
//! (tab-separated, quoted fields), our corrected UTF-8 copy of the published
//! file; see the README there.
//!
//! Codes come in three levels: areas (`05-XX`), sections (`05Cxx`) and the
//! codes announcements use: `05C15`, and general ones such as `05-01`.

use std::collections::HashMap;
use std::sync::LazyLock;

const CSV: &str = include_str!("../data/msc2020/MSC_2020.csv");

pub struct Msc {
    /// (code, name) in the file's order; names may contain `\(...\)` math.
    entries: Vec<(String, String)>,
    /// The names as plain, lowercase, unaccented text, for search.
    keys: Vec<String>,
    index: HashMap<String, usize>,
}


static MSC: LazyLock<Msc> = LazyLock::new(|| {
    let mut entries = Vec::new();
    for line in CSV.lines().skip(1) {
        let mut fields = line.split('\t').map(|f| f.trim().trim_matches('"'));
        if let (Some(code), Some(name)) = (fields.next(), fields.next())
            && !code.is_empty()
        {
            entries.push((code.to_string(), name.to_string()));
        }
    }
    let keys = entries.iter().map(|(_, n)| fold(&plain(n))).collect();
    let index = entries.iter().enumerate().map(|(i, (c, _))| (c.clone(), i)).collect();
    Msc { entries, keys, index }
});

fn plain(name: &str) -> String {
    name.replace("\\(", "").replace("\\)", "")
}

/// Codes an announcement can carry: not the area and section headings.
pub fn assignable(code: &str) -> bool {
    !code.ends_with("xx") && !code.ends_with("XX")
}

/// Canonical spelling: `05c15` → `05C15`, `05cxx` → `05Cxx`, `05-xx` → `05-XX`.
pub fn normalize(code: &str) -> String {
    let c = code.trim();
    let upper = c.to_ascii_uppercase();
    match upper.strip_suffix("XX") {
        Some(stem) if stem.ends_with('-') => upper,
        Some(stem) => format!("{stem}xx"),
        None => upper,
    }
}

/// Codes from a list typed by hand: separated by commas, semicolons or
/// spaces, in canonical spelling.
pub fn split(list: &str) -> Vec<String> {
    list.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|s| !s.is_empty()).map(normalize).collect()
}

/// The name of a code (any level), with its math as written in the list.
pub fn name(code: &str) -> Option<&'static str> {
    let m = &*MSC;
    m.index.get(code).map(|&i| m.entries[i].1.as_str())
}

/// The name with `\(...\)` math turned into the site's `$...$`.
pub fn name_dollar(code: &str) -> Option<String> {
    name(code).map(|n| n.replace("\\(", "$").replace("\\)", "$"))
}

/// The name as plain text, for places that cannot render math.
pub fn name_plain(code: &str) -> Option<String> {
    name(code).map(plain)
}

pub fn is_valid(code: &str) -> bool {
    assignable(code) && MSC.index.contains_key(code)
}

/// A filter value as a code prefix: `05`, `05-XX` → `05`; `05C`, `05Cxx`
/// → `05C`; `05C15` stays. `None` if no code starts with it.
pub fn prefix(filter: &str) -> Option<String> {
    let n = normalize(filter);
    let p = n.trim_end_matches("XX").trim_end_matches("xx").trim_end_matches('-').to_string();
    let valid = p.len() >= 2 && p.chars().take(2).all(|c| c.is_ascii_digit());
    (valid && MSC.entries.iter().any(|(c, _)| c.starts_with(&p))).then_some(p)
}

/// The heading a prefix stands for: `05` → `05-XX`, `05C` → `05Cxx`.
pub fn heading(prefix: &str) -> Option<String> {
    let code = match prefix.len() {
        2 => format!("{prefix}-XX"),
        3 => format!("{prefix}xx"),
        _ => prefix.to_string(),
    };
    MSC.index.contains_key(&code).then_some(code)
}

/// Lowercase without accents, so that "godel" finds "Gödel".
fn fold(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    use unicode_normalization::char::is_combining_mark;
    s.nfd()
        .filter(|c| !is_combining_mark(*c))
        .map(|c| match c {
            'Ł' | 'ł' => 'l',
            c => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

fn word_start(hay: &str, needle: &str) -> bool {
    hay.match_indices(needle).any(|(i, _)| i == 0 || !hay[..i].ends_with(|c: char| c.is_alphanumeric()))
}

/// Codes for a query: by code prefix ("05c1") or by the words of their names
/// ("graph col"), names starting with the query first. Headings (`05-XX`,
/// `05Cxx`) only with `headings`, as for filters.
pub fn search(q: &str, limit: usize, headings: bool) -> Vec<(&'static str, &'static str)> {
    let q = q.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let m = &*MSC;
    let leaves = m.entries.iter().zip(&m.keys).filter(|((c, _), _)| headings || assignable(c));
    if q.len() >= 2 && q.chars().take(2).all(|c| c.is_ascii_digit()) {
        let p = normalize(q);
        let p = p.trim_end_matches("XX").trim_end_matches("xx");
        return leaves.filter(|((c, _), _)| c.starts_with(p)).take(limit).map(|((c, n), _)| (c.as_str(), n.as_str())).collect();
    }
    let words: Vec<String> = fold(q).split_whitespace().map(String::from).collect();
    let mut hits: Vec<(bool, usize, &'static str, &'static str)> = leaves
        .filter(|(_, key)| words.iter().all(|w| word_start(key, w)))
        .map(|((c, n), key)| (!key.starts_with(&words[0]), key.len(), c.as_str(), n.as_str()))
        .collect();
    hits.sort();
    hits.into_iter().take(limit).map(|(_, _, c, n)| (c, n)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_list() {
        assert_eq!(MSC.entries.len(), 6603);
        assert_eq!(name("05C15"), Some("Coloring of graphs and hypergraphs"));
        assert_eq!(name("03F40"), Some("Gödel numberings and issues of incompleteness"));
        assert_eq!(name_dollar("11D88").as_deref(), Some("$p$-adic and power series fields"));
        assert_eq!(name("52C10"), Some("Erdős problems and related topics of discrete geometry"));
        // The published file has `?` for letters outside Latin-1.
        assert!(MSC.entries.iter().all(|(_, n)| !n.contains('?')), "a lost letter is not restored");
        assert!(is_valid("05C15") && is_valid("05-01"));
        assert!(!is_valid("05Cxx") && !is_valid("05-XX") && !is_valid("05C99X"));
    }

    #[test]
    fn normalizes_codes_and_prefixes() {
        assert_eq!(normalize(" 05c15 "), "05C15");
        assert_eq!(normalize("05cxx"), "05Cxx");
        assert_eq!(normalize("05-xx"), "05-XX");
        assert_eq!(split(" 05c15, 68Q12;81p68  05-01,"), ["05C15", "68Q12", "81P68", "05-01"]);
        assert_eq!(prefix("05-XX").as_deref(), Some("05"));
        assert_eq!(prefix("05cxx").as_deref(), Some("05C"));
        assert_eq!(prefix("05C15").as_deref(), Some("05C15"));
        assert_eq!(prefix("zz"), None);
        assert_eq!(heading("05C").as_deref(), Some("05Cxx"));
        assert_eq!(heading("05").as_deref(), Some("05-XX"));
    }

    #[test]
    fn searches_by_code_and_words() {
        let codes = |q, headings| search(q, 3, headings).iter().map(|(c, _)| *c).collect::<Vec<_>>();
        assert_eq!(codes("05c1", false), ["05C10", "05C12", "05C15"]);
        assert_eq!(codes("05c", true), ["05Cxx", "05C05", "05C07"]);
        assert_eq!(codes("05-xx", true), ["05-XX", "05-00", "05-01"]);
        let hits = search("graph col", 10, false);
        assert!(hits.iter().any(|(c, _)| *c == "05C15"), "{hits:?}");
        assert!(search("godel", 5, false).iter().any(|(c, _)| *c == "03F40"));
        assert!(search("erdos", 5, false).iter().any(|(c, _)| *c == "52C10"));
        assert!(search("lukasiewicz", 5, false).iter().any(|(c, _)| *c == "03G20"));
        assert!(search("p-adic", 10, false).iter().any(|(c, _)| *c == "11D88"));
        assert!(search("  ", 5, false).is_empty());
    }
}
