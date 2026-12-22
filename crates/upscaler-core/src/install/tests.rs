// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Tests for the installer: the C# tests that exercised GameInstallationService (ini
//! selection and plugin layout live beside their code), plus install, rollback, revert of
//! an install the C# app made, recovery and the add-ons.

use super::addons::{PreparedOmni, place_omniloader};
use super::*;
use crate::analyze::{self, AnalyzerHost};
use crate::components::omniloader::OmniBuildKind;
use crate::components::upscaler_choice::UpscalerSelection;
use crate::components::{SpoofMethod, amd_driver_files::AmdDriverApi};
use crate::models::{ComponentSource, Game, InstallationManifest, ManifestFileRecord};
use crate::pe::test_data::{TEST_AMD64, build_pe};
use std::fs;
use std::path::{Path, PathBuf};

const MODERN_INI: &str = "[Upscalers]
; xess | fsr21 | fsr22 | ffx | dlss
Dx12Upscaler=auto
; xess_12 | fsr21_12 | fsr22_12 | ffx_12 | dlss
Dx11Upscaler=auto
; xess | fsr21 | fsr22 | ffx | dlss
VulkanUpscaler=auto

[FSR]
; Index of the upscaler reported by the FFX SDK
UpscalerIndex=auto

[FrameGen]
; FGNvngxReplacement = Nukems
FGInput=auto
Enabled=auto

[Menu]
Scale=1.0
";

struct Fx {
    _app: crate::paths::ScopedAppData,
    _root: tempfile::TempDir,
    root: PathBuf,
    game_dir: PathBuf,
    release: PathBuf,
    installer: Installer,
}

fn put(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn pe(version: &str) -> Vec<u8> {
    build_pe(TEST_AMD64, Some(version), false)
}

impl Fx {
    fn new() -> Self {
        let app = crate::paths::ScopedAppData::new();
        let root = tempfile::tempdir().unwrap();
        let r = root.path().to_path_buf();
        let game_dir = r.join("game");
        put(&game_dir.join("Game.exe"), b"exe");
        let release = r.join("release");
        put(&release.join("OptiScaler.dll"), b"OPTI-v1");
        put(&release.join("OptiScaler.ini"), MODERN_INI.as_bytes());
        put(
            &release.join("amd_fidelityfx_upscaler_dx12.dll"),
            &pe("4.1.1.2740"),
        );
        put(&release.join("amd_fidelityfx_dx12.dll"), b"ffx-dx12");
        put(&release.join("Licenses/OptiScaler.txt"), b"license");
        let installer = Installer::with_store(BackupStore::with_root(r.join("backups")).unwrap());
        Self {
            _app: app,
            _root: root,
            root: r,
            game_dir,
            release,
            installer,
        }
    }

    fn game(&self) -> Game {
        Game {
            name: "Game".into(),
            install_path: self.game_dir.to_string_lossy().into_owned(),
            executable_path: self
                .game_dir
                .join("Game.exe")
                .to_string_lossy()
                .into_owned(),
            ..Default::default()
        }
    }

    fn plan(&self) -> InstallPlan {
        let mut p = InstallPlan::new(&self.release);
        p.optiscaler_version = Some("0.9.3".into());
        p
    }

    fn install(&self, game: &mut Game, plan: &InstallPlan) -> Result<InstallOutcome, InstallError> {
        self.installer.install(game, plan, &mut |_| {})
    }

    fn manifest(&self) -> InstallationManifest {
        self.installer
            .store()
            .load_manifest(&self.game_dir)
            .unwrap()
    }

    fn ini(&self, section: &str, key: &str) -> Option<String> {
        crate::ini::read_ini_value(&self.game_dir, section, key)
    }
}

use crate::backup::BackupStore;

#[test]
fn a_fresh_install_places_everything_and_records_it() {
    let fx = Fx::new();
    let mut game = fx.game();
    let mut plan = fx.plan();
    plan.ini.selection = UpscalerSelection::newest_fsr();
    plan.ini.menu_shortcut_key = Some("0x2D".into());
    plan.ini.fsr4_watermark = true;
    let out = fx.install(&mut game, &plan).unwrap();

    for f in [
        "dxgi.dll",
        "OptiScaler.ini",
        "amd_fidelityfx_upscaler_dx12.dll",
        "Licenses/OptiScaler.txt",
    ] {
        assert!(fx.game_dir.join(f).is_file(), "{f}");
    }
    assert_eq!(fs::read(fx.game_dir.join("dxgi.dll")).unwrap(), b"OPTI-v1");
    assert!(!fx.game_dir.join("OptiScaler.dll").exists());
    assert!(out.files_installed >= 4);

    let m = fx.manifest();
    assert_eq!(m.operation_status, "committed");
    assert_eq!(m.injection_method, "dxgi.dll");
    assert_eq!(m.optiscaler_version.as_deref(), Some("0.9.3"));
    assert_eq!(
        m.installed_game_directory.as_deref(),
        Some(fx.game_dir.to_str().unwrap())
    );
    assert!(
        m.files_created
            .iter()
            .any(|r| r.relative_path == "dxgi.dll" && r.post_install_sha256.is_some())
    );
    assert!(m.installed_directories.contains(&"Licenses".to_string()));
    assert!(m.expected_final_markers.contains(&"dxgi.dll".to_string()));
    assert!(m.files_overwritten.is_empty() && m.backed_up_files.is_empty());

    // The keys the Manager owns.
    assert_eq!(fx.ini("Upscalers", "Dx12Upscaler").as_deref(), Some("ffx"));
    assert_eq!(fx.ini("FSR", "UpscalerIndex").as_deref(), Some("0"));
    assert_eq!(
        fx.ini("FSR", "Fsr4EnableWatermark").as_deref(),
        Some("true")
    );
    assert_eq!(fx.ini("Spoofing", "Dxgi").as_deref(), Some("false"));
    assert_eq!(fx.ini("Menu", "ShortcutKey").as_deref(), Some("0x2D"));

    assert!(game.is_optiscaler_installed);
    assert_eq!(game.optiscaler_version.as_deref(), Some("0.9.3"));
    assert!(fx.installer.has_install(&game));
    // No temp files or stash left behind.
    let leftovers: Vec<_> = fs::read_dir(&fx.game_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".um-tmp"))
        .collect();
    assert!(leftovers.is_empty());
}

