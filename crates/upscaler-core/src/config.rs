// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Load/save for config.json plus the pure config rules of
//! Services/ComponentManagementService.cs (`LoadConfiguration`, `SaveConfiguration`,
//! `NightliesNeverListed`) and the built-in download sources.
//!
//! The file is the one the C# app writes: PascalCase names, null properties omitted,
//! unknown properties ignored on load, missing ones defaulted, UTF-8 BOM tolerated.

use crate::backup::atomic_write;
use crate::log;
use crate::models::{AppConfiguration, RepositoryConfig, ScanExclusion, json};
use serde_json::Value;
use std::path::{Path, PathBuf};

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

/// Writes the configuration, creating the parent folder if needed. The file is replaced
/// in one step, so losing power leaves the old settings or the new, never half of one.
pub fn save(path: &Path, config: &AppConfiguration) -> Result<(), ConfigError> {
    atomic_write(path, json::to_string(config)?.as_bytes())
        .map_err(|e| ConfigError::Io(std::io::Error::other(e)))
}

/// Held while config.json is read, changed and written, against other processes.
pub struct ConfigLock(#[allow(dead_code)] std::fs::File);

/// Waits for and takes the lock beside the config file.
pub fn lock(path: &Path) -> std::io::Result<ConfigLock> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("json.lock"))?;
    file.lock()?;
    Ok(ConfigLock(file))
}

/// Moves a damaged config file out of the way, keeping every earlier one, and returns
/// where it went.
pub fn set_aside(path: &Path) -> std::io::Result<PathBuf> {
    let mut n = 1;
    loop {
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(if n == 1 {
            ".damaged".to_string()
        } else {
            format!(".damaged-{n}")
        });
        let target = path.with_file_name(name);
        if !target.exists() {
            std::fs::rename(path, &target)?;
            return Ok(target);
        }
        n += 1;
    }
}

/// What the user is told after a damaged file was set aside.
pub fn damaged_notice(kept: &Path) -> String {
    format!(
        "Your settings file was damaged, so default settings are in use. The old file is \
         kept as {}. Check your custom folders and recipes in Settings.",
        kept.display()
    )
}

