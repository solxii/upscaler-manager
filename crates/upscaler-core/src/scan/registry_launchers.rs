// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/GogScanner.cs, EaScanner.cs, BattleNetScanner.cs and
//! UbisoftScanner.cs. These four launchers register their games in the Windows
//! registry. The registry read is the only `cfg(windows)` part; the rules that turn keys
//! into games work on plain data and are tested everywhere.

use super::{GameScanner, ScanSource};
use crate::models::{Game, GamePlatform};
use std::collections::HashMap;
use std::path::Path;

/// One registry subkey: its name and its string values.
#[derive(Debug, Clone, Default)]
pub(crate) struct Key {
    pub name: String,
    pub values: HashMap<String, String>,
}

impl Key {
    fn get(&self, value: &str) -> Option<&str> {
        self.values.get(value).map(String::as_str)
    }
}

/// Which registry view to read.
#[derive(Clone, Copy)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) enum View {
    Registry32,
    Registry64,
}

/// The subkeys of `HKLM\<path>` with their string values. Empty off Windows or when the
/// key does not exist.
#[cfg(windows)]
pub(crate) fn subkeys(view: View, path: &str) -> Vec<Key> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    let flag = match view {
        View::Registry32 => KEY_WOW64_32KEY,
        View::Registry64 => KEY_WOW64_64KEY,
    };
    let Ok(parent) =
        RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(path, KEY_READ | flag)
    else {
        return Vec::new();
    };
    parent
        .enum_keys()
        .flatten()
        .filter_map(|name| {
            let sub = parent.open_subkey_with_flags(&name, KEY_READ | flag).ok()?;
            let values = sub
                .enum_values()
                .flatten()
                .filter_map(|(k, _)| {
                    let v = sub.get_value::<String, _>(&k).ok()?;
                    Some((k, v))
                })
                .collect();
            Some(Key { name, values })
        })
        .collect()
}

#[cfg(not(windows))]
pub(crate) fn subkeys(_view: View, _path: &str) -> Vec<Key> {
    Vec::new()
}

fn nonempty(s: Option<&str>) -> Option<&str> {
    s.filter(|s| !s.is_empty())
}

fn game(app_id: &str, name: &str, path: &str, platform: GamePlatform) -> Game {
    Game {
        app_id: app_id.to_string(),
        name: name.to_string(),
        install_path: path.to_string(),
        platform,
        ..Game::default()
    }
}

// ---- GOG -----------------------------------------------------------------

pub(crate) fn gog_games(keys: &[Key]) -> Vec<Game> {
    keys.iter()
        .filter_map(|k| {
            let name = nonempty(k.get("gameName"))?;
            let path = nonempty(k.get("path"))?;
            let id = k.get("gameID").unwrap_or(&k.name);
            Path::new(path)
                .is_dir()
                .then(|| game(id, name, path, GamePlatform::GOG))
        })
        .collect()
}

pub struct GogScanner;

impl GameScanner for GogScanner {
    fn source(&self) -> ScanSource {
        ScanSource::Gog
    }
    fn scan(&self) -> Vec<Game> {
        gog_games(&subkeys(
            View::Registry32,
            r"SOFTWARE\WOW6432Node\GOG.com\Games",
        ))
    }
}

// ---- EA ------------------------------------------------------------------

pub(crate) fn ea_games(keys: &[Key]) -> Vec<Game> {
    keys.iter()
        .filter_map(|k| {
            let name = nonempty(Some(k.get("DisplayName").unwrap_or(&k.name)))?;
            let path = nonempty(k.get("Install Dir"))?;
            Path::new(path)
                .is_dir()
                .then(|| game(&k.name, name, path, GamePlatform::EA))
        })
        .collect()
}

pub struct EaScanner;

impl GameScanner for EaScanner {
    fn source(&self) -> ScanSource {
        ScanSource::Ea
    }
    fn scan(&self) -> Vec<Game> {
        [
            r"SOFTWARE\WOW6432Node\Electronic Arts\EA Games",
            r"SOFTWARE\Electronic Arts\EA Games",
        ]
        .iter()
        .flat_map(|p| ea_games(&subkeys(View::Registry64, p)))
        .collect()
    }
}

// ---- Battle.net ----------------------------------------------------------

