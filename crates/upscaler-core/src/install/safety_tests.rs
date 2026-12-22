// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! What must hold for the files of a game whatever happens: after removing or undoing, the
//! folder is compared by contents (and, on Unix, mode) with what it was before.

use super::*;
use crate::backup::BackupStore;
use crate::components::fsr4_swap::{Fsr4Plan, Fsr4Sources, Fsr4Step, Fsr4StepKind};
use crate::fsutil::fault;
use crate::hash;
use crate::models::Game;
use crate::swap::dll::{DllSwapService, SwapBuild, SwapCopy, SwapSlot, SwapVerdict};
use crate::swap::fsr4::Fsr4SwapService;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const INI: &str = "[Upscalers]\nDx12Upscaler=auto\n\n[FSR]\nUpscalerIndex=auto\n";

pub(super) struct World {
    _app: crate::paths::ScopedAppData,
    _root: tempfile::TempDir,
    pub root: PathBuf,
    pub game_dir: PathBuf,
    pub release: PathBuf,
}

pub(super) fn put(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn mode(meta: &fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o777
    }
    #[cfg(not(unix))]
    {
        u32::from(meta.permissions().readonly())
    }
}

/// Every file and folder under `dir`: files by contents and mode.
pub(super) fn tree(dir: &Path) -> BTreeMap<String, String> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
            if p.is_dir() {
                out.insert(format!("{rel}/"), String::new());
                walk(base, &p, out);
            } else {
                let meta = fs::metadata(&p).unwrap();
                let sum = hash::sha256(&p).unwrap();
                out.insert(rel, format!("{} {:o}", &sum[..12], mode(&meta)));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

pub(super) fn set_mode(path: &Path, bits: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(bits)).unwrap();
    }
    #[cfg(not(unix))]
    {
        let mut p = fs::metadata(path).unwrap().permissions();
        p.set_readonly(bits & 0o200 == 0);
        fs::set_permissions(path, p).unwrap();
    }
}

impl World {
    pub fn new() -> Self {
        let app = crate::paths::ScopedAppData::new();
        let root = tempfile::tempdir().unwrap();
        let r = root.path().to_path_buf();
        let game_dir = r.join("game");
        put(&game_dir.join("Game.exe"), b"exe");
        let release = r.join("release");
        put(&release.join("OptiScaler.dll"), b"OPTI-v1");
        put(&release.join("OptiScaler.ini"), INI.as_bytes());
        put(&release.join("libxess.dll"), b"OPTI-XESS");
        put(&release.join("amd_fidelityfx_dx12.dll"), b"OPTI-FFX");
        put(
            &release.join("amd_fidelityfx_framegeneration_dx12.dll"),
            b"OPTI-FG",
        );
        put(&release.join("OptiScaler/nvngx_dlss.dll"), b"OPTI-DLSS");
        put(&release.join("Licenses/OptiScaler.txt"), b"license");
        Self {
            _app: app,
            _root: root,
            root: r,
            game_dir,
            release,
        }
    }

    pub fn store(&self) -> BackupStore {
        BackupStore::with_root(self.root.join("backups")).unwrap()
    }

    /// A new one each time, as after a restart of the app.
    pub fn installer(&self) -> Installer {
        Installer::with_store(self.store())
    }

    pub fn swaps(&self) -> DllSwapService {
        DllSwapService::with_store(self.store())
    }