#[test]
fn uninstall_restores_the_originals_and_removes_the_rest() {
    let fx = Fx::new();
    put(&fx.game_dir.join("dxgi.dll"), b"GAME-DXGI");
    put(&fx.game_dir.join("amd_fidelityfx_dx12.dll"), b"GAME-FFX");
    let mut game = fx.game();
    fx.install(&mut game, &fx.plan()).unwrap();

    let m = fx.manifest();
    assert!(
        m.files_overwritten
            .iter()
            .any(|r| r.relative_path == "dxgi.dll"
                && r.existed_before
                && r.pre_install_sha256.is_some())
    );
    assert!(
        m.backed_up_files
            .contains(&"amd_fidelityfx_dx12.dll".to_string())
    );
    assert_eq!(fs::read(fx.game_dir.join("dxgi.dll")).unwrap(), b"OPTI-v1");

    let report = fx.installer.uninstall(&mut game).unwrap();
    assert!(report.used_manifest && report.failed.is_empty());
    assert_eq!(
        fs::read(fx.game_dir.join("dxgi.dll")).unwrap(),
        b"GAME-DXGI"
    );
    assert_eq!(
        fs::read(fx.game_dir.join("amd_fidelityfx_dx12.dll")).unwrap(),
        b"GAME-FFX"
    );
    for f in [
        "OptiScaler.ini",
        "amd_fidelityfx_upscaler_dx12.dll",
        "Licenses",
    ] {
        assert!(!fx.game_dir.join(f).exists(), "{f}");
    }
    assert!(!fx.installer.store().has_valid_backup(&fx.game_dir));
    assert!(!game.is_optiscaler_installed && game.optiscaler_version.is_none());
}

#[test]
fn a_reinstall_keeps_the_original_backups_and_the_players_settings() {
    let fx = Fx::new();
    put(&fx.game_dir.join("dxgi.dll"), b"GAME-DXGI");
    let mut game = fx.game();
    fx.install(&mut game, &fx.plan()).unwrap();

    // The player changes a setting in the overlay; a new release ships a new DLL.
    let ini = fx.game_dir.join("OptiScaler.ini");
    fs::write(&ini, text(&ini).replace("Scale=1.0", "Scale=1.5")).unwrap();
    put(&fx.release.join("OptiScaler.dll"), b"OPTI-v2");
    fx.install(&mut game, &fx.plan()).unwrap();

    assert_eq!(fs::read(fx.game_dir.join("dxgi.dll")).unwrap(), b"OPTI-v2");
    assert_eq!(fx.ini("Menu", "Scale").as_deref(), Some("1.5"));
    assert_eq!(
        fs::read(
            fx.installer
                .store()
                .files_dir(&fx.game_dir)
                .join("dxgi.dll")
        )
        .unwrap(),
        b"GAME-DXGI",
        "the backup is still the game's own file"
    );

    fx.installer.uninstall(&mut game).unwrap();
    assert_eq!(
        fs::read(fx.game_dir.join("dxgi.dll")).unwrap(),
        b"GAME-DXGI"
    );
    assert!(!fx.game_dir.join("OptiScaler.ini").exists());
}

#[test]
fn a_backup_no_record_claims_is_kept_beside_the_file_the_game_has_now() {
    // Nothing says when the stored copy was made. Removal brings back what was there before
    // the install, and the older copy is not lost.
    let fx = Fx::new();
    let store = fx.installer.store();
    put(&fx.game_dir.join("dxgi.dll"), b"ORIGINAL");
    store
        .backup_file(&fx.game_dir, &fx.game_dir, "dxgi.dll", None)
        .unwrap();
    fs::write(fx.game_dir.join("dxgi.dll"), b"SOME-OTHER-STATE").unwrap();

    let mut game = fx.game();
    fx.install(&mut game, &fx.plan()).unwrap();
    assert_eq!(
        fs::read(store.files_dir(&fx.game_dir).join("dxgi.dll")).unwrap(),
        b"SOME-OTHER-STATE"
    );
    assert!(
        fx.manifest()
            .backed_up_files
            .contains(&"dxgi.dll".to_string())
    );
    fx.installer.uninstall(&mut game).unwrap();
    assert_eq!(
        fs::read(fx.game_dir.join("dxgi.dll")).unwrap(),
        b"SOME-OTHER-STATE"
    );
    let kept = fs::read_dir(super::ownership::leftovers_dir(&fx.game_dir))
        .unwrap()
        .flatten()
        .any(|e| fs::read(e.path()).is_ok_and(|b| b == b"ORIGINAL"));
    assert!(kept, "the older copy is in the leftovers folder");
}

