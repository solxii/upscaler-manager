// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces `GameScannerService.ScanCustomFolder`: every sub-folder of a user-chosen
//! folder is a game, represented by its first plausible `.exe` (up to 3 levels down).

use crate::models::{Game, GamePlatform};
use std::path::{Path, PathBuf};

const MAX_DEPTH: usize = 3;

pub fn scan_custom_folder(root: &Path) -> Vec<Game> {
    let Ok(entries) = std::fs::read_dir(root) else {
        if !root.exists() {
            crate::log!("[Scanner] Custom folder does not exist: {}", root.display());
        } else {
            crate::log!(
                "[Scanner] Error accessing custom folder '{}'",
                root.display()
            );
        }
        return Vec::new();
    };
    let mut folders: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    folders.sort();

    let mut games = Vec::new();
    for folder in folders {
        let name = folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut exes = Vec::new();
        collect_exes(&folder, 0, &mut exes);
        // Only the first valid exe per game folder, to avoid duplicates.
        let Some(exe) = exes.into_iter().find(|e| is_game_exe(e)) else {
            continue;
        };
        crate::log!(
            "[Scanner] Found custom game: {name} ({})",
            exe.file_name().unwrap_or_default().to_string_lossy()
        );
        games.push(Game {
            app_id: format!("Custom_{name}"),
            name,
            executable_path: exe.to_string_lossy().into_owned(),
            install_path: folder.to_string_lossy().into_owned(),
            platform: GamePlatform::Custom,
            ..Game::default()
        });
    }
    games
}

/// `.exe` files of a folder first, then of its sub-folders, each level sorted by name.
fn collect_exes(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    out.extend(
        paths
            .iter()
            .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")))
            .cloned(),
    );
    if depth < MAX_DEPTH {
        for sub in paths.iter().filter(|p| p.is_dir()) {
            collect_exes(sub, depth + 1, out);
        }
    }
}

/// Skips common non-game executables (installers, crash reporters, launchers).
fn is_game_exe(exe: &Path) -> bool {
    let stem = exe
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    !(stem.contains("unins")
        || stem.contains("setup")
        || stem.contains("installer")
        || stem.contains("crash")
        || (stem.contains("launcher") && !stem.contains("game")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    }

    #[test]
    fn picks_the_first_real_exe_per_folder_and_skips_helpers() {
        let d = tempfile::tempdir().unwrap();
        touch(&d.path().join("Alpha/unins000.exe"));
        touch(&d.path().join("Alpha/bin/alpha.exe"));
        touch(&d.path().join("Beta/Launcher.exe"));
        touch(&d.path().join("Gamma/gamelauncher.exe"));
        touch(&d.path().join("Deep/a/b/c/d/deep.exe"));
        touch(&d.path().join("loose.exe"));

        let games = scan_custom_folder(d.path());

        let found: Vec<_> = games
            .iter()
            .map(|g| (g.name.as_str(), g.executable_path.ends_with("alpha.exe")))
            .collect();
        assert_eq!(found, [("Alpha", true), ("Gamma", false)]);
    }

    #[test]
    fn a_missing_folder_gives_nothing() {
        let d = tempfile::tempdir().unwrap();
        assert!(scan_custom_folder(&d.path().join("nope")).is_empty());
    }
}
