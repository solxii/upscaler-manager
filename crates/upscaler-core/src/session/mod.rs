// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The orchestration layer every front end calls. Replaces
//! src/UpscalerManager.App/Services/ManagerService.cs, minus everything that is a view
//! concern (pickers, page state, dialogs).
//!
//! A [`Session`] owns the config, the component manager, the installer, the scanner and
//! analyzer, the swap services, storage, profiles and GPU detection, and exposes the
//! operations the UI, the command line and a future MCP server share. Inputs and results are
//! plain serde types (see [`types`]); progress goes through a callback; long operations take
//! a [`CancelToken`].
//!
//! ```ignore
//! let session = Session::new();
//! session.scan_games(&mut |p| eprintln!("{}", p.message));
//! let game = session.find_game("cyberpunk")?;           // id or name, ambiguity is an error
//! let preview = session.install_preview(&request)?;     // nothing written
//! let report = session.install(&request, &mut |p| ..., &CancelToken::new())?;
//! ```
//!
//! # Threads and locking
//!
//! `Session` is `Send + Sync`; the UI calls it from a worker thread and may share it with
//! others. Every method takes `&self`.
//!
//! * The component manager (config, release lists, caches, downloads) sits behind one mutex.
//!   Reading the settings or a version list waits while a download holds it for a single
//!   `ensure_*` call; the install takes it per step, not for the whole install, so other
//!   calls get in between. Settings reads never wait on a game operation.
//! * The scanned game list has its own short-held lock, never held across disk or network.
//! * One game takes one write operation at a time (install, remove, repair, swap, undo,
//!   FSR 4): a second one on the same game fails at once with "Another change is already
//!   running in <game>." instead of queueing. Different games run in parallel.
//! * Lock order is state, then components, then nothing else. Nothing calls back into the
//!   session while holding a lock, with one exception: download percent callbacks run while
//!   the components lock is held, so a progress callback must not call back into the
//!   session (send the value to another thread instead).
//! * Cancelling a [`CancelToken`] stops listings and downloads between chunks. The file
//!   writes of an install, swap or removal are not interrupted: they are transactional, and
//!   cancelling during one lets it finish (or roll back) rather than leave a half state.
//!
//! # What stays outside
//!
//! Window state, view models, file pickers and dialogs are the front end's. The one trait
//! the front end implements is [`SelfUpdateHost`] (replacing the process after an update).
//! Launching a game starts the launcher; the game is not tracked afterwards.

mod components;
mod doctor;
mod games;
mod imports;
mod install;
mod launch;
mod omni;
mod storage;
mod swaps;
#[cfg(test)]
mod tests;
pub mod types;
mod update;

pub use games::{ResolveError, resolve_game};
pub use launch::launch_command;
pub use types::*;

pub use crate::net::CancelToken;
pub use crate::net::app_update::SelfUpdateHost;