#[test]
fn a_failure_midway_rolls_back_to_the_untouched_game() {
    let fx = Fx::new();
    put(&fx.game_dir.join("dxgi.dll"), b"GAME-DXGI");
    // The release wants a folder where the game has a file of that name.
    put(&fx.game_dir.join("Licenses"), b"the game's own file");
    let mut game = fx.game();
    let err = fx.install(&mut game, &fx.plan()).unwrap_err();
    assert!(
        matches!(err, InstallError::Io { .. } | InstallError::Message(_)),
        "{err}"
    );

    assert_eq!(
        fs::read(fx.game_dir.join("dxgi.dll")).unwrap(),
        b"GAME-DXGI"
    );
    assert_eq!(
        fs::read(fx.game_dir.join("Licenses")).unwrap(),
        b"the game's own file"
    );
    for f in [
        "OptiScaler.ini",
        "amd_fidelityfx_upscaler_dx12.dll",
        "amd_fidelityfx_dx12.dll",
    ] {
        assert!(!fx.game_dir.join(f).exists(), "{f}");
    }
    assert!(!fx.installer.store().manifest_path(&fx.game_dir).exists());
    assert!(!game.is_optiscaler_installed);
}

#[test]
fn a_failed_update_leaves_the_previous_install_standing() {
    let fx = Fx::new();
    put(&fx.game_dir.join("dxgi.dll"), b"GAME-DXGI");
    let mut game = fx.game();
    fx.install(&mut game, &fx.plan()).unwrap();
    let before = fx.manifest();

    put(&fx.release.join("OptiScaler.dll"), b"OPTI-v2");
    put(&fx.release.join("zz/x.txt"), b"x");
    put(&fx.game_dir.join("zz"), b"a file where a folder is wanted");
    fx.install(&mut game, &fx.plan()).unwrap_err();

    assert_eq!(
        fs::read(fx.game_dir.join("dxgi.dll")).unwrap(),
        b"OPTI-v1",
        "the v1 install is back"
    );
    assert_eq!(fx.manifest(), before);
    assert!(fx.installer.store().has_valid_backup(&fx.game_dir));
    // And it still reverts cleanly.
    fx.installer.uninstall(&mut game).unwrap();
    assert_eq!(
        fs::read(fx.game_dir.join("dxgi.dll")).unwrap(),
        b"GAME-DXGI"
    );
}

#[test]
fn nothing_is_written_when_the_package_is_incomplete() {
    let fx = Fx::new();
    fs::remove_file(fx.release.join("OptiScaler.dll")).unwrap();
    let mut game = fx.game();
    let err = fx.install(&mut game, &fx.plan()).unwrap_err();
    assert!(err.to_string().contains("missing OptiScaler.dll"));
    assert!(!fx.game_dir.join("OptiScaler.ini").exists());
    assert!(!fx.installer.store().manifest_path(&fx.game_dir).exists());

    let mut plan = fx.plan();
    plan.release_dir = fx.root.join("nope");
    assert!(
        fx.install(&mut game, &plan)
            .unwrap_err()
            .to_string()
            .contains("download OptiScaler")
    );
    plan.release_dir = fx.root.join("empty");
    fs::create_dir_all(&plan.release_dir).unwrap();
    assert!(
        fx.install(&mut game, &plan)
            .unwrap_err()
            .to_string()
            .contains("empty")
    );
}

#[test]
fn an_override_outside_the_game_is_refused() {
    let fx = Fx::new();
    let elsewhere = fx.root.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let mut plan = fx.plan();
    plan.override_game_dir = Some(elsewhere.clone());
    let mut game = fx.game();
    fx.install(&mut game, &plan).unwrap_err();
    assert!(!elsewhere.join("OptiScaler.ini").exists());
    // An unsafe injection name never gets as far as a path.
    let mut plan = fx.plan();
    plan.injection_dll_name = "../evil.dll".into();
    fx.install(&mut game, &plan).unwrap_err();
    assert!(!fx.root.join("evil.dll").exists());
}

#[test]
fn the_unreal_layout_is_installed_beside_the_shipping_exe() {
    let fx = Fx::new();
    let ue = fx.game_dir.join("MyGame").join("Binaries").join("Win64");
    put(&ue.join("MyGame-Win64-Shipping.exe"), b"exe");
    let mut game = fx.game();
    game.executable_path = String::new();
    let out = fx.install(&mut game, &fx.plan()).unwrap();
    assert_eq!(out.game_dir, ue.to_string_lossy());
    assert!(ue.join("dxgi.dll").is_file());
    // The manifest names the real folder, and revert finds it from the game root.
    fx.installer.uninstall(&mut game).unwrap();
    assert!(!ue.join("dxgi.dll").exists());
}

