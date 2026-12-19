// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Models/VersionOrder.cs: orders component version strings newest-first.
//!
//! Rules: the numeric part decides first; a final release outranks a pre-release of
//! the same number; among pre-releases the trailing number decides (pre66 > pre14); a
//! letter attached to the number is a later revision (4.0.2d > 4.0.2), only "-" or "+"
//! means pre-release; plain text last, so the order is at least stable.

use std::cmp::Ordering;

/// `System.Version` semantics: components not given compare as -1, i.e. lower than 0
/// (so 0.7 sorts below 0.7.0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: i32,
    pub minor: i32,
    pub build: i32,
    pub revision: i32,
}

impl Version {
    /// `new Version(major, minor)`.
    pub fn new(major: i32, minor: i32) -> Self {
        Self {
            major,
            minor,
            build: -1,
            revision: -1,
        }
    }

    /// `Version.TryParse`: two to four non-negative integer parts.
    pub fn parse(text: &str) -> Option<Self> {
        let parts: Vec<&str> = text.split('.').collect();
        if !(2..=4).contains(&parts.len()) {
            return None;
        }
        let mut n = [-1i32; 4];
        for (i, p) in parts.iter().enumerate() {
            if p.is_empty() || !p.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            n[i] = p.parse().ok()?;
        }
        Some(Self {
            major: n[0],
            minor: n[1],
            build: n[2],
            revision: n[3],
        })
    }
}

fn trimmed(version: Option<&str>) -> &str {
    version.unwrap_or("").trim().trim_start_matches(['v', 'V'])
}

/// The numeric part: "v0.7.0-pre66" is 0.7.0. Unparseable text is 0.0.
pub fn base_version(version: Option<&str>) -> Version {
    let mut text = trimmed(version);
    if let Some(dash) = text.find(['-', '+']) {
        text = &text[..dash];
    }
    // Stop at the first thing that is not part of a number, so "0.7_custom" is 0.7.
    let end = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(text.len());
    let digits = text[..end].trim_end_matches('.');
    if digits.is_empty() {
        return Version::new(0, 0);
    }
    // Version parsing needs at least major.minor, so "3" becomes "3.0".
    let owned;
    let digits = if digits.contains('.') {
        digits
    } else {
        owned = format!("{digits}.0");
        &owned
    };
    Version::parse(digits).unwrap_or_else(|| Version::new(0, 0))
}

/// True for a pre-release ("0.6.7-pre14"), which ranks below "0.6.7".
pub fn is_pre_release(version: Option<&str>) -> bool {
    trimmed(version).contains(['-', '+'])
}

/// The number ending a pre-release tag: "pre66" is 66. Tags ending in something else
/// ("old_nightly") have none. Always 0 for a plain version.
pub fn pre_release_ordinal(version: Option<&str>) -> i32 {
    if !is_pre_release(version) {
        return 0;
    }
    let text = trimmed(version);
    let start = text.rfind(|c: char| !c.is_ascii_digit()).map_or(0, |i| {
        i + text[i..].chars().next().map_or(1, char::len_utf8)
    });
    text[start..].parse().unwrap_or(0)
}

/// The revision letters a community build appends: "4.0.2d" is "d". Lowercased; empty
/// for anything that is not a plain version followed only by letters.
pub fn revision_suffix(version: Option<&str>) -> String {
    let text = trimmed(version);
    if text.is_empty() || text.contains(['-', '+']) {
        return String::new();
    }
    let end = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(text.len());
    if end == 0 || end == text.len() {
        return String::new();
    }
    let suffix = &text[end..];
    if suffix.chars().all(char::is_alphabetic) {
        suffix.to_lowercase()
    } else {
        String::new()
    }
}

/// True when `candidate` is a later build than `current`, by the same rules
/// `compare_descending` sorts by. Equal builds are not newer.
pub fn is_newer(candidate: Option<&str>, current: Option<&str>) -> bool {
    let (a, b) = (base_version(candidate), base_version(current));
    if a != b {
        return a > b;
    }
    let (pa, pb) = (is_pre_release(candidate), is_pre_release(current));
    if pa != pb {
        return !pa;
    }
    let by_ordinal = pre_release_ordinal(candidate).cmp(&pre_release_ordinal(current));
    if by_ordinal != Ordering::Equal {
        return by_ordinal == Ordering::Greater;
    }
    revision_suffix(candidate) > revision_suffix(current)
}

