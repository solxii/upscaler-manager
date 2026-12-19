// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/XboxScanner.cs: every non-empty folder inside an `XboxGames` folder
//! at the root of a fixed drive is an installed Game Pass game (Windows only).

use super::{GameScanner, ScanSource};
use crate::models::{Game, GamePlatform};
use std::path::{Path, PathBuf};

pub struct XboxScanner {
    /// Drive roots to look in, e.g. `C:\`.
    roots: Vec<PathBuf>,
}

impl XboxScanner {
    pub fn detect() -> Self {
        let roots = if cfg!(windows) {
            ('A'..='Z')
                .map(|c| PathBuf::from(format!("{c}:\\")))
                .filter(|p| p.is_dir())
                .collect()
        } else {
            Vec::new()
        };
        Self { roots }
    }

    pub fn with_roots(roots: Vec<PathBuf>) -> Self {
        Self { roots }
    }
}

impl GameScanner for XboxScanner {
    fn source(&self) -> ScanSource {
        ScanSource::Xbox
    }

    fn scan(&self) -> Vec<Game> {
        self.roots
            .iter()
            .flat_map(|root| scan_root(&root.join("XboxGames")))
            .collect()
    }
}

fn scan_root(xbox_games: &Path) -> Vec<Game> {
    let Ok(entries) = std::fs::read_dir(xbox_games) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs.into_iter()
        .filter(|dir| {
            // Skip empty folders.
            std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_some())
        })
        .filter_map(|dir| {
            let name = dir.file_name()?.to_string_lossy().into_owned();
            Some(Game {
                // No specific id for Game Pass like Steam's AppId.
                app_id: name.clone(),
                name,
                install_path: dir.to_string_lossy().into_owned(),
                platform: GamePlatform::Xbox,
                ..Game::default()
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_empty_folders_are_games_and_empty_ones_are_skipped() {
        let drive = tempfile::tempdir().unwrap();
        let root = drive.path().join("XboxGames");
        std::fs::create_dir_all(root.join("Halo/Content")).unwrap();
        std::fs::create_dir_all(root.join("Empty")).unwrap();
        std::fs::write(root.join("stray.txt"), "x").unwrap();

        let games = XboxScanner::with_roots(vec![drive.path().to_path_buf()]).scan();

        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "Halo");
        assert_eq!(games[0].app_id, "Halo");
        assert_eq!(games[0].platform, GamePlatform::Xbox);
    }
}