#[test]
fn reverting_an_install_the_csharp_app_made() {
    // Manifest and backup laid out the C# way: store/{slug}/manifest.json and files/.
    let fx = Fx::new();
    let store = fx.installer.store();
    put(&fx.game_dir.join("dxgi.dll"), b"OPTISCALER-DXGI");
    put(&fx.game_dir.join("OptiScaler.ini"), b"[General]\n");
    put(&fx.game_dir.join("OptiScaler.log"), b"log");
    put(&fx.game_dir.join("Licenses/OptiScaler.txt"), b"license");
    put(&fx.game_dir.join("plugins/their_own.asi"), b"game plugin");
    put(
        &store.files_dir(&fx.game_dir).join("dxgi.dll"),
        b"GAME-DXGI",
    );
    let manifest = format!(
        r#"{{
  "ManifestVersion": 2,
  "OperationId": "0123456789abcdef0123456789abcdef",
  "OperationStatus": "committed",
  "StartedAtUtc": "2026-03-01T10:00:00.0000000Z",
  "FinishedAtUtc": "2026-03-01T10:00:01.0000000Z",
  "OptiscalerVersion": "0.9.3",
  "InjectionMethod": "dxgi.dll",
  "InstallDate": "2026-03-01 11:00:00",
  "InstalledGameDirectory": {dir},
  "IncludesOptiscaler": true,
  "IncludesFakenvapi": false,
  "IncludesNukemFG": false,
  "ExpectedFinalMarkers": ["dxgi.dll"],
  "InstalledFiles": ["dxgi.dll", "OptiScaler.ini", "Licenses\\OptiScaler.txt"],
  "BackedUpFiles": ["dxgi.dll"],
  "InstalledDirectories": ["Licenses"],
  "FilesCreated": [
    {{"RelativePath": "OptiScaler.ini", "ExistedBefore": false, "PostInstallSha256": "AB"}},
    {{"RelativePath": "Licenses\\OptiScaler.txt", "ExistedBefore": false, "PostInstallSha256": "{license}"}}
  ],
  "FilesOverwritten": [
    {{"RelativePath": "dxgi.dll", "BackupRelativePath": "dxgi.dll", "ExistedBefore": true, "PreInstallSha256": "EF", "PostInstallSha256": "{installed}"}}
  ],
  "PreInstallKeyFiles": [{{"RelativePath": "dxgi.dll", "Existed": true, "Sha256": "EF"}}]
}}"#,
        dir = serde_json::to_string(fx.game_dir.to_str().unwrap()).unwrap(),
        installed = crate::hash::sha256(&fx.game_dir.join("dxgi.dll")).unwrap(),
        license = crate::hash::sha256(&fx.game_dir.join("Licenses/OptiScaler.txt")).unwrap(),
    );
    put(&store.manifest_path(&fx.game_dir), manifest.as_bytes());

    let mut game = fx.game();
    game.is_optiscaler_installed = true;
    assert!(fx.installer.has_install(&game));
    let report = fx.installer.uninstall(&mut game).unwrap();

    assert!(
        report.failed.is_empty() && report.missing_backups.is_empty(),
        "{report:?}"
    );
    assert_eq!(
        fs::read(fx.game_dir.join("dxgi.dll")).unwrap(),
        b"GAME-DXGI"
    );
    assert!(!fx.game_dir.join("OptiScaler.ini").exists());
    assert!(!fx.game_dir.join("OptiScaler.log").exists());
    assert!(!fx.game_dir.join("Licenses").exists());
    // A folder of the game's own named like one of OptiScaler's survives.
    assert!(fx.game_dir.join("plugins/their_own.asi").is_file());
    assert!(!store.backup_root(&fx.game_dir).exists());
}

#[test]
fn a_manifest_cannot_reach_outside_the_game() {
    let fx = Fx::new();
    let store = fx.installer.store();
    let outside = fx.root.join("outside.txt");
    put(&outside, b"not yours");
    let other_dir = fx.root.join("other");
    put(&other_dir.join("victim.dll"), b"victim");
    put(&fx.game_dir.join("dxgi.dll"), b"OPTI");
    let m = InstallationManifest {
        operation_status: "committed".into(),
        installed_game_directory: Some(other_dir.to_string_lossy().into_owned()),
        files_created: [
            "../outside.txt",
            "victim.dll",
            "dxgi.dll",
            "/etc/hostname",
            "..\\outside.txt",
        ]
        .iter()
        .map(|p| ManifestFileRecord {
            relative_path: p.to_string(),
            ..Default::default()
        })
        .collect(),
        ..Default::default()
    };
    store.save_manifest(&fx.game_dir, &m).unwrap();

    let mut game = fx.game();
    fx.installer.uninstall(&mut game).unwrap();
    assert!(
        outside.is_file(),
        "a path climbing out of the folder was followed"
    );
    assert!(
        other_dir.join("victim.dll").is_file(),
        "a folder outside the game was used"
    );
    assert!(
        !fx.game_dir.join("dxgi.dll").exists(),
        "the file inside the game was still removed"
    );
}

