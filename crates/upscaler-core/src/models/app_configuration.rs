// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Models/AppConfiguration.cs: the config.json model, the release caches and
//! the custom FSR DLL record. Field names are the C# property names (PascalCase).

use super::datetime::IsoDateTime;
use super::scan_exclusion::ScanExclusion;
use super::serde_util::{int_enum, named_f64};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

int_enum! {
    /// How the scanner handles games that have no detectable upscaler DLLs.
    pub enum UpscalerFilterMode {
        /// Scan and show all games normally.
        ShowAll = 0,
        /// Scan all games, but hide those without detectable upscalers.
        HideWithoutUpscaler = 1,
        /// Do not add games without detectable DLSS / FSR / XeSS DLLs to the list.
        SkipWithoutUpscaler = 2,
    }
    default ShowAll
}

/// New settings are left out of the file while they are on (the default), so a config
/// written by the C# app reads and writes back unchanged until the user switches one off.
fn is_true(value: &bool) -> bool {
    *value
}

/// The entries of `LastInstalls` that can be read. One that cannot (a later version's, or a
/// hand edit) is dropped rather than making the whole config unreadable.
fn readable_installs<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, InstallRecipe>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    let serde_json::Value::Object(map) = v else {
        return Ok(BTreeMap::new());
    };
    Ok(map
        .into_iter()
        .filter_map(|(id, v)| Some((id, serde_json::from_value(v).ok()?)))
        .collect())
}

/// Network and proxy configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct NetworkConfig {
    /// When true, the OS proxy / HTTP_PROXY env vars are used.
    pub use_system_proxy: bool,
    /// "HTTPS" (HTTP CONNECT tunneling) or "SOCKS5".
    pub proxy_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_port: Option<i32>,
    pub proxy_requires_auth: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_username: Option<String>,
    /// Stored in plaintext, as the C# app does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_password: Option<String>,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            use_system_proxy: true,
            proxy_type: "HTTPS".to_string(),
            proxy_host: None,
            proxy_port: None,
            proxy_requires_auth: false,
            proxy_username: None,
            proxy_password: None,
        }
    }
}

/// A GitHub repository a component is downloaded from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct RepositoryConfig {
    pub repo_owner: String,
    pub repo_name: String,
}

impl RepositoryConfig {
    pub fn new(owner: &str, name: &str) -> Self {
        Self {
            repo_owner: owner.to_string(),
            repo_name: name.to_string(),
        }
    }

    /// True when either half is blank.
    pub fn is_blank(&self) -> bool {
        self.repo_owner.is_empty() || self.repo_name.is_empty()
    }
}

/// Which launchers are scanned.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct ScanSourcesConfig {
    pub scan_steam: bool,
    pub scan_epic: bool,
    #[serde(rename = "ScanGOG")]
    pub scan_gog: bool,
    pub scan_xbox: bool,
    #[serde(rename = "ScanEA")]
    pub scan_ea: bool,
    pub scan_ubisoft: bool,
    /// Battle.net was always scanned in the C# app; now it can be turned off.
    pub scan_battle_net: bool,
    /// Heroic Games Launcher (Epic, GOG, Amazon). Linux handhelds.
    pub scan_heroic: bool,
    /// Lutris. Linux handhelds.
    pub scan_lutris: bool,
    pub custom_folders: Vec<String>,
    pub upscaler_filter: UpscalerFilterMode,
    /// Hide games that ship a kernel-level anti-cheat. Off by default.
    pub hide_anti_cheat_games: bool,
}

impl Default for ScanSourcesConfig {
    fn default() -> Self {
        Self {
            scan_steam: true,
            scan_epic: true,
            scan_gog: true,
            scan_xbox: true,
            scan_ea: true,
            scan_ubisoft: true,
            scan_battle_net: true,
            scan_heroic: true,
            scan_lutris: true,
            custom_folders: Vec::new(),
            upscaler_filter: UpscalerFilterMode::ShowAll,
            hide_anti_cheat_games: false,
        }
    }
}

/// Which app releases the update check offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub enum UpdateChannel {
    /// Releases only.
    #[default]
    Stable,
    /// Releases and testing builds (pre-releases), whichever is newest. Not recommended.
    Testing,
}

impl UpdateChannel {
    pub fn is_stable(&self) -> bool {
        *self == Self::Stable
    }

    /// The config text, which the UI also uses.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Testing => "Testing",
        }
    }

    /// Anything that is not "Testing" (case aside) is Stable, so a value written by a
    /// later version never makes the config unreadable.
    pub fn parse(text: &str) -> Self {
        if text.trim().eq_ignore_ascii_case("testing") {
            Self::Testing
        } else {
            Self::Stable
        }
    }
}