    pub fn game(&self) -> Game {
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

    pub fn plan(&self) -> InstallPlan {
        let mut p = InstallPlan::new(&self.release);
        p.optiscaler_version = Some("0.9.3".into());
        p
    }

    pub fn install(&self) -> Result<InstallOutcome, InstallError> {
        self.installer()
            .install(&mut self.game(), &self.plan(), &mut |_| {})
    }

    pub fn remove(&self) -> UninstallReport {
        let report = self.installer().uninstall(&mut self.game()).unwrap();
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        report
    }

    /// A library build of `file` with these bytes.
    pub fn build(&self, file: &str, bytes: &[u8]) -> SwapBuild {
        let path = self
            .root
            .join("library")
            .join(String::from_utf8_lossy(bytes).as_ref())
            .join(file);
        put(&path, bytes);
        SwapBuild {
            file_name: file.into(),
            version: "2".into(),
            path,
            source_label: "from the library".into(),
        }
    }

    /// The slot for `file`, found in these folders of the game ("" for its root).
    pub fn slot(&self, file: &str, dirs: &[&str]) -> SwapSlot {
        let swapped = self
            .swaps()
            .load_manifest(&self.game())
            .unwrap()
            .files
            .into_iter()
            .find(|f| f.file_name.eq_ignore_ascii_case(file));
        SwapSlot {
            file_name: file.into(),
            copies: dirs
                .iter()
                .map(|d| SwapCopy {
                    directory: if d.is_empty() {
                        self.game_dir.to_string_lossy().into_owned()
                    } else {
                        self.game_dir.join(d).to_string_lossy().into_owned()
                    },
                    version: None,
                    fsr_version: None,
                    file_name: file.into(),
                })
                .collect(),
            swapped,
            verdict: SwapVerdict::ok(),
        }
    }

    pub fn swap(&self, file: &str, bytes: &[u8]) {
        let slot = self.slot(file, &[""]);
        self.swaps()
            .swap(&self.game(), &slot, &self.build(file, bytes))
            .unwrap();
    }

    pub fn undo(&self, file: &str) {
        let record = self.slot(file, &[""]).swapped.expect("a swap record");
        self.swaps().revert(&self.game(), &record, false).unwrap();
    }
}

impl World {
    pub fn fsr4(&self) -> Fsr4SwapService {
        Fsr4SwapService::with_store(self.store())
    }

    /// FSR 4 without OptiScaler: the game's runtime replaced by a loader, and a frame
    /// generation module added beside it.
    pub fn fsr4_apply(&self) -> Result<(), crate::swap::dll::SwapError> {
        let sources = Fsr4Sources {
            upscaler_path: PathBuf::new(),
            label: "test build".into(),
            upscaler_version: None,
            loader: None,
            frame_generation: None,
        };
        let step = |kind, name: &str, bytes: &[u8]| Fsr4Step {
            kind,
            directory: self.game_dir.clone(),
            file_name: name.into(),
            source_path: self.build(name, bytes).path,
            source_text: String::new(),
            replaces_text: None,
        };
        let plan = Fsr4Plan {
            steps: vec![
                step(
                    Fsr4StepKind::AddFrameGeneration,
                    "amd_fidelityfx_framegeneration_dx12.dll",
                    b"SWAP-FG",
                ),
                step(
                    Fsr4StepKind::ReplaceRuntimeWithLoader,
                    "amd_fidelityfx_dx12.dll",
                    b"SWAP-LOADER",
                ),
            ],
            ..Fsr4Plan::default()
        };
        self.fsr4().apply(&self.game(), &plan, &sources).map(|_| ())
    }

    pub fn fsr4_undo(&self) {
        self.fsr4().revert(&self.game(), false).unwrap();
    }

    fn records(&self) -> usize {
        let dll = self
            .swaps()
            .load_manifest(&self.game())
            .unwrap()
            .files
            .len();
        dll + usize::from(self.fsr4().is_active(&self.game()))
    }

