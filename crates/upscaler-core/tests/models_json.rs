// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Loads JSON written the C# way (System.Text.Json, PascalCase, null omitted, enums as
//! numbers) into the models of Models/*.cs and checks it writes back unchanged.

use serde_json::Value;
use upscaler_core::models::{
    ComponentSource, Fsr4SwapManifest, Game, GamePlatform, InstallationManifest, LibraryEntryMeta,
    OptiScalerReleasesCache, SwapManifest, SwappedFile, TechRole, json,
};

fn round_trip<T: serde::Serialize + serde::de::DeserializeOwned>(text: &str) -> T {
    let value: T = json::from_str(text).unwrap();
    let back: Value = serde_json::to_value(&value).unwrap();
    let original: Value = serde_json::from_str(text).unwrap();
    assert_eq!(back, original);
    value
}

#[test]
fn installation_manifest() {
    let m: InstallationManifest = round_trip(
        r#"{
  "ManifestVersion": 2,
  "OperationId": "abc",
  "OperationStatus": "committed",
  "StartedAtUtc": "2026-01-01T00:00:00.0000000Z",
  "FinishedAtUtc": "2026-01-01T00:00:01.0000000Z",
  "OptiscalerVersion": "0.9.3",
  "InjectionMethod": "dxgi.dll",
  "InstallDate": "2026-01-01 00:00:01",
  "InstalledGameDirectory": "/g/Game/Binaries",
  "IncludesOptiscaler": true,
  "IncludesFakenvapi": true,
  "IncludesNukemFG": true,
  "IncludesExtras": true,
  "IncludesOptiPatcher": true,
  "IncludesCustomFsr4Dll": true,
  "IncludesCustomFsrSdk": true,
  "ExtrasVersion": "4.0.2d",
  "CustomFsr4DllVersion": "2.3.1.0",
  "CustomFsrSdkVersion": "2.3.0",
  "AppliedProfileName": "OptiScaler Standard",
  "ExpectedFinalMarkers": ["OptiScaler.ini"],
  "InstalledFiles": ["dxgi.dll"],
  "BackedUpFiles": ["dxgi.dll"],
  "InstalledDirectories": ["plugins"],
  "FilesCreated": [ { "RelativePath": "dxgi.dll", "ExistedBefore": false, "PostInstallSha256": "AB" } ],
  "FilesOverwritten": [ { "RelativePath": "a.dll", "BackupRelativePath": "b/a.dll", "ExistedBefore": true, "PreInstallSha256": "CD", "PostInstallSha256": "EF" } ],
  "PreInstallKeyFiles": [ { "RelativePath": "a.dll", "Existed": true, "Sha256": "CD" } ],
  "MigrationSource": "legacy"
}"#,
    );
    assert!(m.includes_nukem_fg);
    assert_eq!(
        m.files_overwritten[0].backup_relative_path.as_deref(),
        Some("b/a.dll")
    );
}

#[test]
fn a_minimal_manifest_gets_the_csharp_defaults() {
    let m: InstallationManifest =
        json::from_str(r#"{ "InstalledFiles": ["x.dll"], "Unknown": 1 }"#).unwrap();
    assert_eq!(m.manifest_version, 2);
    assert_eq!(m.operation_status, "committed");
    assert!(m.includes_optiscaler);
    assert_eq!(m.installed_files, ["x.dll"]);
}

#[test]
fn game_with_enums_as_numbers() {
    let g: Game = round_trip(
        r#"{
  "Name": "Cyberpunk 2077",
  "InstallPath": "/g/Cyberpunk 2077",
  "Platform": 1,
  "AppId": "123",
  "ExecutablePath": "/g/Cyberpunk 2077/bin/x64/Cyberpunk2077.exe",
  "DlssVersion": "310.2.1.0",
  "DlssPath": "/g/Cyberpunk 2077/nvngx_dlss.dll",
  "IsOptiscalerInstalled": true,
  "OptiscalerVersion": "0.9.3",
  "AntiCheat": "BattlEye",
  "DetectedComponents": [
    {
      "Technology": "DLSS",
      "FileName": "nvngx_dlss.dll",
      "Version": "310.2.1.0",
      "RelativePath": "nvngx_dlss.dll",
      "Role": 0,
      "Source": 1,
      "Vendor": "Nvidia",
      "Explanation": "Upscaler."
    }
  ],
  "IsHidden": true,
  "DisplayOrder": 4
}"#,
    );
    assert_eq!(g.platform, GamePlatform::Epic);
    assert!(g.has_upscaler() && !g.is_manual());
    assert_eq!(g.detected_components[0].role, TechRole::Upscaler);
    assert_eq!(g.detected_components[0].source, ComponentSource::Manager);
}

