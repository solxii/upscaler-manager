// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/EpicScanner.cs: the Epic Games Launcher's `*.item` manifests in
//! `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests` (Windows only; on Linux Epic
//! games come through Heroic).

use super::{GameScanner, ScanSource};
use crate::models::{Game, GamePlatform, LaunchInfo};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub struct EpicScanner {
    manifests: Option<PathBuf>,
}

impl EpicScanner {
    pub fn detect() -> Self {
        let manifests = std::env::var_os("ProgramData").map(|pd| {
            PathBuf::from(pd)
                .join("Epic")
                .join("EpicGamesLauncher")
                .join("Data")
                .join("Manifests")
        });
        Self { manifests }
    }

    pub fn with_manifests_dir(dir: impl Into<PathBuf>) -> Self {
        Self {
            manifests: Some(dir.into()),
        }
    }
}

impl GameScanner for EpicScanner {
    fn source(&self) -> ScanSource {
        ScanSource::Epic
    }

    fn scan(&self) -> Vec<Game> {
        let Some(dir) = self.manifests.as_deref().filter(|d| d.is_dir()) else {
            return Vec::new();
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "item"))
            .collect();
        files.sort();
        files
            .iter()
            .filter_map(|file| match parse_item(file) {
                Ok(game) => game,
                Err(e) => {
                    crate::log!("[Epic] Error parsing manifest '{}': {e}", file.display());
                    None
                }
            })
            .collect()
    }
}

/// `Ok(None)` for a manifest that is valid but not a main game; `Err` for one the C#
/// code would have thrown on (missing property, bad JSON).
fn parse_item(file: &Path) -> Result<Option<Game>, String> {
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    let bytes = bytes
        .strip_prefix(&[0xEF, 0xBB, 0xBF][..])
        .unwrap_or(&bytes);
    let root: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;

    let is_game = root
        .get("AppCategories")
        .and_then(Value::as_array)
        .is_some_and(|cats| cats.iter().any(|c| c.as_str() == Some("games")));
    if !is_game {
        return Ok(None);
    }
    let prop = |name: &str| -> Result<Option<&str>, String> {
        match root.get(name) {
            Some(Value::String(s)) => Ok(Some(s)),
            Some(Value::Null) => Ok(None),
            _ => Err(format!("missing property {name}")),
        }
    };
    let app_name = prop("AppName")?;
    // Not the main game: DLC.
    if app_name != prop("MainGameAppName")? {
        return Ok(None);
    }
    let display_name = prop("DisplayName")?;
    let install_location = prop("InstallLocation")?;
    let catalog_item_id = prop("CatalogItemId")?;

    let (Some(name), Some(location)) = (
        display_name.filter(|s| !s.is_empty()),
        install_location.filter(|s| !s.is_empty()),
    ) else {
        return Ok(None);
    };
    if !Path::new(location).is_dir() {
        return Ok(None);
    }
    Ok(Some(Game {
        name: name.to_string(),
        install_path: location.to_string(),
        platform: GamePlatform::Epic,
        app_id: catalog_item_id.unwrap_or("Unknown").to_string(),
        launch: app_name.map(|id| LaunchInfo {
            launcher: "epic".into(),
            id: id.to_string(),
            ..LaunchInfo::default()
        }),
        ..Game::default()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(app: &str, main: &str, cats: &str, loc: &Path) -> String {
        format!(
            r#"{{"AppCategories":{cats},"AppName":"{app}","MainGameAppName":"{main}","DisplayName":"Game {app}","InstallLocation":{loc:?},"CatalogItemId":"cat{app}"}}"#,
            loc = loc.to_string_lossy()
        )
    }

    #[test]
    fn reads_main_games_only() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("g");
        std::fs::create_dir(&install).unwrap();
        let m = dir.path().join("m");
        std::fs::create_dir(&m).unwrap();
        std::fs::write(
            m.join("a.item"),
            item("A", "A", r#"["games","public"]"#, &install),
        )
        .unwrap();
        std::fs::write(m.join("dlc.item"), item("D", "A", r#"["games"]"#, &install)).unwrap();
        std::fs::write(
            m.join("app.item"),
            item("B", "B", r#"["applications"]"#, &install),
        )
        .unwrap();
        std::fs::write(
            m.join("gone.item"),
            item("C", "C", r#"["games"]"#, &dir.path().join("nope")),
        )
        .unwrap();
        std::fs::write(m.join("bad.item"), "{ not json").unwrap();
        std::fs::write(m.join("other.txt"), "x").unwrap();

        let games = EpicScanner::with_manifests_dir(&m).scan();

        assert_eq!(games.len(), 1);
        assert_eq!(games[0].app_id, "catA");
        assert_eq!(games[0].platform, GamePlatform::Epic);
        assert_eq!(games[0].launch.as_ref().unwrap().id, "A");
    }

    #[test]
    fn a_missing_folder_gives_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            EpicScanner::with_manifests_dir(dir.path().join("x"))
                .scan()
                .is_empty()
        );
    }
}