    /// Puts `file` over an installed one the way an older version of the app could: with
    /// no look at the install's record.
    fn swap_blind(&self, file: &str, bytes: &[u8]) {
        let manifest = self.store().manifest_path(&self.game_dir);
        let aside = self.root.join("manifest.aside");
        fs::rename(&manifest, &aside).unwrap();
        self.swap(file, bytes);
        fs::rename(&aside, &manifest).unwrap();
    }
}

fn with_originals() -> World {
    let w = World::new();
    for (name, bytes) in [
        ("dxgi.dll", "GAME-DXGI"),
        ("libxess.dll", "GAME-XESS"),
        ("nvngx_dlss.dll", "GAME-DLSS"),
        ("amd_fidelityfx_dx12.dll", "GAME-FFX"),
    ] {
        put(&w.game_dir.join(name), bytes.as_bytes());
    }
    w
}

fn read(w: &World, name: &str) -> String {
    fs::read_to_string(w.game_dir.join(name)).unwrap_or_else(|_| "<none>".into())
}

// ── Swaps and installs on one game ──────────────────────────────────────────

/// A swap of a file the install does not touch, in either order: Remove takes OptiScaler
/// out and nothing else, and Undo brings the game's own file back.
#[test]
fn removing_optiscaler_never_touches_a_swap() {
    for swap_first in [true, false] {
        let w = with_originals();
        let before = tree(&w.game_dir);
        if swap_first {
            w.swap("nvngx_dlss.dll", b"NEW-DLSS");
            w.install().unwrap();
        } else {
            w.install().unwrap();
            w.swap("nvngx_dlss.dll", b"NEW-DLSS");
        }
        w.remove();
        assert_eq!(
            read(&w, "nvngx_dlss.dll"),
            "NEW-DLSS",
            "swap first: {swap_first}"
        );
        assert_eq!(w.records(), 1);
        w.undo("nvngx_dlss.dll");
        assert_eq!(tree(&w.game_dir), before, "swap first: {swap_first}");
        // Remove on a game that only has a swap changes nothing.
        w.swap("nvngx_dlss.dll", b"NEW-DLSS");
        let swapped = tree(&w.game_dir);
        w.remove();
        assert_eq!(tree(&w.game_dir), swapped);
        w.undo("nvngx_dlss.dll");
        assert_eq!(tree(&w.game_dir), before);
    }
}

#[test]
fn undoing_a_swap_while_optiscaler_is_installed_and_then_removing_it() {
    for swap_first in [true, false] {
        let w = with_originals();
        let before = tree(&w.game_dir);
        if swap_first {
            w.swap("nvngx_dlss.dll", b"NEW-DLSS");
            w.install().unwrap();
        } else {
            w.install().unwrap();
            w.swap("nvngx_dlss.dll", b"NEW-DLSS");
        }
        w.undo("nvngx_dlss.dll");
        assert_eq!(read(&w, "nvngx_dlss.dll"), "GAME-DLSS");
        w.remove();
        assert_eq!(tree(&w.game_dir), before, "swap first: {swap_first}");
    }
}

/// libxess.dll is the game's, is swapped, and is also in the release.
#[test]
fn a_swap_installed_over_comes_back_on_remove_and_can_then_be_undone() {
    let w = with_originals();
    let before = tree(&w.game_dir);
    w.swap("libxess.dll", b"NEW-XESS");
    let swapped = tree(&w.game_dir);
    w.install().unwrap();
    assert_eq!(read(&w, "libxess.dll"), "OPTI-XESS");
    w.remove();
    assert_eq!(tree(&w.game_dir), swapped);
    w.undo("libxess.dll");
    assert_eq!(tree(&w.game_dir), before);
}

#[test]
fn a_swap_installed_over_and_undone_leaves_the_games_own_file_on_remove() {
    let w = with_originals();
    let before = tree(&w.game_dir);
    w.swap("libxess.dll", b"NEW-XESS");
    w.install().unwrap();
    w.undo("libxess.dll");
    assert_eq!(read(&w, "libxess.dll"), "GAME-XESS");
    assert_eq!(w.records(), 0);
    let report = w.remove();
    assert_eq!(tree(&w.game_dir), before);
    assert!(report.moved_aside.is_empty(), "{:?}", report.moved_aside);
}

#[test]
fn a_file_optiscaler_installed_is_not_swapped_over() {
    let w = with_originals();
    w.install().unwrap();
    let slot = w.slot("libxess.dll", &[""]);
    let refused = w
        .swaps()
        .swap(&w.game(), &slot, &w.build("libxess.dll", b"NEW-XESS"));
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("Remove OptiScaler first")
    );
    assert_eq!(read(&w, "libxess.dll"), "OPTI-XESS");
    assert_eq!(w.records(), 0);
}

#[test]
fn a_swap_made_over_an_installed_file_by_an_older_version_goes_with_the_install() {
    let w = with_originals();
    let before = tree(&w.game_dir);
    w.install().unwrap();
    w.swap_blind("libxess.dll", b"NEW-XESS");
    w.remove();
    assert_eq!(tree(&w.game_dir), before);
    assert_eq!(w.records(), 0, "its 'original' was OptiScaler's file");

    // Or undone first: back to OptiScaler's file, then Remove.
    w.install().unwrap();
    w.swap_blind("libxess.dll", b"NEW-XESS");
    w.undo("libxess.dll");
    assert_eq!(read(&w, "libxess.dll"), "OPTI-XESS");
    w.remove();
    assert_eq!(tree(&w.game_dir), before);
}

