// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Models/InstallationManifest.cs: the per-game install manifest.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct ManifestFileRecord {
    pub relative_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_relative_path: Option<String>,
    pub existed_before: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pre_install_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub post_install_sha256: Option<String>,
    /// What earlier steps of an operation that has not finished had written here. The
    /// record is saved before each write, so after a crash the file may still be any of
    /// these.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub replaced_sha256: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct KeyFileSnapshot {
    pub relative_path: String,
    pub existed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// Tracks every file installed for one game, so it can be uninstalled completely.
///
/// The `*_utc` and `install_date` fields are text, as in C#.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct InstallationManifest {
    /// Version of the manifest format.
    pub manifest_version: i32,
    pub operation_id: String,
    pub operation_status: String,
    pub started_at_utc: String,
    pub finished_at_utc: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optiscaler_version: Option<String>,
    /// Injection method used (e.g. dxgi.dll, winmm.dll).
    pub injection_method: String,
    pub install_date: String,
    /// Absolute directory where OptiScaler was physically installed (may be a
    /// subdirectory such as Phoenix\Binaries\Win64 rather than the game root).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_game_directory: Option<String>,
    pub includes_optiscaler: bool,
    pub includes_fakenvapi: bool,
    #[serde(rename = "IncludesNukemFG")]
    pub includes_nukem_fg: bool,
    pub includes_extras: bool,
    pub includes_opti_patcher: bool,
    pub includes_custom_fsr4_dll: bool,
    pub includes_custom_fsr_sdk: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extras_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_fsr4_dll_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_fsr_sdk_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applied_profile_name: Option<String>,
    pub expected_final_markers: Vec<String>,
    /// Relative paths from the game directory.
    pub installed_files: Vec<String>,
    pub backed_up_files: Vec<String>,
    /// Directories created by the install; removed on uninstall when empty.
    pub installed_directories: Vec<String>,
    pub files_created: Vec<ManifestFileRecord>,
    pub files_overwritten: Vec<ManifestFileRecord>,
    pub pre_install_key_files: Vec<KeyFileSnapshot>,
    /// Set when this manifest was created by migrating a legacy in-folder backup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub migration_source: Option<String>,
    /// Where the installed release keeps its libraries, relative to the game folder ("" for
    /// the folder itself). Absent in manifests from before it was recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library_directory: Option<String>,
    /// The files the installed release itself placed, so an update can retire the ones the
    /// next release does not ship.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub release_files: Vec<String>,
    /// Stored "originals" found to be OptiScaler's own, which are never restored.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dropped_originals: Vec<String>,
    /// OptiScaler was already in the folder when this install first wrote to it, so some
    /// files may be its own even where the records call them the game's.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub optiscaler_was_present: bool,
    /// The custom upscaler folder this install made for the FSR 4 build, by name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_upscaler: Option<String>,
}

impl Default for InstallationManifest {
    fn default() -> Self {
        Self {
            manifest_version: 2,
            operation_id: String::new(),
            operation_status: "committed".to_string(),
            started_at_utc: String::new(),
            finished_at_utc: String::new(),
            optiscaler_version: None,
            injection_method: String::new(),
            install_date: String::new(),
            installed_game_directory: None,
            includes_optiscaler: true,
            includes_fakenvapi: false,
            includes_nukem_fg: false,
            includes_extras: false,
            includes_opti_patcher: false,
            includes_custom_fsr4_dll: false,
            includes_custom_fsr_sdk: false,
            extras_version: None,
            custom_fsr4_dll_version: None,
            custom_fsr_sdk_version: None,
            applied_profile_name: None,
            expected_final_markers: Vec::new(),
            installed_files: Vec::new(),
            backed_up_files: Vec::new(),
            installed_directories: Vec::new(),
            files_created: Vec::new(),
            files_overwritten: Vec::new(),
            pre_install_key_files: Vec::new(),
            migration_source: None,
            library_directory: None,
            release_files: Vec::new(),
            dropped_originals: Vec::new(),
            optiscaler_was_present: false,
            custom_upscaler: None,
        }
    }
}