impl<'de> Deserialize<'de> for UpdateChannel {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        // Any JSON value, so a wrong type reads as Stable too.
        let v = serde_json::Value::deserialize(d)?;
        Ok(v.as_str().map(Self::parse).unwrap_or_default())
    }
}

/// What a config.json that lacks `SourceOptiScalerExtras` means.
fn extras_of_an_older_file() -> bool {
    true
}

/// Root configuration (config.json in the app-data folder).
///
/// Unknown properties are ignored on load; null properties are omitted on save, as
/// the C# serializer options do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct AppConfiguration {
    pub app: RepositoryConfig,
    pub opti_scaler: RepositoryConfig,
    pub opti_scaler_betas: RepositoryConfig,
    /// OptiScaler's daily builds (optiscaler/OptiScaler-nightly), tagged nightly-YYYYMMDD.
    pub opti_scaler_nightly: RepositoryConfig,
    pub opti_scaler_extras: RepositoryConfig,
    pub fakenvapi: RepositoryConfig,
    #[serde(rename = "NukemFG")]
    pub nukem_fg: RepositoryConfig,
    pub opti_patcher: RepositoryConfig,
    pub language: String,
    pub debug: bool,
    pub default_profile_name: String,
    pub auto_scan: bool,
    pub animations_enabled: bool,
    pub prefer_grid_view: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_gpu_id: Option<String>,
    pub has_shown_initial_scan_prompt: bool,
    pub has_completed_initial_scan: bool,
    pub scan_drive_roots: Vec<String>,
    /// Overlay key as a Windows virtual-key hex string ("0x2D" is Insert).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub menu_shortcut_key: Option<String>,
    /// Drive the UI with a controller (Linux/evdev).
    pub gamepad_navigation: bool,
    /// Offer the DLSS Swapper archive as a download source.
    pub swap_repository_downloads: bool,
    /// Check this app's own repository for a newer release at startup. New in the Rust
    /// app; files written by the C# app lack it and read as on, as before. Only written
    /// when off.
    #[serde(skip_serializing_if = "is_true")]
    pub check_app_updates: bool,
    /// Which app releases the update check offers. Stable unless the user chose Testing.
    /// New in the Rust app; only written when it is not Stable.
    #[serde(skip_serializing_if = "UpdateChannel::is_stable")]
    pub update_channel: UpdateChannel,
    /// The app update version the person chose to stop being told about. A newer version
    /// shows again. New in the Rust app; only written when set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dismissed_app_update: Option<String>,
    /// List component releases (OptiScaler, fakenvapi, ...) from GitHub on its own.
    /// When off, the lists come from the local caches until the user asks. New in the
    /// Rust app, on by default.
    #[serde(skip_serializing_if = "is_true")]
    pub check_component_releases: bool,
    /// Fetch game cover art from the Steam CDN. Local Steam art is still used. New in
    /// the Rust app, on by default.
    #[serde(skip_serializing_if = "is_true")]
    pub download_cover_art: bool,
    /// Offer the FSR 4 INT8 builds from the OptiScaler-Extras repository. A third-party
    /// source, so a new install has it off. A file without the key was written while it
    /// was on by default, and keeps it on.
    #[serde(default = "extras_of_an_older_file")]
    pub source_opti_scaler_extras: bool,
    /// Offer the faster FSR 4.1.1 builds. Off by default.
    pub source_fsr4_shader_overrides: bool,
    pub window_width: f64,
    pub window_height: f64,
    pub window_maximized: bool,
    /// NaN when the position was never saved.
    #[serde(with = "named_f64")]
    pub window_left: f64,
    #[serde(with = "named_f64")]
    pub window_top: f64,
    /// Null or "none" means do not inject one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_extras_version: Option<String>,
    /// Null or "auto" means let the app choose.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_opti_scaler_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_opti_patcher_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_fakenvapi_version: Option<String>,
    #[serde(
        rename = "DefaultNukemFGVersion",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_nukem_fg_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_custom_fsr4_dll_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_custom_fsr_sdk_version: Option<String>,
    pub scan_sources: ScanSourcesConfig,
    #[serde(rename = "SteamGridDBApiKey")]
    pub steam_grid_db_api_key: String,
    pub scan_exclusions: Vec<ScanExclusion>,
    /// Labels of custom OptiScaler versions; each is a folder under Cache/OptiScaler/.
    pub custom_opti_scaler_versions: Vec<String>,
    pub network: NetworkConfig,
    /// The look the Rust app shows: "system" (or empty), "light" or "dark". New in the Rust
    /// app; the C# app ignores it. Only written when changed from the default.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub theme: String,
    /// Text size in the Rust app: "small", "default" (or empty) or "large".
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text_size: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_migrated_app_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen_app_version: Option<String>,
    /// Named install recipes; `default_recipe` is the one Install and quick install use.
    /// Empty until the app first writes one from the older default fields.
    // Left out until set, so a config the C# app wrote reads back unchanged.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recipes: Vec<InstallRecipe>,
    #[serde(skip_serializing_if = "is_zero")]
    pub default_recipe: usize,
    /// The recipe chosen for a game (by its id) when it is not the default one. A name, so
    /// moving or removing recipes never points a game at the wrong one; a name that no longer
    /// exists reads as the default. Only written when a game has a choice.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub game_recipes: BTreeMap<String, String>,
    /// What was last installed successfully in a game (by its id), written like a recipe
    /// with no name. An update or a reinstall keeps those choices. `OptiScalerVersion` is
    /// left out when the game follows the newest release. Removed with OptiScaler.
    #[serde(
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "readable_installs"
    )]
    pub last_installs: BTreeMap<String, InstallRecipe>,
    /// The welcome screen has been closed once.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub welcome_shown: bool,
    /// UTC time of the last successful GitHub API check (survives restarts).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_api_check_time: Option<IsoDateTime>,
}

