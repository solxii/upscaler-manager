// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/SteamScanner.cs. Reads `libraryfolders.vdf` and each library's
//! `appmanifest_*.acf`. Beyond the C# app, every Steam install found on Linux is read
//! (native, Snap and Flatpak, not only the first one) and Flatpak games are marked so
//! they can be launched through the right Steam.

use super::dirs::{UserDirs, canonical_path};
use super::{GameScanner, ScanSource};
use crate::models::{Game, GamePlatform, LaunchInfo};
use regex::Regex;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

static PATH_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""path"\s+"([^"]+)""#).expect("valid regex"));
static APPID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""appid"\s+"(\d+)""#).expect("valid regex"));
static NAME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""name"\s+"([^"]+)""#).expect("valid regex"));
static INSTALLDIR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""installdir"\s+"([^"]+)""#).expect("valid regex"));

#[cfg(not(windows))]
pub const FLATPAK_ID: &str = "com.valvesoftware.Steam";

/// A Steam installation folder (the one that holds `steamapps`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamRoot {
    pub path: PathBuf,
    pub flatpak: bool,
}

pub struct SteamScanner {
    roots: Vec<SteamRoot>,
}

impl SteamScanner {
    /// Looks for Steam where it lives on this OS.
    pub fn detect(dirs: &UserDirs) -> Self {
        Self::with_roots(detect_roots(dirs))
    }

    pub fn with_roots(roots: Vec<SteamRoot>) -> Self {
        Self { roots }
    }
}

impl GameScanner for SteamScanner {
    fn source(&self) -> ScanSource {
        ScanSource::Steam
    }

    fn scan(&self) -> Vec<Game> {
        // One library reached by two roots (or two paths) is read once.
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut libraries: Vec<(PathBuf, bool)> = Vec::new();
        for root in &self.roots {
            for folder in library_folders(&root.path) {
                if seen.insert(folder.clone()) {
                    libraries.push((folder, root.flatpak));
                }
            }
        }
        let mut app_ids = HashSet::new();
        let mut games = Vec::new();
        for (folder, flatpak) in libraries {
            for mut game in scan_library(&folder, &mut app_ids) {
                if let Some(launch) = game.launch.as_mut() {
                    launch.flatpak = flatpak;
                }
                games.push(game);
            }
        }
        games
    }
}

#[cfg(windows)]
fn detect_roots(_dirs: &UserDirs) -> Vec<SteamRoot> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY};
    // The 32-bit registry view (Steam is usually a 32-bit app).
    let path = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(r"SOFTWARE\Valve\Steam", KEY_READ | KEY_WOW64_32KEY)
        .and_then(|key| key.get_value::<String, _>("InstallPath"));
    match path {
        Ok(path) if !path.is_empty() => vec![SteamRoot {
            path: PathBuf::from(path),
            flatpak: false,
        }],
        Ok(_) => Vec::new(),
        Err(e) => {
            crate::log!("[Steam] Error reading registry: {e}");
            Vec::new()
        }
    }
}

#[cfg(not(windows))]
fn detect_roots(dirs: &UserDirs) -> Vec<SteamRoot> {
    if !dirs.is_known() {
        return Vec::new();
    }
    let flatpak = dirs.flatpak(FLATPAK_ID);
    let candidates = [
        (dirs.home.join(".steam").join("steam"), false),
        (dirs.home.join(".local").join("share").join("Steam"), false),
        (dirs.data().join("Steam"), false),
        (
            dirs.home
                .join("snap")
                .join("steam")
                .join("common")
                .join(".steam")
                .join("steam"),
            false,
        ),
        (flatpak.join(".local").join("share").join("Steam"), true),
        (flatpak.join("data").join("Steam"), true),
    ];
    let mut seen = HashSet::new();
    let mut roots = Vec::new();
    for (path, flatpak) in candidates {
        if path.join("steamapps").is_dir() && seen.insert(canonical_path(&path)) {
            roots.push(SteamRoot { path, flatpak });
        }
    }
    roots
}

/// The Steam folder itself plus every library listed in `libraryfolders.vdf`
/// (other drives, SD cards), each once.
pub(crate) fn library_folders(steam_path: &Path) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut folders = Vec::new();

    let canonical = canonical_path(steam_path);
    seen.insert(canonical.clone());
    folders.push(canonical);

    let vdf = steam_path.join("steamapps").join("libraryfolders.vdf");
    let content = match std::fs::read(&vdf) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) => {
            if vdf.exists() {
                crate::log!("[Steam] Error reading libraryfolders.vdf: {e}");
            }
            return folders;
        }
    };
    for cap in PATH_RE.captures_iter(&content) {
        let path = cap[1].replace("\\\\", "\\");
        let canon = canonical_path(Path::new(&path));
        if seen.insert(canon.clone()) {
            folders.push(canon);
        }
    }
    folders
}