pub(crate) fn battle_net_games(keys: &[Key]) -> Vec<Game> {
    keys.iter()
        .filter_map(|k| {
            let publisher = nonempty(k.get("Publisher"))?;
            if !publisher.to_lowercase().contains("blizzard entertainment") {
                return None;
            }
            let name = k.get("DisplayName");
            // The launcher itself is not a game.
            if matches!(name, Some("Battle.net" | "Blizzard Battle.net App")) {
                return None;
            }
            let name = nonempty(name)?;
            let path = nonempty(k.get("InstallLocation"))?;
            Path::new(path).is_dir().then(|| {
                game(
                    &k.name,
                    &name.replace(" (PTR)", ""),
                    path,
                    GamePlatform::BattleNet,
                )
            })
        })
        .collect()
}

pub struct BattleNetScanner;

impl GameScanner for BattleNetScanner {
    fn source(&self) -> ScanSource {
        ScanSource::BattleNet
    }
    fn scan(&self) -> Vec<Game> {
        [
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ]
        .iter()
        .flat_map(|p| battle_net_games(&subkeys(View::Registry64, p)))
        .collect()
    }
}

// ---- Ubisoft Connect -----------------------------------------------------

const UPLAY_PREFIX: &str = "Uplay Install ";

pub(crate) fn ubisoft_games(keys: &[Key]) -> Vec<Game> {
    keys.iter()
        .filter_map(|k| {
            // Uplay games usually start with "Uplay Install ".
            let head = k.name.get(..UPLAY_PREFIX.len())?;
            if !head.eq_ignore_ascii_case(UPLAY_PREFIX) {
                return None;
            }
            let name = nonempty(k.get("DisplayName"))?;
            let path = nonempty(k.get("InstallLocation"))?;
            // C# `Replace("Uplay Install ", "")` is case-sensitive and removes every
            // occurrence; the id is what is left, trimmed.
            let id = k.name.replace(UPLAY_PREFIX, "");
            Path::new(path)
                .is_dir()
                .then(|| game(id.trim(), name, path, GamePlatform::Ubisoft))
        })
        .collect()
}

pub struct UbisoftScanner;

impl GameScanner for UbisoftScanner {
    fn source(&self) -> ScanSource {
        ScanSource::Ubisoft
    }
    fn scan(&self) -> Vec<Game> {
        ubisoft_games(&subkeys(
            View::Registry64,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str, values: &[(&str, &str)]) -> Key {
        Key {
            name: name.into(),
            values: values
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    #[test]
    fn gog_uses_the_game_id_or_the_key_name() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().to_str().unwrap();
        let games = gog_games(&[
            key("1", &[("gameName", "A"), ("path", p), ("gameID", "111")]),
            key("2", &[("gameName", "B"), ("path", p)]),
            key("3", &[("gameName", "C"), ("path", "/nope")]),
            key("4", &[("path", p)]),
        ]);
        let ids: Vec<_> = games.iter().map(|g| g.app_id.as_str()).collect();
        assert_eq!(ids, ["111", "2"]);
    }

    #[test]
    fn ea_falls_back_to_the_key_name_for_the_title() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().to_str().unwrap();
        let games = ea_games(&[key("Apex", &[("Install Dir", p)])]);
        assert_eq!(games[0].name, "Apex");
        assert_eq!(games[0].platform, GamePlatform::EA);
    }

    #[test]
    fn battle_net_keeps_blizzard_games_and_skips_the_launcher() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().to_str().unwrap();
        let blizz = |name: &str| {
            key(
                "k",
                &[
                    ("Publisher", "Blizzard Entertainment"),
                    ("DisplayName", name),
                    ("InstallLocation", p),
                ],
            )
        };
        let games = battle_net_games(&[
            blizz("Diablo IV (PTR)"),
            blizz("Battle.net"),
            blizz("Blizzard Battle.net App"),
            key(
                "x",
                &[
                    ("Publisher", "Other"),
                    ("DisplayName", "Z"),
                    ("InstallLocation", p),
                ],
            ),
        ]);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "Diablo IV");
    }

    #[test]
    fn ubisoft_takes_only_uplay_install_keys() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().to_str().unwrap();
        let games = ubisoft_games(&[
            key(
                "Uplay Install 123",
                &[("DisplayName", "Far Cry"), ("InstallLocation", p)],
            ),
            key(
                "uplay install 9",
                &[("DisplayName", "Low"), ("InstallLocation", p)],
            ),
            key("Other", &[("DisplayName", "No"), ("InstallLocation", p)]),
        ]);
        assert_eq!(games[0].app_id, "123");
        assert_eq!(games.len(), 2);
    }

    #[test]
    fn off_windows_the_registry_is_empty() {
        if !cfg!(windows) {
            assert!(GogScanner.scan().is_empty());
        }
    }
}