#[test]
fn an_install_that_never_committed_is_rolled_back_by_recovery() {
    let fx = Fx::new();
    let store = fx.installer.store();
    put(&fx.game_dir.join("dxgi.dll"), b"GAME-DXGI");
    store
        .backup_file(&fx.game_dir, &fx.game_dir, "dxgi.dll", None)
        .unwrap();
    // The crash happened after OptiScaler's files landed.
    put(&fx.game_dir.join("dxgi.dll"), b"OPTI");
    put(&fx.game_dir.join("OptiScaler.ini"), b"[General]\n");
    let m = InstallationManifest {
        operation_status: "in_progress".into(),
        installed_game_directory: Some(fx.game_dir.to_string_lossy().into_owned()),
        files_created: vec![ManifestFileRecord {
            relative_path: "OptiScaler.ini".into(),
            ..Default::default()
        }],
        files_overwritten: vec![ManifestFileRecord {
            relative_path: "dxgi.dll".into(),
            backup_relative_path: Some("dxgi.dll".into()),
            existed_before: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    store.save_manifest(&fx.game_dir, &m).unwrap();
    assert!(
        fx.installer.external_manifest(&fx.game_dir).is_none(),
        "not a valid install yet"
    );

    // The analyzer asks the host, as it does when it meets an uncommitted manifest.
    AnalyzerHost::recover_incomplete_install(&fx.installer, &fx.game_dir);
    assert_eq!(
        fs::read(fx.game_dir.join("dxgi.dll")).unwrap(),
        b"GAME-DXGI"
    );
    assert!(!fx.game_dir.join("OptiScaler.ini").exists());
    assert!(!store.manifest_path(&fx.game_dir).exists());
    assert!(
        !fx.installer.recover_incomplete_install(&fx.game_dir),
        "nothing left to recover"
    );
}

#[test]
fn recovery_leaves_a_committed_install_alone() {
    let fx = Fx::new();
    let mut game = fx.game();
    fx.install(&mut game, &fx.plan()).unwrap();
    assert!(!fx.installer.recover_incomplete_install(&fx.game_dir));
    assert!(fx.game_dir.join("dxgi.dll").is_file());
    assert!(fx.installer.external_manifest(&fx.game_dir).is_some());
    assert!(fx.installer.repair(&mut game).unwrap().issues.is_empty());
    fs::remove_file(fx.game_dir.join("dxgi.dll")).unwrap();
    let report = fx.installer.repair(&mut game).unwrap();
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.relative_path == "dxgi.dll" && i.missing)
    );
}

#[test]
fn a_leftover_from_an_untracked_install_is_cleared_not_backed_up() {
    let fx = Fx::new();
    // OptiScaler's files from an install that was never removed, no manifest.
    put(&fx.game_dir.join("OptiScaler.log"), b"old log");
    put(&fx.game_dir.join("fakenvapi.ini"), b"old");
    let mut game = fx.game();
    fx.install(&mut game, &fx.plan()).unwrap();
    let m = fx.manifest();
    assert!(
        m.backed_up_files.is_empty(),
        "residue is not a game original: {:?}",
        m.backed_up_files
    );
    fx.installer.uninstall(&mut game).unwrap();
    assert!(!fx.game_dir.join("OptiScaler.log").exists());
}

#[test]
fn fakenvapi_and_nukem_go_where_optiscaler_reads_them() {
    let fx = Fx::new();
    put(&fx.release.join("OptiScaler/OptiScaler.txt"), b"marker");
    let fake = fx.root.join("fake");
    put(&fake.join("nvapi64.dll"), b"nvapi");
    put(&fake.join("fakenvapi.ini"), b"[fake]");
    put(&fake.join("other.dll"), b"ignored");
    let nukem = fx.root.join("nukem");
    put(&nukem.join("dlssg_to_fsr3_amd_is_better.dll"), b"nukem");
    put(&nukem.join("nvngx.dll"), b"must not be copied");
    let mut plan = fx.plan();
    plan.fakenvapi_dir = Some(fake);
    plan.nukem_dir = Some(nukem);
    let mut game = fx.game();
    fx.install(&mut game, &plan).unwrap();

    assert!(fx.game_dir.join("nvapi64.dll").is_file());
    assert!(fx.game_dir.join("fakenvapi.ini").is_file());
    assert!(!fx.game_dir.join("other.dll").exists());
    assert!(!fx.game_dir.join("nvngx.dll").exists());
    let sep = std::path::MAIN_SEPARATOR;
    let nukem_rel = format!("OptiScaler{sep}dlssg_to_fsr3_amd_is_better.dll");
    assert!(
        fx.game_dir.join(&nukem_rel).is_file(),
        "next to the OptiScaler subfolder's libraries"
    );
    assert_eq!(fx.ini("FrameGen", "FGInput").as_deref(), Some("nvngxfg"));
    assert_eq!(fx.ini("FrameGen", "Enabled").as_deref(), Some("true"));
    let m = fx.manifest();
    assert!(m.includes_fakenvapi && m.includes_nukem_fg);
    assert!(m.expected_final_markers.contains(&nukem_rel));

    fx.installer.uninstall(&mut game).unwrap();
    assert!(!fx.game_dir.join("nvapi64.dll").exists());
    assert!(!fx.game_dir.join("OptiScaler").exists());
}

#[test]
fn a_missing_addon_package_stops_before_anything_is_written() {
    let fx = Fx::new();
    let mut plan = fx.plan();
    plan.nukem_dir = Some(fx.root.join("empty-nukem"));
    fs::create_dir_all(plan.nukem_dir.as_ref().unwrap()).unwrap();
    let mut game = fx.game();
    let err = fx.install(&mut game, &plan).unwrap_err();
    assert!(err.to_string().contains("NukemFG package is corrupt"));
    assert!(!fx.game_dir.join("OptiScaler.ini").exists());
}

fn installed(fx: &Fx) -> Game {
    let mut game = fx.game();
    fx.install(&mut game, &fx.plan()).unwrap();
    game
}

#[test]
fn an_addon_file_is_recorded_so_revert_and_attribution_know_it() {
    let fx = Fx::new();
    let game = installed(&fx);
    let src = fx.root.join("amdxcffx64.dll");
    put(&src, &pe("4.1.1.0"));
    fx.installer
        .install_tracked_file(
            &game,
            &src,
            "amdxcffx64.dll",
            &fx.game_dir,
            Some(&|m: &mut InstallationManifest| {
                m.includes_extras = true;
                m.extras_version = Some("1.1.0".into());
            }),
            "AddOn",
        )
        .unwrap();
    let saved = fx.manifest();
    assert!(
        saved
            .installed_files
            .contains(&"amdxcffx64.dll".to_string())
    );
    assert!(saved.includes_extras && saved.extras_version.as_deref() == Some("1.1.0"));
    assert!(
        saved
            .expected_final_markers
            .contains(&"amdxcffx64.dll".to_string())
    );

    let mut g = game.clone();
    analyze::analyze_game(&mut g, &fx.installer, true);
    let source = g
        .detected_components
        .iter()
        .find(|c| c.file_name == "amdxcffx64.dll")
        .map(|c| c.source);
    assert_eq!(source, Some(ComponentSource::Manager));

    let mut g = game;
    fx.installer.uninstall(&mut g).unwrap();
    assert!(!fx.game_dir.join("amdxcffx64.dll").exists());
}

#[test]
fn an_addon_overwriting_a_game_file_backs_it_up_and_revert_restores_it() {
    let fx = Fx::new();
    put(&fx.game_dir.join("amdxcffx64.dll"), b"GAME-AMD");
    let mut game = installed(&fx);
    let src = fx.root.join("mine.dll");
    put(&src, b"MINE");
    fx.installer
        .install_tracked_file(&game, &src, "amdxcffx64.dll", &fx.game_dir, None, "AddOn")
        .unwrap();
    // Twice: the second pass must not mistake our copy for the game's.
    put(&src, b"MINE2");
    fx.installer
        .install_tracked_file(&game, &src, "amdxcffx64.dll", &fx.game_dir, None, "AddOn")
        .unwrap();
    assert_eq!(
        fs::read(fx.game_dir.join("amdxcffx64.dll")).unwrap(),
        b"MINE2"
    );
    fx.installer.uninstall(&mut game).unwrap();
    assert_eq!(
        fs::read(fx.game_dir.join("amdxcffx64.dll")).unwrap(),
        b"GAME-AMD"
    );
}

#[test]
fn an_addon_without_an_install_does_not_overwrite_what_it_cannot_restore() {
    let fx = Fx::new();
    let game = fx.game();
    put(&fx.game_dir.join("a.dll"), b"GAME");
    let src = fx.root.join("src.dll");
    put(&src, b"X");
    let err = fx
        .installer
        .install_tracked_file(&game, &src, "a.dll", &fx.game_dir, None, "AddOn")
        .unwrap_err();
    assert!(matches!(err, InstallError::NotInstalled));
    assert_eq!(fs::read(fx.game_dir.join("a.dll")).unwrap(), b"GAME");
    // A new file is placed, as before.
    fx.installer
        .install_tracked_file(&game, &src, "b.dll", &fx.game_dir, None, "AddOn")
        .unwrap();
    assert!(fx.game_dir.join("b.dll").is_file());
    // An escape is refused.
    assert!(
        fx.installer
            .install_tracked_file(&game, &src, "../b.dll", &fx.game_dir, None, "AddOn")
            .is_err()
    );
    assert!(!fx.root.join("b.dll").exists());
}

#[test]
fn a_failing_addon_leaves_the_install_as_it_was() {
    let fx = Fx::new();
    let game = installed(&fx);
    let before = fx.manifest();
    let src = fx.root.join("x.dll");
    put(&src, b"x");
    // A file where its folder should be.
    put(&fx.game_dir.join("sub"), b"file");
    fx.installer
        .install_tracked_file(&game, &src, "sub/x.dll", &fx.game_dir, None, "AddOn")
        .unwrap_err();
    assert_eq!(fx.manifest(), before);
}

#[test]
fn custom_dlls_swap_in_place_and_only_chosen_names_are_added() {
    let fx = Fx::new();
    put(&fx.game_dir.join("amdxcffx64.dll"), b"GAME-AMD");
    let mut game = installed(&fx);
    let pkg = fx.root.join("pkg");
    put(
        &pkg.join("amd_fidelityfx_upscaler_dx12.dll"),
        &pe("4.2.0.1"),
    );
    put(&pkg.join("amd_fidelityfx_loader_dx12.dll"), b"loader");
    put(&pkg.join("amd_fidelityfx_vk.dll"), b"not in the install");
    put(&pkg.join("amdxcffx64.dll"), b"CUSTOM-AMD");
    put(&pkg.join("random.dll"), b"ignored");
    fx.installer
        .install_custom_fsr_sdk(
            &mut game,
            &pkg,
            "custom",
            None,
            &["amdxcffx64.dll".to_string()],
        )
        .unwrap();

    assert_eq!(
        fs::read(fx.game_dir.join("amd_fidelityfx_upscaler_dx12.dll")).unwrap(),
        pe("4.2.0.1")
    );
    assert_eq!(
        fs::read(fx.game_dir.join("amd_fidelityfx_dx12.dll")).unwrap(),
        b"loader",
        "the loader goes over its renamed twin"
    );
    assert!(!fx.game_dir.join("amd_fidelityfx_vk.dll").exists());
    assert!(!fx.game_dir.join("random.dll").exists());
    assert_eq!(
        fs::read(fx.game_dir.join("amdxcffx64.dll")).unwrap(),
        b"CUSTOM-AMD"
    );
    assert_eq!(game.custom_fsr_sdk_version.as_deref(), Some("custom"));
    assert_eq!(fx.ini("Upscalers", "Dx12Upscaler").as_deref(), Some("ffx"));
    let m = fx.manifest();
    assert!(m.includes_custom_fsr_sdk && m.custom_fsr_sdk_version.as_deref() == Some("custom"));

    fx.installer.uninstall(&mut game).unwrap();
    assert_eq!(
        fs::read(fx.game_dir.join("amdxcffx64.dll")).unwrap(),
        b"GAME-AMD"
    );
    assert!(
        !fx.game_dir
            .join("amd_fidelityfx_upscaler_dx12.dll")
            .exists()
    );
}

#[test]
fn a_custom_set_with_nothing_to_swap_is_refused() {
    let fx = Fx::new();
    let mut game = installed(&fx);
    let pkg = fx.root.join("pkg");
    put(&pkg.join("amd_fidelityfx_loader_dx12.dll"), b"loader");
    let err = fx
        .installer
        .install_custom_fsr_sdk(&mut game, &pkg, "x", None, &[])
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("missing amd_fidelityfx_upscaler_dx12.dll")
    );
}

