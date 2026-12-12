//! Public identifiers: `pp:YYYYMMDD:NNNN`, with `vN` appended for a version.
//!
//! The date is the UTC day of the first announcement; the counter restarts
//! every day and is zero-padded to four digits (it widens if a day ever needs
//! more). The shape is deliberately unlike arXiv's `YYMM.NNNNN`.

use std::sync::LazyLock;

use regex::Regex;

pub const PREFIX: &str = "pp";

/// Canonical identifier for the `n`-th announcement (from 1) of `day` (YYYYMMDD).
pub fn format(day: &str, n: i64) -> String {
    format!("{PREFIX}:{day}:{n:04}")
}

/// Lenient parsing of what people type or paste: the prefix is optional and
/// case-insensitive, and `-` may replace `:` (as in file names).
static ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:pp[:-])?(\d{8})[:-](\d{4,})(?:v(\d+))?$").unwrap());

/// Returns the canonical identifier and the version, if one was given.
pub fn parse(s: &str) -> Option<(String, Option<i64>)> {
    let c = ID.captures(s.trim())?;
    let date = &c[1];
    chrono::NaiveDate::parse_from_str(date, "%Y%m%d").ok()?;
    let n: i64 = c[2].parse().ok()?;
    if n == 0 {
        return None;
    }
    Some((format(date, n), c.get(3).and_then(|v| v.as_str().parse().ok())))
}

/// File-name form, without colons: `pp-20261205-0001`.
pub fn file_stem(id: &str) -> String {
    id.replace(':', "-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format() {
        assert_eq!(format("20261205", 7), "pp:20261205:0007");
        assert_eq!(format("20261205", 12345), "pp:20261205:12345");
        let canon = Some(("pp:20261205:0007".to_string(), None));
        assert_eq!(parse("pp:20261205:0007"), canon);
        assert_eq!(parse("PP:20261205:0007"), canon, "uppercase, as before");
        assert_eq!(parse(" pp:20261205:0007 "), canon);
        assert_eq!(parse("20261205:0007"), canon);
        assert_eq!(parse("PP-20261205-0007"), canon);
        assert_eq!(parse("pp:20261205:0007v3"), Some(("pp:20261205:0007".to_string(), Some(3))));
        assert_eq!(parse("pp:20261205:12345"), Some(("pp:20261205:12345".to_string(), None)));
        assert_eq!(parse("PP:20261305:0007"), None, "invalid month");
        assert_eq!(parse("PP:20261205:007"), None, "too few digits");
        assert_eq!(parse("PP:20261205:0000"), None);
        assert_eq!(parse("2612.00001"), None, "arXiv-style");
        assert_eq!(file_stem("pp:20261205:0007"), "pp-20261205-0007");
    }
}
