// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! What must hold for the files of a game whatever happens: after removing or undoing, the
//! folder is compared by contents (and, on Unix, mode) with what it was before.

use super::*;
use crate::backup::BackupStore;
use crate::components::SpoofMethod;
use crate::components::amd_driver_files::AmdDriverApi;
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
    /// `None` for a world that shares the app data a test holds, so that several can run
    /// at once.
    _app: Option<crate::paths::ScopedAppData>,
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

impl Drop for World {
    fn drop(&mut self) {
        // The analysis cache is one for the process and is written out whole after every
        // install: left to grow over thousands of worlds it dominates the run time.
        crate::analyze::invalidate_cache_for_path(&self.game_dir);
    }
}

impl World {
    pub fn new() -> Self {
        Self::within(Some(crate::paths::ScopedAppData::new()))
    }

    /// A world under the app data the caller holds a [`crate::paths::ScopedAppData`] for.
    fn within(app: Option<crate::paths::ScopedAppData>) -> Self {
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
    add_originals(World::new())
}

fn add_originals(w: World) -> World {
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

// ── Files the game has replaced since ───────────────────────────────────────

fn kept_in_leftovers(w: &World, name: &str, bytes: &str) -> bool {
    let dir = super::ownership::leftovers_dir(&w.game_dir);
    fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
        e.file_name().to_string_lossy().starts_with(name)
            && fs::read_to_string(e.path()).is_ok_and(|t| t == bytes)
    })
}

/// A game update over a replaced file, and one that brings a file where the install had
/// added one: Remove leaves both, says so, and keeps the older original.
#[test]
fn removal_keeps_what_a_game_update_wrote() {
    let w = with_originals();
    fs::remove_file(w.game_dir.join("amd_fidelityfx_dx12.dll")).unwrap();
    w.install().unwrap();
    put(&w.game_dir.join("libxess.dll"), b"GAME-XESS-patched");
    put(&w.game_dir.join("amd_fidelityfx_dx12.dll"), b"GAME-FFX-new");
    put(&w.game_dir.join("Licenses/game.txt"), b"the game's");
    let report = w.remove();
    assert_eq!(read(&w, "libxess.dll"), "GAME-XESS-patched");
    assert_eq!(read(&w, "amd_fidelityfx_dx12.dll"), "GAME-FFX-new");
    assert_eq!(read(&w, "Licenses/game.txt"), "the game's");
    assert_eq!(read(&w, "dxgi.dll"), "GAME-DXGI");
    let mut kept = report.kept_newer.clone();
    kept.sort();
    assert_eq!(kept, ["amd_fidelityfx_dx12.dll", "libxess.dll"]);
    assert!(kept_in_leftovers(&w, "libxess.dll", "GAME-XESS"));
}

#[test]
fn an_update_stores_what_a_game_update_wrote() {
    let w = with_originals();
    fs::remove_file(w.game_dir.join("amd_fidelityfx_dx12.dll")).unwrap();
    w.install().unwrap();
    put(&w.game_dir.join("libxess.dll"), b"GAME-XESS-patched");
    put(&w.game_dir.join("amd_fidelityfx_dx12.dll"), b"GAME-FFX-new");
    let patched = {
        put(&w.release.join("OptiScaler.dll"), b"OPTI-v2");
        w.install().unwrap();
        w.remove();
        tree(&w.game_dir)
    };
    assert_eq!(read(&w, "libxess.dll"), "GAME-XESS-patched");
    assert_eq!(read(&w, "amd_fidelityfx_dx12.dll"), "GAME-FFX-new");
    assert!(kept_in_leftovers(&w, "libxess.dll", "GAME-XESS"));
    // And once more from there.
    w.install().unwrap();
    w.remove();
    assert_eq!(tree(&w.game_dir), patched);
}