#[test]
fn the_faster_build_replaces_whatever_upscaler_the_release_shipped() {
    let fx = Fx::new();
    let game = installed(&fx);
    let faster = fx.root.join("faster.dll");
    put(&faster, &build_pe(TEST_AMD64, Some("4.1.1.2740"), true));
    fx.installer.install_faster_fsr4(&game, &faster).unwrap();
    assert_eq!(
        fs::read(fx.game_dir.join("amd_fidelityfx_upscaler_dx12.dll")).unwrap(),
        build_pe(TEST_AMD64, Some("4.1.1.2740"), true)
    );

    // A newer FSR in the game (e.g. OptiScaler 0.9.5 ships 4.1.2): replaced all the same.
    put(
        &fx.game_dir.join("amd_fidelityfx_upscaler_dx12.dll"),
        &pe("4.1.2.4555"),
    );
    fx.installer.install_faster_fsr4(&game, &faster).unwrap();
    assert_eq!(
        fs::read(fx.game_dir.join("amd_fidelityfx_upscaler_dx12.dll")).unwrap(),
        build_pe(TEST_AMD64, Some("4.1.1.2740"), true)
    );
}

#[test]
fn a_release_without_the_upscaler_refuses_the_faster_build_before_anything_is_written() {
    let fx = Fx::new();
    fs::remove_file(fx.release.join("amd_fidelityfx_upscaler_dx12.dll")).unwrap();
    let faster = fx.root.join("faster.dll");
    put(&faster, &pe("4.1.1.2740"));
    let mut plan = fx.plan();
    plan.fsr4 = Fsr4Source::FasterShaders {
        dll: faster,
        name: "4.1.2-exact-r2-cyboman".into(),
    };
    let mut game = fx.game();
    fx.install(&mut game, &plan).unwrap_err();
    assert!(!fx.game_dir.join("OptiScaler.ini").exists());
}

