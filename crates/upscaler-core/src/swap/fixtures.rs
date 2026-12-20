// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Shared test setup for the swap and storage tests: a scratch app-data folder, a game
//! folder, and PE files of known versions.

use super::dll::{DllSwapService, SwapBuild, SwapSlot};
use crate::models::{DetectedComponent, Game};
use crate::paths::ScopedAppData;
use crate::pe::test_data::{TEST_AMD64, build_pe};
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

pub struct Env {
    pub game_dir: PathBuf,
    pub game: Game,
    pub tmp: TempDir,
    pub _app: ScopedAppData,
}

impl Env {
    pub fn new() -> Self {
        let app = ScopedAppData::new();
        let tmp = TempDir::new().unwrap();
        let game_dir = tmp.path().join("game");
        fs::create_dir_all(&game_dir).unwrap();
        let game = Game {
            name: "Test Game".into(),
            install_path: game_dir.to_string_lossy().into_owned(),
            ..Game::default()
        };
        Self {
            game_dir,
            game,
            tmp,
            _app: app,
        }
    }

    pub fn service(&self) -> DllSwapService {
        DllSwapService::new().unwrap()
    }

    /// A DLL of the given version in the game folder.
    pub fn game_dll(&self, name: &str, version: &str) -> PathBuf {
        put(&self.game_dir, name, version)
    }

    pub fn component(&self, name: &str, version: &str) -> DetectedComponent {
        DetectedComponent {
            file_name: name.into(),
            version: Some(version.into()),
            relative_path: name.into(),
            ..DetectedComponent::default()
        }
    }

    /// The same DLL in a subdirectory, as an Unreal title carries one under Engine/Binaries.
    pub fn nested(&self, name: &str, version: &str, sub: &str) -> DetectedComponent {
        put(&self.game_dir.join(sub), name, version);
        let mut c = self.component(name, version);
        c.relative_path = format!("{sub}/{name}");
        c
    }

    pub fn build(&self, name: &str, version: &str) -> SwapBuild {
        let dir = self.tmp.path().join(format!("lib-{version}"));
        SwapBuild {
            file_name: name.into(),
            version: version.into(),
            path: put(&dir, name, version),
            source_label: "imported".into(),
        }
    }

    pub fn slot(&self, svc: &DllSwapService, name: &str) -> SwapSlot {
        let mut slots = svc.slots(&self.game);
        slots.retain(|s| s.file_name.eq_ignore_ascii_case(name));
        assert_eq!(slots.len(), 1, "expected one slot for {name}");
        slots.remove(0)
    }
}

pub fn put(dir: &Path, name: &str, version: &str) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, build_pe(TEST_AMD64, Some(version), false)).unwrap();
    path
}

pub fn file_version(path: &Path) -> String {
    crate::pe::inspect(path)
        .unwrap()
        .file_version
        .unwrap_or_else(|| "none".into())
}