impl AppConfiguration {
    /// Name of the built-in default profile (`OptiScalerProfile.BuiltInDefaultName`).
    pub const DEFAULT_PROFILE_NAME: &'static str = "OptiScaler Standard";
}

impl Default for AppConfiguration {
    fn default() -> Self {
        Self {
            app: RepositoryConfig::default(),
            opti_scaler: RepositoryConfig::default(),
            opti_scaler_betas: RepositoryConfig::default(),
            opti_scaler_nightly: RepositoryConfig::default(),
            opti_scaler_extras: RepositoryConfig::default(),
            fakenvapi: RepositoryConfig::default(),
            nukem_fg: RepositoryConfig::default(),
            opti_patcher: RepositoryConfig::default(),
            language: "en".to_string(),
            debug: false,
            default_profile_name: Self::DEFAULT_PROFILE_NAME.to_string(),
            auto_scan: true,
            animations_enabled: true,
            prefer_grid_view: true,
            default_gpu_id: None,
            has_shown_initial_scan_prompt: false,
            has_completed_initial_scan: false,
            scan_drive_roots: Vec::new(),
            menu_shortcut_key: None,
            gamepad_navigation: true,
            swap_repository_downloads: true,
            check_app_updates: true,
            update_channel: UpdateChannel::Stable,
            dismissed_app_update: None,
            check_component_releases: true,
            download_cover_art: true,
            source_opti_scaler_extras: false,
            source_fsr4_shader_overrides: false,
            window_width: 1200.0,
            window_height: 720.0,
            window_maximized: false,
            window_left: f64::NAN,
            window_top: f64::NAN,
            default_extras_version: None,
            default_opti_scaler_version: None,
            default_opti_patcher_version: None,
            default_fakenvapi_version: None,
            default_nukem_fg_version: None,
            default_custom_fsr4_dll_version: None,
            default_custom_fsr_sdk_version: None,
            scan_sources: ScanSourcesConfig::default(),
            steam_grid_db_api_key: String::new(),
            scan_exclusions: Vec::new(),
            custom_opti_scaler_versions: Vec::new(),
            network: NetworkConfig::default(),
            theme: String::new(),
            text_size: String::new(),
            last_migrated_app_version: None,
            last_seen_app_version: None,
            recipes: Vec::new(),
            game_recipes: BTreeMap::new(),
            last_installs: BTreeMap::new(),
            default_recipe: 0,
            welcome_shown: false,
            last_api_check_time: None,
        }
    }
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// What an install writes when nothing is changed for the game.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct InstallRecipe {
    pub name: String,
    /// "beta" or "nightly" for the newest of that channel, a version to keep to, or null
    /// for the newest stable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opti_scaler_version: Option<String>,
    /// The FSR 4 files, as the app names them ("optiscaler", "driver:25.9.1"...). Null
    /// lets the app choose for the machine.
    #[serde(rename = "FSR4Source", skip_serializing_if = "Option::is_none")]
    pub fsr4_source: Option<String>,
    /// With `fsr4_source` "omni" (several builds, switchable in-game): the builds it loads,
    /// by id ("optiscaler", "faster:lossy", "extras:FSR_4.1.1b"...). Null with "omni" is
    /// every build on offer, which is what "omni" meant before the builds could be chosen.
    #[serde(rename = "FSR4Builds", skip_serializing_if = "Option::is_none")]
    pub fsr4_builds: Option<Vec<String>>,
    /// An OptiScaler.ini profile by name; null keeps OptiScaler's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// An upscaler choice id; null lets OptiScaler pick.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upscaler: Option<String>,
    /// The advanced switches that are not at their default, by name ("Fakenvapi": 1).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub advanced: BTreeMap<String, usize>,
    /// Only in the record of an install: the FSR 4 files that were placed, named as
    /// `fsr4_source` names them. `fsr4_source` can be null there ("choose for the
    /// machine"), which may mean something else by now. Never a path.
    #[serde(rename = "FSR4SourcePlaced", skip_serializing_if = "Option::is_none")]
    pub fsr4_source_placed: Option<String>,
}