#[test]
fn int8_builds_go_where_optiscaler_loads_that_name() {
    let fx = Fx::new();
    put(&fx.release.join("OptiScaler/x.txt"), b"subfolder release");
    let mut game = installed(&fx);
    let sep = std::path::MAIN_SEPARATOR;

    let upscaler = fx.root.join("amd_fidelityfx_upscaler_dx12.dll");
    put(&upscaler, &pe("4.0.0.1"));
    let name = fx
        .installer
        .install_int8_community(&mut game, &upscaler, "1.0")
        .unwrap();
    assert_eq!(name, "amd_fidelityfx_upscaler_dx12.dll");
    assert_eq!(
        fs::read(
            fx.game_dir
                .join(format!("OptiScaler{sep}amd_fidelityfx_upscaler_dx12.dll"))
        )
        .unwrap(),
        pe("4.0.0.1")
    );
    assert_eq!(game.fsr4_extra_version.as_deref(), Some("1.0"));

    let driver_named = fx.root.join("drv/amdxcffx64.dll");
    put(&driver_named, b"INT8-AS-DRIVER");
    fx.installer
        .install_int8_community(&mut game, &driver_named, "1.1")
        .unwrap();
    assert!(
        fx.game_dir
            .join(format!("OptiScaler{sep}amdxcffx64.dll"))
            .is_file()
    );
    let m = fx.manifest();
    assert!(m.includes_extras && m.extras_version.as_deref() == Some("1.1"));
}

#[test]
fn driver_files_land_in_the_library_folder_and_say_what_they_replaced() {
    let fx = Fx::new();
    let game = installed(&fx);
    let drv = fx.root.join("drv/amdxcffx64.dll");
    put(&drv, b"AMD-DRIVER");
    let files = [DriverFileInput {
        api: AmdDriverApi::Dx12,
        version: "26.1.1".into(),
        path: drv,
    }];
    fx.installer.install_driver_files(&game, &files).unwrap();
    assert_eq!(
        fs::read(fx.game_dir.join("amdxcffx64.dll")).unwrap(),
        b"AMD-DRIVER"
    );
    assert!(
        fx.manifest()
            .files_created
            .iter()
            .any(|r| r.relative_path == "amdxcffx64.dll")
    );

    // An install that names a driver file that is gone stops before writing.
    let mut plan = fx.plan();
    plan.driver_files = vec![DriverFileInput {
        api: AmdDriverApi::Vulkan,
        version: "1".into(),
        path: fx.root.join("gone.dll"),
    }];
    let mut g = fx.game();
    assert!(
        fx.install(&mut g, &plan)
            .unwrap_err()
            .to_string()
            .contains("is gone")
    );
}

#[test]
fn optipatcher_goes_where_plugins_are_read_and_loading_is_forced() {
    let fx = Fx::new();
    put(&fx.release.join("OptiScaler/x.txt"), b"subfolder release");
    let asi = fx.root.join("OptiPatcher.asi");
    put(&asi, b"asi");
    // A copy an older version of this app left in the game folder.
    put(&fx.game_dir.join("plugins/OptiPatcher.asi"), b"old copy");
    let mut plan = fx.plan();
    plan.spoof = SpoofMethod::OptiPatcher;
    plan.optipatcher_asi = Some(asi);
    let mut game = fx.game();
    fx.install(&mut game, &plan).unwrap();

    let sep = std::path::MAIN_SEPARATOR;
    assert!(
        fx.game_dir
            .join(format!("OptiScaler{sep}plugins{sep}OptiPatcher.asi"))
            .is_file()
    );
    assert!(
        !fx.game_dir.join("plugins/OptiPatcher.asi").exists(),
        "the stale copy is gone"
    );
    assert_eq!(fx.ini("Plugins", "LoadAsiPlugins").as_deref(), Some("true"));
    // "auto" reads as unset, so look at the text.
    assert!(text(&fx.game_dir.join("OptiScaler.ini")).contains("Dxgi=auto"));
    assert!(fx.manifest().includes_opti_patcher);

    fx.installer.uninstall(&mut game).unwrap();
    assert!(!fx.game_dir.join("OptiScaler").exists());

    // Asked for and not supplied: stops first.
    let mut plan = fx.plan();
    plan.spoof = SpoofMethod::OptiPatcher;
    fx.install(&mut fx.game(), &plan).unwrap_err();
}

