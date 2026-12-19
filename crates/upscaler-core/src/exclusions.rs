// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/ExclusionService.cs: the scan exclusion list and the
//! `is_excluded(game)` check used by the scanner.
//!
//! A game is excluded when ANY rule matches: its `Name` equals the rule name
//! (case-insensitive), its install path contains `PathSegment` (case-insensitive), or
//! the path matches `PathRegex` (case-insensitive). Blank fields are not used.

use crate::models::{Game, ScanExclusion};
use regex::{Regex, RegexBuilder};
use serde_json::Value;
use std::path::Path;

struct Rule {
    exclusion: ScanExclusion,
    regex: Option<Regex>,
}

pub struct ExclusionService {
    rules: Vec<Rule>,
}

fn upper(s: &str) -> String {
    s.chars().flat_map(char::to_uppercase).collect()
}

impl Rule {
    fn new(exclusion: ScanExclusion) -> Self {
        let regex = exclusion
            .path_regex
            .as_deref()
            .filter(|p| !p.trim().is_empty())
            // An invalid pattern never matches (C# would throw out of the scan).
            .and_then(|p| RegexBuilder::new(p).case_insensitive(true).build().ok());
        Self { exclusion, regex }
    }
}

impl ExclusionService {
    /// Loads the rules from the `ScanExclusions` array of a config file. A missing or
    /// malformed file, or a missing/non-array property, gives the built-in defaults.
    ///
    /// Like the C# loader, only `Name` and `PathSegment` are read from the file;
    /// `PathRegex` is not (so the default Proton rule is the only regex in use).
    pub fn new(config_path: &Path) -> Self {
        Self::from_exclusions(load(config_path))
    }

    pub fn from_exclusions(exclusions: Vec<ScanExclusion>) -> Self {
        Self {
            rules: exclusions.into_iter().map(Rule::new).collect(),
        }
    }

    /// True if the game should be skipped during scanning.
    pub fn is_excluded(&self, game: &Game) -> bool {
        let name = upper(&game.name);
        let path = upper(&game.install_path);
        self.rules.iter().any(|rule| {
            let e = &rule.exclusion;
            (!e.name.trim().is_empty() && name == upper(&e.name))
                || (!e.path_segment.trim().is_empty() && path.contains(&upper(&e.path_segment)))
                || rule
                    .regex
                    .as_ref()
                    .is_some_and(|r| r.is_match(&game.install_path))
        })
    }

    /// All loaded rules, for the UI to display.
    pub fn exclusions(&self) -> Vec<&ScanExclusion> {
        self.rules.iter().map(|r| &r.exclusion).collect()
    }
}

fn load(config_path: &Path) -> Vec<ScanExclusion> {
    try_load(config_path).unwrap_or_else(default_exclusions)
}

/// `None` for every case the C# loader falls back to the defaults on.
fn try_load(config_path: &Path) -> Option<Vec<ScanExclusion>> {
    let bytes = std::fs::read(config_path).ok()?;
    let bytes = bytes
        .strip_prefix(&[0xEF, 0xBB, 0xBF][..])
        .unwrap_or(&bytes);
    let doc: Value = serde_json::from_slice(bytes).ok()?;
    let items = doc.get("ScanExclusions")?.as_array()?;

    // A string property, or null/absent (read as ""); any other kind makes the whole
    // load fail in C# (GetString throws), which falls back to the defaults.
    let text = |item: &Value, key: &str| -> Option<String> {
        match item.get(key) {
            None | Some(Value::Null) => Some(String::new()),
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => None,
        }
    };
    items
        .iter()
        .map(|item| {
            item.is_object().then_some(())?;
            Some(ScanExclusion {
                name: text(item, "Name")?,
                path_segment: text(item, "PathSegment")?,
                path_regex: None,
            })
        })
        .collect()
}

