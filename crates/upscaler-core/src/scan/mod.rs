// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Finding installed games. Replaces Services/IGameScanner.cs, GameScannerService.cs and
//! PlatformServiceFactory.cs (the scanner-selection part), plus one module per launcher
//! (see each file) and `anticheat` for AntiCheat.cs.
//!
//! Scanning is read-only, makes no network connection and never hashes game files. Each
//! launcher is a [`ScanSource`] that the config can turn off.
//!
//! `GameAnalyzerService` (finding upscaler DLLs in a game folder) lives elsewhere. The
//! service takes it as the smallest possible trait, [`GameAnalyzer`]: one method that
//! fills in a `&mut Game`. Any `Fn(&mut Game) + Sync` closure qualifies.

pub mod anticheat;
mod custom;
mod dirs;
mod epic;
mod heroic;
mod lutris;
mod registry_launchers;
mod steam;
mod xbox;

pub use custom::scan_custom_folder;
pub use dirs::UserDirs;
pub use epic::EpicScanner;
pub use heroic::HeroicScanner;
pub use lutris::{LutrisRoot, LutrisScanner};
pub use registry_launchers::{BattleNetScanner, EaScanner, GogScanner, UbisoftScanner};
pub use steam::{SteamRoot, SteamScanner};
pub use xbox::XboxScanner;

use crate::exclusions::ExclusionService;
use crate::models::{Game, ScanSourcesConfig};
use std::collections::HashSet;
use std::path::Path;

/// A launcher the user can switch off individually.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScanSource {
    Steam,
    Epic,
    Gog,
    Xbox,
    Ea,
    BattleNet,
    Ubisoft,
    Heroic,
    Lutris,
}

impl ScanSource {
    pub const ALL: [ScanSource; 9] = [
        ScanSource::Steam,
        ScanSource::Epic,
        ScanSource::Gog,
        ScanSource::Xbox,
        ScanSource::Ea,
        ScanSource::BattleNet,
        ScanSource::Ubisoft,
        ScanSource::Heroic,
        ScanSource::Lutris,
    ];

    /// Whether the config asks for this launcher to be scanned.
    pub fn enabled(self, config: &ScanSourcesConfig) -> bool {
        match self {
            Self::Steam => config.scan_steam,
            Self::Epic => config.scan_epic,
            Self::Gog => config.scan_gog,
            Self::Xbox => config.scan_xbox,
            Self::Ea => config.scan_ea,
            Self::BattleNet => config.scan_battle_net,
            Self::Ubisoft => config.scan_ubisoft,
            Self::Heroic => config.scan_heroic,
            Self::Lutris => config.scan_lutris,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Steam => "Steam",
            Self::Epic => "Epic",
            Self::Gog => "GOG",
            Self::Xbox => "Xbox",
            Self::Ea => "EA",
            Self::BattleNet => "Battle.net",
            Self::Ubisoft => "Ubisoft",
            Self::Heroic => "Heroic",
            Self::Lutris => "Lutris",
        }
    }
}

/// Common interface for all launcher scanners (IGameScanner).
pub trait GameScanner: Send + Sync {
    fn source(&self) -> ScanSource;
    fn scan(&self) -> Vec<Game>;
}

/// Fills in what is installed in a game's folder (components, anti-cheat...). Implemented
/// by the game analyzer; the scanner only calls it.
pub trait GameAnalyzer: Sync {
    fn analyze(&self, game: &mut Game);
}

impl<F: Fn(&mut Game) + Sync> GameAnalyzer for F {
    fn analyze(&self, game: &mut Game) {
        self(game)
    }
}

/// An analyzer that does nothing: games come back without components.
pub struct NoAnalysis;

impl GameAnalyzer for NoAnalysis {
    fn analyze(&self, _game: &mut Game) {}
}

