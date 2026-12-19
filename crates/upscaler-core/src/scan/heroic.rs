// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Heroic Games Launcher (Linux handhelds). No C# counterpart.
//!
//! Heroic keeps one installed-games file per store under its config folder
//! (`~/.config/heroic`, or `~/.var/app/com.heroicgameslauncher.hgl/config/heroic` for the
//! Flatpak). Formats, from Heroic's source (`src/backend/storeManagers/*/constants.ts`):
//!
//! - Epic (legendary): `legendaryConfig/legendary/installed.json`, an object keyed by app
//!   name; each entry has `title`, `install_path`, `is_dlc`, `platform`.
//! - GOG: `gog_store/installed.json`, `{"installed":[{appName, install_path, platform}]}`.
//!   The title is only in the library cache `store_cache/gog_library.json`
//!   (`{"games":[{app_name, title}]}`).
//! - Amazon (nile): `nile_config/nile/installed.json`, `[{id, path, version}]`. Titles are
//!   in `store_cache/nile_library.json` (`{"library":[{app_name, title}]}`) or, failing
//!   that, nile's own `nile_config/nile/library.json` (`[{id, product:{title}}]`).
//!
//! When no title is known the install folder's name is used. Reading only; Heroic's files
//! are never written.

use super::dirs::UserDirs;
use super::{GameScanner, ScanSource};
use crate::models::{Game, GamePlatform, LaunchInfo};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const FLATPAK_ID: &str = "com.heroicgameslauncher.hgl";

pub struct HeroicScanner {
    /// `(config folder, is Flatpak)`.
    roots: Vec<(PathBuf, bool)>,
}

impl HeroicScanner {
    pub fn detect(dirs: &UserDirs) -> Self {
        if !dirs.is_known() {
            return Self { roots: Vec::new() };
        }
        let mut roots: Vec<(PathBuf, bool)> = Vec::new();
        for path in [
            dirs.config().join("heroic"),
            dirs.home.join(".config").join("heroic"),
        ] {
            if !roots.iter().any(|(p, _)| *p == path) {
                roots.push((path, false));
            }
        }
        roots.push((dirs.flatpak(FLATPAK_ID).join("config").join("heroic"), true));
        Self { roots }
    }

    pub fn with_roots(roots: Vec<(PathBuf, bool)>) -> Self {
        Self { roots }
    }
}

impl GameScanner for HeroicScanner {
    fn source(&self) -> ScanSource {
        ScanSource::Heroic
    }

    fn scan(&self) -> Vec<Game> {
        let mut seen = HashSet::new();
        let mut games = Vec::new();
        for (root, flatpak) in self.roots.iter().filter(|(r, _)| r.is_dir()) {
            crate::log!("[Heroic] Scanning {}", root.display());
            for game in scan_root(root, *flatpak) {
                let launch = game.launch.as_ref();
                let key = launch.map(|l| (l.runner.clone(), l.id.clone()));
                if seen.insert(key) {
                    games.push(game);
                }
            }
        }
        games
    }
}

fn read_json(path: &Path) -> Option<Value> {
    let bytes = std::fs::read(path).ok()?;
    let bytes = bytes
        .strip_prefix(&[0xEF, 0xBB, 0xBF][..])
        .unwrap_or(&bytes);
    match serde_json::from_slice(bytes) {
        Ok(v) => Some(v),
        Err(e) => {
            crate::log!("[Heroic] Could not read '{}': {e}", path.display());
            None
        }
    }
}

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn scan_root(root: &Path, flatpak: bool) -> Vec<Game> {
    let mut games = Vec::new();
    games.extend(legendary(root, flatpak));
    games.extend(gog(root, flatpak));
    games.extend(nile(root, flatpak));
    games
}

fn make_game(
    platform: GamePlatform,
    runner: &str,
    app_name: &str,
    title: Option<&str>,
    install: &str,
    flatpak: bool,
) -> Option<Game> {
    let path = Path::new(install);
    if !path.is_dir() {
        return None;
    }
    let name = title
        .map(str::to_string)
        .or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()))?;
    Some(Game {
        name,
        install_path: install.to_string(),
        platform,
        app_id: app_name.to_string(),
        launch: Some(LaunchInfo {
            launcher: "heroic".into(),
            id: app_name.to_string(),
            runner: Some(runner.to_string()),
            slug: None,
            flatpak,
        }),
        ..Game::default()
    })
}

