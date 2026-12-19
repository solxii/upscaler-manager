// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Load/save for config.json plus the pure config rules of
//! Services/ComponentManagementService.cs (`LoadConfiguration`, `SaveConfiguration`,
//! `MissesARepository`, `NightliesNeverListed`, `MergeReposFromTemplate`).
//!
//! The file is the one the C# app writes: PascalCase names, null properties omitted,
//! unknown properties ignored on load, missing ones defaulted, UTF-8 BOM tolerated.

use crate::log;
use crate::models::{AppConfiguration, json};
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot access config file: {0}")]
    Io(#[from] std::io::Error),
    #[error("config file is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
}

/// Reads and parses a config file. A JSON `null` document reads as the defaults, as
/// `Deserialize(...) ?? new()` does.
pub fn load(path: &Path) -> Result<AppConfiguration, ConfigError> {
    let bytes = std::fs::read(path)?;
    let parsed: Option<AppConfiguration> = json::from_slice(&bytes)?;
    Ok(parsed.unwrap_or_default())
}

/// The configuration at `path`, or the defaults when the file is missing or unreadable
/// (the failure is logged, never fatal).
pub fn load_or_default(path: &Path) -> AppConfiguration {
    if !path.is_file() {
        return AppConfiguration::default();
    }
    match load(path) {
        Ok(config) => config,
        Err(e) => {
            log!("[Config] Failed to load configuration, using defaults: {e}");
            AppConfiguration::default()
        }
    }
}

/// Writes the configuration, creating the parent folder if needed.
pub fn save(path: &Path, config: &AppConfiguration) -> Result<(), ConfigError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, json::to_string(config)?)?;
    Ok(())
}

/// True when any download source is blank, as in a config saved by a version that
/// predates it (the nightlies were added in 0.35.0).
pub fn misses_a_repository(config: &AppConfiguration) -> bool {
    [
        &config.opti_scaler,
        &config.opti_scaler_betas,
        &config.opti_scaler_nightly,
        &config.opti_scaler_extras,
        &config.fakenvapi,
        &config.nukem_fg,
        &config.opti_patcher,
    ]
    .iter()
    .any(|r| r.is_blank())
}

/// True when the nightly repository is set but no nightly has ever been listed.
pub fn nightlies_never_listed(config: &AppConfiguration, nightlies_listed: usize) -> bool {
    nightlies_listed == 0 && !config.opti_scaler_nightly.is_blank()
}