/// The scanners for the current OS. The registry launchers, Epic's manifests and Xbox
/// only exist on Windows; Heroic and Lutris are looked for everywhere (they find nothing
/// where they are not installed).
pub fn default_scanners(dirs: &UserDirs) -> Vec<Box<dyn GameScanner>> {
    let mut scanners: Vec<Box<dyn GameScanner>> = vec![Box::new(SteamScanner::detect(dirs))];
    if cfg!(windows) {
        scanners.push(Box::new(EpicScanner::detect()));
        scanners.push(Box::new(GogScanner));
        scanners.push(Box::new(XboxScanner::detect()));
        scanners.push(Box::new(EaScanner));
        scanners.push(Box::new(BattleNetScanner));
        scanners.push(Box::new(UbisoftScanner));
    }
    scanners.push(Box::new(HeroicScanner::detect(dirs)));
    scanners.push(Box::new(LutrisScanner::detect(dirs)));
    scanners
}

pub struct GameScannerService {
    scanners: Vec<Box<dyn GameScanner>>,
    exclusions: ExclusionService,
}

impl GameScannerService {
    pub fn new(exclusions: ExclusionService) -> Self {
        Self::with_scanners(exclusions, default_scanners(&UserDirs::from_env()))
    }

    pub fn with_scanners(
        exclusions: ExclusionService,
        scanners: Vec<Box<dyn GameScanner>>,
    ) -> Self {
        Self {
            scanners,
            exclusions,
        }
    }

    /// Scans every enabled launcher and the custom folders, drops excluded games, games
    /// on drives that are not allowed and duplicates, runs `analyzer` over the rest (up
    /// to 4 at a time) and returns them ordered by platform, then name.
    ///
    /// `allowed_drive_roots`: `None` or empty allows every drive.
    pub fn scan_all_games(
        &self,
        config: &ScanSourcesConfig,
        allowed_drive_roots: Option<&[String]>,
        analyzer: &dyn GameAnalyzer,
    ) -> Vec<Game> {
        crate::log!("[Scanner] Executing global game scan across all platforms...");
        let allowed = |game: &Game| is_drive_allowed(&game.install_path, allowed_drive_roots);

        // 1. Launchers, in parallel.
        let batches: Vec<Vec<Game>> = std::thread::scope(|scope| {
            let handles: Vec<_> = self
                .scanners
                .iter()
                .filter(|s| s.source().enabled(config))
                .map(|s| {
                    let label = s.source().label();
                    let handle = scope.spawn(move || {
                        crate::log!("[Scanner] Scanning {label} library...");
                        s.scan()
                    });
                    (label, handle)
                })
                .collect();
            handles
                .into_iter()
                .map(|(label, handle)| {
                    handle.join().unwrap_or_else(|_| {
                        crate::log!("[Scanner] {label} scan error: scanner panicked");
                        Vec::new()
                    })
                })
                .collect()
        });

        // 2. Merge, filter, add custom folders.
        let mut all: Vec<Game> = batches
            .into_iter()
            .flatten()
            .filter(|g| !self.exclusions.is_excluded(g) && allowed(g))
            .collect();

        if !config.custom_folders.is_empty() {
            crate::log!(
                "[Scanner] Scanning {} custom folder(s)...",
                config.custom_folders.len()
            );
            for folder in &config.custom_folders {
                let found = scan_custom_folder(Path::new(folder));
                crate::log!("[Scanner] Found {} games in '{folder}'", found.len());
                all.extend(
                    found
                        .into_iter()
                        .filter(|g| !self.exclusions.is_excluded(g) && allowed(g)),
                );
            }
        }

        let mut games = dedupe(all);

        // 3. Analysis, up to 4 at a time.
        let chunk = games.len().div_ceil(4).max(1);
        std::thread::scope(|scope| {
            for part in games.chunks_mut(chunk) {
                scope.spawn(move || part.iter_mut().for_each(|g| analyzer.analyze(g)));
            }
        });

        games.sort_by_cached_key(|g| (g.platform as i64, g.name.to_lowercase(), g.name.clone()));
        crate::log!(
            "[Scanner] Scan completed. Found {} games (UpscalerFilter={:?}).",
            games.len(),
            config.upscaler_filter
        );
        games
    }
}