fn legendary(root: &Path, flatpak: bool) -> Vec<Game> {
    let file = root
        .join("legendaryConfig")
        .join("legendary")
        .join("installed.json");
    let Some(Value::Object(map)) = read_json(&file) else {
        return Vec::new();
    };
    let mut entries: Vec<_> = map.iter().collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    entries
        .into_iter()
        .filter(|(_, v)| v.get("is_dlc").and_then(Value::as_bool) != Some(true))
        .filter_map(|(key, v)| {
            let app_name = str_of(v, "app_name").unwrap_or(key);
            make_game(
                GamePlatform::Epic,
                "legendary",
                app_name,
                str_of(v, "title"),
                str_of(v, "install_path")?,
                flatpak,
            )
        })
        .collect()
}

/// `app_name -> title` from a Heroic library cache `{ "<key>": [ {app_name, title} ] }`.
fn cached_titles(root: &Path, file: &str, key: &str) -> HashMap<String, String> {
    let path = root.join("store_cache").join(file);
    read_json(&path)
        .and_then(|v| v.get(key).and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|g| {
            Some((
                str_of(g, "app_name")?.to_string(),
                str_of(g, "title")?.to_string(),
            ))
        })
        .collect()
}

fn gog(root: &Path, flatpak: bool) -> Vec<Game> {
    let file = root.join("gog_store").join("installed.json");
    let Some(doc) = read_json(&file) else {
        return Vec::new();
    };
    let titles = cached_titles(root, "gog_library.json", "games");
    doc.get("installed")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|v| {
            let app_name = str_of(v, "appName")?;
            make_game(
                GamePlatform::GOG,
                "gog",
                app_name,
                titles.get(app_name).map(String::as_str),
                str_of(v, "install_path")?,
                flatpak,
            )
        })
        .collect()
}