#[test]
fn game_ignores_the_computed_properties_csharp_also_writes() {
    let g: Game = json::from_str(
        r#"{ "Name": "G", "Platform": 7, "IsManual": true, "HasUpscaler": false,
             "DetectedComponents": [ { "Technology": "FSR", "VersionText": "FSR 4.0", "FidelityFxRole": 2, "Role": 3 } ] }"#,
    )
    .unwrap();
    assert!(g.is_manual());
    assert_eq!(g.detected_components[0].role, TechRole::Runtime);
}

#[test]
fn swap_manifest_and_legacy_records() {
    let m: SwapManifest = round_trip(
        r#"{
  "ManifestVersion": 1,
  "GameName": "Game",
  "Files": [
    {
      "FileName": "nvngx_dlss.dll",
      "InstalledInDirectory": "/g/Game",
      "InstalledVersion": "310.2.1.0",
      "SourceLabel": "from Other",
      "InstalledSha256": "AA",
      "OriginalVersion": "3.7.0.0",
      "OriginalSha256": "BB",
      "ExistedBefore": true,
      "SwappedAtUtc": "2026-01-01T00:00:00.0000000Z",
      "Copies": [
        { "Directory": "/g/Game", "InstalledSha256": "AA", "OriginalVersion": "3.7.0.0", "OriginalSha256": "BB", "ExistedBefore": true, "BackupRelative": "swaps/a/nvngx_dlss.dll" }
      ]
    }
  ]
}"#,
    );
    assert_eq!(m.files[0].copies.len(), 1);

    // A record from before `Copies` existed: normalize rebuilds the single copy and
    // points it at the legacy backup path.
    let mut legacy: SwappedFile = json::from_str(
        r#"{ "FileName": "nvngx_dlss.dll", "InstalledInDirectory": "/g", "InstalledSha256": "AA", "OriginalSha256": "BB" }"#,
    )
    .unwrap();
    assert!(legacy.existed_before);
    legacy.normalize();
    assert_eq!(legacy.copies.len(), 1);
    assert_eq!(legacy.copies[0].directory, "/g");
    assert_eq!(
        legacy.copies[0].backup_relative,
        legacy.legacy_backup_relative()
    );
    assert_eq!(
        std::path::Path::new(&legacy.copies[0].backup_relative),
        std::path::Path::new("swaps").join("nvngx_dlss.dll")
    );
    legacy.normalize(); // idempotent
    assert_eq!(legacy.copies.len(), 1);

    legacy.copies[0].directory = "/other".into();
    legacy.copies[0].installed_sha256 = Some("ZZ".into());
    legacy.mirror_first_copy();
    assert_eq!(legacy.installed_in_directory, "/other");
    assert_eq!(legacy.installed_sha256.as_deref(), Some("ZZ"));
}

#[test]
fn fsr4_swap_manifest_and_library_meta() {
    let m: Fsr4SwapManifest = round_trip(
        r#"{
  "ManifestVersion": 1,
  "GameName": "Game",
  "BuildLabel": "FSR 4.1.1",
  "BuildVersion": "4.1.1.2740",
  "LosesFrameGeneration": true,
  "AppliedAtUtc": "2026-01-01T00:00:00.0000000Z",
  "Files": [ { "Directory": "/g", "FileName": "amdxcffx64.dll", "Kind": "loader", "ExistedBefore": false, "BackupRelative": "", "InstalledSha256": "AA" } ]
}"#,
    );
    assert!(m.loses_frame_generation && !m.files[0].existed_before);

    let _: LibraryEntryMeta = round_trip(
        r#"{ "Version": "1.0", "Origin": "swap", "SourceLabel": "x", "Sha256": "AA", "AddedUtc": "2026-01-01T00:00:00Z" }"#,
    );
}

#[test]
fn release_cache_keeps_the_dotnet_timestamp_text() {
    let c: OptiScalerReleasesCache = round_trip(
        r#"{
  "LastUpdated": "2026-12-19T10:11:12.1234567Z",
  "Releases": [ { "Version": "0.9.3", "DownloadUrl": "https://x/y.7z", "IsBeta": false, "IsLatestStable": true, "IsLatestBeta": false, "IsNightly": false, "IsLatestNightly": false } ]
}"#,
    );
    assert_eq!(c.releases.len(), 1);
    let empty: OptiScalerReleasesCache = json::from_str("{}").unwrap();
    assert_eq!(empty.last_updated.as_str(), "0001-01-01T00:00:00");
}
