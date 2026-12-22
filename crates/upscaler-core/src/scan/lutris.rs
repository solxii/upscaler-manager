// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Lutris (Linux handhelds). No C# counterpart.
//!
//! Lutris keeps its library in `pga.db` (SQLite, table `games`) under
//! `$XDG_DATA_HOME/lutris` (default `~/.local/share/lutris`) or, for the Flatpak,
//! `~/.var/app/net.lutris.Lutris/data/lutris`. The per-game yml files only hold the
//! runner options (exe, prefix) and not the game's name, so the database is needed for
//! the name and install folder; hence `rusqlite` with the `bundled` feature (SQLite is
//! compiled in, no system library). The database is opened read-only. The yml is read
//! only to find the main executable.

use super::dirs::UserDirs;
use super::{GameScanner, ScanSource};
use crate::models::{Game, GamePlatform, LaunchInfo};
use rusqlite::{Connection, OpenFlags};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const FLATPAK_ID: &str = "net.lutris.Lutris";

/// One Lutris install: where its database and its game ymls are.
#[derive(Debug, Clone)]
pub struct LutrisRoot {
    pub db: PathBuf,
    pub games_config: PathBuf,
    pub flatpak: bool,
}

pub struct LutrisScanner {
    roots: Vec<LutrisRoot>,
}

impl LutrisScanner {
    pub fn detect(dirs: &UserDirs) -> Self {
        if !dirs.is_known() {
            return Self { roots: Vec::new() };
        }
        let flat = dirs.flatpak(FLATPAK_ID);
        Self {
            roots: vec![
                LutrisRoot {
                    db: dirs.data().join("lutris").join("pga.db"),
                    games_config: dirs.config().join("lutris").join("games"),
                    flatpak: false,
                },
                LutrisRoot {
                    db: flat.join("data").join("lutris").join("pga.db"),
                    games_config: flat.join("config").join("lutris").join("games"),
                    flatpak: true,
                },
            ],
        }
    }

    pub fn with_roots(roots: Vec<LutrisRoot>) -> Self {
        Self { roots }
    }
}

impl GameScanner for LutrisScanner {
    fn source(&self) -> ScanSource {
        ScanSource::Lutris
    }

    fn scan(&self) -> Vec<Game> {
        let mut seen = HashSet::new();
        let mut games = Vec::new();
        for root in self.roots.iter().filter(|r| r.db.is_file()) {
            crate::log!("[Lutris] Reading {}", root.db.display());
            match read_db(root) {
                Ok(found) => {
                    for game in found {
                        if seen.insert(game.install_path.clone()) {
                            games.push(game);
                        }
                    }
                }
                Err(e) => crate::log!("[Lutris] Could not read '{}': {e}", root.db.display()),
            }
        }
        games
    }
}

fn read_db(root: &LutrisRoot) -> rusqlite::Result<Vec<Game>> {
    let conn = Connection::open_with_flags(
        &root.db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let mut stmt = conn.prepare(
        "SELECT id, name, slug, runner, directory, configpath FROM games \
         WHERE installed = 1 ORDER BY id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
        ))
    })?;

    let mut games = Vec::new();
    for row in rows {
        let (id, name, slug, runner, directory, configpath) = row?;
        let yml = configpath.map(|c| root.games_config.join(format!("{c}.yml")));
        let (directory, executable) = match directory.filter(|d| !d.is_empty()) {
            Some(d) if Path::new(&d).is_dir() => {
                let exe = yml
                    .and_then(|y| exe_from_config(&y, &d))
                    .unwrap_or_default();
                (d, exe)
            }
            Some(_) => continue,
            // Lutris often leaves the folder empty for a game added by hand.
            None => match yml.and_then(|y| folder_of_exe(&y, root)) {
                Some(found) => found,
                None => continue,
            },
        };
        let name = name.filter(|n| !n.is_empty()).or_else(|| slug.clone());
        let Some(name) = name else { continue };
        games.push(Game {
            name,
            install_path: directory,
            platform: GamePlatform::Lutris,
            app_id: slug.clone().unwrap_or_else(|| id.to_string()),
            executable_path: executable,
            launch: Some(LaunchInfo {
                launcher: "lutris".into(),
                id: id.to_string(),
                runner: runner.filter(|r| !r.is_empty()),
                slug: slug.filter(|s| !s.is_empty()),
                flatpak: root.flatpak,
            }),
            ..Game::default()
        });
    }
    Ok(games)
}