use crate::analyze::{self, AnalyzerHost, GameAnalyzerService};
use crate::backup::BackupStore;
use crate::exclusions::ExclusionService;
use crate::gpu::{self, GpuInfo, RadeonGeneration};
use crate::install::{InstallError, Installer};
use crate::manage::{
    AmdDriverLibrary, ComponentManager, CustomDllStore, DllLibrary, ManageError,
    ManualComponentProvider, ManualComponentRequest,
};
use crate::models::{AppConfiguration, Game};
use crate::net::{GitHubClient, HttpClient, NetError};
use crate::paths;
use crate::profiles::{ProfileError, ProfileStore};
use crate::scan::{GameScanner, GameScannerService, UserDirs};
use crate::swap::dll::{DllSwapService, SwapError};
use crate::swap::fsr4::Fsr4SwapService;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Why an operation did not happen. Every message is meant to be shown as it stands.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    /// A refusal or a failure with its own plain-language message.
    #[error("{0}")]
    Message(String),
    #[error("No game matches '{0}'. Try `scan` to list them.")]
    NoSuchGame(String),
    #[error("'{query}' matches {} games. Be more specific, or use an id.", .candidates.len())]
    Ambiguous {
        query: String,
        candidates: Vec<GameSummary>,
    },
    /// "latest" was asked for and nothing newer than the game's own file exists. Nothing
    /// was changed.
    #[error("{0}")]
    AlreadyNewest(String),
    /// An install or swap in a game with anti-cheat, without the user's agreement.
    #[error(
        "{game} uses {anti_cheat}. Changing its files can get you banned in online play, so \
         nothing was changed. If you accept the risk, do it in the app window or with the \
         command line, which ask you first."
    )]
    AntiCheat { game: String, anti_cheat: String },
    #[error("Cancelled.")]
    Cancelled,
    #[error(transparent)]
    Install(#[from] InstallError),
    #[error(transparent)]
    Swap(#[from] SwapError),
    #[error(transparent)]
    Manage(#[from] ManageError),
    #[error(transparent)]
    Net(#[from] NetError),
    #[error(transparent)]
    Profile(#[from] ProfileError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl SessionError {
    pub(crate) fn msg(text: impl Into<String>) -> Self {
        Self::Message(text.into())
    }

    pub fn is_cancelled(&self) -> bool {
        match self {
            Self::Cancelled => true,
            Self::Manage(e) => e.is_cancelled(),
            Self::Net(NetError::Cancelled) => true,
            _ => false,
        }
    }

    pub fn is_rate_limited(&self) -> bool {
        match self {
            Self::Manage(e) => e.is_rate_limited(),
            Self::Net(NetError::RateLimited { .. }) => true,
            _ => false,
        }
    }
}

pub type Result<T> = std::result::Result<T, SessionError>;

/// Where the GPU comes from.
#[derive(Debug, Clone, Default)]
pub enum GpuSource {
    /// Ask the platform (lspci and sysfs on Linux). Done once, on first need.
    #[default]
    Detect,
    /// A fixed answer, for tests and for hosts that know better.
    Fixed(Option<GpuInfo>),
}

/// Clock, stagger between listings and download waits.
pub type ComponentTiming = (fn() -> i64, Duration, Vec<Duration>);

/// Overrides for the parts of a session that normally come from the machine. Everything is
/// optional; `SessionOptions::default()` is the real app.
#[derive(Default)]
pub struct SessionOptions {
    /// The settings to start with, instead of the config file's.
    pub config: Option<AppConfiguration>,
    /// Another GitHub API root (tests run a local server).
    pub github_base: Option<String>,
    /// Another network client.
    pub http: Option<HttpClient>,
    pub gpu: GpuSource,
    /// Other launchers' scanners, instead of the ones for this OS.
    pub scanners: Option<Vec<Box<dyn GameScanner>>>,
    /// The Steam folder for local cover art; `Some(None)` for none.
    pub steam_root: Option<Option<PathBuf>>,
    /// Another Steam art CDN root.
    pub cdn_base: Option<String>,
    /// Another DLL index URL.
    pub repository_manifest_url: Option<String>,
    /// Clock, stagger between listings and download waits (tests).
    pub component_timing: Option<ComponentTiming>,
}

/// Lets `import_nukem_fg` use the component manager's own bookkeeping: it asks for the file,
/// and this hands it the one the caller named.
#[derive(Default)]
struct PendingFile(Arc<Mutex<Option<PathBuf>>>);

impl ManualComponentProvider for PendingFile {
    fn provide(&self, request: &ManualComponentRequest) -> bool {
        let Some(source) = self.0.lock().ok().and_then(|mut p| p.take()) else {
            return false;
        };
        let target = request.target_cache_path.join(&request.required_file_name);
        let copy = || -> std::io::Result<()> {
            std::fs::create_dir_all(&request.target_cache_path)?;
            // Whole or not at all, and safe when the file named is the one held already.
            crate::fsutil::copy_atomic(&source, &target)
        };
        match copy() {
            Ok(()) => true,
            Err(e) => {
                crate::log!("[Nukem] Could not copy {}: {e}", source.display());
                false
            }
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    games: Vec<Game>,
    scanned: bool,
    gpu: Option<Option<GpuInfo>>,
}

/// The orchestration object. See the [module docs](self) for the threading rules.
pub struct Session {
    components: Mutex<ComponentManager>,
    state: Mutex<State>,
    busy: Mutex<HashSet<String>>,
    installer: Installer,
    analyzer: GameAnalyzerService,
    scanner: GameScannerService,
    dll_swaps: DllSwapService,
    fsr4: Fsr4SwapService,
    library: DllLibrary,
    amd: AmdDriverLibrary,
    custom: CustomDllStore,
    profiles: ProfileStore,
    http: HttpClient,
    github: GitHubClient,
    gpu_source: GpuSource,
    steam_root: Option<PathBuf>,
    cdn_base: Option<String>,
    repository_manifest_url: Option<String>,
    nukem_pending: Arc<Mutex<Option<PathBuf>>>,
    config_notice: Option<String>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Held while one write operation runs on a game.
pub(crate) struct OpGuard<'a> {
    set: &'a Mutex<HashSet<String>>,
    key: String,
}

impl Drop for OpGuard<'_> {
    fn drop(&mut self) {
        lock(self.set).remove(&self.key);
    }
}

impl Session {
    /// The real app: config, data folders and scanners of this machine.
    pub fn new() -> Self {
        Self::with_options(SessionOptions::default())
    }

    pub fn with_options(options: SessionOptions) -> Self {
        let loaded = match options.config.clone() {
            Some(config) => crate::manage::Loaded {
                config,
                notice: None,
            },
            None => crate::manage::load_default_configuration(),
        };
        let config = loaded.config;
        let http = options
            .http
            .clone()
            .unwrap_or_else(|| HttpClient::new(Some(&config.network)));
        let mut github =
            GitHubClient::new(http.clone()).with_etag_cache(GitHubClient::default_etag_dir());
        if let Some(base) = &options.github_base {
            github = github.with_base(base);
        }

        let pending = Arc::new(Mutex::new(None));
        let mut components = ComponentManager::with_parts(
            paths::root(),
            paths::cache(),
            config.clone(),
            http.clone(),
            github.clone(),
        )
        .with_manual_provider(Box::new(PendingFile(pending.clone())));
        if let Some((clock, stagger, backoff)) = options.component_timing.clone() {
            components = components.with_timing(clock, stagger, backoff);
        }

        let store = BackupStore::new().unwrap_or_else(|e| {
            // The folder cannot be made: every operation will say so when it fails.
            crate::log!("[Session] Could not open the backup store: {e}");
            BackupStore::with_root(std::env::temp_dir().join("upscaler-manager-backups"))
                .expect("a temp folder can be made")
        });
        let installer = Installer::with_store(store.clone());
        let analyzer =
            GameAnalyzerService::new(Box::new(installer.clone()) as Box<dyn AnalyzerHost>);
        let dirs = UserDirs::from_env();
        let scanners = options
            .scanners
            .unwrap_or_else(|| crate::scan::default_scanners(&dirs));
        let scanner = GameScannerService::with_scanners(
            ExclusionService::new(&paths::config_file()),
            scanners,
        );
        let profiles = ProfileStore::new().unwrap_or_else(|e| {
            crate::log!("[Session] Could not open the profile store: {e}");
            ProfileStore::with_root(std::env::temp_dir().join("upscaler-manager-profiles"))
                .expect("a temp folder can be made")
        });
        let steam_root = options
            .steam_root
            .unwrap_or_else(|| games::guess_steam_root(&dirs));

        Self {
            components: Mutex::new(components),
            config_notice: loaded.notice,
            state: Mutex::new(State::default()),
            busy: Mutex::new(HashSet::new()),
            dll_swaps: DllSwapService::with_store(store.clone()),
            fsr4: Fsr4SwapService::with_store(store),
            installer,
            analyzer,
            scanner,
            library: DllLibrary::new(),
            amd: AmdDriverLibrary::new(),
            custom: CustomDllStore::new(),
            profiles,
            http,
            github,
            gpu_source: options.gpu,
            steam_root,
            cdn_base: options.cdn_base,
            repository_manifest_url: options.repository_manifest_url,
            nukem_pending: pending,
        }
    }

    // -- Plumbing ---------------------------------------------------------------------

    pub(crate) fn components(&self) -> MutexGuard<'_, ComponentManager> {
        lock(&self.components)
    }

    pub(super) fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// One write operation per game at a time.
    pub(crate) fn begin(&self, game: &Game) -> Result<OpGuard<'_>> {
        let key = game.install_path.to_lowercase();
        if !lock(&self.busy).insert(key.clone()) {
            return Err(SessionError::msg(format!(
                "Another change is already running in {}.",
                game.name
            )));
        }
        Ok(OpGuard {
            set: &self.busy,
            key,
        })
    }

    /// Refuses to change a game with anti-cheat unless the user agreed to it.
    pub(crate) fn check_anti_cheat(game: &Game, allow: bool) -> Result<()> {
        match &game.anti_cheat {
            Some(anti_cheat) if !allow => Err(SessionError::AntiCheat {
                game: game.name.clone(),
                anti_cheat: anti_cheat.clone(),
            }),
            _ => Ok(()),
        }
    }

    pub(crate) fn check_cancel(cancel: &CancelToken) -> Result<()> {
        if cancel.is_cancelled() {
            Err(SessionError::Cancelled)
        } else {
            Ok(())
        }
    }

    // -- Settings ---------------------------------------------------------------------

    /// A copy of the settings.
    pub fn settings(&self) -> AppConfiguration {
        self.components().config().clone()
    }

    /// What to tell the user about the settings file, when a damaged one was set aside.
    pub fn config_notice(&self) -> Option<&str> {
        self.config_notice.as_deref()
    }

    /// Changes the settings and saves them to config.json. Returns what `change` returns.
    pub fn update_settings<R>(&self, change: impl FnOnce(&mut AppConfiguration) -> R) -> R {
        self.components().update_configuration(change)
    }

    // -- GPU --------------------------------------------------------------------------

    /// The GPU the app reports: the discrete one, else the first. Detected once; detection
    /// shells out to lspci on Linux.
    pub fn primary_gpu(&self) -> Option<GpuInfo> {
        if let Some(known) = self.state().gpu.clone() {
            return known;
        }
        let detected = match &self.gpu_source {
            GpuSource::Fixed(g) => g.clone(),
            GpuSource::Detect => {
                gpu::platform_detector().and_then(|d| d.discrete_gpu().or_else(|| d.primary_gpu()))
            }
        };
        self.state().gpu = Some(detected.clone());
        detected
    }

    /// Which Radeon generation this machine's GPU is, for anything cut per generation.
    pub fn gpu_generation(&self) -> RadeonGeneration {
        gpu::radeon_generation(self.primary_gpu().as_ref())
    }

    /// Why this GPU gets no faster FSR 4 build, or `None` when it gets both.
    pub fn faster_fsr4_refusal(&self) -> Option<String> {
        crate::components::fsr4_shader_overrides::refusal_for(self.gpu_generation())
            .map(str::to_string)
    }

    /// Whether an install should place AMD driver files unless told otherwise: on Linux,
    /// where there is no AMD driver store for OptiScaler to find them in. On Windows the
    /// installed driver provides them, and a copy next to OptiScaler would pin an older one.
    pub fn driver_files_needed() -> bool {
        cfg!(target_os = "linux")
    }

    /// The analyzer cache is read from disk once, before the first scan or analysis.
    fn warm_analyzer(&self) {
        analyze::load_cache_from_disk();
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(dead_code)]
fn assert_send_sync() {
    fn is<T: Send + Sync>() {}
    is::<Session>();
}

#[cfg(test)]
mod pending_file_tests {
    use super::*;

    /// Choosing the copy the app already holds must not empty it.
    #[test]
    fn providing_the_cached_file_to_itself_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let held = dir.path().join("dlssg_to_fsr3_amd_is_better.dll");
        std::fs::write(&held, "the dll").unwrap();
        let pending = PendingFile(Arc::new(Mutex::new(Some(held.clone()))));
        pending.provide(&ManualComponentRequest {
            component_name: String::new(),
            required_file_name: "dlssg_to_fsr3_amd_is_better.dll".into(),
            target_cache_path: dir.path().into(),
            is_update: true,
        });
        assert_eq!(std::fs::read_to_string(&held).unwrap(), "the dll");
    }
}