/// Copies the repositories (and, when the target has none, the scan exclusions) of the
/// install-dir `template` config into `target`. User preferences already in `target`
/// are left untouched. A repository is taken when the template's owner is non-empty.
pub fn merge_repos_from_template(target: &mut AppConfiguration, template: &AppConfiguration) {
    macro_rules! take {
        ($($field:ident),+) => {$(
            if !template.$field.repo_owner.is_empty() {
                target.$field = template.$field.clone();
            }
        )+};
    }
    take!(
        app,
        opti_scaler,
        opti_scaler_betas,
        opti_scaler_nightly,
        opti_scaler_extras,
        fakenvapi,
        nukem_fg,
        opti_patcher
    );
    if target.scan_exclusions.is_empty() && !template.scan_exclusions.is_empty() {
        target.scan_exclusions = template.scan_exclusions.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{RepositoryConfig, ScanExclusion, UpscalerFilterMode};
    use serde_json::Value;

    fn full() -> AppConfiguration {
        AppConfiguration {
            opti_scaler: RepositoryConfig::new("optiscaler", "OptiScaler"),
            opti_scaler_betas: RepositoryConfig::new("Agustinm28", "OptiScaler-Betas"),
            opti_scaler_nightly: RepositoryConfig::new("optiscaler", "OptiScaler-nightly"),
            opti_scaler_extras: RepositoryConfig::new("Agustinm28", "OptiScaler-Extras"),
            fakenvapi: RepositoryConfig::new("optiscaler", "fakenvapi"),
            nukem_fg: RepositoryConfig::new("Nukem9", "dlssg-to-fsr3"),
            opti_patcher: RepositoryConfig::new("optiscaler", "OptiPatcher"),
            ..AppConfiguration::default()
        }
    }

    #[test]
    fn a_config_from_before_the_nightlies_is_refilled() {
        let mut saved = full();
        saved.opti_scaler_nightly = RepositoryConfig::default();
        assert!(misses_a_repository(&saved));
        assert!(!misses_a_repository(&full()));
    }

    #[test]
    fn nightlies_never_listed_skip_the_saved_cooldown() {
        assert!(nightlies_never_listed(&full(), 0));
        assert!(!nightlies_never_listed(&full(), 3));
        let mut no_repo = full();
        no_repo.opti_scaler_nightly = RepositoryConfig::default();
        assert!(!nightlies_never_listed(&no_repo, 0));
    }

    /// A config.json exactly as System.Text.Json writes it for every property
    /// (indented, PascalCase, enums as numbers, NaN as a string).
    fn csharp_full_json() -> Value {
        serde_json::from_str(
            r#"{
            "App": { "RepoOwner": "solxii", "RepoName": "upscaler-manager" },
            "OptiScaler": { "RepoOwner": "optiscaler", "RepoName": "OptiScaler" },
            "OptiScalerBetas": { "RepoOwner": "Agustinm28", "RepoName": "OptiScaler-Betas" },
            "OptiScalerNightly": { "RepoOwner": "optiscaler", "RepoName": "OptiScaler-nightly" },
            "OptiScalerExtras": { "RepoOwner": "Agustinm28", "RepoName": "OptiScaler-Extras" },
            "Fakenvapi": { "RepoOwner": "optiscaler", "RepoName": "fakenvapi" },
            "NukemFG": { "RepoOwner": "Nukem9", "RepoName": "dlssg-to-fsr3" },
            "OptiPatcher": { "RepoOwner": "optiscaler", "RepoName": "OptiPatcher" },
            "Language": "it",
            "Debug": true,
            "DefaultProfileName": "My profile",
            "AutoScan": false,
            "AnimationsEnabled": false,
            "PreferGridView": false,
            "DefaultGpuId": "gpu-1",
            "HasShownInitialScanPrompt": true,
            "HasCompletedInitialScan": true,
            "ScanDriveRoots": ["D:\\Games"],
            "MenuShortcutKey": "0x2D",
            "GamepadNavigation": false,
            "SwapRepositoryDownloads": false,
            "SourceOptiScalerExtras": false,
            "SourceFsr4ShaderOverrides": true,
            "WindowWidth": 1300.5,
            "WindowHeight": 800.0,
            "WindowMaximized": true,
            "WindowLeft": 10.0,
            "WindowTop": "NaN",
            "DefaultExtrasVersion": "none",
            "DefaultOptiScalerVersion": "auto",
            "DefaultOptiPatcherVersion": "1.0",
            "DefaultFakenvapiVersion": "0.9",
            "DefaultNukemFGVersion": "0.1",
            "DefaultCustomFsr4DllVersion": "4.0.2",
            "DefaultCustomFsrSdkVersion": "2.3.0",
            "ScanSources": {
                "ScanSteam": true, "ScanEpic": false, "ScanGOG": true, "ScanXbox": false,
                "ScanEA": true, "ScanUbisoft": false,
                "ScanBattleNet": true, "ScanHeroic": false, "ScanLutris": true,
                "CustomFolders": ["/mnt/games"],
                "UpscalerFilter": 2,
                "HideAntiCheatGames": true
            },
            "SteamGridDBApiKey": "abc",
            "ScanExclusions": [
                { "Name": "Proton", "PathSegment": "", "PathRegex": "[/\\\\]Proton[ \\-]" },
                { "Name": "SteamVR", "PathSegment": "SteamVR" }
            ],
            "CustomOptiScalerVersions": ["custom-1"],
            "Network": {
                "UseSystemProxy": false, "ProxyType": "SOCKS5", "ProxyHost": "proxy.local",
                "ProxyPort": 1080, "ProxyRequiresAuth": true, "ProxyUsername": "u",
                "ProxyPassword": "p"
            },
            "LastMigratedAppVersion": "0.36.0",
            "LastSeenAppVersion": "0.37.0",
            "LastApiCheckTime": "2026-12-19T10:11:12.1234567Z"
        }"#,
        )
        .unwrap()
    }

    #[test]
    fn a_config_written_by_the_csharp_app_round_trips_with_every_property() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let text = serde_json::to_string_pretty(&csharp_full_json()).unwrap();
        // File.WriteAllText with the default encoding writes no BOM, but a hand-edited
        // file from Notepad may have one.
        std::fs::write(&path, format!("\u{feff}{text}")).unwrap();

        let config = load(&path).unwrap();

        assert_eq!(config.language, "it");
        assert!(config.debug);
        assert_eq!(config.nukem_fg.repo_name, "dlssg-to-fsr3");
        assert_eq!(config.default_nukem_fg_version.as_deref(), Some("0.1"));
        assert_eq!(config.steam_grid_db_api_key, "abc");
        assert_eq!(config.window_left, 10.0);
        assert!(config.window_top.is_nan());
        assert_eq!(
            config.scan_sources.upscaler_filter,
            UpscalerFilterMode::SkipWithoutUpscaler
        );
        assert!(!config.scan_sources.scan_epic && config.scan_sources.scan_gog);
        assert_eq!(config.network.proxy_port, Some(1080));
        assert_eq!(
            config.scan_exclusions[0],
            ScanExclusion {
                name: "Proton".into(),
                path_segment: "".into(),
                path_regex: Some("[/\\\\]Proton[ \\-]".into())
            }
        );
        assert_eq!(
            config.last_api_check_time.as_ref().unwrap().as_str(),
            "2026-12-19T10:11:12.1234567Z"
        );

        // Writing it back produces the same document: no property renamed or lost.
        let out = dir.path().join("out.json");
        save(&out, &config).unwrap();
        let written: Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
        assert_eq!(written, csharp_full_json());
    }

    #[test]
    fn unknown_properties_do_not_fail_loading_and_missing_ones_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{ "Language": "de", "SomethingFromTheFuture": { "x": [1, 2] }, "Network": { "Extra": 1 } }"#,
        )
        .unwrap();

        let config = load(&path).unwrap();

        assert_eq!(config.language, "de");
        assert!(config.auto_scan);
        assert_eq!(config.window_width, 1200.0);
        assert_eq!(config.default_profile_name, "OptiScaler Standard");
        assert!(config.network.use_system_proxy);
        assert_eq!(config.network.proxy_type, "HTTPS");
    }

    #[test]
    fn defaults_serialize_the_way_the_csharp_defaults_do() {
        let value = serde_json::to_value(AppConfiguration::default()).unwrap();
        let obj = value.as_object().unwrap();
        // Null properties are omitted entirely.
        for omitted in [
            "DefaultGpuId",
            "MenuShortcutKey",
            "DefaultExtrasVersion",
            "LastApiCheckTime",
            "LastSeenAppVersion",
            "LastMigratedAppVersion",
            "DefaultNukemFGVersion",
        ] {
            assert!(!obj.contains_key(omitted), "{omitted}");
        }
        // A never-saved window position is NaN, written as a named literal.
        assert_eq!(obj["WindowLeft"], "NaN");
        assert_eq!(obj["WindowTop"], "NaN");
        assert_eq!(obj["ScanSources"]["UpscalerFilter"], 0);
        assert_eq!(obj["Language"], "en");
        assert_eq!(obj["Network"]["ProxyType"], "HTTPS");
        assert!(
            !obj["Network"]
                .as_object()
                .unwrap()
                .contains_key("ProxyHost")
        );
    }

    #[test]
    fn load_or_default_survives_missing_and_broken_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let defaults = serde_json::to_value(AppConfiguration::default()).unwrap();
        let as_json = |c: AppConfiguration| serde_json::to_value(c).unwrap();
        assert_eq!(as_json(load_or_default(&path)), defaults);
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(as_json(load_or_default(&path)), defaults);
        assert!(matches!(load(&path), Err(ConfigError::Json(_))));
        std::fs::write(&path, "null").unwrap();
        assert_eq!(as_json(load(&path).unwrap()), defaults);
    }

    #[test]
    fn save_creates_the_folder_and_reload_is_lossless() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/config.json");
        let mut config = full();
        config.language = "fr".into();
        config.window_left = 5.0;
        save(&path, &config).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(back.language, "fr");
        assert_eq!(back.window_left, 5.0);
        assert!(back.window_top.is_nan());
    }

    #[test]
    fn merging_from_the_template_fills_repos_and_keeps_preferences() {
        let mut target = AppConfiguration {
            language: "es".into(),
            ..AppConfiguration::default()
        };
        let mut template = full();
        template.scan_exclusions = vec![ScanExclusion {
            name: "Proton".into(),
            ..ScanExclusion::default()
        }];
        template.language = "xx".into();

        merge_repos_from_template(&mut target, &template);

        assert_eq!(target.language, "es");
        assert_eq!(target.opti_scaler.repo_name, "OptiScaler");
        assert_eq!(target.scan_exclusions.len(), 1);
        assert!(target.app.is_blank()); // the template had no App repo

        target.scan_exclusions[0].name = "Mine".into();
        merge_repos_from_template(&mut target, &template);
        assert_eq!(target.scan_exclusions[0].name, "Mine");
    }
}
