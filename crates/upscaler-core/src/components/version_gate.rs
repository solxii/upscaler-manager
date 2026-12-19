// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces `GameInstallationService.SupportsCustomFsr4Dll` and its minimum-version
//! constants: which OptiScaler releases can load a custom amdxcffx64.dll from the game
//! folder. The gate is a table, not a code branch.

use crate::models::version_order::Version;
use regex::Regex;
use std::sync::OnceLock;

/// First stable release that loads a custom FSR 4 DLL from the game folder.
pub const MIN_VERSION_FOR_CUSTOM_FSR4: Version = Version {
    major: 0,
    minor: 7,
    build: 8,
    revision: -1,
};

/// Pre-releases of a release older than the minimum that already support it: the base
/// version, and the first `preN` that does.
const PRE_RELEASE_GATES: &[(Version, u32)] = &[(
    Version {
        major: 0,
        minor: 7,
        build: 7,
        revision: -1,
    },
    9,
)];

/// True when the given OptiScaler version string is known to support loading a custom
/// amdxcffx64.dll from the game folder. Unparseable versions (e.g. user-imported custom
/// builds) return true - those cannot be judged.
pub fn supports_custom_fsr4_dll(optiscaler_version: Option<&str>) -> bool {
    let Some(text) = optiscaler_version.filter(|v| !v.trim().is_empty()) else {
        return true;
    };
    let clean: String = text
        .trim_start_matches(['v', 'V'])
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let Some(parsed) = Version::parse(clean.trim_end_matches('.')) else {
        return true;
    };
    if parsed >= MIN_VERSION_FOR_CUSTOM_FSR4 {
        return true;
    }
    if let Some((_, first_pre)) = PRE_RELEASE_GATES.iter().find(|(base, _)| *base == parsed) {
        static PRE: OnceLock<Regex> = OnceLock::new();
        let re = PRE.get_or_init(|| Regex::new(r"(?i)pre[\s\-]?(\d+)").expect("static pattern"));
        if let Some(n) = re.captures(text).and_then(|c| c[1].parse::<u32>().ok()) {
            return n >= *first_pre;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::supports_custom_fsr4_dll as gate;

    #[test]
    fn new_enough_stable_is_supported() {
        for v in ["0.7.8", "0.8.0", "1.0.0", "v0.7.8"] {
            assert!(gate(Some(v)), "{v}");
        }
    }

    #[test]
    fn older_stable_is_not_supported() {
        for v in ["0.7.7", "0.7.6", "0.6.0"] {
            assert!(!gate(Some(v)), "{v}");
        }
    }

    #[test]
    fn pre_releases_gate_at_pre9() {
        for (v, expected) in [
            ("0.7.7-pre9", true),
            ("0.7.7-pre12", true),
            ("0.7.7-pre8", false),
            ("0.7.7-pre1", false),
        ] {
            assert_eq!(gate(Some(v)), expected, "{v}");
        }
    }

    #[test]
    fn unknown_or_custom_is_not_blocked() {
        for v in [
            None,
            Some(""),
            Some("custom-my-build"),
            Some("nightly-abc123"),
        ] {
            assert!(gate(v), "{v:?}");
        }
    }
}