/// Fallback list used when the config is missing or malformed.
fn default_exclusions() -> Vec<ScanExclusion> {
    let rule = |name: &str, segment: &str, regex: Option<&str>| ScanExclusion {
        name: name.to_string(),
        path_segment: segment.to_string(),
        path_regex: regex.map(str::to_string),
    };
    vec![
        rule("Wallpaper Engine", "wallpaper_engine", None),
        rule(
            "Steamworks Common Redistributables",
            "Steamworks Shared",
            None,
        ),
        rule("Steam Linux Runtime", "SteamLinuxRuntime", None),
        // All Proton variants: "Proton 8.0-5", "Proton Experimental", "Proton Hotfix",
        // "Proton EasyAntiCheat Runtime", "Proton BattlEye Runtime", and names like
        // "Proton-9.0" that use a dash instead of a space.
        rule("Proton", "", Some(r"[/\\]Proton[ \-]")),
        rule("SteamVR", "SteamVR", None),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(name: &str, path: &str) -> Game {
        Game {
            name: name.into(),
            install_path: path.into(),
            ..Game::default()
        }
    }

    fn service_with(json: &str) -> ExclusionService {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, json).unwrap();
        ExclusionService::new(&path)
    }

    #[test]
    fn a_missing_file_gives_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let svc = ExclusionService::new(&dir.path().join("nope.json"));
        assert_eq!(svc.exclusions().len(), 5);
        assert!(svc.is_excluded(&game("Wallpaper Engine", "/x/y")));
    }

    #[test]
    fn matches_by_name_ignoring_case_but_only_exactly() {
        let svc = service_with(r#"{ "ScanExclusions": [ { "Name": "Wallpaper Engine" } ] }"#);
        assert!(svc.is_excluded(&game("wallpaper ENGINE", "/g/a")));
        assert!(!svc.is_excluded(&game("Wallpaper Engine 2", "/g/a")));
    }

    #[test]
    fn matches_by_path_segment_anywhere_in_the_path() {
        let svc =
            service_with(r#"{ "ScanExclusions": [ { "PathSegment": "Steamworks Shared" } ] }"#);
        assert!(svc.is_excluded(&game("Other", "/lib2/steamapps/common/steamworks SHARED")));
        assert!(!svc.is_excluded(&game("Other", "/lib2/steamapps/common/Game")));
    }

    #[test]
    fn blank_fields_match_nothing() {
        let svc = service_with(r#"{ "ScanExclusions": [ { "Name": "  ", "PathSegment": "" } ] }"#);
        assert!(!svc.is_excluded(&game("", "")));
        assert!(!svc.is_excluded(&game("  ", "/a")));
    }

    #[test]
    fn the_default_proton_regex_catches_every_variant_and_nothing_else() {
        let svc = ExclusionService::from_exclusions(default_exclusions());
        for p in [
            "/home/u/.steam/steamapps/common/Proton 8.0-5",
            "/steamapps/common/Proton Experimental",
            "/steamapps/common/Proton-9.0",
            "C:\\Steam\\steamapps\\common\\Proton Hotfix",
        ] {
            assert!(svc.is_excluded(&game("x", p)), "{p}");
        }
        assert!(!svc.is_excluded(&game("x", "/steamapps/common/Protonic Game")));
        assert!(!svc.is_excluded(&game("x", "/steamapps/common/My Proton")));
    }

    #[test]
    fn a_regex_on_a_rule_is_case_insensitive_and_a_bad_one_never_matches() {
        let svc = ExclusionService::from_exclusions(vec![
            ScanExclusion {
                path_regex: Some("^/tools/.*$".into()),
                ..Default::default()
            },
            ScanExclusion {
                path_regex: Some("(unclosed".into()),
                ..Default::default()
            },
        ]);
        assert!(svc.is_excluded(&game("a", "/TOOLS/thing")));
        assert!(!svc.is_excluded(&game("a", "/games/thing")));
    }

    #[test]
    fn malformed_files_and_shapes_fall_back_to_the_defaults() {
        for json in [
            "{ not json",
            r#"{ "Other": 1 }"#,
            r#"{ "ScanExclusions": "nope" }"#,
            r#"{ "ScanExclusions": [ 5 ] }"#,
            r#"{ "ScanExclusions": [ { "Name": 5 } ] }"#,
        ] {
            assert_eq!(service_with(json).exclusions().len(), 5, "{json}");
        }
    }

    #[test]
    fn an_empty_list_is_respected_and_null_fields_read_as_empty() {
        assert!(
            service_with(r#"{ "ScanExclusions": [] }"#)
                .exclusions()
                .is_empty()
        );
        let svc =
            service_with(r#"{ "ScanExclusions": [ { "Name": null, "PathSegment": "abc" } ] }"#);
        assert_eq!(svc.exclusions()[0].name, "");
        assert!(svc.is_excluded(&game("n", "/ABC/")));
    }

    #[test]
    fn loads_from_a_real_app_config_with_a_bom() {
        let svc = service_with(
            "\u{feff}{ \"Language\": \"en\", \"ScanExclusions\": [ { \"Name\": \"SteamVR\", \"PathSegment\": \"SteamVR\" } ] }",
        );
        assert_eq!(svc.exclusions().len(), 1);
        assert!(svc.is_excluded(&game("SteamVR", "/x")));
    }
}
