// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Where in a game OptiScaler goes, and which files are known to be its: the lists and
//! `DetermineInstallDirectory` / `DetectCorrectInstallDirectory` / `IsUnrealShippingPath`
//! of Services/GameInstallationService.cs.

use crate::components::walk;
use crate::models::Game;
use std::fs;
use std::path::{Path, PathBuf};

/// Files OptiScaler or its add-ons put in a game folder (relative, `/` separated; the
/// path code accepts either slash). Entries ending in `/` are folders.
///
/// Used to spot residue of an install that was never removed, and by the legacy uninstall
/// for installs from before manifests. The injection DLLs (dxgi.dll and friends) are
/// deliberately not here: a game may ship them.
pub const KNOWN_ARTIFACTS: &[&str] = &[
    // OptiScaler core
    "OptiScaler.ini",
    "OptiScaler.log",
    "OptiScaler.dll",
    "setup_linux.sh",
    "setup_windows.bat",
    "D3D12_Optiscaler/",
    "Licenses/",
    "!! README_EXTRACT ALL FILES TO GAME FOLDER !!.txt",
    // Fakenvapi
    "nvapi64.dll",
    "fakenvapi.ini",
    "fakenvapi.log",
    "fakenvapi.dll",
    // NukemFG
    "dlssg_to_fsr3_amd_is_better.dll",
    // FSR 4 INT8 mod
    "amd_fidelityfx_upscaler_dx12.dll",
    // Custom FSR 4.x driver DLL (user-supplied; installed next to the game exe)
    "amdxcffx64.dll",
    // OptiPatcher: both places OptiScaler has looked for plugins, so the one a previous
    // version of this app wrote is cleaned up too.
    "plugins/OptiPatcher.asi",
    "OptiScaler/plugins/OptiPatcher.asi",
    // Nukem's, where a release with an OptiScaler subfolder reads it from.
    "OptiScaler/dlssg_to_fsr3_amd_is_better.dll",
];

/// The folders OptiScaler creates. `plugins` is also a folder games use for their own.
pub const KNOWN_DIRECTORIES: &[&str] = &["D3D12_Optiscaler", "Licenses", "plugins"];

/// Sensitive files that OptiScaler may place in the game folder but that could also be
/// native game files. The UI offers them as opt-in checkboxes.
pub const SENSITIVE_ARTIFACTS: &[&str] = &[
    "amd_fidelityfx_dx12.dll",
    "amd_fidelityfx_framegeneration_dx12.dll",
    "amd_fidelityfx_vk.dll",
    "dxgi.dll",
    "libxell.dll",
    "libxess.dll",
    "libxess_dx11.dll",
    "libxess_fg.dll",
];

/// Files whose state is recorded before an install, as `PreInstallKeyFiles`.
pub(crate) const CRITICAL_FILES: &[&str] = &[
    "dxgi.dll",
    "version.dll",
    "winmm.dll",
    "nvngx.dll",
    "nvngx_dlssg.dll",
    "libxess.dll",
];

/// Whether an executable sits under Unreal Engine's shipping layout,
/// `<Project>/Binaries/Win64`.
///
/// Compares path segments rather than a literal string: enumeration returns `\` on Windows
/// and `/` on Linux, and a path can arrive in Windows form while running on Linux (game
/// manifests inside a Proton prefix).
pub fn is_unreal_shipping_path(exe_path: &str) -> bool {
    let parts: Vec<&str> = exe_path
        .split(['/', '\\'])
        .filter(|p| !p.is_empty())
        .collect();
    parts.len() >= 3
        && parts[parts.len() - 2].eq_ignore_ascii_case("Win64")
        && parts[parts.len() - 3].eq_ignore_ascii_case("Binaries")
}

