// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Installs, updates and removals against the two real release layouts: 0.9.5 keeps its
//! libraries beside the game's executable, the nightly in an `OptiScaler` subfolder.
//! Every DLL here is a stub.

use super::*;
use crate::backup::BackupStore;
use crate::components::{SpoofMethod, amd_driver_files::AmdDriverApi};
use crate::models::{Game, InstallationManifest, ManifestFileRecord};
use crate::pe::test_data::build_versioned_pe_exporting;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const INI: &str = "[Upscalers]
; xess | fsr21 | fsr22 | ffx | dlss
Dx12Upscaler=auto
[FSR]
UpscalerIndex=auto
";

const FRAME_GEN: &str = "[FrameGen]
Enabled=auto
FGInput=auto
FGNvngxReplacement=auto
";

const BUILD: &str = "4.1.2l-lossy-r2-cyboman";
const UPSCALER: &str = "amd_fidelityfx_upscaler_dx12.dll";
const LIBRARIES: &[&str] = &[
    UPSCALER,
    "amd_fidelityfx_dx12.dll",
    "amd_fidelityfx_framegeneration_dx12.dll",
    "amd_fidelityfx_vk.dll",
    "libxess.dll",
    "libxess_dx11.dll",
    "libxess_fg.dll",
    "libxell.dll",
];

fn put(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// A stub DLL that tells itself apart by `what`.
fn dll(version: &str, original_name: &str, what: &str) -> Vec<u8> {
    build_versioned_pe_exporting(version, &[], Some(original_name), Some(what))
}

fn opti(release: &str) -> Vec<u8> {
    dll(
        "0.9.5.0",
        "OptiScaler.dll",
        &format!("OptiScaler {release}"),
    )
}

/// The library `name` as `release` ships it.
fn lib(release: &str, name: &str) -> Vec<u8> {
    let version = if name == UPSCALER {
        "4.1.2.4555"
    } else {
        "2.4.0.0"
    };
    dll(version, name, &format!("vendor {release}"))
}

fn community() -> Vec<u8> {
    dll("4.1.1.2740", UPSCALER, "community build")
}

/// Where files moved out of a game are kept.
fn leftovers(game_dir: &Path) -> PathBuf {
    crate::paths::root()
        .join("Leftovers")
        .join(crate::backup::compute_game_slug(game_dir))
}

struct Fx {
    _app: crate::paths::ScopedAppData,
    _root: tempfile::TempDir,
    root: PathBuf,
    game_dir: PathBuf,
    installer: Installer,
}

/// Every file under `dir`, by `/` separated path.
fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    crate::components::walk::for_each_file(dir, false, |p| {
        let rel = p
            .strip_prefix(dir)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        out.insert(rel, fs::read(p).unwrap());
        true
    });
    out
}

fn release_dir(version: &str) -> PathBuf {
    crate::paths::cache().join("OptiScaler").join(version)
}