impl AppConfiguration {
    /// The recipes, or the one the older default fields describe when none were saved.
    pub fn recipes_or_standard(&self) -> Vec<InstallRecipe> {
        if !self.recipes.is_empty() {
            return self.recipes.clone();
        }
        vec![InstallRecipe {
            name: "Standard".into(),
            opti_scaler_version: self
                .default_opti_scaler_version
                .clone()
                .filter(|v| !v.is_empty() && v != "auto"),
            fsr4_source: None,
            fsr4_builds: None,
            fsr4_source_placed: None,
            profile: Some(self.default_profile_name.clone())
                .filter(|p| p != Self::DEFAULT_PROFILE_NAME),
            upscaler: None,
            advanced: Default::default(),
        }]
    }

    /// Which recipe Install uses for game `game_id`: the one chosen for it (found by name),
    /// else the default. An index into `recipes_or_standard()`.
    pub fn recipe_for_game(&self, game_id: &str) -> usize {
        let list = self.recipes_or_standard();
        let default = self.default_recipe.min(list.len().saturating_sub(1));
        self.game_recipes
            .get(game_id)
            .and_then(|n| list.iter().position(|r| &r.name == n))
            .unwrap_or(default)
    }
}

#[cfg(test)]
mod game_recipe_tests {
    use super::*;

    fn two_recipes() -> AppConfiguration {
        let mut c = AppConfiguration::default();
        let r = |n: &str| InstallRecipe {
            name: n.into(),
            ..InstallRecipe::default()
        };
        c.recipes = vec![r("Standard"), r("Lean")];
        c
    }

    #[test]
    fn old_configs_load_with_the_default_recipe() {
        let c: AppConfiguration =
            serde_json::from_str(r#"{"Recipes":[{"Name":"A"},{"Name":"B"}],"DefaultRecipe":1}"#)
                .unwrap();
        assert!(c.game_recipes.is_empty());
        assert_eq!(c.recipe_for_game("steam:1"), 1);
        // Nothing is written for a game without a choice.
        assert!(!serde_json::to_string(&c).unwrap().contains("GameRecipes"));
    }

    #[test]
    fn a_games_choice_round_trips_and_missing_names_fall_back() {
        let mut c = two_recipes();
        c.game_recipes.insert("steam:1".into(), "Lean".into());
        c.game_recipes.insert("steam:2".into(), "Gone".into());
        let back: AppConfiguration =
            serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.recipe_for_game("steam:1"), 1);
        assert_eq!(back.recipe_for_game("steam:2"), 0);
        assert_eq!(back.recipe_for_game("steam:3"), 0);
    }
}

/// Version information for all components.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct ComponentVersions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opti_scaler_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fakenvapi_version: Option<String>,
    #[serde(rename = "NukemFGVersion", skip_serializing_if = "Option::is_none")]
    pub nukem_fg_version: Option<String>,
}

/// One release of a component that ships a single versioned artifact.
pub trait ReleaseEntry {
    fn version(&self) -> &str;
    fn is_latest(&self) -> bool;
    fn download_url(&self) -> Option<&str>;
}

/// What the shared load/save helpers need of a release cache file.
pub trait ReleasesCacheFile {
    fn release_count(&self) -> usize;
}

/// One OptiScaler release in the local releases cache (metadata only).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct OptiScalerReleaseEntry {
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
    pub is_beta: bool,
    pub is_latest_stable: bool,
    pub is_latest_beta: bool,
    /// A daily build from the nightly repository.
    pub is_nightly: bool,
    pub is_latest_nightly: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct OptiScalerReleasesCache {
    pub last_updated: IsoDateTime,
    pub releases: Vec<OptiScalerReleaseEntry>,
}

impl ReleasesCacheFile for OptiScalerReleasesCache {
    fn release_count(&self) -> usize {
        self.releases.len()
    }
}