fn cmp_ignore_case(a: &str, b: &str) -> Ordering {
    a.chars()
        .flat_map(char::to_uppercase)
        .cmp(b.chars().flat_map(char::to_uppercase))
}

/// Newest first.
pub fn compare_descending(x: &str, y: &str) -> Ordering {
    let (x, y) = (Some(x), Some(y));
    base_version(y)
        .cmp(&base_version(x))
        // A final release outranks any pre-release carrying the same number.
        .then_with(|| is_pre_release(x).cmp(&is_pre_release(y)))
        .then_with(|| pre_release_ordinal(y).cmp(&pre_release_ordinal(x)))
        // Same number, neither a pre-release: a revision letter is the later build.
        .then_with(|| revision_suffix(y).cmp(&revision_suffix(x)))
        .then_with(|| cmp_ignore_case(y.unwrap_or(""), x.unwrap_or("")))
}

/// Sorts version strings newest-first, dropping case-insensitive duplicates.
pub fn newest<S: AsRef<str>>(versions: impl IntoIterator<Item = S>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut list: Vec<String> = versions
        .into_iter()
        .map(|v| v.as_ref().to_string())
        .filter(|v| seen.insert(v.chars().flat_map(char::to_uppercase).collect::<String>()))
        .collect();
    list.sort_by(|a, b| compare_descending(a, b));
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(v: &[&str]) -> Vec<String> {
        newest(v.iter().copied())
    }

    #[test]
    fn orders_real_optiscaler_tags_newest_first() {
        let shuffled = [
            "0.6.7-pre14",
            "0.9.3",
            "0.7.0-pre9",
            "0.6.7",
            "0.9.0",
            "0.7.0-pre66",
            "0.7.9",
            "0.7.7-pre9",
            "0.7-old_nightly",
            "0.7.0-pre23",
        ];
        assert_eq!(
            n(&shuffled),
            [
                "0.9.3",
                "0.9.0",
                "0.7.9",
                "0.7.7-pre9",
                "0.7.0-pre66",
                "0.7.0-pre23",
                "0.7.0-pre9",
                "0.7-old_nightly",
                "0.6.7",
                "0.6.7-pre14",
            ]
        );
    }

    #[test]
    fn pre_release_numbers_are_numbers_not_text() {
        assert_eq!(
            n(&["0.7.0-pre9", "0.7.0-pre66", "0.7.0-pre14"]),
            ["0.7.0-pre66", "0.7.0-pre14", "0.7.0-pre9"]
        );
    }

    #[test]
    fn double_digit_parts_beat_single_digit_ones() {
        assert_eq!(
            n(&["1.9.0", "1.2.0", "1.10.0"]),
            ["1.10.0", "1.9.0", "1.2.0"]
        );
    }

    #[test]
    fn final_release_outranks_its_pre_releases() {
        assert_eq!(
            n(&["0.6.7-pre7", "0.6.7", "0.6.7-pre14"]),
            ["0.6.7", "0.6.7-pre14", "0.6.7-pre7"]
        );
    }

    #[test]
    fn parses_the_numeric_part() {
        for (tag, expected) in [
            ("v0.9.3", Version::parse("0.9.3")),
            ("0.7.0-pre66", Version::parse("0.7.0")),
            ("0.7-old_nightly", Version::parse("0.7")),
            ("3", Version::parse("3.0")),
            ("0.7_custom", Version::parse("0.7")),
        ] {
            assert_eq!(Some(base_version(Some(tag))), expected, "{tag}");
        }
    }

    #[test]
    fn unparseable_names_do_not_panic_and_sort_last() {
        for name in [Some("latest"), Some(""), None] {
            assert_eq!(base_version(name), Version::new(0, 0));
            let text = name.unwrap_or("");
            assert_eq!(n(&[text, "0.1.0"]), ["0.1.0", text]);
        }
    }

    #[test]
    fn duplicates_are_dropped() {
        assert_eq!(n(&["1.0.0", "1.0.0"]), ["1.0.0"]);
    }

    #[test]
    fn a_lettered_revision_is_newer_than_the_bare_version() {
        assert_eq!(
            n(&["4.0.2", "4.1.1", "4.0.2d", "4.1.1b"]),
            ["4.1.1b", "4.1.1", "4.0.2d", "4.0.2"]
        );
    }

    #[test]
    fn revision_letters_order_alphabetically() {
        assert_eq!(
            n(&["4.0.2b", "4.0.2", "4.0.2d", "4.0.2c"]),
            ["4.0.2d", "4.0.2c", "4.0.2b", "4.0.2"]
        );
    }

    #[test]
    fn a_pre_release_still_ranks_below_its_release() {
        assert_eq!(
            n(&["0.6.7-pre9", "0.6.7", "0.6.7-pre14", "0.6.7d"]),
            ["0.6.7d", "0.6.7", "0.6.7-pre14", "0.6.7-pre9"]
        );
    }

    #[test]
    fn the_revision_suffix_is_only_letters_attached_to_a_version() {
        assert_eq!(revision_suffix(Some("4.0.2d")), "d");
        assert_eq!(revision_suffix(Some("v4.1.1B")), "b");
        assert_eq!(revision_suffix(Some("4.0.2")), "");
        assert_eq!(revision_suffix(Some("0.6.7-pre14")), "");
        assert_eq!(revision_suffix(Some("1.0.1.38338")), "");
        assert_eq!(revision_suffix(Some("4.0.2_final")), "");
        assert_eq!(revision_suffix(Some("nightly")), "");
        assert_eq!(revision_suffix(None), "");
    }

    #[test]
    fn the_ordinal_only_applies_to_pre_releases() {
        assert_eq!(pre_release_ordinal(Some("4.0.2")), 0);
        assert_eq!(pre_release_ordinal(Some("1.0.1.38338")), 0);
        assert_eq!(pre_release_ordinal(Some("0.6.7-pre14")), 14);
        assert_eq!(pre_release_ordinal(Some("0.7-old_nightly")), 0);
    }

    #[test]
    fn real_version_shapes_all_sort_newest_first() {
        assert_eq!(
            n(&["2.5.1.0", "310.9.1.0", "3.7.20.0", "310.2.1.0", "1.0.0.0"])[0],
            "310.9.1.0"
        );
        assert_eq!(
            n(&["1.0.0.36208", "1.0.1.38338", "1.0.2.38022", "1.0.1.41314"])[0],
            "1.0.2.38022"
        );
        assert_eq!(
            n(&["3.1.4", "3.1.10", "4.1.1", "4.0.1"]),
            ["4.1.1", "4.0.1", "3.1.10", "3.1.4"]
        );
    }

    #[test]
    fn a_build_is_only_newer_when_it_really_is_a_later_build() {
        let t = |a, b| is_newer(a, b);
        assert!(t(Some("310.9.1.0"), Some("310.1.0.0")));
        assert!(!t(Some("310.1.0.0"), Some("310.9.1.0")));
        assert!(!t(Some("310.9.1.0"), Some("310.9.1.0")));
        assert!(t(Some("310.2.1.0"), Some("3.7.20.0")));
        assert!(t(Some("3.1.10"), Some("3.1.4")));
        assert!(t(Some("4.1.1b"), Some("4.1.1")));
        assert!(!t(Some("4.1.1"), Some("4.1.1b")));
        assert!(t(Some("0.7.0"), Some("0.7.0-pre66")));
        assert!(t(Some("0.7.0-pre66"), Some("0.7.0-pre14")));
        assert!(t(Some("310.1.0.0"), None));
        assert!(!t(None, Some("310.1.0.0")));
        assert!(!t(None, None));
    }

    #[test]
    fn nightlies_sort_newest_first_by_their_date() {
        let mut v = vec!["nightly-20261018", "nightly-20261024", "nightly-20260930"];
        v.sort_by(|a, b| compare_descending(a, b));
        assert_eq!(
            v,
            ["nightly-20261024", "nightly-20261018", "nightly-20260930"]
        );
    }

    #[test]
    fn missing_version_parts_rank_below_zero_like_system_version() {
        assert!(base_version(Some("0.7.0")) > base_version(Some("0.7")));
        assert_eq!(Version::parse("1"), None);
        assert_eq!(Version::parse("1.2.3.4.5"), None);
        assert_eq!(Version::parse("1..2"), None);
        assert_eq!(Version::parse("99999999999.1"), None);
    }
}