/// The file as it is now: `None` when there is none, or when it was damaged and has been
/// set aside (the second value then says where). An error means it must not be written.
pub fn read_current(
    path: &Path,
) -> Result<(Option<AppConfiguration>, Option<PathBuf>), ConfigError> {
    match load(path) {
        Ok(config) => Ok((Some(config), None)),
        Err(ConfigError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok((None, None)),
        Err(ConfigError::Json(e)) => {
            log!("[Config] The settings file is damaged: {e}");
            let kept = set_aside(path)?;
            log!("[Config] It was kept as {}", kept.display());
            Ok((None, Some(kept)))
        }
        Err(e) => Err(e),
    }
}

/// `theirs` with the changes made from `base` to `mine` on top, setting by setting, so a
/// save never reverts what another process changed meanwhile.
pub fn merge(
    base: &AppConfiguration,
    mine: &AppConfiguration,
    theirs: &AppConfiguration,
) -> Result<AppConfiguration, ConfigError> {
    let merged = merge_values(
        Some(&serde_json::to_value(base)?),
        Some(&serde_json::to_value(mine)?),
        Some(&serde_json::to_value(theirs)?),
    );
    Ok(serde_json::from_value(merged.unwrap_or(Value::Null))?)
}

/// `None` is an absent property (a default that is not written).
fn merge_values(
    base: Option<&Value>,
    mine: Option<&Value>,
    theirs: Option<&Value>,
) -> Option<Value> {
    if mine == base {
        return theirs.cloned();
    }
    // Objects merge property by property; an absent one counts as empty.
    let objects = [base, mine, theirs];
    if objects.iter().all(|v| v.is_none_or(Value::is_object)) && mine.is_some() && theirs.is_some()
    {
        let mut out = serde_json::Map::new();
        for key in objects
            .iter()
            .flat_map(|v| v.and_then(Value::as_object))
            .flat_map(|m| m.keys())
        {
            if out.contains_key(key) {
                continue;
            }
            let get = |v: Option<&'_ Value>| v.and_then(|v| v.get(key)).cloned();
            let (b, m, t) = (get(base), get(mine), get(theirs));
            if let Some(v) = merge_values(b.as_ref(), m.as_ref(), t.as_ref()) {
                out.insert(key.clone(), v);
            }
        }
        return Some(Value::Object(out));
    }
    mine.cloned()
}

/// True when the nightly repository is set but no nightly has ever been listed.
pub fn nightlies_never_listed(config: &AppConfiguration, nightlies_listed: usize) -> bool {
    nightlies_listed == 0 && !config.opti_scaler_nightly.is_blank()
}

/// The download sources built into the app. A release ships no config.json, so these are
/// what a new install has. (The app's own repository is `AppRepository::current`.)
pub const DEFAULT_OPTISCALER: (&str, &str) = ("optiscaler", "OptiScaler");
pub const DEFAULT_OPTISCALER_BETAS: (&str, &str) = ("Agustinm28", "OptiScaler-Betas");
pub const DEFAULT_OPTISCALER_NIGHTLY: (&str, &str) = ("optiscaler", "OptiScaler-nightly");
pub const DEFAULT_OPTISCALER_EXTRAS: (&str, &str) = ("Agustinm28", "OptiScaler-Extras");
pub const DEFAULT_FAKENVAPI: (&str, &str) = ("optiscaler", "fakenvapi");
pub const DEFAULT_NUKEM_FG: (&str, &str) = ("Nukem9", "dlssg-to-fsr3");
pub const DEFAULT_OPTIPATCHER: (&str, &str) = ("optiscaler", "OptiPatcher");

/// Launcher entries that are not games, as (name, part of the install path).
const DEFAULT_EXCLUSIONS: &[(&str, &str)] = &[
    ("Wallpaper Engine", "wallpaper_engine"),
    ("Steamworks Common Redistributables", "Steamworks Shared"),
    ("GameSave", "GameSave"),
    ("SteamVR", "SteamVR"),
    ("Steam Linux Runtime", "SteamLinuxRuntime"),
    ("Proton", "Proton "),
    ("", "SteamLinuxRuntime"),
    ("", "common/Proton "),
    ("", "Proton Hotfix"),
    ("", "Proton EasyAntiCheat Runtime"),
    ("", "Proton BattlEye Runtime"),
];

/// Gives every blank download source its built-in value; one that is set is kept. A config
/// with no source at all has never had the built-in settings, so its empty scan exclusion
/// list gets the built-in one too. Returns whether anything changed.
pub fn fill_default_sources(config: &mut AppConfiguration) -> bool {
    let mut changed = false;
    let mut all_blank = true;
    for (repo, (owner, name)) in [
        (&mut config.opti_scaler, DEFAULT_OPTISCALER),
        (&mut config.opti_scaler_betas, DEFAULT_OPTISCALER_BETAS),
        (&mut config.opti_scaler_nightly, DEFAULT_OPTISCALER_NIGHTLY),
        (&mut config.opti_scaler_extras, DEFAULT_OPTISCALER_EXTRAS),
        (&mut config.fakenvapi, DEFAULT_FAKENVAPI),
        (&mut config.nukem_fg, DEFAULT_NUKEM_FG),
        (&mut config.opti_patcher, DEFAULT_OPTIPATCHER),
    ] {
        if repo.is_blank() {
            *repo = RepositoryConfig::new(owner, name);
            changed = true;
        } else {
            all_blank = false;
        }
    }
    if all_blank && config.scan_exclusions.is_empty() {
        config.scan_exclusions = DEFAULT_EXCLUSIONS
            .iter()
            .map(|(name, segment)| ScanExclusion {
                name: name.to_string(),
                path_segment: segment.to_string(),
                path_regex: None,
            })
            .collect();
        changed = true;
    }
    changed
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
}