/// A stored copy no record claims is older than a game file that differs from it.
#[test]
fn an_unclaimed_stored_copy_gives_way_to_the_games_file() {
    let w = with_originals();
    let before = tree(&w.game_dir);
    put(
        &w.store().files_dir(&w.game_dir).join("libxess.dll"),
        b"STALE",
    );
    w.install().unwrap();
    w.remove();
    assert_eq!(tree(&w.game_dir), before);
    assert!(kept_in_leftovers(&w, "libxess.dll", "STALE"));
}

#[test]
fn swapping_again_after_a_game_update_undoes_to_the_updated_file() {
    let w = with_originals();
    w.swap("nvngx_dlss.dll", b"NEW-DLSS");
    put(&w.game_dir.join("nvngx_dlss.dll"), b"GAME-DLSS-patched");
    w.swap("nvngx_dlss.dll", b"NEWER-DLSS");
    assert_eq!(read(&w, "nvngx_dlss.dll"), "NEWER-DLSS");
    w.undo("nvngx_dlss.dll");
    assert_eq!(read(&w, "nvngx_dlss.dll"), "GAME-DLSS-patched");
    assert!(kept_in_leftovers(&w, "nvngx_dlss.dll", "GAME-DLSS"));
}

// ── Names that differ only in case ──────────────────────────────────────────

/// Names in `dir`, at any depth, that a Windows game would read as one.
fn clashes(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = tree(dir).keys().map(|k| k.to_lowercase()).collect();
    names.sort();
    names
        .windows(2)
        .filter(|w| w[0] == w[1])
        .map(|w| w[0].clone())
        .collect()
}

fn read_case(w: &World, name: &str) -> String {
    fs::read_to_string(w.game_dir.join(name)).unwrap_or_else(|_| "<none>".into())
}

#[test]
fn a_game_that_spells_a_name_another_way_keeps_one_file() {
    let w = World::new();
    put(&w.game_dir.join("DXGI.dll"), b"GAME-DXGI");
    put(&w.game_dir.join("LibXess.DLL"), b"GAME-XESS");
    // The folder and the file both spelled otherwise.
    put(&w.game_dir.join("licenses/OPTISCALER.TXT"), b"GAME-LICENSE");
    let before = tree(&w.game_dir);
    w.install().unwrap();
    assert_eq!(clashes(&w.game_dir), Vec::<String>::new());
    assert_eq!(read_case(&w, "DXGI.dll"), "OPTI-v1");
    assert_eq!(read_case(&w, "LibXess.DLL"), "OPTI-XESS");
    assert_eq!(read_case(&w, "licenses/OPTISCALER.TXT"), "license");
    assert!(w.installer().verify(&w.game()).is_empty());
    // Installed again, and the game still counts as installed.
    w.install().unwrap();
    assert_eq!(clashes(&w.game_dir), Vec::<String>::new());
    assert!(w.installer().has_install(&w.game()));
    w.remove();
    assert_eq!(tree(&w.game_dir), before);
}

#[test]
fn a_swap_writes_the_file_the_game_has_however_it_is_spelled() {
    let w = World::new();
    put(&w.game_dir.join("NVNGX_DLSS.DLL"), b"GAME-DLSS");
    let before = tree(&w.game_dir);
    w.swap("nvngx_dlss.dll", b"NEW-DLSS");
    assert_eq!(clashes(&w.game_dir), Vec::<String>::new());
    assert_eq!(read_case(&w, "NVNGX_DLSS.DLL"), "NEW-DLSS");
    w.undo("nvngx_dlss.dll");
    assert_eq!(tree(&w.game_dir), before);
}

// ── Installs recorded by older versions ─────────────────────────────────────