/// True when the game's drive root is in the allowed list (case-insensitive).
fn is_drive_allowed(install_path: &str, allowed: Option<&[String]>) -> bool {
    let Some(allowed) = allowed.filter(|a| !a.is_empty()) else {
        return true;
    };
    let root = path_root(install_path);
    !root.is_empty() && allowed.iter().any(|a| a.eq_ignore_ascii_case(&root))
}

/// Path.GetPathRoot: `C:\` for a drive path, `/` (or `\`) for a rooted one, else empty.
fn path_root(path: &str) -> String {
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return match bytes.get(2) {
            Some(b'\\' | b'/') => path[..3].to_string(),
            _ => path[..2].to_string(),
        };
    }
    match bytes.first() {
        Some(b'/' | b'\\') => path[..1].to_string(),
        _ => String::new(),
    }
}

/// Removes games the user would see twice. Rules, in order of arrival (Steam first, then
/// the other launchers, then custom folders):
///
/// - the same platform and app id twice is one game (Steam: one library reached by two
///   paths, or a game listed in two libraries; Heroic: native and Flatpak);
/// - the same folder reached by a *different* platform is one game (Lutris listing a
///   Steam game, a custom folder inside a Steam library): the earlier entry wins.
///
/// Two games of one platform that share a folder with different ids are kept, as in C#.
fn dedupe(games: Vec<Game>) -> Vec<Game> {
    let mut by_id: HashSet<(i64, String)> = HashSet::new();
    let mut by_path: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    let mut out = Vec::with_capacity(games.len());
    for game in games {
        let platform = game.platform as i64;
        if !game.app_id.is_empty() && !by_id.insert((platform, game.app_id.clone())) {
            continue;
        }
        let key = dirs::canonical_path(Path::new(&game.install_path))
            .to_string_lossy()
            .to_lowercase();
        match by_path.get(&key) {
            Some(&first) if first != platform => continue,
            Some(_) => {}
            None => {
                by_path.insert(key, platform);
            }
        }
        out.push(game);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::GamePlatform;

    struct Fixed(ScanSource, Vec<Game>);
    impl GameScanner for Fixed {
        fn source(&self) -> ScanSource {
            self.0
        }
        fn scan(&self) -> Vec<Game> {
            self.1.clone()
        }
    }

    struct Panics;
    impl GameScanner for Panics {
        fn source(&self) -> ScanSource {
            ScanSource::Epic
        }
        fn scan(&self) -> Vec<Game> {
            panic!("boom")
        }
    }

    fn g(name: &str, id: &str, path: &str, platform: GamePlatform) -> Game {
        Game {
            name: name.into(),
            app_id: id.into(),
            install_path: path.into(),
            platform,
            ..Game::default()
        }
    }

    fn service(scanners: Vec<Box<dyn GameScanner>>) -> GameScannerService {
        GameScannerService::with_scanners(ExclusionService::from_exclusions(vec![]), scanners)
    }

    #[test]
    fn a_game_listed_twice_is_returned_once() {
        let svc = service(vec![
            Box::new(Fixed(
                ScanSource::Steam,
                vec![
                    g("BG3", "1086940", "/lib/BG3", GamePlatform::Steam),
                    g("BG3", "1086940", "/lib/BG3", GamePlatform::Steam),
                ],
            )),
            // Same folder through another launcher: the Steam entry wins.
            Box::new(Fixed(
                ScanSource::Lutris,
                vec![g("BG3 (Lutris)", "bg3", "/lib/BG3", GamePlatform::Lutris)],
            )),
        ]);

        let games = svc.scan_all_games(&ScanSourcesConfig::default(), None, &NoAnalysis);

        assert_eq!(games.len(), 1);
        assert_eq!(games[0].platform, GamePlatform::Steam);
    }

    #[test]
    fn two_apps_of_one_platform_in_one_folder_are_kept() {
        let svc = service(vec![Box::new(Fixed(
            ScanSource::Steam,
            vec![
                g("A", "1", "/lib/shared", GamePlatform::Steam),
                g("B", "2", "/lib/shared", GamePlatform::Steam),
            ],
        ))]);
        let games = svc.scan_all_games(&ScanSourcesConfig::default(), None, &NoAnalysis);
        assert_eq!(games.len(), 2);
    }

    #[test]
    fn a_launcher_that_is_turned_off_is_not_scanned() {
        let svc = service(vec![
            Box::new(Fixed(
                ScanSource::Steam,
                vec![g("S", "1", "/s", GamePlatform::Steam)],
            )),
            Box::new(Fixed(
                ScanSource::Heroic,
                vec![g("H", "h", "/h", GamePlatform::Epic)],
            )),
            Box::new(Fixed(
                ScanSource::Lutris,
                vec![g("L", "l", "/l", GamePlatform::Lutris)],
            )),
            Box::new(Fixed(
                ScanSource::BattleNet,
                vec![g("B", "b", "/b", GamePlatform::BattleNet)],
            )),
        ]);
        let config = ScanSourcesConfig {
            scan_heroic: false,
            scan_lutris: false,
            scan_battle_net: false,
            ..ScanSourcesConfig::default()
        };
        let games = svc.scan_all_games(&config, None, &NoAnalysis);
        assert_eq!(
            games.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
            ["S"]
        );
    }

    #[test]
    fn every_source_has_a_switch_defaulting_to_on() {
        let config = ScanSourcesConfig::default();
        assert!(ScanSource::ALL.iter().all(|s| s.enabled(&config)));
    }

    #[test]
    fn a_failing_scanner_does_not_stop_the_others() {
        let svc = service(vec![
            Box::new(Panics),
            Box::new(Fixed(
                ScanSource::Steam,
                vec![g("S", "1", "/s", GamePlatform::Steam)],
            )),
        ]);
        assert_eq!(
            svc.scan_all_games(&ScanSourcesConfig::default(), None, &NoAnalysis)
                .len(),
            1
        );
    }

    #[test]
    fn exclusions_drive_filter_analysis_and_ordering() {
        let svc = GameScannerService::with_scanners(
            ExclusionService::from_exclusions(vec![crate::models::ScanExclusion {
                name: "Proton Experimental".into(),
                ..Default::default()
            }]),
            vec![Box::new(Fixed(
                ScanSource::Steam,
                vec![
                    g("zeta", "3", "D:\\Games\\zeta", GamePlatform::Steam),
                    g("Alpha", "1", "C:\\Games\\alpha", GamePlatform::Steam),
                    g(
                        "Proton Experimental",
                        "2",
                        "C:\\Games\\p",
                        GamePlatform::Steam,
                    ),
                    g("beta", "4", "C:\\Games\\beta", GamePlatform::Steam),
                ],
            ))],
        );
        let allowed = vec!["c:\\".to_string()];
        let analyzer = |game: &mut Game| game.anti_cheat = Some("seen".into());

        let games = svc.scan_all_games(&ScanSourcesConfig::default(), Some(&allowed), &analyzer);

        let names: Vec<_> = games.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "beta"]);
        assert!(
            games
                .iter()
                .all(|g| g.anti_cheat.as_deref() == Some("seen"))
        );
    }

    #[test]
    fn path_roots_follow_get_path_root() {
        assert_eq!(path_root("C:\\Games\\x"), "C:\\");
        assert_eq!(path_root("c:/x"), "c:/");
        assert_eq!(path_root("/mnt/x"), "/");
        assert_eq!(path_root("relative"), "");
    }

    #[test]
    fn custom_folders_are_scanned_and_deduped_against_launchers() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("games");
        std::fs::create_dir_all(root.join("Cool Game")).unwrap();
        std::fs::write(root.join("Cool Game/cool.exe"), "").unwrap();
        let config = ScanSourcesConfig {
            custom_folders: vec![
                root.to_string_lossy().into_owned(),
                root.to_string_lossy().into_owned(),
            ],
            ..ScanSourcesConfig::default()
        };

        let games = service(vec![]).scan_all_games(&config, None, &NoAnalysis);

        assert_eq!(games.len(), 1);
        assert_eq!(games[0].platform, GamePlatform::Custom);
        assert_eq!(games[0].app_id, "Custom_Cool Game");
    }
}