#[test]
fn the_fsr4_setup_survives_an_install_and_its_removal() {
    let w = with_originals();
    let before = tree(&w.game_dir);
    w.fsr4_apply().unwrap();
    let applied = tree(&w.game_dir);
    w.install().unwrap();
    w.remove();
    assert_eq!(tree(&w.game_dir), applied);
    w.fsr4_undo();
    assert_eq!(tree(&w.game_dir), before);
}

#[test]
fn the_fsr4_setup_undone_under_an_install_then_removed() {
    let w = with_originals();
    let before = tree(&w.game_dir);
    w.fsr4_apply().unwrap();
    w.install().unwrap();
    w.fsr4_undo();
    assert_eq!(read(&w, "amd_fidelityfx_dx12.dll"), "GAME-FFX");
    // The module the setup added is OptiScaler's by now, until it is removed.
    assert_eq!(
        read(&w, "amd_fidelityfx_framegeneration_dx12.dll"),
        "OPTI-FG"
    );
    w.remove();
    assert_eq!(tree(&w.game_dir), before);
}

#[test]
fn a_failed_first_install_keeps_the_swap_records() {
    let w = with_originals();
    let before = tree(&w.game_dir);
    w.swap("nvngx_dlss.dll", b"NEW-DLSS");
    let swapped = tree(&w.game_dir);
    let ops = fault::count(|| w.install().unwrap());
    w.remove();
    assert_eq!(tree(&w.game_dir), swapped);
    fault::fail_at(ops / 2, || w.install()).unwrap_err();
    assert_eq!(tree(&w.game_dir), swapped);
    w.undo("nvngx_dlss.dll");
    assert_eq!(tree(&w.game_dir), before);
}

#[test]
fn a_swap_is_found_after_removal_under_another_spelling_of_the_folder() {
    let w = with_originals();
    let before = tree(&w.game_dir);
    w.swap("nvngx_dlss.dll", b"NEW-DLSS");
    #[cfg(unix)]
    {
        let link = w.root.join("link");
        std::os::unix::fs::symlink(&w.game_dir, &link).unwrap();
        let mut game = w.game();
        game.install_path = link.to_string_lossy().into_owned();
        game.executable_path = link.join("Game.exe").to_string_lossy().into_owned();
        assert_eq!(w.swaps().load_manifest(&game).unwrap().files.len(), 1);
    }
    w.undo("nvngx_dlss.dll");
    assert_eq!(tree(&w.game_dir), before);
}

// ── Read-only files ─────────────────────────────────────────────────────────

fn with_read_only_originals() -> World {
    let w = World::new();
    for (name, bytes) in [("dxgi.dll", "GAME-DXGI"), ("libxess.dll", "GAME-XESS")] {
        put(&w.game_dir.join(name), bytes.as_bytes());
        set_mode(&w.game_dir.join(name), 0o444);
    }
    w
}

#[test]
fn read_only_originals_install_update_and_come_back_as_they_were() {
    let w = with_read_only_originals();
    let before = tree(&w.game_dir);
    w.install().unwrap();
    put(&w.release.join("OptiScaler.dll"), b"OPTI-v2");
    w.install().unwrap();
    w.remove();
    assert_eq!(tree(&w.game_dir), before);
}

#[test]
fn a_failed_install_over_read_only_files_puts_them_back() {
    let w = with_read_only_originals();
    let before = tree(&w.game_dir);
    let ops = fault::count(|| w.install().unwrap());
    w.remove();
    drop(w);
    let mut failed = 0;
    for at in 0..ops {
        let w = with_read_only_originals();
        match fault::fail_at(at, || w.install()) {
            // Some failures, such as a stash that stays behind, do not stop an install.
            Ok(_) => {
                w.remove();
            }
            Err(_) => failed += 1,
        }
        assert_eq!(tree(&w.game_dir), before, "failing operation {at}");
    }
    assert!(failed > 0);
}

#[test]
fn a_read_only_dll_swaps_and_comes_back() {
    let w = World::new();
    put(&w.game_dir.join("nvngx_dlss.dll"), b"GAME-DLSS");
    set_mode(&w.game_dir.join("nvngx_dlss.dll"), 0o444);
    let before = tree(&w.game_dir);
    w.swap("nvngx_dlss.dll", b"NEW-DLSS");
    w.swap("nvngx_dlss.dll", b"NEWER-DLSS");
    w.undo("nvngx_dlss.dll");
    assert_eq!(tree(&w.game_dir), before);
}