/// A record with only `InstalledFiles` and `BackedUpFiles`, updated to a release that no
/// longer ships one of those files.
#[test]
fn updating_an_old_record_does_not_lose_track_of_what_it_installed() {
    let w = World::new();
    put(&w.game_dir.join("dxgi.dll"), b"GAME-DXGI");
    let before = tree(&w.game_dir);
    let store = w.store();
    store
        .backup_file(&w.game_dir, &w.game_dir, "dxgi.dll", None)
        .unwrap();
    for (name, bytes) in [
        ("dxgi.dll", "OLD-OPTI"),
        ("OptiScaler.ini", INI),
        ("old_helper.dll", "OLD-HELPER"),
    ] {
        put(&w.game_dir.join(name), bytes.as_bytes());
    }
    let old = crate::models::InstallationManifest {
        operation_status: "committed".into(),
        injection_method: "dxgi.dll".into(),
        installed_game_directory: Some(w.game_dir.to_string_lossy().into_owned()),
        installed_files: ["dxgi.dll", "OptiScaler.ini", "old_helper.dll"]
            .map(String::from)
            .to_vec(),
        backed_up_files: vec!["dxgi.dll".into()],
        ..Default::default()
    };
    store.save_manifest(&w.game_dir, &old).unwrap();
    w.install().unwrap();
    w.remove();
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

// ── A crash after any single file operation ─────────────────────────────────

/// What the player can do after the app was stopped mid-way.
#[derive(Debug, Clone, Copy)]
enum After {
    /// Repair (or the next scan), then Remove and Undo.
    Repair,
    /// Remove and Undo straight away.
    Remove,
}

/// Takes everything out again, the way the buttons do.
fn take_everything_out(w: &World, after: After) {
    if matches!(after, After::Repair) {
        w.installer().recover_incomplete_install(&w.game_dir);
    }
    w.remove();
    let records = w.swaps().load_manifest(&w.game()).unwrap().files;
    for record in records {
        w.swaps().revert(&w.game(), &record, false).unwrap();
    }
    if w.fsr4().is_active(&w.game()) {
        w.fsr4_undo();
    }
}

fn leftover_free(t: BTreeMap<String, String>) -> BTreeMap<String, String> {
    assert!(!t.keys().any(|k| k.ends_with(".um-tmp")), "{t:?}");
    t
}

type Step<'a> = &'a (dyn Fn(&World) + Sync);

/// Runs `f(worker, of)` on `of` threads under one app data folder.
fn on_every_core<T: Send>(f: impl Fn(usize, usize) -> T + Sync) -> Vec<T> {
    let _app = crate::paths::ScopedAppData::new();
    let of = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|scope| {
        let f = &f;
        let workers: Vec<_> = (0..of)
            .map(|worker| scope.spawn(move || f(worker, of)))
            .collect();
        workers
            .into_iter()
            .map(|w| w.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    })
}

fn shared_with_originals() -> World {
    add_originals(World::within(None))
}

/// Stops `op` before each of its file operations in turn, on a new copy of the game each
/// time, and requires the folder to come back exactly. Returns the number of points.
fn crash_everywhere(name: &str, setup: Step, op: Step) -> usize {
    let mut points = 0;
    for after in [After::Repair, After::Remove] {
        // Each worker takes every `of`th point until the operation runs to its end; the
        // smallest point at which it did is the number of points.
        let ends = on_every_core(|worker, of| {
            for at in (worker..).step_by(of) {
                let w = shared_with_originals();
                let pristine = tree(&w.game_dir);
                setup(&w);
                let finished = fault::crash_at(at, || op(&w)).is_some();
                take_everything_out(&w, after);
                assert_eq!(
                    leftover_free(tree(&w.game_dir)),
                    pristine,
                    "{name}: stopped at operation {at}, then {after:?}"
                );
                if finished {
                    return at;
                }
            }
            unreachable!("the range of points has no end")
        });
        points = ends.into_iter().min().unwrap_or_default();
    }
    eprintln!("{name}: {points} crash points, each followed by Repair and by Remove");
    assert!(points > 0);
    points
}

fn install_ok(w: &World) {
    w.install().unwrap();
}

/// A plan that places something of every kind.
fn full_plan(w: &World) -> InstallPlan {
    let addons = w.root.join("addons");
    put(&addons.join("fake/nvapi64.dll"), b"FAKE-NVAPI");
    put(&addons.join("fake/fakenvapi.ini"), b"[fakenvapi]\n");
    put(
        &addons.join("nukem/dlssg_to_fsr3_amd_is_better.dll"),
        b"NUKEM",
    );
    put(&addons.join("OptiPatcher.asi"), b"PATCHER");
    put(&addons.join("amdxcffx64.dll"), b"DRIVER");
    let mut plan = w.plan();
    plan.fakenvapi_dir = Some(addons.join("fake"));
    plan.nukem_dir = Some(addons.join("nukem"));
    plan.spoof = SpoofMethod::OptiPatcher;
    plan.optipatcher_asi = Some(addons.join("OptiPatcher.asi"));
    plan.driver_files = vec![DriverFileInput {
        api: AmdDriverApi::Dx12,
        version: "1".into(),
        path: addons.join("amdxcffx64.dll"),
    }];
    plan
}

fn full_install(w: &World) {
    let plan = full_plan(w);
    w.installer()
        .install(&mut w.game(), &plan, &mut |_| {})
        .unwrap();
}

/// A newer release: changed files, one gone, one new.
fn newer_release(w: &World) {
    put(&w.release.join("OptiScaler.dll"), b"OPTI-v2");
    put(&w.release.join("libxess.dll"), b"OPTI-XESS-v2");
    put(
        &w.release.join("OptiScaler/nvngx_dlss.dll"),
        b"OPTI-DLSS-v2",
    );
    fs::remove_file(w.release.join("amd_fidelityfx_dx12.dll")).unwrap();
    put(&w.release.join("OptiScaler/new.dll"), b"NEW-IN-v2");
}

#[test]
fn a_crash_during_an_install() {
    crash_everywhere("install", &|_| {}, &install_ok);
}

#[test]
fn a_crash_during_an_install_with_every_add_on() {
    crash_everywhere("install with add-ons", &|_| {}, &full_install);
}

#[test]
fn a_crash_during_an_update() {
    crash_everywhere(
        "update",
        &|w| {
            install_ok(w);
            newer_release(w);
        },
        &install_ok,
    );
}

#[test]
fn a_crash_during_an_add_on_added_later() {
    crash_everywhere("add-on", &install_ok, &|w| {
        let dll = w.build("amd_fidelityfx_upscaler_dx12.dll", b"INT8").path;
        w.installer()
            .install_int8_community(&mut w.game(), &dll, "4.0")
            .unwrap();
        let asi = w.build("OptiPatcher.asi", b"PATCHER").path;
        w.installer().install_optipatcher(&w.game(), &asi).unwrap();
    });
}

#[test]
fn a_crash_during_a_removal() {
    crash_everywhere("removal", &full_install, &|w| {
        w.remove();
    });
}

#[test]
fn a_crash_during_a_swap() {
    crash_everywhere("swap", &|_| {}, &|w| {
        w.swap("nvngx_dlss.dll", b"NEW-DLSS");
        w.swap("nvngx_dlss.dll", b"NEWER-DLSS");
    });
}

#[test]
fn a_crash_during_an_undo() {
    crash_everywhere("undo", &|w| w.swap("nvngx_dlss.dll", b"NEW-DLSS"), &|w| {
        w.undo("nvngx_dlss.dll")
    });
}

#[test]
fn a_crash_during_the_fsr4_setup_and_its_undo() {
    crash_everywhere("fsr4 setup", &|_| {}, &|w| w.fsr4_apply().unwrap());
    crash_everywhere("fsr4 undo", &|w| w.fsr4_apply().unwrap(), &|w| {
        w.fsr4_undo()
    });
}

#[test]
fn a_crash_while_a_swap_and_an_install_meet() {
    let swapped = |w: &World| w.swap("libxess.dll", b"NEW-XESS");
    crash_everywhere("install over a swap", &swapped, &install_ok);
    let both = |w: &World| {
        w.swap("libxess.dll", b"NEW-XESS");
        install_ok(w);
    };
    crash_everywhere("undo under an install", &both, &|w| w.undo("libxess.dll"));
    crash_everywhere("removal over a swap", &both, &|w| {
        w.remove();
    });
}

/// Recovery can itself be stopped, at any point, and run again.
#[test]
fn a_crash_during_recovery() {
    let nothing = |_: &World| {};
    let outdated = |w: &World| {
        install_ok(w);
        newer_release(w);
    };
    let cases: [(&str, Step, Step); 2] = [
        ("install", &nothing, &full_install),
        ("update", &outdated, &install_ok),
    ];
    for (name, setup, op) in cases {
        let total = {
            let w = with_originals();
            setup(&w);
            fault::count(|| op(&w))
        };
        // Every third point of the operation, and the last one, with every point of the
        // recovery that follows; all of them with UM_ALL_CRASH_POINTS set, which takes
        // some minutes.
        let all = std::env::var_os("UM_ALL_CRASH_POINTS").is_some();
        let first: Vec<usize> = (0..total)
            .filter(|at| all || at % 3 == 0 || at + 1 == total)
            .collect();
        let runs: usize = on_every_core(|worker, of| {
            let mut runs = 0;
            for &at in first.iter().skip(worker).step_by(of) {
                for again in 0.. {
                    let w = shared_with_originals();
                    let pristine = tree(&w.game_dir);
                    setup(&w);
                    fault::crash_at(at, || op(&w));
                    let finished = fault::crash_at(again, || {
                        w.installer().recover_incomplete_install(&w.game_dir);
                    })
                    .is_some();
                    runs += 1;
                    take_everything_out(&w, After::Repair);
                    assert_eq!(
                        leftover_free(tree(&w.game_dir)),
                        pristine,
                        "{name} stopped at {at}, recovery stopped at {again}"
                    );
                    if finished {
                        break;
                    }
                }
            }
            runs
        })
        .into_iter()
        .sum();
        eprintln!("recovery after a stopped {name}: {runs} pairs of crash points");
    }
}

#[test]
fn a_record_that_cannot_be_saved_stops_the_write() {
    // Every operation of an install failing in turn, the manifest saves among them.
    let ops = {
        let w = with_originals();
        fault::count(|| full_install(&w))
    };
    for at in 0..ops {
        let w = with_originals();
        let pristine = tree(&w.game_dir);
        let plan = full_plan(&w);
        let result = fault::fail_at(at, || {
            w.installer().install(&mut w.game(), &plan, &mut |_| {})
        });
        if result.is_err() {
            assert_eq!(
                leftover_free(tree(&w.game_dir)),
                pristine,
                "operation {at} failed"
            );
        } else {
            take_everything_out(&w, After::Remove);
            assert_eq!(tree(&w.game_dir), pristine, "operation {at} failed");
        }
    }
    eprintln!("install: {ops} operations failed one at a time");
}

// ── Review: ownership calls with little to go on ────────────────────────────

/// Whether these bytes are still somewhere: in the game, in its leftovers or in the store.
fn still_there(w: &World, bytes: &[u8]) -> bool {
    let mut found = false;
    for root in [w.root.clone(), crate::paths::root()] {
        crate::components::walk::for_each_file(&root, false, |p| {
            found |= fs::read(p).is_ok_and(|b| b == bytes);
            true
        });
    }
    found
}

/// An old record has no hashes. What a game update then wrote over a file it lists must
/// not be lost to installing again.
#[test]
fn updating_an_old_record_keeps_what_the_game_wrote_since() {
    let w = World::new();
    put(&w.game_dir.join("libxess.dll"), b"GAME-XESS");
    let store = w.store();
    store
        .backup_file(&w.game_dir, &w.game_dir, "libxess.dll", None)
        .unwrap();
    put(&w.game_dir.join("libxess.dll"), b"GAME-XESS-PATCHED");
    let old = crate::models::InstallationManifest {
        operation_status: "committed".into(),
        injection_method: "dxgi.dll".into(),
        installed_game_directory: Some(w.game_dir.to_string_lossy().into_owned()),
        installed_files: vec!["libxess.dll".into()],
        backed_up_files: vec!["libxess.dll".into()],
        ..Default::default()
    };
    store.save_manifest(&w.game_dir, &old).unwrap();
    w.install().unwrap();
    assert!(still_there(&w, b"GAME-XESS-PATCHED"));
}

/// The record is gone, the stored original is not, and OptiScaler is visibly in the
/// folder: the file there is not to replace the original in the store.
#[test]
fn a_lost_record_does_not_turn_optiscalers_file_into_the_original() {
    let w = World::new();
    put(&w.game_dir.join("dxgi.dll"), b"GAME-DXGI");
    w.store()
        .backup_file(&w.game_dir, &w.game_dir, "dxgi.dll", None)
        .unwrap();
    put(&w.game_dir.join("dxgi.dll"), b"OPTI-OF-AN-UNKNOWN-RELEASE");
    put(&w.game_dir.join("OptiScaler.ini"), INI.as_bytes());
    w.install().unwrap();
    w.remove();
    assert_eq!(read(&w, "dxgi.dll"), "GAME-DXGI");
    assert!(still_there(&w, b"OPTI-OF-AN-UNKNOWN-RELEASE"));
}

/// A second swap stopped anywhere, then a game update, then a third swap: the game's
/// newer file is never the one that gets lost.
#[test]
fn a_swap_over_an_unfinished_one_loses_nothing_the_game_wrote() {
    for at in 0.. {
        let w = World::new();
        put(&w.game_dir.join("nvngx_dlss.dll"), b"GAME-DLSS");
        w.swap("nvngx_dlss.dll", b"BUILD-1");
        let finished = fault::crash_at(at, || w.swap("nvngx_dlss.dll", b"BUILD-2")).is_some();
        put(&w.game_dir.join("nvngx_dlss.dll"), b"GAME-PATCHED");
        w.swap("nvngx_dlss.dll", b"BUILD-3");
        assert!(still_there(&w, b"GAME-PATCHED"), "stopped at {at}");
        if finished {
            break;
        }
    }
}

#[test]
fn undoing_an_unfinished_swap_keeps_a_file_it_cannot_vouch_for() {
    for at in 0.. {
        let w = World::new();
        put(&w.game_dir.join("nvngx_dlss.dll"), b"GAME-DLSS");
        w.swap("nvngx_dlss.dll", b"BUILD-1");
        let finished = fault::crash_at(at, || w.swap("nvngx_dlss.dll", b"BUILD-2")).is_some();
        put(&w.game_dir.join("nvngx_dlss.dll"), b"GAME-PATCHED");
        let record = w.slot("nvngx_dlss.dll", &[""]).swapped.unwrap();
        let undone = w.swaps().revert(&w.game(), &record, false).is_ok();
        assert!(
            still_there(&w, b"GAME-PATCHED"),
            "stopped at {at}, {undone}"
        );
        if finished {
            break;
        }
    }
}

/// The new original was stored but the record not yet saved; the game's files were then
/// checked and the first original came back. Undo must not put the newer one over it.
#[test]
fn undo_leaves_a_file_that_is_already_the_recorded_original() {
    let w = World::new();
    put(&w.game_dir.join("nvngx_dlss.dll"), b"GAME-DLSS");
    w.swap("nvngx_dlss.dll", b"BUILD-1");
    let record = w.slot("nvngx_dlss.dll", &[""]).swapped.unwrap();
    let stored = w
        .store()
        .files_dir(&w.game_dir)
        .join(&record.copies[0].backup_relative);
    put(&stored, b"GAME-PATCHED");
    put(&w.game_dir.join("nvngx_dlss.dll"), b"GAME-DLSS");
    w.undo("nvngx_dlss.dll");
    assert_eq!(read(&w, "nvngx_dlss.dll"), "GAME-DLSS");
    assert!(still_there(&w, b"GAME-PATCHED"));
}

// ── A forced undo, and records dropped with originals behind them ───────────

/// Whether the leftovers folder of the game holds these bytes.
fn in_leftovers(w: &World, bytes: &[u8]) -> bool {
    let mut found = false;
    let dir = super::ownership::leftovers_dir(&w.game_dir);
    crate::components::walk::for_each_file(&dir, false, |p| {
        found |= fs::read(p).is_ok_and(|b| b == bytes);
        true
    });
    found
}

#[test]
fn a_forced_undo_keeps_a_copy_of_the_changed_file() {
    let w = World::new();
    put(&w.game_dir.join("nvngx_dlss.dll"), b"GAME-DLSS");
    w.swap("nvngx_dlss.dll", b"BUILD");
    put(&w.game_dir.join("nvngx_dlss.dll"), b"GAME-PATCHED");
    let record = w.slot("nvngx_dlss.dll", &[""]).swapped.unwrap();
    let kept = w.swaps().revert(&w.game(), &record, true).unwrap();
    assert_eq!(read(&w, "nvngx_dlss.dll"), "GAME-DLSS");
    assert_eq!(kept.len(), 1);
    assert_eq!(fs::read(&kept[0]).unwrap(), b"GAME-PATCHED");
}

#[test]
fn a_plain_undo_keeps_no_copy() {
    let w = World::new();
    put(&w.game_dir.join("nvngx_dlss.dll"), b"GAME-DLSS");
    w.swap("nvngx_dlss.dll", b"BUILD");
    let record = w.slot("nvngx_dlss.dll", &[""]).swapped.unwrap();
    assert!(
        w.swaps()
            .revert(&w.game(), &record, false)
            .unwrap()
            .is_empty()
    );
    assert!(!super::ownership::leftovers_dir(&w.game_dir).exists());
}

#[test]
fn a_forced_fsr4_undo_keeps_copies_of_changed_files() {
    let w = World::new();
    put(&w.game_dir.join("amd_fidelityfx_dx12.dll"), b"GAME-FFX");
    w.fsr4_apply().unwrap();
    put(
        &w.game_dir.join("amd_fidelityfx_dx12.dll"),
        b"GAME-FFX-PATCHED",
    );
    // One the setup added, and something else has written since.
    let added = w.game_dir.join("amd_fidelityfx_framegeneration_dx12.dll");
    put(&added, b"GAME-FG-NEW");
    let kept = w.fsr4().revert(&w.game(), true).unwrap();
    assert_eq!(kept.len(), 2);
    assert!(in_leftovers(&w, b"GAME-FFX-PATCHED"));
    assert!(in_leftovers(&w, b"GAME-FG-NEW"));
    assert_eq!(read(&w, "amd_fidelityfx_dx12.dll"), "GAME-FFX");
    assert!(!added.exists());
}

#[test]
fn a_swap_whose_file_is_gone_leaves_its_original_where_it_can_be_found() {
    let w = World::new();
    put(&w.game_dir.join("nvngx_dlss.dll"), b"GAME-DLSS");
    w.swap("nvngx_dlss.dll", b"BUILD");
    fs::remove_file(w.game_dir.join("nvngx_dlss.dll")).unwrap();
    assert_eq!(w.swaps().forget_stale_swaps(&w.game()).unwrap(), 1);
    assert!(in_leftovers(&w, b"GAME-DLSS"));
}

#[test]
fn an_fsr4_setup_whose_files_are_gone_leaves_its_originals_where_they_can_be_found() {
    let w = World::new();
    put(&w.game_dir.join("amd_fidelityfx_dx12.dll"), b"GAME-FFX");
    w.fsr4_apply().unwrap();
    fs::remove_file(w.game_dir.join("amd_fidelityfx_dx12.dll")).unwrap();
    fs::remove_file(w.game_dir.join("amd_fidelityfx_framegeneration_dx12.dll")).unwrap();
    assert!(w.fsr4().forget_stale(&w.game()));
    assert!(in_leftovers(&w, b"GAME-FFX"));
}

#[test]
fn forgetting_a_patched_swap_leaves_its_original_where_it_can_be_found() {
    let w = World::new();
    put(&w.game_dir.join("nvngx_dlss.dll"), b"GAME-DLSS");
    w.swap("nvngx_dlss.dll", b"BUILD");
    put(&w.game_dir.join("nvngx_dlss.dll"), b"GAME-PATCHED");
    let record = w.slot("nvngx_dlss.dll", &[""]).swapped.unwrap();
    w.swaps().revert_what_remains(&w.game(), &record).unwrap();
    assert!(in_leftovers(&w, b"GAME-DLSS"));
}

// ── An archive unpacked by hand ─────────────────────────────────────────────

const MARKER: &str = "!! EXTRACT ALL FILES TO GAME FOLDER !!";
const ARCHIVE_LICENSES: [&str; 2] = ["XeSS_LICENSE.txt", "FidelityFX_v1_LICENSE.md"];

/// OptiScaler's files copied into the game by hand, from a release the app does not have.
fn unpacked_by_hand(w: &World) {
    put(&w.game_dir.join("dxgi.dll"), b"OPTI-v1");
    put(&w.game_dir.join("OptiScaler.ini"), INI.as_bytes());
    put(&w.game_dir.join(MARKER), b"");
    for name in ARCHIVE_LICENSES {
        put(
            &w.game_dir.join("Licenses").join(name),
            b"another release's text",
        );
    }
    put(&w.game_dir.join("Licenses/game.txt"), b"the game's");
}

/// The empty file the cache holds must not make every empty file of a game OptiScaler's.
#[test]
fn an_empty_file_of_the_games_is_left_alone() {
    let w = World::new();
    put(&w.release.join(MARKER), b"");
    put(
        &crate::paths::cache()
            .join("OptiScaler/nightly")
            .join(MARKER),
        b"",
    );
    put(&w.game_dir.join("portable.txt"), b"");
    put(&w.game_dir.join("dxgi.dll"), b"OPTI-v1");
    put(&w.game_dir.join("OptiScaler.ini"), INI.as_bytes());
    w.install().unwrap();
    w.remove();
    assert!(w.game_dir.join("portable.txt").is_file());
}

#[test]
fn removal_takes_the_marker_and_names_what_it_cannot_be_sure_of() {
    let w = World::new();
    unpacked_by_hand(&w);
    w.install().unwrap();
    let report = w.remove();
    assert!(!w.game_dir.join(MARKER).exists());
    for name in ARCHIVE_LICENSES {
        assert!(w.game_dir.join("Licenses").join(name).is_file());
        let listed = format!("Licenses/{name}");
        assert!(report.uncertain.contains(&listed), "{:?}", report.uncertain);
    }
    assert!(report.check_files);
    assert!(!report.uncertain.iter().any(|u| u.ends_with("game.txt")));
    assert_eq!(read(&w, "Licenses/game.txt"), "the game's");
}

/// The same names in a game nothing shows OptiScaler was unpacked into are the game's.
#[test]
fn a_games_own_licenses_are_not_named() {
    let w = World::new();
    put(&w.game_dir.join("Licenses/XeSS_LICENSE.txt"), b"the game's");
    w.install().unwrap();
    let report = w.remove();
    assert!(report.uncertain.is_empty(), "{:?}", report.uncertain);
    assert_eq!(read(&w, "Licenses/XeSS_LICENSE.txt"), "the game's");
}