/// The fallback directory for uninstalls of installs older than the manifest: the UE
/// `Phoenix/Binaries/Win64` layout, then the generic `Binaries/Win64`, else `base_dir`.
pub fn detect_correct_install_directory(base_dir: &Path) -> PathBuf {
    let phoenix = base_dir.join("Phoenix").join("Binaries").join("Win64");
    if phoenix.is_dir() {
        return phoenix;
    }
    let binaries = base_dir.join("Binaries").join("Win64");
    if binaries.is_dir() {
        return binaries;
    }
    base_dir.to_path_buf()
}

fn letters(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Determines the directory OptiScaler belongs in for a game: next to the main executable.
/// `None` when the game has neither an install folder nor an executable on disk.
pub fn determine_install_directory(game: &Game) -> Option<PathBuf> {
    let install = Path::new(&game.install_path);
    let exe = Path::new(&game.executable_path);
    let known_exe_dir = || {
        (!game.executable_path.is_empty() && exe.is_file())
            .then(|| exe.parent().map(Path::to_path_buf))
            .flatten()
    };

    if game.install_path.is_empty() || !install.is_dir() {
        return known_exe_dir();
    }

    // Rule 1: the folder of the main .exe; scan to find it.
    let mut all_exes: Vec<PathBuf> = Vec::new();
    walk::for_each_file(install, false, |p| {
        if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
            all_exes.push(p.to_path_buf());
        }
        true
    });

    // Rule 2: Unreal Engine ships its real executables under <Project>/Binaries/Win64.
    // When any exist, only they are candidates: an engine-mandated layout beats the
    // name/size/DLL heuristics below, which a launcher stub in the root can sway.
    let is_ue = |p: &PathBuf| is_unreal_shipping_path(&p.to_string_lossy());
    let unreal: Vec<PathBuf> = all_exes.iter().filter(|p| is_ue(p)).cloned().collect();
    if unreal.len() == 1 {
        return unreal[0].parent().map(Path::to_path_buf);
    }
    if unreal.len() > 1 {
        all_exes = unreal;
    }

    let best_match_dir: Option<PathBuf>;
    if !all_exes.is_empty() {
        let mut best_score = -1i32;
        let mut best_exe: Option<&PathBuf> = None;
        let game_letters = letters(&game.name).to_lowercase();

        for exe_path in &all_exes {
            let file_name = exe_path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let lower = file_name.to_lowercase();
            // Filter out known non-game executables.
            if [
                "crash",
                "redist",
                "setup",
                "launcher",
                "unrealcefsubprocess",
                "prerequisites",
            ]
            .iter()
            .any(|bad| lower.contains(bad))
            {
                continue;
            }

            let mut score = 0;
            let exe_letters = letters(&file_name).to_lowercase();
            if !exe_letters.is_empty()
                && !game_letters.is_empty()
                && (exe_letters.contains(&game_letters) || game_letters.contains(&exe_letters))
            {
                score += 15;
            }
            if is_ue(exe_path) {
                score += 5;
            }
            // Main game executables are usually decently sized (> 5MB).
            match fs::metadata(exe_path) {
                Ok(m) if m.len() > 5 * 1024 * 1024 => score += 10,
                Ok(_) => {}
                Err(e) => crate::log!(
                    "[Install] Could not read file info for '{}': {e}",
                    exe_path.display()
                ),
            }
            if let Some(dir) = exe_path.parent() {
                match fs::read_dir(dir) {
                    Ok(entries) => {
                        let scaling_dll_nearby = entries.flatten().any(|e| {
                            let name = e.file_name().to_string_lossy().to_lowercase();
                            name.ends_with(".dll")
                                && ["amd", "fsr", "nvngx", "dlss", "sl.interposer", "xess"]
                                    .iter()
                                    .any(|k| name.contains(k))
                        });
                        if scaling_dll_nearby {
                            score += 25; // High confidence if scaling DLLs are nearby.
                        }
                    }
                    Err(e) => crate::log!(
                        "[Install] Could not enumerate DLLs in '{}': {e}",
                        dir.display()
                    ),
                }
            }

            if score > best_score {
                best_score = score;
                best_exe = Some(exe_path);
            }
        }

        let by_name = best_exe.and_then(|e| e.parent().map(Path::to_path_buf));

        // Fallback: no match by name, so the known executable path.
        best_match_dir = by_name.or_else(|| {
            known_exe_dir().or_else(|| {
                let binaries: Vec<&PathBuf> = all_exes.iter().filter(|p| is_ue(p)).collect();
                (binaries.len() == 1)
                    .then(|| binaries[0].parent().map(Path::to_path_buf))
                    .flatten()
            })
        });
    } else {
        best_match_dir = known_exe_dir();
    }

    match best_match_dir {
        Some(dir) if dir.is_dir() => Some(dir),
        // Fall back to the main install path, if nothing else works.
        _ => Some(install.to_path_buf()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_unreal_shipping_paths_on_either_separator() {
        for (path, expected) in [
            (
                "/games/MyGame/MyGame/Binaries/Win64/MyGame-Win64-Shipping.exe",
                true,
            ),
            (
                r"C:\games\MyGame\MyGame\Binaries\Win64\MyGame-Win64-Shipping.exe",
                true,
            ),
            (
                "/games/MyGame/Phoenix/Binaries/Win64/Phoenix-Win64-Shipping.exe",
                true,
            ),
            ("/games/MyGame/MyGame.exe", false),
            ("/games/MyGame/Binaries/Win32/Game.exe", false),
            ("/games/MyGame/Engine/Binaries/Win64/deeper/Tool.exe", false),
        ] {
            assert_eq!(is_unreal_shipping_path(path), expected, "{path}");
        }
    }

    fn put(root: &Path, rel: &str, len: usize) -> PathBuf {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, vec![0u8; len]).unwrap();
        p
    }

    fn game(root: &Path, name: &str) -> Game {
        Game {
            name: name.into(),
            install_path: root.to_string_lossy().into_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn a_single_unreal_executable_decides_it() {
        let d = tempfile::tempdir().unwrap();
        put(d.path(), "Launcher.exe", 10);
        put(d.path(), "Game/Binaries/Win64/Game-Win64-Shipping.exe", 10);
        assert_eq!(
            determine_install_directory(&game(d.path(), "Game")).unwrap(),
            d.path().join("Game/Binaries/Win64")
        );
    }

    #[test]
    fn the_executable_named_like_the_game_wins_and_launchers_are_skipped() {
        let d = tempfile::tempdir().unwrap();
        put(d.path(), "Launcher.exe", 10);
        put(d.path(), "UnityCrashHandler.exe", 10);
        put(d.path(), "bin/Elden Ring.exe", 10);
        put(d.path(), "tools/other.exe", 10);
        assert_eq!(
            determine_install_directory(&game(d.path(), "ELDEN RING")).unwrap(),
            d.path().join("bin")
        );
    }

    #[test]
    fn nothing_found_falls_back_to_the_install_path_or_the_exe_folder() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            determine_install_directory(&game(d.path(), "X")).unwrap(),
            d.path()
        );
        let missing = Game {
            install_path: d.path().join("gone").to_string_lossy().into_owned(),
            executable_path: put(d.path(), "run/x.exe", 1).to_string_lossy().into_owned(),
            ..Default::default()
        };
        assert_eq!(
            determine_install_directory(&missing).unwrap(),
            d.path().join("run")
        );
        assert!(determine_install_directory(&Game::default()).is_none());
    }

    #[test]
    fn the_legacy_fallback_finds_the_unreal_layout() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(detect_correct_install_directory(d.path()), d.path());
        fs::create_dir_all(d.path().join("Binaries/Win64")).unwrap();
        assert_eq!(
            detect_correct_install_directory(d.path()),
            d.path().join("Binaries/Win64")
        );
        fs::create_dir_all(d.path().join("Phoenix/Binaries/Win64")).unwrap();
        assert_eq!(
            detect_correct_install_directory(d.path()),
            d.path().join("Phoenix/Binaries/Win64")
        );
    }
}