/// The installed games in these libraries, each Steam app once. Steam installs an app in
/// one library only, so a second sighting is the same library reached by another path.
#[cfg(test)]
pub(crate) fn games_in<I>(library_folders: I) -> Vec<Game>
where
    I: IntoIterator,
    I::Item: AsRef<Path>,
{
    let mut app_ids = HashSet::new();
    library_folders
        .into_iter()
        .flat_map(|lib| scan_library(lib.as_ref(), &mut app_ids))
        .collect()
}

fn scan_library(library: &Path, app_ids: &mut HashSet<String>) -> Vec<Game> {
    let steamapps = library.join("steamapps");
    crate::log!("[Steam] Scanning library: {}", steamapps.display());
    let Ok(entries) = std::fs::read_dir(&steamapps) else {
        return Vec::new();
    };
    let mut manifests: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("appmanifest_") && n.ends_with(".acf"))
        })
        .collect();
    manifests.sort();

    let mut games = Vec::new();
    for file in manifests {
        if let Some(game) = parse_manifest(&file)
            && Path::new(&game.install_path).is_dir()
            && app_ids.insert(game.app_id.clone())
        {
            games.push(game);
        }
    }
    games
}

fn parse_manifest(manifest: &Path) -> Option<Game> {
    let bytes = match std::fs::read(manifest) {
        Ok(b) => b,
        Err(e) => {
            crate::log!(
                "[Steam] Error parsing manifest '{}': {e}",
                manifest.display()
            );
            return None;
        }
    };
    let content = String::from_utf8_lossy(&bytes);

    let app_id = match APPID_RE.captures(&content) {
        Some(c) => c[1].to_string(),
        None => manifest
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .replace("appmanifest_", "")
            .replace(".acf", ""),
    };
    let name = NAME_RE
        .captures(&content)
        .map_or_else(|| "Unknown Game".to_string(), |c| c[1].to_string());
    let install_dir = INSTALLDIR_RE.captures(&content)?[1].to_string();
    let steamapps = manifest.parent()?;
    let install_path = steamapps.join("common").join(install_dir);

    Some(Game {
        launch: Some(LaunchInfo {
            launcher: "steam".into(),
            id: app_id.clone(),
            ..LaunchInfo::default()
        }),
        app_id,
        name,
        install_path: install_path.to_string_lossy().into_owned(),
        platform: GamePlatform::Steam,
        ..Game::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A library with one manifest and one game folder per `(appid, dir)`.
    fn library(root: &Path, name: &str, games: &[(&str, &str)]) -> PathBuf {
        let lib = root.join(name);
        let steamapps = lib.join("steamapps");
        fs::create_dir_all(&steamapps).unwrap();
        for (app_id, dir) in games {
            fs::create_dir_all(steamapps.join("common").join(dir)).unwrap();
            fs::write(
                steamapps.join(format!("appmanifest_{app_id}.acf")),
                format!(
                    "\"AppState\"\n{{\n\t\"appid\"\t\t\"{app_id}\"\n\t\"name\"\t\t\"{dir}\"\n\t\"installdir\"\t\t\"{dir}\"\n}}\n"
                ),
            )
            .unwrap();
        }
        lib
    }

    fn vdf(lib: &Path, paths: &[String]) {
        let mut text = String::from("\"libraryfolders\"\n{\n");
        for (i, p) in paths.iter().enumerate() {
            text += &format!("\t\"{i}\"\n\t{{\n\t\t\"path\"\t\t\"{p}\"\n\t}}\n");
        }
        text += "}\n";
        fs::write(lib.join("steamapps").join("libraryfolders.vdf"), text).unwrap();
    }

    #[test]
    fn a_library_listed_with_a_trailing_slash_is_read_once() {
        let dir = tempfile::tempdir().unwrap();
        let steam = library(dir.path(), "Steam", &[("1086940", "Baldurs Gate 3")]);
        vdf(&steam, &[format!("{}/", steam.display())]);

        let folders = library_folders(&steam);

        assert_eq!(folders.len(), 1);
        assert_eq!(games_in(&folders).len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_library_reached_through_a_link_is_read_once() {
        let dir = tempfile::tempdir().unwrap();
        let steam = library(dir.path(), "Steam", &[("1086940", "Baldurs Gate 3")]);
        let link = dir.path().join("dot-steam");
        std::os::unix::fs::symlink(&steam, &link).unwrap();
        vdf(&steam, &[steam.display().to_string()]);

        assert_eq!(library_folders(&link).len(), 1);
    }

    #[test]
    fn a_game_seen_in_two_libraries_is_listed_once() {
        let dir = tempfile::tempdir().unwrap();
        let first = library(
            dir.path(),
            "Steam",
            &[("1086940", "Baldurs Gate 3"), ("2842040", "Outlaws")],
        );
        let second = library(dir.path(), "Games", &[("1086940", "Baldurs Gate 3")]);

        let games = games_in([&first, &second]);

        let mut ids: Vec<_> = games.iter().map(|g| g.app_id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, ["1086940", "2842040"]);
    }

    #[test]
    fn a_manifest_without_its_game_folder_is_skipped_and_ids_carry_launch_info() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(dir.path(), "Steam", &[("10", "Here")]);
        fs::write(
            lib.join("steamapps").join("appmanifest_20.acf"),
            "\"AppState\"\n{\n\"appid\" \"20\"\n\"name\" \"Gone\"\n\"installdir\" \"Gone\"\n}\n",
        )
        .unwrap();

        let games = games_in([&lib]);

        assert_eq!(games.len(), 1);
        let launch = games[0].launch.as_ref().unwrap();
        assert_eq!(
            (launch.launcher.as_str(), launch.id.as_str()),
            ("steam", "10")
        );
        assert_eq!(games[0].platform, GamePlatform::Steam);
    }

    #[test]
    #[cfg(not(windows))] // Windows finds Steam through the registry
    fn native_and_flatpak_steam_are_both_read_and_flatpak_is_marked() {
        let home = tempfile::tempdir().unwrap();
        let native = library(home.path(), ".local/share/Steam", &[("1", "Native")]);
        let flat = library(
            home.path(),
            ".var/app/com.valvesoftware.Steam/.local/share/Steam",
            &[("2", "Flat")],
        );
        // A non-default library listed by the Flatpak Steam.
        let extra = library(home.path(), "mnt/sd", &[("3", "OnCard")]);
        vdf(&flat, &[extra.display().to_string()]);

        let scanner = SteamScanner::detect(&UserDirs::with_home(home.path()));
        let mut games = scanner.scan();
        games.sort_by(|a, b| a.app_id.cmp(&b.app_id));

        let flags: Vec<_> = games
            .iter()
            .map(|g| (g.app_id.as_str(), g.launch.as_ref().unwrap().flatpak))
            .collect();
        assert_eq!(flags, [("1", false), ("2", true), ("3", true)]);
        let _ = native;
    }

    #[test]
    #[cfg(not(windows))]
    fn two_roots_pointing_at_one_library_list_each_game_once() {
        let home = tempfile::tempdir().unwrap();
        let _steam = library(home.path(), ".local/share/Steam", &[("1", "One")]);
        std::fs::create_dir_all(home.path().join(".steam")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&_steam, home.path().join(".steam").join("steam")).unwrap();

        let games = SteamScanner::detect(&UserDirs::with_home(home.path())).scan();

        assert_eq!(games.len(), 1);
    }
}