#[test]
fn the_omniloader_sits_over_the_upscaler_with_its_builds_beside_it() {
    let fx = Fx::new();
    let game = installed(&fx);
    let builds = [
        ("OptiScaler's own FSR", pe("4.1.1.2740")),
        ("Faster", pe("4.1.1.2741")),
    ];
    let prepared: Vec<PreparedOmni> = builds
        .iter()
        .enumerate()
        .map(|(i, (label, bytes))| {
            let path = fx.root.join(format!("b{i}.dll"));
            put(&path, bytes);
            PreparedOmni {
                path,
                label: label.to_string(),
                kind: OmniBuildKind::Module,
            }
        })
        .collect();
    let loader = fx.root.join("omniloader.dll");
    put(&loader, b"LOADER");
    fx.installer
        .with_tracked(&game, None, |ctx| {
            place_omniloader(ctx, &game, &prepared, &loader)
        })
        .unwrap();

    let upscaler = fx.game_dir.join("amd_fidelityfx_upscaler_dx12.dll");
    assert_eq!(fs::read(&upscaler).unwrap(), b"LOADER");
    assert!(
        fx.game_dir
            .join("amd_fidelityfx_upscaler_dx12.omni.ini")
            .is_file()
    );
    let builds_dir = fx.game_dir.join("omni/upscaler");
    let names: Vec<String> = fs::read_dir(&builds_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 2);
    assert!(
        names
            .iter()
            .all(|n| n.starts_with("amd_fidelityfx_upscaler_dx12_"))
    );
    let m = fx.manifest();
    assert!(
        m.installed_directories
            .iter()
            .any(|d| d.replace('\\', "/") == "omni/upscaler")
    );
    assert!(m.installed_directories.iter().any(|d| d == "omni"));

    let mut g = game;
    fx.installer.uninstall(&mut g).unwrap();
    assert!(!fx.game_dir.join("omni").exists());
    assert!(
        !fx.game_dir
            .join("amd_fidelityfx_upscaler_dx12.omni.ini")
            .exists()
    );
}

#[test]
fn omni_builds_that_are_not_upscalers_are_skipped_and_reported() {
    let fx = Fx::new();
    let ok = fx.root.join("ok.dll");
    put(
        &ok,
        &crate::pe::test_data::build_pe_exporting(&[
            "ffxConfigure",
            "ffxCreateContext",
            "ffxDestroyContext",
            "ffxDispatch",
            "ffxQuery",
        ]),
    );
    let junk = fx.root.join("junk.dll");
    put(&junk, b"not a pe");
    let inputs = [
        OmniBuildInput {
            path: ok,
            label: "Good".into(),
        },
        OmniBuildInput {
            path: junk.clone(),
            label: "Junk".into(),
        },
    ];
    let (prepared, notes) = super::addons::prepare_omni_builds(&inputs).unwrap();
    assert_eq!(prepared.len(), 1);
    assert!(notes[0].contains("Junk"));
    assert!(super::addons::prepare_omni_builds(&inputs[1..]).is_err());
    assert!(super::addons::prepare_omni_builds(&[]).is_err());
}

#[test]
fn a_profile_is_written_over_the_release_ini() {
    let fx = Fx::new();
    let mut profile = crate::models::OptiScalerProfile {
        name: "Mine".into(),
        ..Default::default()
    };
    profile
        .ini_settings
        .entry("Menu".into())
        .or_default()
        .insert("Scale".into(), "2.0".into());
    let mut plan = fx.plan();
    plan.profile = Some(profile);
    let mut game = fx.game();
    fx.install(&mut game, &plan).unwrap();
    assert_eq!(fx.ini("Menu", "Scale").as_deref(), Some("2.0"));
    assert_eq!(fx.manifest().applied_profile_name.as_deref(), Some("Mine"));
}

#[test]
fn the_error_type_prints_plain_messages() {
    assert_eq!(
        InstallError::NotInstalled.to_string(),
        "OptiScaler must be installed for this game before adding this."
    );
}

#[test]
fn install_reports_numbered_steps_that_end_at_the_total() {
    let fx = Fx::new();
    let mut game = fx.game();
    let mut plan = fx.plan();
    plan.driver_files = Vec::new();
    let mut seen: Vec<(usize, usize, String)> = Vec::new();
    fx.installer
        .install(&mut game, &plan, &mut |s| {
            seen.push((s.n, s.of, s.text.clone()))
        })
        .unwrap();
    assert!(seen.len() >= 2, "{seen:?}");
    for (i, (n, of, _)) in seen.iter().enumerate() {
        assert_eq!(*n, i + 1, "steps count up from 1: {seen:?}");
        assert_eq!(*of, seen.len(), "the total is known from the first step");
    }
    assert_eq!(seen[0].2, "Copying OptiScaler 0.9.3");
    assert_eq!(seen.last().unwrap().2, "Writing OptiScaler.ini");
}

#[test]
fn a_profile_adds_a_step() {
    let fx = Fx::new();
    let mut game = fx.game();
    let plain = {
        let mut n = 0;
        fx.installer
            .install(&mut game, &fx.plan(), &mut |s| n = s.of)
            .unwrap();
        n
    };
    // A reinstall keeps the player's settings, which is a step of its own.
    let mut again = 0;
    fx.installer
        .install(&mut game, &fx.plan(), &mut |s| again = s.of)
        .unwrap();
    assert_eq!(again, plain + 1);
}