fn nile(root: &Path, flatpak: bool) -> Vec<Game> {
    let dir = root.join("nile_config").join("nile");
    let Some(Value::Array(installed)) = read_json(&dir.join("installed.json")) else {
        return Vec::new();
    };
    let mut titles = cached_titles(root, "nile_library.json", "library");
    if let Some(Value::Array(lib)) = read_json(&dir.join("library.json")) {
        for g in &lib {
            let title = g.get("product").and_then(|p| str_of(p, "title"));
            if let (Some(id), Some(title)) = (str_of(g, "id"), title) {
                titles
                    .entry(id.to_string())
                    .or_insert_with(|| title.to_string());
            }
        }
    }
    installed
        .iter()
        .filter_map(|v| {
            let id = str_of(v, "id")?;
            make_game(
                GamePlatform::Amazon,
                "nile",
                id,
                titles.get(id).map(String::as_str),
                str_of(v, "path")?,
                flatpak,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn dir(base: &Path, name: &str) -> String {
        let p = base.join(name);
        fs::create_dir_all(&p).unwrap();
        p.to_string_lossy().into_owned()
    }

    /// A Heroic config with one game per store, plus a DLC and a game whose folder is gone.
    fn fixture(base: &Path, config: &str) -> PathBuf {
        let root = base.join(config);
        let (a, b, c) = (
            dir(base, "g/Alan"),
            dir(base, "g/Witcher"),
            dir(base, "g/Amz"),
        );
        write(
            &root,
            "legendaryConfig/legendary/installed.json",
            &format!(
                r#"{{"Sugar":{{"app_name":"Sugar","title":"Alan Wake","install_path":{a:?},"is_dlc":false,"platform":"Windows"}},
                    "SugarDlc":{{"app_name":"SugarDlc","title":"DLC","install_path":{a:?},"is_dlc":true}},
                    "Gone":{{"app_name":"Gone","title":"Gone","install_path":"/does/not/exist","is_dlc":false}}}}"#
            ),
        );
        write(
            &root,
            "gog_store/installed.json",
            &format!(
                r#"{{"installed":[{{"appName":"1207664643","install_path":{b:?},"platform":"windows"}}]}}"#
            ),
        );
        write(
            &root,
            "store_cache/gog_library.json",
            r#"{"games":[{"app_name":"1207664643","title":"The Witcher"}]}"#,
        );
        write(
            &root,
            "nile_config/nile/installed.json",
            &format!(r#"[{{"id":"amzn1.adg.product.X","version":"1","path":{c:?}}}]"#),
        );
        write(
            &root,
            "nile_config/nile/library.json",
            r#"[{"id":"amzn1.adg.product.X","product":{"id":"p","title":"Amazon Thing"}}]"#,
        );
        root
    }

    #[test]
    fn reads_epic_gog_and_amazon_with_launch_ids() {
        let base = tempfile::tempdir().unwrap();
        let root = fixture(base.path(), "cfg/heroic");

        let mut games = HeroicScanner::with_roots(vec![(root, false)]).scan();
        games.sort_by(|a, b| a.name.cmp(&b.name));

        let summary: Vec<_> = games
            .iter()
            .map(|g| {
                let l = g.launch.as_ref().unwrap();
                (
                    g.name.as_str(),
                    g.platform,
                    l.runner.clone().unwrap(),
                    l.id.as_str(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                (
                    "Alan Wake",
                    GamePlatform::Epic,
                    "legendary".to_string(),
                    "Sugar"
                ),
                (
                    "Amazon Thing",
                    GamePlatform::Amazon,
                    "nile".to_string(),
                    "amzn1.adg.product.X"
                ),
                (
                    "The Witcher",
                    GamePlatform::GOG,
                    "gog".to_string(),
                    "1207664643"
                ),
            ]
        );
        assert!(games.iter().all(|g| !g.launch.as_ref().unwrap().flatpak));
    }

    #[test]
    fn gog_without_a_library_cache_is_named_after_its_folder() {
        let base = tempfile::tempdir().unwrap();
        let root = fixture(base.path(), "heroic");
        fs::remove_file(root.join("store_cache/gog_library.json")).unwrap();

        let games = HeroicScanner::with_roots(vec![(root, false)]).scan();

        assert!(
            games
                .iter()
                .any(|g| g.platform == GamePlatform::GOG && g.name == "Witcher")
        );
    }

    #[test]
    fn native_and_flatpak_installs_are_found_and_marked_without_duplicates() {
        let home = tempfile::tempdir().unwrap();
        let native = fixture(home.path(), ".config/heroic");
        let flat = fixture(
            home.path(),
            ".var/app/com.heroicgameslauncher.hgl/config/heroic",
        );
        // Make the Flatpak one differ: only its GOG game, under another id.
        fs::remove_dir_all(flat.join("legendaryConfig")).unwrap();
        fs::remove_dir_all(flat.join("nile_config")).unwrap();
        let extra = dir(home.path(), "g/Other");
        write(
            &flat,
            "gog_store/installed.json",
            &format!(r#"{{"installed":[{{"appName":"42","install_path":{extra:?}}}]}}"#),
        );
        let _ = native;

        let games = HeroicScanner::detect(&UserDirs::with_home(home.path())).scan();

        assert_eq!(games.len(), 4);
        let flat_games: Vec<_> = games
            .iter()
            .filter(|g| g.launch.as_ref().unwrap().flatpak)
            .collect();
        assert_eq!(flat_games.len(), 1);
        assert_eq!(flat_games[0].app_id, "42");
    }

    #[test]
    fn missing_or_broken_files_give_nothing() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("heroic");
        write(&root, "legendaryConfig/legendary/installed.json", "{ nope");
        write(&root, "gog_store/installed.json", r#"{"installed":"x"}"#);
        assert!(
            HeroicScanner::with_roots(vec![(root, false)])
                .scan()
                .is_empty()
        );
        assert!(
            HeroicScanner::with_roots(vec![(base.path().join("none"), false)])
                .scan()
                .is_empty()
        );
    }
}