impl Fx {
    fn new() -> Self {
        let app = crate::paths::ScopedAppData::new();
        let root = tempfile::tempdir().unwrap();
        let r = root.path().to_path_buf();
        let game_dir = r.join("game");
        put(&game_dir.join("Game.exe"), b"exe");
        for version in ["0.9.5", "nightly"] {
            let release = release_dir(version);
            put(&release.join("OptiScaler.dll"), &opti(version));
            put(&release.join("OptiScaler.ini"), INI.as_bytes());
            put(&release.join("setup_windows.bat"), version.as_bytes());
            let folder = if version == "nightly" {
                release.join("OptiScaler")
            } else {
                release.clone()
            };
            for name in LIBRARIES {
                put(&folder.join(name), &lib(version, name));
            }
            put(&folder.join("Licenses/XeSS.txt"), b"licence text");
            if version == "nightly" {
                put(
                    &folder.join("amd_fidelityfx_loader_dx12.dll"),
                    &lib(version, "amd_fidelityfx_loader_dx12.dll"),
                );
                put(&folder.join("D3D12_OptiScaler/D3D12Core.dll"), b"agility");
                put(&folder.join("Streamlined_fetcher_windows.bat"), b"fetch");
            }
        }
        let installer = Installer::with_store(BackupStore::with_root(r.join("backups")).unwrap());
        Self {
            _app: app,
            _root: root,
            root: r,
            game_dir,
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

    fn plan(&self, version: &str) -> InstallPlan {
        let mut p = InstallPlan::new(release_dir(version));
        p.optiscaler_version = Some(version.into());
        p
    }

    fn community_plan(&self, version: &str) -> InstallPlan {
        let path = self.root.join("community").join(UPSCALER);
        put(&path, &community());
        let mut p = self.plan(version);
        p.fsr4 = Fsr4Source::FasterShaders {
            dll: path,
            name: BUILD.into(),
        };
        p
    }

    fn install(&self, game: &mut Game, plan: &InstallPlan) {
        self.installer
            .install(game, plan, &mut |_| {})
            .unwrap_or_else(|e| panic!("{e}"));
    }

    fn remove(&self, game: &mut Game) -> UninstallReport {
        self.installer.uninstall(game).unwrap()
    }

    fn read(&self, rel: &str) -> Option<Vec<u8>> {
        fs::read(self.game_dir.join(rel)).ok()
    }

    fn exists(&self, rel: &str) -> bool {
        self.game_dir.join(rel).exists()
    }

    fn names(&self) -> Vec<String> {
        tree(&self.game_dir).into_keys().collect()
    }

    /// What OptiScaler's `release` archive leaves when unpacked by hand.
    fn unpack_by_hand(&self, release: &str) {
        for (rel, bytes) in tree(&release_dir(release)) {
            let rel = rel.replace("OptiScaler.dll", "dxgi.dll");
            put(&self.game_dir.join(rel), &bytes);
        }
    }

    /// The record an earlier version left: the named files, as they stand in the game,
    /// stored as the game's originals.
    fn polluted_record(&self, originals: &[&str]) {
        let store = self.installer.store();
        let mut m = InstallationManifest {
            operation_status: "committed".into(),
            optiscaler_version: Some("0.9.5".into()),
            injection_method: "dxgi.dll".into(),
            installed_game_directory: Some(self.game_dir.to_string_lossy().into_owned()),
            ..Default::default()
        };
        for rel in originals {
            store
                .backup_file(&self.game_dir, &self.game_dir, rel, None)
                .unwrap();
            m.backed_up_files.push(rel.to_string());
            m.installed_files.push(rel.to_string());
            m.files_overwritten.push(ManifestFileRecord {
                relative_path: rel.to_string(),
                backup_relative_path: Some(rel.to_string()),
                existed_before: true,
                pre_install_sha256: crate::hash::sha256(self.game_dir.join(rel)),
                post_install_sha256: crate::hash::sha256(self.game_dir.join(rel)),
                ..Default::default()
            });
        }
        store.save_manifest(&self.game_dir, &m).unwrap();
    }
}

#[test]
fn a_fresh_0_9_5_install_puts_the_community_build_beside_the_exe() {
    let fx = Fx::new();
    let mut game = fx.game();
    fx.install(&mut game, &fx.community_plan("0.9.5"));
    assert_eq!(fx.read(UPSCALER), Some(community()));
    assert!(!fx.exists("OptiScaler"));
    fx.remove(&mut game);
    assert_eq!(fx.names(), ["Game.exe"]);
}

#[test]
fn a_fresh_nightly_install_puts_the_community_build_in_the_subfolder() {
    let fx = Fx::new();
    let mut game = fx.game();
    fx.install(&mut game, &fx.community_plan("nightly"));
    assert_eq!(
        fx.read(&format!("OptiScaler/{UPSCALER}")),
        Some(community())
    );
    assert!(!fx.exists(UPSCALER));
    fx.remove(&mut game);
    assert_eq!(fx.names(), ["Game.exe"]);
}

#[test]
fn a_stale_subfolder_does_not_decide_where_0_9_5_goes() {
    let fx = Fx::new();
    put(
        &fx.game_dir
            .join("OptiScaler/D3D12_OptiScaler/D3D12Core.dll"),
        b"rt",
    );
    let mut game = fx.game();
    fx.install(&mut game, &fx.community_plan("0.9.5"));
    assert_eq!(fx.read(UPSCALER), Some(community()));
    assert!(!fx.exists(&format!("OptiScaler/{UPSCALER}")));
}

#[test]
fn removing_clears_runtime_files_and_a_reinstall_goes_to_the_right_place() {
    let fx = Fx::new();
    let mut game = fx.game();
    fx.install(&mut game, &fx.plan("nightly"));
    put(
        &fx.game_dir
            .join("OptiScaler/D3D12_OptiScaler/D3D12SDKLayers.dll"),
        b"rt",
    );
    fx.remove(&mut game);
    assert_eq!(fx.names(), ["Game.exe"]);
    assert!(!fx.exists("OptiScaler"));

    put(
        &fx.game_dir
            .join("OptiScaler/D3D12_OptiScaler/D3D12Core.dll"),
        b"rt",
    );
    fx.install(&mut game, &fx.community_plan("0.9.5"));
    assert_eq!(fx.read(UPSCALER), Some(community()));
}

#[test]
fn updating_nightly_to_0_9_5_moves_to_the_game_folder() {
    let fx = Fx::new();
    let mut game = fx.game();
    fx.install(&mut game, &fx.community_plan("nightly"));
    fx.install(&mut game, &fx.community_plan("0.9.5"));
    assert_eq!(fx.read(UPSCALER), Some(community()));
    assert_eq!(fx.read("dxgi.dll"), Some(opti("0.9.5")));
    assert!(!fx.exists("OptiScaler"), "{:?}", fx.names());
    fx.remove(&mut game);
    assert_eq!(fx.names(), ["Game.exe"]);
}

#[test]
fn updating_0_9_5_to_nightly_retires_the_old_libraries_and_restores_the_games() {
    let fx = Fx::new();
    put(&fx.game_dir.join("libxess.dll"), b"the game's XeSS");
    let mut game = fx.game();
    fx.install(&mut game, &fx.community_plan("0.9.5"));
    fx.install(&mut game, &fx.community_plan("nightly"));
    assert_eq!(
        fx.read(&format!("OptiScaler/{UPSCALER}")),
        Some(community())
    );
    assert_eq!(fx.read("libxess.dll"), Some(b"the game's XeSS".to_vec()));
    for name in LIBRARIES.iter().filter(|n| **n != "libxess.dll") {
        assert!(!fx.exists(name), "{name}");
    }
    assert!(!fx.exists("Licenses"));
    fx.remove(&mut game);
    assert_eq!(fx.names(), ["Game.exe", "libxess.dll"]);
}

#[test]
fn an_add_on_follows_the_installed_layout_not_a_stray_folder() {
    let fx = Fx::new();
    let mut game = fx.game();
    fx.install(&mut game, &fx.plan("0.9.5"));
    put(&fx.game_dir.join("OptiScaler/stray.txt"), b"x");
    let path = fx.root.join("community").join(UPSCALER);
    put(&path, &community());
    fx.installer.install_faster_fsr4(&game, &path).unwrap();
    assert_eq!(fx.read(UPSCALER), Some(community()));
}

#[test]
fn a_missing_upscaler_is_reported_by_path_not_blamed_on_the_release() {
    let fx = Fx::new();
    let mut game = fx.game();
    fx.install(&mut game, &fx.plan("nightly"));
    let expected = fx.game_dir.join("OptiScaler").join(UPSCALER);
    fs::remove_file(&expected).unwrap();
    let path = fx.root.join("community").join(UPSCALER);
    put(&path, &community());
    let err = fx
        .installer
        .install_faster_fsr4(&game, &path)
        .unwrap_err()
        .to_string();
    assert!(err.contains(expected.to_str().unwrap()), "{err}");
    assert!(!err.contains("release ships no"), "{err}");
}

#[test]
fn installing_over_a_hand_unpacked_optiscaler_does_not_keep_it_as_the_games() {
    let fx = Fx::new();
    fx.unpack_by_hand("0.9.5");
    fx.unpack_by_hand("nightly");
    let mut game = fx.game();
    fx.install(&mut game, &fx.plan("nightly"));
    let m = fx.installer.store().load_manifest(&fx.game_dir).unwrap();
    assert!(m.backed_up_files.is_empty(), "{:?}", m.backed_up_files);
    fx.remove(&mut game);
    assert_eq!(fx.names(), ["Game.exe"]);
}

const POLLUTED: &[&str] = &[
    "dxgi.dll",
    UPSCALER,
    "amd_fidelityfx_dx12.dll",
    "libxess.dll",
    "Licenses/XeSS.txt",
];

#[test]
fn a_polluted_backup_is_healed_on_removal() {
    let fx = Fx::new();
    fx.unpack_by_hand("0.9.5");
    fx.polluted_record(POLLUTED);
    let mut game = fx.game();
    fx.remove(&mut game);
    assert_eq!(fx.names(), ["Game.exe"]);
    assert!(!fx.installer.store().has_valid_backup(&fx.game_dir));
}

#[test]
fn a_polluted_backup_is_healed_on_update() {
    let fx = Fx::new();
    fx.unpack_by_hand("0.9.5");
    fx.polluted_record(POLLUTED);
    let mut game = fx.game();
    fx.install(&mut game, &fx.plan("nightly"));
    let m = fx.installer.store().load_manifest(&fx.game_dir).unwrap();
    assert!(m.backed_up_files.is_empty(), "{:?}", m.backed_up_files);
    assert!(
        !fx.installer
            .store()
            .files_dir(&fx.game_dir)
            .join("dxgi.dll")
            .exists()
    );
    assert!(!fx.exists("libxess.dll"));
    fx.remove(&mut game);
    assert_eq!(fx.names(), ["Game.exe"]);
}

/// Healing was saved but the stored copies were still there when the app stopped.
#[test]
fn an_interrupted_healing_is_finished_and_restores_nothing_of_optiscaler() {
    let fx = Fx::new();
    fx.unpack_by_hand("0.9.5");
    fx.polluted_record(POLLUTED);
    let store = fx.installer.store();
    let mut m = store.load_manifest(&fx.game_dir).unwrap();
    super::ownership::Ownership::new(&[])
        .heal(&store.files_dir(&fx.game_dir), &mut m, &|_, _| false);
    store.save_manifest(&fx.game_dir, &m).unwrap();
    let mut game = fx.game();
    fx.remove(&mut game);
    assert_eq!(fx.names(), ["Game.exe"]);
}

#[test]
fn a_file_the_store_put_back_after_healing_is_not_deleted() {
    let fx = Fx::new();
    fx.unpack_by_hand("0.9.5");
    fx.polluted_record(POLLUTED);
    let mut game = fx.game();
    fx.install(&mut game, &fx.plan("0.9.5"));
    // A file check puts the game's own library back over ours.
    put(&fx.game_dir.join("libxess.dll"), b"the game's XeSS");
    let report = fx.remove(&mut game);
    assert_eq!(fx.names(), ["Game.exe", "libxess.dll"]);
    assert_eq!(report.uncertain, ["libxess.dll"]); // report
}

/// The game ships its own ReShade and libraries; one of them is byte for byte what
/// OptiScaler ships.
#[test]
fn the_games_own_files_come_back_byte_for_byte() {
    let fx = Fx::new();
    let own = [
        ("dxgi.dll", dll("6.0.0.0", "ReShade64.dll", "ReShade")),
        ("libxess.dll", lib("0.9.5", "libxess.dll")),
        ("amd_fidelityfx_dx12.dll", b"the game's FidelityFX".to_vec()),
    ];
    for (name, bytes) in &own {
        put(&fx.game_dir.join(name), bytes);
    }
    let before = tree(&fx.game_dir);
    let mut game = fx.game();
    fx.install(&mut game, &fx.plan("0.9.5"));
    fx.install(&mut game, &fx.plan("0.9.5"));
    fx.remove(&mut game);
    assert_eq!(tree(&fx.game_dir), before);

    fx.install(&mut game, &fx.plan("nightly"));
    fx.remove(&mut game);
    assert_eq!(tree(&fx.game_dir), before);
}

#[test]
fn the_players_own_files_in_optiscalers_folder_are_moved_aside() {
    let fx = Fx::new();
    let mut game = fx.game();
    fx.install(&mut game, &fx.plan("nightly"));
    put(&fx.game_dir.join("OptiScaler/amdxcffx64.dll"), b"my driver");
    put(
        &fx.game_dir.join("OptiScaler/plugins/Mine.asi"),
        b"my plugin",
    );
    let report = fx.remove(&mut game);
    assert_eq!(fx.names(), ["Game.exe"]);
    let kept = leftovers(&fx.game_dir);
    assert_eq!(
        fs::read(kept.join("OptiScaler/amdxcffx64.dll")).unwrap(),
        b"my driver"
    );
    assert_eq!(
        fs::read(kept.join("OptiScaler/plugins/Mine.asi")).unwrap(),
        b"my plugin"
    );
    assert_eq!(report.moved_aside.len(), 2, "{report:?}"); // report
}

#[test]
fn a_driver_file_of_the_players_that_an_install_overwrites_is_kept() {
    let fx = Fx::new();
    put(&fx.game_dir.join("OptiScaler/amdxcffx64.dll"), b"my driver");
    let drv = fx.root.join("drv/amdxcffx64.dll");
    put(&drv, b"imported driver");
    let mut plan = fx.plan("nightly");
    plan.driver_files = vec![DriverFileInput {
        api: AmdDriverApi::Dx12,
        version: "1".into(),
        path: drv,
    }];
    let mut game = fx.game();
    fx.install(&mut game, &plan);
    let kept = leftovers(&fx.game_dir);
    assert_eq!(
        fs::read(kept.join("OptiScaler/amdxcffx64.dll")).unwrap(),
        b"my driver"
    );
    fx.remove(&mut game);
    assert_eq!(fx.names(), ["Game.exe"]);
}

#[test]
fn a_failed_update_across_layouts_puts_everything_back() {
    let fx = Fx::new();
    put(&fx.game_dir.join("libxess.dll"), b"the game's XeSS");
    let mut game = fx.game();
    fx.install(&mut game, &fx.community_plan("0.9.5"));
    // A file where OptiPatcher's folder is wanted fails the update near its end.
    put(&fx.game_dir.join("OptiScaler/plugins"), b"in the way");
    let before = tree(&fx.game_dir);
    let stored = tree(&fx.installer.store().backup_root(&fx.game_dir));
    let asi = fx.root.join("OptiPatcher.asi");
    put(&asi, b"asi");
    let mut plan = fx.plan("nightly");
    plan.spoof = SpoofMethod::OptiPatcher;
    plan.optipatcher_asi = Some(asi);
    fx.installer
        .install(&mut game, &plan, &mut |_| {})
        .unwrap_err();
    assert_eq!(tree(&fx.game_dir), before);
    assert_eq!(
        tree(&fx.installer.store().backup_root(&fx.game_dir)),
        stored
    );
}

#[test]
fn a_failed_install_over_leftovers_puts_everything_back() {
    let fx = Fx::new();
    fx.unpack_by_hand("0.9.5");
    put(&fx.game_dir.join("OptiScaler"), b"in the way");
    let before = tree(&fx.game_dir);
    let mut game = fx.game();
    fx.installer
        .install(&mut game, &fx.plan("nightly"), &mut |_| {})
        .unwrap_err();
    assert_eq!(tree(&fx.game_dir), before);
}

#[cfg(unix)]
#[test]
fn a_linked_optiscaler_folder_is_never_followed_out_of_the_game() {
    let fx = Fx::new();
    let outside = fx.root.join("outside");
    put(&outside.join("precious.dll"), b"not the game's");
    put(&outside.join(UPSCALER), b"not the game's either");
    let before = tree(&outside);
    let mut game = fx.game();
    fx.install(&mut game, &fx.plan("0.9.5"));
    std::os::unix::fs::symlink(&outside, fx.game_dir.join("OptiScaler")).unwrap();
    fx.remove(&mut game);
    assert_eq!(tree(&outside), before);

    // Installing through it is refused.
    fx.installer
        .install(&mut game, &fx.plan("nightly"), &mut |_| {})
        .unwrap_err();
    assert_eq!(tree(&outside), before);
}

#[test]
fn removing_without_a_record_takes_out_what_is_certainly_optiscalers() {
    let fx = Fx::new();
    fx.unpack_by_hand("0.9.5");
    put(&fx.game_dir.join("OptiScaler/mine.cfg"), b"mine");
    let mut game = fx.game();
    let report = fx.remove(&mut game);
    assert!(!report.used_manifest);
    assert_eq!(fx.names(), ["Game.exe"]);

    // Another mod's proxy is not OptiScaler's.
    let reshade = dll("6.0.0.0", "ReShade64.dll", "ReShade");
    put(&fx.game_dir.join("dxgi.dll"), &reshade);
    put(
        &fx.game_dir.join("libxess.dll"),
        &lib("0.9.5", "libxess.dll"),
    );
    fx.remove(&mut game);
    assert_eq!(fx.names(), ["Game.exe", "dxgi.dll", "libxess.dll"]);
}

/// A nightly recorded over leftovers: the libraries an earlier 0.9.5 left beside the exe
/// are on no list at all, and go only because the record shows OptiScaler was there.
#[test]
fn libraries_left_over_from_another_layout_go_with_a_polluted_record() {
    let fx = Fx::new();
    fx.unpack_by_hand("0.9.5");
    fx.polluted_record(&["dxgi.dll"]);
    let mut game = fx.game();
    let report = fx.remove(&mut game);
    assert_eq!(fx.names(), ["Game.exe"]);
    // The libraries a game could also ship are kept aside, not lost.
    assert!(leftovers(&fx.game_dir).join("libxess.dll").is_file());
    assert!(report.moved_aside.contains(&"libxess.dll".to_string()));
}

#[cfg(unix)]
#[test]
fn a_tracked_folder_replaced_by_a_link_is_not_deleted_through() {
    let fx = Fx::new();
    let mut game = fx.game();
    fx.install(&mut game, &fx.plan("nightly"));
    let outside = fx.root.join("outside");
    fs::rename(fx.game_dir.join("OptiScaler"), &outside).unwrap();
    std::os::unix::fs::symlink(&outside, fx.game_dir.join("OptiScaler")).unwrap();
    let before = tree(&outside);
    fx.remove(&mut game);
    assert_eq!(tree(&outside), before);
}

// -- When removal asks for a file check -----------------------------------------------

/// A clean game that ships libraries of its own under OptiScaler's names: nothing was
/// seen, nothing matches, so there is nothing to ask of the player.
#[test]
fn removing_from_a_clean_game_with_its_own_libraries_asks_for_no_file_check() {
    let fx = Fx::new();
    put(&fx.game_dir.join("libxess.dll"), b"the game's XeSS");
    put(
        &fx.game_dir.join("amd_fidelityfx_dx12.dll"),
        b"the game's FidelityFX",
    );
    let mut game = fx.game();
    for version in ["0.9.5", "nightly"] {
        fx.install(&mut game, &fx.plan(version));
        let report = fx.remove(&mut game);
        assert!(!report.check_files, "{version}: {report:?}");
        assert!(report.uncertain.is_empty(), "{version}: {report:?}");
    }
    // Nor without a record.
    let report = fx.remove(&mut game);
    assert!(!report.check_files, "{report:?}");
}

#[test]
fn a_library_identical_to_optiscalers_asks_for_a_file_check() {
    let fx = Fx::new();
    put(
        &fx.game_dir.join("libxess.dll"),
        &lib("0.9.5", "libxess.dll"),
    );
    let mut game = fx.game();
    for version in ["0.9.5", "nightly"] {
        fx.install(&mut game, &fx.plan(version));
        let report = fx.remove(&mut game);
        assert!(report.check_files, "{version}: {report:?}");
        assert_eq!(report.uncertain, ["libxess.dll"], "{version}");
    }
}

#[test]
fn optiscaler_seen_at_install_is_remembered_across_updates() {
    let fx = Fx::new();
    fx.unpack_by_hand("0.9.5");
    let mut game = fx.game();
    fx.install(&mut game, &fx.plan("0.9.5"));
    fx.install(&mut game, &fx.plan("nightly"));
    let m = fx.installer.store().load_manifest(&fx.game_dir).unwrap();
    assert!(m.optiscaler_was_present);
    assert!(m.dropped_originals.is_empty());
    // Nothing is left to list, but a file may still be missing.
    let report = fx.remove(&mut game);
    assert!(report.check_files, "{report:?}");
}

#[test]
fn healing_or_a_recordless_optiscaler_asks_for_a_file_check() {
    let fx = Fx::new();
    fx.unpack_by_hand("0.9.5");
    fx.polluted_record(POLLUTED);
    let mut game = fx.game();
    assert!(fx.remove(&mut game).check_files);

    fx.unpack_by_hand("0.9.5");
    let report = fx.remove(&mut game);
    assert!(!report.used_manifest);
    assert!(report.check_files, "{report:?}");
    assert!(report.uncertain.contains(&"libxess.dll".to_string()));
}

// -- Leftover AMD driver files --------------------------------------------------------

#[test]
fn an_unchosen_driver_file_is_set_aside_and_a_chosen_one_stays() {
    for (version, library) in [("0.9.5", ""), ("nightly", "OptiScaler/")] {
        let fx = Fx::new();
        let stale = format!("{library}amdxcffx64.dll");
        let other = format!("{library}mine.dll");
        put(&fx.game_dir.join(&stale), b"an older driver file");
        put(&fx.game_dir.join(&other), b"something else");
        let drv = fx.root.join("drv/amdvkffx64.dll");
        put(&drv, b"chosen driver");
        let mut plan = fx.plan(version);
        plan.driver_files = vec![DriverFileInput {
            api: AmdDriverApi::Vulkan,
            version: "1".into(),
            path: drv,
        }];
        let mut game = fx.game();
        let done = fx.installer.install(&mut game, &plan, &mut |_| {}).unwrap();
        assert!(!fx.exists(&stale), "{version}");
        assert!(fx.exists(&other), "{version}");
        assert!(fx.exists(&format!("{library}amdvkffx64.dll")), "{version}");
        assert_eq!(
            fs::read(leftovers(&fx.game_dir).join(&stale)).unwrap(),
            b"an older driver file"
        );
        assert!(
            done.notes.iter().any(|n| n.contains("amdxcffx64.dll")),
            "{:?}",
            done.notes
        );

        // Not chosen any more on the next update: the one this app placed goes too.
        fx.install(&mut game, &fx.plan(version));
        assert!(!fx.exists(&format!("{library}amdvkffx64.dll")), "{version}");
        let m = fx.installer.store().load_manifest(&fx.game_dir).unwrap();
        assert!(
            !m.installed_files.iter().any(|f| f.ends_with("ffx64.dll")),
            "{:?}",
            m.installed_files
        );
        // Out of the way is not missing, and removal puts the folder back as it was.
        assert_eq!(fx.installer.verify(&game), [], "{version}");
        fx.remove(&mut game);
        // Beside the executable it goes back where it was; OptiScaler's own folder goes.
        let back = library.is_empty().then_some(&b"an older driver file"[..]);
        assert_eq!(fx.read(&stale).as_deref(), back, "{version}");
    }
}

#[test]
fn a_failed_install_puts_the_set_aside_driver_file_back() {
    let fx = Fx::new();
    put(&fx.game_dir.join("OptiScaler/amdxcffx64.dll"), b"mine");
    // The settings cannot be written last, after the driver file was moved.
    let release = release_dir("nightly");
    fs::remove_file(release.join("OptiScaler.ini")).unwrap();
    fs::create_dir(fx.game_dir.join("OptiScaler.ini")).unwrap();
    let mut game = fx.game();
    fx.installer
        .install(&mut game, &fx.plan("nightly"), &mut |_| {})
        .unwrap_err();
    assert_eq!(
        fx.read("OptiScaler/amdxcffx64.dll").as_deref(),
        Some(&b"mine"[..])
    );
}

// -- Nukem's settings -----------------------------------------------------------------

fn with_frame_gen_settings(comment: &str) {
    for version in ["0.9.5", "nightly"] {
        let ini = format!("{INI}{FRAME_GEN}{comment}");
        put(&release_dir(version).join("OptiScaler.ini"), ini.as_bytes());
    }
}

fn frame_gen(fx: &Fx, key: &str) -> Option<String> {
    crate::ini::read_ini_value(&fx.game_dir, "FrameGen", key)
}

#[test]
fn nukem_settings_go_when_a_layout_change_retires_nukem() {
    for documented in [false, true] {
        let fx = Fx::new();
        let comment = if documented {
            "; FGNvngxReplacement = Nukems\n"
        } else {
            ""
        };
        with_frame_gen_settings(comment);
        let nukem = fx.root.join("nukem");
        put(&nukem.join("dlssg_to_fsr3_amd_is_better.dll"), b"nukem");
        let mut with = fx.plan("0.9.5");
        with.nukem_dir = Some(nukem);
        let mut game = fx.game();
        fx.install(&mut game, &with);
        assert_eq!(frame_gen(&fx, "Enabled").as_deref(), Some("true"));
        assert!(frame_gen(&fx, "FGInput").is_some());

        fx.install(&mut game, &fx.plan("nightly"));
        for key in ["Enabled", "FGInput", "FGNvngxReplacement"] {
            assert_eq!(frame_gen(&fx, key), None, "{documented} {key}");
        }
    }
}

#[test]
fn frame_generation_the_player_changed_survives_nukems_retirement() {
    let fx = Fx::new();
    with_frame_gen_settings("");
    let nukem = fx.root.join("nukem");
    put(&nukem.join("dlssg_to_fsr3_amd_is_better.dll"), b"nukem");
    let mut with = fx.plan("0.9.5");
    with.nukem_dir = Some(nukem);
    let mut game = fx.game();
    fx.install(&mut game, &with);
    crate::ini::modify_optiscaler_ini_key(&fx.game_dir, "FrameGen", "FGInput", "fsrfg").unwrap();
    fx.install(&mut game, &fx.plan("nightly"));
    assert_eq!(frame_gen(&fx, "FGInput").as_deref(), Some("fsrfg"));
    assert_eq!(frame_gen(&fx, "Enabled").as_deref(), Some("true"));
}

// -- The FSR 4 build the player picked ------------------------------------------------

const CUSTOM_INI: &str = "[Upscalers]
; fsr22 | xess_12 | ffx_12 | dlss, or the name of a custom upscaler
Dx11Upscaler=auto
; xess | fsr21 | fsr22 | ffx | dlss
; or the name of a custom upscaler: a folder in the 'custom' folder
Dx12Upscaler=auto
VulkanUpscaler=auto
[FSR]
UpscalerIndex=auto
";

/// The nightly the way it documents custom upscalers; 0.9.5 stays as it was.
fn with_custom_upscalers() -> Fx {
    let fx = Fx::new();
    put(
        &release_dir("nightly").join("OptiScaler.ini"),
        CUSTOM_INI.as_bytes(),
    );
    fx
}

fn custom_dll(name: &str) -> String {
    format!("OptiScaler/custom/{name}/ffx/{UPSCALER}")
}

fn ini(fx: &Fx, section: &str, key: &str) -> Option<String> {
    crate::ini::read_ini_value(&fx.game_dir, section, key)
}

/// What the player's INT8 choice hands the installer.
fn int8(fx: &Fx, file: &str, tag: &str) -> Fsr4Source {
    let dll = fx.root.join("extras").join(tag).join(file);
    put(&dll, &community());
    Fsr4Source::Int8Community {
        dll,
        version: tag.into(),
    }
}

#[test]
fn the_build_runs_under_its_own_name_where_custom_upscalers_load() {
    let fx = with_custom_upscalers();
    let mut game = fx.game();
    for (source, name) in [
        (fx.community_plan("nightly").fsr4, BUILD),
        (int8(&fx, UPSCALER, "4.1.1-int8"), "4.1.1-int8"),
    ] {
        let mut plan = fx.plan("nightly");
        plan.fsr4 = source;
        fx.install(&mut game, &plan);
        assert_eq!(fx.read(&custom_dll(name)), Some(community()), "{name}");
        // OptiScaler's own upscaler stays.
        assert_eq!(
            fx.read(&format!("OptiScaler/{UPSCALER}")),
            Some(lib("nightly", UPSCALER))
        );
        for key in ["Dx12Upscaler", "Dx11Upscaler"] {
            assert_eq!(ini(&fx, "Upscalers", key).as_deref(), Some(name), "{key}");
        }
        assert_eq!(ini(&fx, "Upscalers", "VulkanUpscaler"), None);
        assert_eq!(ini(&fx, name, "UpscalerIndex").as_deref(), Some("0"));
        assert!(fx.installer.verify(&game).is_empty());
    }
    // The second source retired the first, files and settings.
    assert!(!fx.exists(&format!("OptiScaler/custom/{BUILD}")));
    assert_eq!(ini(&fx, BUILD, "UpscalerIndex"), None);
    assert_eq!(game.fsr4_shader_build, None);
    fx.remove(&mut game);
    assert_eq!(fx.names(), ["Game.exe"]);
}

#[test]
fn an_explicit_upscaler_is_kept_and_auto_or_fsr_mean_the_build() {
    use crate::components::upscaler_choice::UpscalerSelection;
    for (choice, custom, regular) in [
        ("auto", BUILD, "fsr31"),
        ("ffx", BUILD, "fsr31"),
        ("xess", "xess", "xess"),
    ] {
        for version in ["nightly", "0.9.5"] {
            let fx = with_custom_upscalers();
            // The older release, as it spells the FidelityFX codes.
            put(
                &release_dir("0.9.5").join("OptiScaler.ini"),
                INI.replace("ffx", "fsr31").as_bytes(),
            );
            let mut plan = fx.community_plan(version);
            plan.ini.selection = UpscalerSelection::new(choice, None);
            let mut game = fx.game();
            fx.install(&mut game, &plan);
            let expected = match (version, choice) {
                ("nightly", _) => custom,
                (_, _) => regular,
            };
            assert_eq!(
                ini(&fx, "Upscalers", "Dx12Upscaler").as_deref(),
                Some(expected),
                "{version} {choice}"
            );
            if version == "0.9.5" {
                let index = (choice != "xess").then_some("0");
                assert_eq!(ini(&fx, "FSR", "UpscalerIndex").as_deref(), index);
                assert_eq!(fx.read(UPSCALER), Some(community()));
                assert!(!fx.exists("custom"));
            }
        }
    }
}

#[test]
fn a_saved_provider_index_is_put_back_to_the_build() {
    for version in ["nightly", "0.9.5"] {
        let fx = with_custom_upscalers();
        let mut game = fx.game();
        fx.install(&mut game, &fx.community_plan(version));
        let section = if version == "nightly" { BUILD } else { "FSR" };
        crate::ini::modify_optiscaler_ini_key(&fx.game_dir, section, "UpscalerIndex", "1").unwrap();
        fx.install(&mut game, &fx.community_plan(version));
        assert_eq!(
            ini(&fx, section, "UpscalerIndex").as_deref(),
            Some("0"),
            "{version}"
        );
    }
}

#[test]
fn switching_source_and_back_leaves_the_players_custom_folders_alone() {
    let fx = with_custom_upscalers();
    let mine = "OptiScaler/custom/mine/ffx/mine.dll";
    let same_name = format!("OptiScaler/custom/{BUILD}/ffx/notes.txt");
    put(&fx.game_dir.join(mine), b"the player's upscaler");
    put(&fx.game_dir.join(&same_name), b"the player's folder");
    let mut game = fx.game();
    let ours = custom_dll(&format!("{BUILD}-2"));

    fx.install(&mut game, &fx.community_plan("nightly"));
    assert!(fx.exists(&ours));
    fx.install(&mut game, &fx.plan("nightly"));
    assert!(!fx.exists(&ours));
    assert_eq!(ini(&fx, "Upscalers", "Dx12Upscaler"), None);
    assert_eq!(ini(&fx, &format!("{BUILD}-2"), "UpscalerIndex"), None);
    fx.install(&mut game, &fx.community_plan("nightly"));
    assert!(fx.exists(&ours));
    // A release without custom upscalers takes ours with it.
    fx.install(&mut game, &fx.community_plan("0.9.5"));
    assert!(!fx.exists(&ours));
    fx.install(&mut game, &fx.community_plan("nightly"));
    fx.remove(&mut game);
    assert_eq!(fx.names(), ["Game.exe", same_name.as_str(), mine]);
}

#[test]
fn a_failed_update_to_a_custom_build_puts_everything_back() {
    let fx = with_custom_upscalers();
    let mut game = fx.game();
    fx.install(&mut game, &fx.community_plan("nightly"));
    put(&fx.game_dir.join("OptiScaler/plugins"), b"in the way");
    let before = tree(&fx.game_dir);
    let asi = fx.root.join("OptiPatcher.asi");
    put(&asi, b"asi");
    let mut plan = fx.plan("nightly");
    plan.fsr4 = int8(&fx, UPSCALER, "4.1.1-int8");
    plan.spoof = SpoofMethod::OptiPatcher;
    plan.optipatcher_asi = Some(asi);
    fx.installer
        .install(&mut game, &plan, &mut |_| {})
        .unwrap_err();
    assert_eq!(tree(&fx.game_dir), before);
}

/// A driver-named build is loaded by that name, so FidelityFX is what has to be selected,
/// and a driver file chosen beside a build can outrank it where there are no custom ones.
#[test]
fn driver_files_select_fidelityfx_and_are_flagged_where_they_may_win() {
    let fx = with_custom_upscalers();
    let mut plan = fx.plan("nightly");
    plan.fsr4 = int8(&fx, "amdxcffx64.dll", "4.0.2");
    let mut game = fx.game();
    fx.install(&mut game, &plan);
    assert_eq!(
        ini(&fx, "Upscalers", "Dx12Upscaler").as_deref(),
        Some("ffx")
    );
    assert!(!fx.exists("OptiScaler/custom"));

    let drv = fx.root.join("drv/amdxcffx64.dll");
    put(&drv, b"chosen driver");
    for version in ["nightly", "0.9.5"] {
        let mut plan = fx.community_plan(version);
        plan.driver_files = vec![DriverFileInput {
            api: AmdDriverApi::Dx12,
            version: "1".into(),
            path: drv.clone(),
        }];
        let done = fx.installer.install(&mut game, &plan, &mut |_| {}).unwrap();
        let warned = done.notes.iter().any(|n| n.contains("take precedence"));
        assert_eq!(warned, version == "0.9.5", "{:?}", done.notes);
    }
}

#[test]
fn an_add_on_that_replaces_the_source_retires_the_custom_build() {
    let fx = with_custom_upscalers();
    let mut game = fx.game();
    fx.install(&mut game, &fx.community_plan("nightly"));
    let dll = fx.root.join("extras").join(UPSCALER);
    put(&dll, &community());
    fx.installer
        .install_int8_community(&mut game, &dll, "4.1.1-int8")
        .unwrap();
    assert!(!fx.exists(&custom_dll(BUILD)));
    assert_eq!(
        ini(&fx, "Upscalers", "Dx12Upscaler").as_deref(),
        Some("ffx")
    );
    assert_eq!(
        fx.read(&format!("OptiScaler/{UPSCALER}")),
        Some(community())
    );
}