/// The game folder and executable of a game Lutris records no folder for. A program in a
/// system folder, or in a folder that also holds Lutris itself (the home folder), is not
/// taken: that folder is not the game's.
fn folder_of_exe(yml: &Path, root: &LutrisRoot) -> Option<(String, String)> {
    let executable = exe_from_config(yml, "")?;
    let path = Path::new(&executable);
    let folder = path.parent()?;
    let system = ["/usr", "/bin", "/sbin"]
        .iter()
        .any(|s| folder.starts_with(s));
    if !path.is_absolute() || !path.is_file() || system || root.db.starts_with(folder) {
        return None;
    }
    Some((folder.to_string_lossy().into_owned(), executable))
}

/// The `exe:` under the top-level `game:` section of a Lutris yml, made absolute against
/// the install folder. A line scan is enough for this one key; no YAML parser needed.
fn exe_from_config(yml: &Path, directory: &str) -> Option<String> {
    let text = std::fs::read_to_string(yml).ok()?;
    let mut in_game = false;
    for line in text.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let indented = line.starts_with(' ') || line.starts_with('\t');
        if !indented {
            in_game = line.trim_end() == "game:";
            continue;
        }
        if in_game && let Some(rest) = line.trim_start().strip_prefix("exe:") {
            let exe = rest.trim().trim_matches(['"', '\'']);
            if exe.is_empty() {
                return None;
            }
            let path = Path::new(exe);
            return Some(if path.is_absolute() {
                exe.to_string()
            } else {
                Path::new(directory)
                    .join(path)
                    .to_string_lossy()
                    .into_owned()
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A pga.db like Lutris writes: more columns than we read, to prove we ignore them.
    #[allow(clippy::type_complexity)]
    fn make_db(path: &Path, rows: &[(i64, &str, &str, &str, Option<&str>, i64, &str)]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE games (id INTEGER PRIMARY KEY, name TEXT, slug TEXT, platform TEXT, \
             runner TEXT, directory TEXT, installed INTEGER, configpath TEXT, service TEXT, \
             playtime REAL)",
        )
        .unwrap();
        for (id, name, slug, runner, dir, installed, config) in rows {
            conn.execute(
                "INSERT INTO games (id, name, slug, runner, directory, installed, configpath) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![id, name, slug, runner, dir, installed, config],
            )
            .unwrap();
        }
    }

    #[test]
    fn reads_installed_games_with_slug_runner_and_exe() {
        let base = tempfile::tempdir().unwrap();
        let game = base.path().join("Games/hades");
        let other = base.path().join("Games/linuxgame");
        fs::create_dir_all(&game).unwrap();
        fs::create_dir_all(&other).unwrap();
        let games_cfg = base.path().join("config/games");
        fs::create_dir_all(&games_cfg).unwrap();
        fs::write(
            games_cfg.join("hades-1700.yml"),
            "game:\n  exe: bin/Hades.exe\n  prefix: /p\nwine:\n  exe: wrong\n",
        )
        .unwrap();
        let db = base.path().join("data/pga.db");
        let g = game.to_str().unwrap();
        let o = other.to_str().unwrap();
        make_db(
            &db,
            &[
                (1, "Hades", "hades", "wine", Some(g), 1, "hades-1700"),
                (2, "Native", "native", "linux", Some(o), 1, "missing-config"),
                (3, "Uninstalled", "u", "wine", Some(g), 0, "u"),
                (4, "NoDir", "nodir", "wine", None, 1, "n"),
                (5, "Vanished", "v", "wine", Some("/gone/forever"), 1, "v"),
            ],
        );

        let scanner = LutrisScanner::with_roots(vec![LutrisRoot {
            db,
            games_config: games_cfg,
            flatpak: true,
        }]);
        let games = scanner.scan();

        assert_eq!(games.len(), 2);
        let hades = &games[0];
        assert_eq!(hades.name, "Hades");
        assert_eq!(hades.platform, GamePlatform::Lutris);
        assert_eq!(hades.app_id, "hades");
        assert_eq!(
            hades.executable_path,
            game.join("bin/Hades.exe").to_string_lossy()
        );
        let launch = hades.launch.as_ref().unwrap();
        assert_eq!(launch.id, "1");
        assert_eq!(launch.slug.as_deref(), Some("hades"));
        assert_eq!(launch.runner.as_deref(), Some("wine"));
        assert!(launch.flatpak);
        assert_eq!(games[1].executable_path, "");
    }

    #[test]
    fn a_game_without_a_folder_is_found_by_its_executable() {
        let home = tempfile::tempdir().unwrap();
        let game = home.path().join("Games/added");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("Game.exe"), "x").unwrap();
        fs::write(home.path().join("loose.exe"), "x").unwrap();
        let games_cfg = home.path().join(".config/lutris/games");
        fs::create_dir_all(&games_cfg).unwrap();
        let yml = |name: &str, exe: &Path| {
            let text = format!("game:\n  exe: {}\n", exe.display());
            fs::write(games_cfg.join(format!("{name}.yml")), text).unwrap();
        };
        yml("added", &game.join("Game.exe"));
        yml("home", &home.path().join("loose.exe"));
        yml("gone", &home.path().join("Games/gone/Game.exe"));
        yml("relative", Path::new("Game.exe"));
        make_db(
            &home.path().join(".local/share/lutris/pga.db"),
            &[
                (1, "Added", "added", "wine", None, 1, "added"),
                (2, "In home", "home", "wine", Some(""), 1, "home"),
                (3, "Gone", "gone", "wine", None, 1, "gone"),
                (4, "Relative", "relative", "wine", None, 1, "relative"),
            ],
        );

        let games = LutrisScanner::detect(&UserDirs::with_home(home.path())).scan();

        assert_eq!(games.len(), 1, "{games:?}");
        assert_eq!(games[0].name, "Added");
        assert_eq!(games[0].install_path, game.to_string_lossy());
        assert_eq!(
            games[0].executable_path,
            game.join("Game.exe").to_string_lossy()
        );
    }

    #[test]
    fn native_and_flatpak_databases_are_both_read() {
        let home = tempfile::tempdir().unwrap();
        let a = home.path().join("g/a");
        let b = home.path().join("g/b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        make_db(
            &home.path().join(".local/share/lutris/pga.db"),
            &[(1, "A", "a", "wine", Some(a.to_str().unwrap()), 1, "a")],
        );
        make_db(
            &home
                .path()
                .join(".var/app/net.lutris.Lutris/data/lutris/pga.db"),
            &[(1, "B", "b", "wine", Some(b.to_str().unwrap()), 1, "b")],
        );

        let games = LutrisScanner::detect(&UserDirs::with_home(home.path())).scan();

        let flags: Vec<_> = games
            .iter()
            .map(|g| (g.name.as_str(), g.launch.as_ref().unwrap().flatpak))
            .collect();
        assert_eq!(flags, [("A", false), ("B", true)]);
    }

    #[test]
    fn a_missing_or_corrupt_database_gives_nothing() {
        let base = tempfile::tempdir().unwrap();
        let bad = base.path().join("pga.db");
        fs::write(&bad, "not sqlite").unwrap();
        let root = |db: PathBuf| LutrisRoot {
            db,
            games_config: base.path().to_path_buf(),
            flatpak: false,
        };
        assert!(LutrisScanner::with_roots(vec![root(bad)]).scan().is_empty());
        assert!(
            LutrisScanner::with_roots(vec![root(base.path().join("x.db"))])
                .scan()
                .is_empty()
        );
    }
}
