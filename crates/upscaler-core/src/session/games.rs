// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Scanning, listing and looking up games, their pages, and their cover art.

use super::types::*;
use super::{CancelToken, Result, Session, SessionError};
use crate::analyze::{self, GameAnalyzer as _};
use crate::components::fsr4_swap;
use crate::models::{AppConfiguration, Game, UpscalerFilterMode};
use crate::net::cover_art::CoverArtService;
use crate::net::{NetError, steam_art};
use crate::scan::UserDirs;
use crate::swap::fsr4::{self, Fsr4SwapService};
use std::path::{Path, PathBuf};

/// Why a query did not name one game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    NotFound,
    Ambiguous(Vec<GameSummary>),
}

/// Finds the game a person means: an id (`steam:1245620`), else an exact name, else an
/// install folder, else part of a name, case-insensitively. More than one match at the
/// same step is [`ResolveError::Ambiguous`] with every candidate, never a guess.
pub fn resolve_game<'a>(
    games: &'a [Game],
    query: &str,
) -> std::result::Result<&'a Game, ResolveError> {
    let q = query.trim();
    if q.is_empty() {
        return Err(ResolveError::NotFound);
    }
    let lower = q.to_lowercase();
    let steps: [&dyn Fn(&Game) -> bool; 4] = [
        &|g| game_id(g).to_lowercase() == lower,
        &|g| g.name.to_lowercase() == lower,
        &|g| g.install_path.to_lowercase() == lower,
        &|g| g.name.to_lowercase().contains(&lower),
    ];
    for matches in steps {
        let found: Vec<&Game> = games.iter().filter(|g| matches(g)).collect();
        match found.as_slice() {
            [] => continue,
            [one] => return Ok(one),
            many => {
                return Err(ResolveError::Ambiguous(
                    many.iter().map(|g| GameSummary::of(g)).collect(),
                ));
            }
        }
    }
    Err(ResolveError::NotFound)
}

impl GameFilter {
    /// The filters the toolbar toggles persist in the settings.
    pub fn from_settings(config: &AppConfiguration) -> Self {
        Self {
            search: None,
            hide_without_upscaler: config.scan_sources.upscaler_filter
                == UpscalerFilterMode::HideWithoutUpscaler,
            hide_anti_cheat: config.scan_sources.hide_anti_cheat_games,
            only_installed: false,
        }
    }

    pub fn allows(&self, game: &Game) -> bool {
        if self.hide_without_upscaler && !game.has_upscaler() {
            return false;
        }
        if self.hide_anti_cheat && game.anti_cheat.is_some() {
            return false;
        }
        if self.only_installed && !game.is_optiscaler_installed {
            return false;
        }
        if let Some(s) = self
            .search
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return game.name.to_lowercase().contains(&s.to_lowercase());
        }
        true
    }
}

/// Steam's own folder, for the art it keeps. A small stand-in for the scanner's detection,
/// which does not expose the folders it found.
pub(super) fn guess_steam_root(dirs: &UserDirs) -> Option<PathBuf> {
    if !dirs.is_known() {
        return None;
    }
    let flatpak = dirs.flatpak("com.valvesoftware.Steam");
    [
        dirs.home.join(".steam").join("steam"),
        dirs.home.join(".local").join("share").join("Steam"),
        dirs.data().join("Steam"),
        flatpak.join(".local").join("share").join("Steam"),
        flatpak.join("data").join("Steam"),
        PathBuf::from(r"C:\Program Files (x86)\Steam"),
    ]
    .into_iter()
    .find(|p| p.join("appcache").is_dir() || p.join("userdata").is_dir())
}

impl Session {
    // -- Scan -------------------------------------------------------------------------

    /// Scans every enabled launcher and custom folder, analyses what is in each game's
    /// folder (served from the analyzer cache while the folder is unchanged), remembers the
    /// result for every other call and flushes the cache to disk. Returns all games, before
    /// any list filter. Scanning is read-only and makes no network connection.
    pub fn scan_games(&self, progress: ProgressFn) -> Vec<GameSummary> {
        self.scan(false, progress)
    }

