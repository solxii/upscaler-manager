// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/AntiCheat.cs: which kernel-level anti-cheat a game ships, if any.
//! OptiScaler and replacement DLLs change what a game loads, which is exactly what these
//! catch, so a game that carries one is flagged before anything is installed into it.
//!
//! The file list follows Optiscaler-Client-Next's AntiCheatHelper; the Steam install
//! script check is the same idea, for anti-cheats whose files arrive later.

use std::path::Path;

const EASY_ANTI_CHEAT: &str = "Easy Anti-Cheat";
const BATTLEYE: &str = "BattlEye";
const DENUVO_ANTI_CHEAT: &str = "Denuvo Anti-Cheat";

const MARKERS: &[(&str, &str)] = &[
    ("start_protected_game.exe", EASY_ANTI_CHEAT),
    ("EasyAntiCheat_EOS.exe", EASY_ANTI_CHEAT),
    ("EasyAntiCheat_EOS_Setup.exe", EASY_ANTI_CHEAT),
    ("EasyAntiCheat_x64.dll", EASY_ANTI_CHEAT),
    ("EasyAntiCheat_Setup.exe", EASY_ANTI_CHEAT),
    ("BEService.exe", BATTLEYE),
    ("BEService_x64.exe", BATTLEYE),
    ("BEClient_x64.dll", BATTLEYE),
    ("AntiCheatInstaller.exe", DENUVO_ANTI_CHEAT),
    ("Elytra-Setup.msi", DENUVO_ANTI_CHEAT),
];

/// The file names that mark a game, for the analyzer's one pass over its folder.
pub fn marker_files() -> impl Iterator<Item = &'static str> {
    MARKERS.iter().map(|(file, _)| *file)
}

/// The anti-cheat named by any of these file names (paths allowed), or `None`.
pub fn from_files<I, S>(file_names: I) -> Option<&'static str>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    file_names.into_iter().find_map(|name| {
        let name = name.as_ref();
        let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
        MARKERS
            .iter()
            .find(|(file, _)| file.eq_ignore_ascii_case(base))
            .map(|(_, found)| *found)
    })
}

/// The anti-cheat a Steam install script (`*.vdf`) in the game's root declares, or
/// `None`. Steam installs some anti-cheats on first launch, so their files are not on
/// disk until then, but the script that installs them is.
pub fn from_steam_install_scripts(root: &Path) -> Option<&'static str> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) => {
            crate::log!(
                "[AntiCheat] Could not read install scripts in '{}': {e}",
                root.display()
            );
            return None;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_vdf = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("vdf"));
        if !is_vdf {
            continue;
        }
        let text = match std::fs::read(&path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).to_lowercase(),
            Err(e) => {
                crate::log!(
                    "[AntiCheat] Could not read install scripts in '{}': {e}",
                    root.display()
                );
                return None;
            }
        };
        if text.contains("battleye") {
            return Some(BATTLEYE);
        }
        if text.contains("easyanticheat") || text.contains("easy anti-cheat") {
            return Some(EASY_ANTI_CHEAT);
        }
        if text.contains("anticheat") || text.contains("anti-cheat") {
            return Some("an anti-cheat");
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_file_name_names_it() {
        for (file, expected) in [
            ("start_protected_game.exe", "Easy Anti-Cheat"),
            ("easyanticheat_x64.dll", "Easy Anti-Cheat"),
            ("BEService_x64.exe", "BattlEye"),
            ("AntiCheatInstaller.exe", "Denuvo Anti-Cheat"),
        ] {
            let found = from_files(["Binaries/Win64/game.exe".to_string(), format!("x/{file}")]);
            assert_eq!(found, Some(expected), "{file}");
        }
    }

    #[test]
    fn an_ordinary_game_has_none() {
        assert_eq!(from_files(["game.exe", "nvngx_dlss.dll"]), None);
    }

    #[test]
    fn a_steam_script_declares_one_that_is_not_on_disk_yet() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("installscript.vdf"),
            "\"InstallScript\"\n{\n  \"Run Process\"\n  {\n    \"BattlEye\"\n    {\n      \"process 1\" \"%INSTALLDIR%\\\\BattlEye\\\\Install_BattlEye.bat\"\n    }\n  }\n}\n",
        )
        .unwrap();
        assert_eq!(from_steam_install_scripts(dir.path()), Some("BattlEye"));
    }

    #[test]
    fn a_script_that_installs_something_else_is_not_an_anti_cheat() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("installscript.vdf"),
            "\"InstallScript\"\n{\n  \"Run Process\"\n  {\n    \"DirectX\" {}\n  }\n}\n",
        )
        .unwrap();
        assert_eq!(from_steam_install_scripts(dir.path()), None);
    }

    #[test]
    fn marker_files_lists_every_marker() {
        assert_eq!(marker_files().count(), 10);
    }
}