/// One OptiScaler Extras (FSR4 INT8 mod) release.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct ExtrasReleaseEntry {
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
    pub is_latest: bool,
    /// Marked pre-release upstream.
    pub is_pre_release: bool,
    /// The release's own one-line description, shortened.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct ExtrasReleasesCache {
    pub last_updated: IsoDateTime,
    pub releases: Vec<ExtrasReleaseEntry>,
}

impl ReleasesCacheFile for ExtrasReleasesCache {
    fn release_count(&self) -> usize {
        self.releases.len()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct OptiPatcherReleaseEntry {
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
    pub is_latest: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct OptiPatcherReleasesCache {
    pub last_updated: IsoDateTime,
    pub releases: Vec<OptiPatcherReleaseEntry>,
}

impl ReleasesCacheFile for OptiPatcherReleasesCache {
    fn release_count(&self) -> usize {
        self.releases.len()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct FakenvapiReleaseEntry {
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
    pub is_latest: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct FakenvapiReleasesCache {
    pub last_updated: IsoDateTime,
    pub releases: Vec<FakenvapiReleaseEntry>,
}

impl ReleasesCacheFile for FakenvapiReleasesCache {
    fn release_count(&self) -> usize {
        self.releases.len()
    }
}

macro_rules! impl_release_entry {
    ($($t:ty),+) => {$(
        impl ReleaseEntry for $t {
            fn version(&self) -> &str { &self.version }
            fn is_latest(&self) -> bool { self.is_latest }
            fn download_url(&self) -> Option<&str> { self.download_url.as_deref() }
        }
    )+};
}
impl_release_entry!(
    ExtrasReleaseEntry,
    OptiPatcherReleaseEntry,
    FakenvapiReleaseEntry
);

/// Metadata for one DLL inside a user-imported custom FSR package.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct CustomDllFileEntry {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    pub has_authenticode_signature: bool,
}

/// A user-imported FSR DLL or DLL set, recorded as dll_info.json beside it in the cache.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct CustomFsr4DllInfo {
    /// Cache folder name / display label.
    pub version_label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_version: Option<String>,
    /// SHA-256 of the imported DLL (uppercase hex).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    pub has_authenticode_signature: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_file_name: Option<String>,
    /// UTC timestamp of the import, kept as text like the C# property.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imported_at_utc: Option<String>,
    /// All DLLs in this package. Empty for legacy single-file imports.
    pub files: Vec<CustomDllFileEntry>,
}

#[cfg(test)]
mod recipe_tests {
    use super::*;

    #[test]
    fn a_recipe_from_before_builds_could_be_chosen_still_loads() {
        // "omni" then meant every build: the list is simply absent.
        let old = r#"{"Name":"Handheld","FSR4Source":"omni","Profile":"Handheld"}"#;
        let r: InstallRecipe = serde_json::from_str(old).unwrap();
        assert_eq!(r.fsr4_source.as_deref(), Some("omni"));
        assert_eq!(r.fsr4_builds, None);
        // And it is written back the way it was, with no list invented.
        assert!(!serde_json::to_string(&r).unwrap().contains("FSR4Builds"));
        let c: AppConfiguration =
            serde_json::from_str(r#"{"Recipes":[{"Name":"Old","FSR4Source":"optiscaler"}]}"#)
                .unwrap();
        assert_eq!(c.recipes[0].fsr4_builds, None);
    }

    #[test]
    fn the_chosen_builds_round_trip() {
        let r = InstallRecipe {
            name: "Several".into(),
            fsr4_source: Some("omni".into()),
            fsr4_builds: Some(vec!["optiscaler".into(), "extras:FSR_4.1.1b".into()]),
            ..Default::default()
        };
        let text = serde_json::to_string(&r).unwrap();
        assert!(text.contains(r#""FSR4Builds":["optiscaler","extras:FSR_4.1.1b"]"#));
        assert_eq!(serde_json::from_str::<InstallRecipe>(&text).unwrap(), r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unreadable_last_install_is_dropped_not_the_config() {
        let c: AppConfiguration = serde_json::from_str(
            r#"{"Language":"it","LastInstalls":{"a":{"Upscaler":"xess","Later":1},"b":{"Advanced":"x"},"c":7}}"#,
        )
        .unwrap();
        assert_eq!(c.language, "it");
        assert_eq!(c.last_installs.keys().collect::<Vec<_>>(), ["a"]);
        let c: AppConfiguration = serde_json::from_str(r#"{"LastInstalls":[1]}"#).unwrap();
        assert!(c.last_installs.is_empty());
    }
}