    /// [`Session::scan_games`] when the user asked for it: every game folder is read again,
    /// so a file changed anywhere below it is seen.
    pub fn rescan_games(&self, progress: ProgressFn) -> Vec<GameSummary> {
        self.scan(true, progress)
    }

    fn scan(&self, force: bool, progress: ProgressFn) -> Vec<GameSummary> {
        progress(&Progress::step("Scanning your libraries..."));
        self.warm_analyzer();
        let config = self.settings();
        let allowed = (!config.scan_drive_roots.is_empty()).then_some(&config.scan_drive_roots[..]);
        let analyzer = |game: &mut Game| self.analyzer.analyze_game(game, force);
        let games = self
            .scanner
            .scan_all_games(&config.scan_sources, allowed, &analyzer);
        analyze::flush_cache_to_disk();
        crate::log!("[Session] Scan found {} game(s).", games.len());
        let summaries = games.iter().map(GameSummary::of).collect();
        {
            let mut state = self.state();
            state.games = games;
            state.scanned = true;
        }
        progress(&Progress::step("Scan finished."));
        summaries
    }

    /// True once a scan has run in this session.
    pub fn has_scanned(&self) -> bool {
        self.state().scanned
    }

    /// The games from the last scan that pass `filter`.
    pub fn list_games(&self, filter: &GameFilter) -> Vec<GameSummary> {
        self.state()
            .games
            .iter()
            .filter(|g| filter.allows(g))
            .map(GameSummary::of)
            .collect()
    }

    /// The scanned games, as the scan produced them.
    pub fn games(&self) -> Vec<Game> {
        self.state().games.clone()
    }

    /// Adds a game the scan did not find (a folder the user pointed at), or replaces the
    /// one with the same id. For hosts that keep their own manual list.
    pub fn add_game(&self, game: Game) -> GameSummary {
        let summary = GameSummary::of(&game);
        let mut state = self.state();
        match state.games.iter_mut().find(|g| game_id(g) == summary.id) {
            Some(slot) => *slot = game,
            None => state.games.push(game),
        }
        summary
    }

    /// The game a query names (see [`resolve_game`]).
    pub fn find_game(&self, query: &str) -> Result<GameSummary> {
        self.game(query).map(|g| GameSummary::of(&g))
    }

    /// A copy of the game a query names.
    pub fn game(&self, query: &str) -> Result<Game> {
        let state = self.state();
        match resolve_game(&state.games, query) {
            Ok(game) => Ok(game.clone()),
            Err(ResolveError::NotFound) => Err(SessionError::NoSuchGame(query.to_string())),
            Err(ResolveError::Ambiguous(candidates)) => Err(SessionError::Ambiguous {
                query: query.to_string(),
                candidates,
            }),
        }
    }

    /// Puts a changed game back in the list.
    pub(super) fn store_game(&self, game: &Game) {
        let id = game_id(game);
        let mut state = self.state();
        if let Some(slot) = state
            .games
            .iter_mut()
            .find(|g| game_id(g) == id || g.install_path == game.install_path)
        {
            *slot = game.clone();
        }
    }

    /// Re-reads a game's folder, ignoring the cached result. The analyzer caches on the
    /// folder's write stamp, which does not change when a file is edited in place.
    pub fn refresh_game(&self, query: &str) -> Result<GameSummary> {
        let mut game = self.game(query)?;
        self.reanalyze(&mut game);
        Ok(GameSummary::of(&game))
    }

    pub(super) fn reanalyze(&self, game: &mut Game) {
        self.read_again(game);
        self.store_game(game);
    }

    /// Reads the game's folder as it is now, without touching the game list.
    pub(super) fn read_again(&self, game: &mut Game) {
        self.warm_analyzer();
        analyze::invalidate_cache_for_path(Path::new(&game.install_path));
        self.analyzer.analyze_game(game, true);
    }

    // -- A game's page ----------------------------------------------------------------

