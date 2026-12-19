// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Models/VersionLabel.cs: how versions read in the UI.

/// Drops trailing ".0" groups: "3.7.0.0" reads as "3.7". Whole groups only, never
/// trailing zero characters (that would turn 3.7.10.0 into 3.7.1). Keeps at least two.
pub fn short(version: &str) -> String {
    let mut parts: Vec<&str> = version.split('.').collect();
    while parts.len() > 2 && parts.last() == Some(&"0") {
        parts.pop();
    }
    parts.join(".")
}

#[cfg(test)]
mod tests {
    use super::short;

    #[test]
    fn shortens_versions_without_changing_them() {
        for (raw, expected) in [
            ("3.7.0.0", "3.7"),
            ("4.1.1.0", "4.1.1"),
            ("1.3.0.0", "1.3"),
            ("1.0.0.0", "1.0"),
            ("3.1.5", "3.1.5"),
            ("3.7.10.0", "3.7.10"),
            ("10.0.0.0", "10.0"),
        ] {
            assert_eq!(short(raw), expected);
        }
    }
}
