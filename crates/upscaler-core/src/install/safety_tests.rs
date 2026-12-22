// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! What must hold for the files of a game whatever happens: after removing or undoing, the
//! folder is compared by contents (and, on Unix, mode) with what it was before.

use super::*;
use crate::backup::BackupStore;
use crate::fsutil::fault;
use crate::hash;
use crate::models::Game;
use crate::swap::dll::{DllSwapService, SwapBuild, SwapCopy, SwapSlot, SwapVerdict};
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