    /// Where OptiScaler actually sits for this game. Usually the install folder, but some
    /// games (UE5) put the executable, and so the mod and its ini, in a nested Binaries
    /// folder, which the manifest recorded at install time.
    pub fn installed_directory(&self, game: &Game) -> String {
        let store = self.installer.store();
        let mut candidates = Vec::new();
        if !game.executable_path.is_empty()
            && let Some(dir) = Path::new(&game.executable_path).parent()
            && !dir.as_os_str().is_empty()
        {
            candidates.push(dir.to_path_buf());
        }
        if !game.install_path.is_empty() {
            candidates.push(PathBuf::from(&game.install_path));
        }
        for dir in candidates {
            if let Some(m) = store.load_manifest(&dir) {
                if let Some(recorded) = m
                    .installed_game_directory
                    .as_deref()
                    .filter(|r| !r.is_empty() && Path::new(r).is_dir())
                {
                    return recorded.to_string();
                }
                return dir.to_string_lossy().into_owned();
            }
        }
        game.install_path.clone()
    }

    /// True when a committed OptiScaler install is recorded for this game.
    pub fn has_install(&self, query: &str) -> Result<bool> {
        Ok(self.installer.has_install(&self.game(query)?))
    }

    /// Everything a game's page shows.
    pub fn game_info(&self, query: &str) -> Result<GameInfo> {
        let game = self.game(query)?;
        let _ = self.dll_swaps.forget_stale_swaps(&game);
        self.fsr4.forget_stale(&game);
        Ok(GameInfo {
            summary: GameSummary::of(&game),
            installed_directory: self.installed_directory(&game),
            has_install: self.installer.has_install(&game),
            swap_slots: self.dll_swaps.slots(&game),
            fsr4: self.fsr4_overview_of(&game),
            launch: super::launch::launch_command(&game),
            game,
        })
    }

    /// FSR 4 without OptiScaler, as a game's page needs it. Opens every DLL in the folder.
    pub fn fsr4_overview(&self, query: &str) -> Result<Fsr4Overview> {
        let game = self.game(query)?;
        self.fsr4.forget_stale(&game);
        Ok(self.fsr4_overview_of(&game))
    }

    fn fsr4_overview_of(&self, game: &Game) -> Fsr4Overview {
        let active = self.fsr4.current(game);
        let optiscaler = self.fsr4.optiscaler_installed(game);
        let files = if active.is_none() && !optiscaler {
            Fsr4SwapService::scan(game)
        } else {
            Vec::new()
        };
        let offered = active.is_none() && !optiscaler && !fsr4_swap::targets(&files).is_empty();
        Fsr4Overview {
            game_files: files
                .iter()
                .map(|f| Fsr4GameFile {
                    path: f.full_path.to_string_lossy().into_owned(),
                    role: format!("{:?}", f.role),
                    version: f.version_text(),
                })
                .collect(),
            active_build: active.as_ref().map(|m| m.build_label.clone()),
            standing: active.is_some().then(|| fsr4::standing_of(active.as_ref())),
            optiscaler_installed: optiscaler,
            offered,
            refusal: if active.is_none() {
                self.fsr4.refusal(game)
            } else {
                None
            },
        }
    }

    // -- Cover art --------------------------------------------------------------------

    /// Steam's own art for a game, already on disk. No network, never slow.
    pub fn local_cover_path(&self, query: &str) -> Result<Option<PathBuf>> {
        let game = self.game(query)?;
        Ok(self
            .steam_root
            .as_deref()
            .filter(|_| !game.app_id.is_empty())
            .and_then(|root| {
                (game.platform == crate::models::GamePlatform::Steam)
                    .then(|| steam_art::local_cover(root, &game.app_id))
                    .flatten()
            }))
    }

    /// A game's cover: Steam's art on disk first, then the cache, then the Steam CDN when
    /// `download_cover_art` is on. `None` when there is none to be had.
    pub fn cover_path(&self, query: &str, cancel: &CancelToken) -> Result<Option<PathBuf>> {
        let game = self.game(query)?;
        let download = self.settings().download_cover_art;
        let mut service =
            CoverArtService::new(self.http.clone(), self.steam_root.clone(), download);
        if let Some(base) = &self.cdn_base {
            service = service.with_cdn_base(base);
        }
        match service.get_cover(&game, cancel) {
            Ok(path) => Ok(path),
            Err(NetError::Cancelled) => Err(SessionError::Cancelled),
            Err(e) => Err(e.into()),
        }
    }
}
