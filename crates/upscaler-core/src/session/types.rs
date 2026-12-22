// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The plain, serializable inputs and results of [`super::Session`].
//!
//! Everything here is `serde`-serializable (snake_case JSON) so a command line, an MCP
//! server and the UI can all speak it. Requests have `#[serde(default)]` throughout, so a
//! caller only names what it cares about.

use crate::components::{FasterFsr4Kind, Fsr4Backend, Fsr4ModelChoice, SpoofMethod};
use crate::ini::IniKeyChange;
use crate::models::{Game, GamePlatform};
use crate::net::download::Transfer;
use crate::swap::dll::{SwapSlot, SwapStanding};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

// ---------------------------------------------------------------------------------------
// Progress
// ---------------------------------------------------------------------------------------

/// One progress report: what is happening now, and how far along a download is.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Progress {
    pub message: String,
    /// 0 to 100 while a download runs, otherwise `None`.
    pub percent: Option<f64>,
    /// Bytes done and bytes expected while a download runs with a declared length.
    pub bytes: Option<(u64, u64)>,
    /// Which step of how many while files go into a game (counted from 1), otherwise `None`.
    pub steps: Option<(u32, u32)>,
}

impl Progress {
    pub fn step(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            percent: None,
            bytes: None,
            steps: None,
        }
    }
    pub fn percent(message: impl Into<String>, percent: f64) -> Self {
        Self {
            message: message.into(),
            percent: Some(percent),
            bytes: None,
            steps: None,
        }
    }
    /// A download that knows its length: the percentage and the byte counts.
    pub fn transfer(message: impl Into<String>, t: Transfer) -> Self {
        Self {
            message: message.into(),
            percent: Some(t.percent()),
            bytes: Some((t.done, t.total)),
            steps: None,
        }
    }
    /// A step of the install: its words and where it stands in the whole.
    pub fn numbered(message: impl Into<String>, n: u32, of: u32) -> Self {
        Self {
            message: message.into(),
            percent: None,
            bytes: None,
            steps: Some((n, of.max(n))),
        }
    }
}

/// The callback long operations report through. Called on the thread running the operation.
pub type ProgressFn<'a> = &'a mut dyn FnMut(&Progress);

// ---------------------------------------------------------------------------------------
// Games
// ---------------------------------------------------------------------------------------

/// A stable name for a game: `<platform>:<app id>`, or `<platform>:<hash of the folder>` for
/// games with no app id. Unique per game in a scan, and the same across scans.
pub fn game_id(game: &Game) -> String {
    let platform = platform_name(game.platform);
    if !game.app_id.trim().is_empty() {
        format!("{platform}:{}", game.app_id.trim())
    } else {
        use sha2::{Digest, Sha256};
        let digest = hex::encode(Sha256::digest(game.install_path.to_lowercase().as_bytes()));
        format!("{platform}:{}", &digest[..10])
    }
}

pub fn platform_name(platform: GamePlatform) -> &'static str {
    match platform {
        GamePlatform::Steam => "steam",
        GamePlatform::Epic => "epic",
        GamePlatform::GOG => "gog",
        GamePlatform::Xbox => "xbox",
        GamePlatform::EA => "ea",
        GamePlatform::BattleNet => "battlenet",
        GamePlatform::Ubisoft => "ubisoft",
        GamePlatform::Manual => "manual",
        GamePlatform::Custom => "custom",
        GamePlatform::Amazon => "amazon",
        GamePlatform::Lutris => "lutris",
    }
}

/// One row of the game list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GameSummary {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub install_path: String,
    pub app_id: String,
    pub optiscaler_installed: bool,
    pub optiscaler_version: Option<String>,
    pub dlss_version: Option<String>,
    pub dlss_frame_gen_version: Option<String>,
    pub fsr_version: Option<String>,
    pub xess_version: Option<String>,
    pub anti_cheat: Option<String>,
    pub has_upscaler: bool,
    /// The game can be started through its launcher.
    pub launchable: bool,
}

impl GameSummary {
    pub fn of(game: &Game) -> Self {
        Self {
            id: game_id(game),
            name: game.name.clone(),
            platform: platform_name(game.platform).to_string(),
            install_path: game.install_path.clone(),
            app_id: game.app_id.clone(),
            optiscaler_installed: game.is_optiscaler_installed,
            optiscaler_version: game.optiscaler_version.clone(),
            dlss_version: game.dlss_version.clone(),
            dlss_frame_gen_version: game.dlss_frame_gen_version.clone(),
            fsr_version: game.fsr_version.clone(),
            xess_version: game.xess_version.clone(),
            anti_cheat: game.anti_cheat.clone(),
            has_upscaler: game.has_upscaler(),
            launchable: super::launch::launch_command(game).is_some(),
        }
    }
}

/// Which games the list shows. [`GameFilter::from_settings`] is what the toolbar toggles
/// persist; the games are always all scanned, so turning a filter off needs no new scan.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameFilter {
    /// Case-insensitive part of the name.
    pub search: Option<String>,
    pub hide_without_upscaler: bool,
    pub hide_anti_cheat: bool,
    /// Only games this app has put OptiScaler in.
    pub only_installed: bool,
}

/// A game's page: the summary, the raw record, and what can be done to it.
#[derive(Debug, Clone, Serialize)]
pub struct GameInfo {
    pub summary: GameSummary,
    /// The scan's record, in the shape the config files use (PascalCase).
    pub game: Game,
    /// The folder OptiScaler sits in, which is not always the install folder.
    pub installed_directory: String,
    /// A committed install is recorded in the backup store.
    pub has_install: bool,
    pub swap_slots: Vec<SwapSlot>,
    pub fsr4: Fsr4Overview,
    pub launch: Option<LaunchCommand>,
}

/// How a launcher is started for a game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LaunchCommand {
    pub program: String,
    pub args: Vec<String>,
}

impl LaunchCommand {
    /// The command as a person would type it.
    pub fn display(&self) -> String {
        std::iter::once(self.program.as_str())
            .chain(self.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

// ---------------------------------------------------------------------------------------
// Doctor
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    Ok,
    /// Worth knowing, nothing to fix.
    Note,
    Warn,
    Fail,
}

/// One line of the game's health check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub label: String,
    pub state: CheckState,
    pub detail: String,
}

impl Check {
    pub fn new(label: &str, state: CheckState, detail: impl Into<String>) -> Self {
        Self {
            label: label.to_string(),
            state,
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub game: GameSummary,
    pub checks: Vec<Check>,
    /// No check failed (warnings do not count).
    pub healthy: bool,
    /// An earlier install stopped halfway; a repair puts the game's files back.
    pub unfinished_install: bool,
}

// ---------------------------------------------------------------------------------------
// Components
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Stable,
    Beta,
    Nightly,
}

impl std::str::FromStr for Channel {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "stable" => Ok(Self::Stable),
            "beta" => Ok(Self::Beta),
            "nightly" => Ok(Self::Nightly),
            other => Err(format!(
                "Unknown channel '{other}'. Use stable, beta or nightly."
            )),
        }
    }
}

/// One OptiScaler release on offer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VersionEntry {
    pub version: String,
    pub channel: Channel,
    /// The newest of its channel.
    pub latest: bool,
    /// Already in the cache, so installing it needs no download.
    pub downloaded: bool,
    /// How a person reads it (nightlies by their date).
    pub label: String,
}

/// What the last component check knows. Nothing here is installed or downloaded.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ComponentUpdates {
    /// False when listing is switched off in Settings and the lists come from the cache.
    pub listed_from_network: bool,
    pub rate_limited: bool,
    /// Why a check did not complete, in plain words.
    pub error: Option<String>,
    pub latest_stable: Option<String>,
    pub latest_beta: Option<String>,
    pub latest_nightly: Option<String>,
    /// The OptiScaler version this app last installed.
    pub optiscaler_installed: Option<String>,
    pub optiscaler_update_available: bool,
    pub fakenvapi_installed: Option<String>,
    pub fakenvapi_latest: Option<String>,
    pub fakenvapi_update_available: bool,
    pub nukem_fg_installed: Option<String>,
    pub nukem_fg_latest: Option<String>,
    pub nukem_fg_update_available: bool,
    pub extras_latest: Option<String>,
    pub optipatcher_latest: Option<String>,
}

// ---------------------------------------------------------------------------------------
// Install
// ---------------------------------------------------------------------------------------

/// Where the FSR 4 files come from (the C# `Fsr4Backend`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    /// OptiScaler's own files only.
    #[default]
    Default,
    /// A community INT8 build from OptiScaler-Extras.
    Int8,
    /// The DLLs you imported, laid over the install.
    Custom,
    /// The faster FSR 4.1.1 builds (Radeon, not RX 9000).
    Faster,
    /// Several builds behind the omniloader.
    Omniloader,
}

impl From<BackendKind> for Fsr4Backend {
    fn from(k: BackendKind) -> Self {
        match k {
            BackendKind::Default => Self::Default,
            BackendKind::Int8 => Self::Int8Community,
            BackendKind::Custom => Self::CustomMerged,
            BackendKind::Faster => Self::FasterShaders,
            BackendKind::Omniloader => Self::Omniloader,
        }
    }
}

impl std::str::FromStr for BackendKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "default" | "optiscaler" => Ok(Self::Default),
            "int8" | "extras" => Ok(Self::Int8),
            "custom" => Ok(Self::Custom),
            "faster" => Ok(Self::Faster),
            "omni" | "omniloader" => Ok(Self::Omniloader),
            other => Err(format!(
                "Unknown FSR 4 source '{other}'. Use default, int8, custom, faster or omni."
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpoofKind {
    #[default]
    Off,
    On,
    Auto,
    Optipatcher,
}

impl From<SpoofKind> for SpoofMethod {
    fn from(k: SpoofKind) -> Self {
        match k {
            SpoofKind::Off => Self::Off,
            SpoofKind::On => Self::On,
            SpoofKind::Auto => Self::Auto,
            SpoofKind::Optipatcher => Self::OptiPatcher,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelKind {
    #[default]
    Auto,
    Fp8,
    Int8,
    Int8Rdna2,
    Int8Lite,
}

impl From<ModelKind> for Fsr4ModelChoice {
    fn from(k: ModelKind) -> Self {
        match k {
            ModelKind::Auto => Self::Auto,
            ModelKind::Fp8 => Self::Fp8,
            ModelKind::Int8 => Self::Int8,
            ModelKind::Int8Rdna2 => Self::Int8Rdna2,
            ModelKind::Int8Lite => Self::Int8Lite,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FasterKind {
    #[default]
    Exact,
    Lossy,
    LiteExact,
    LiteLossy,
}

impl FasterKind {
    /// The build a `faster:<id>` build id names.
    pub fn from_id(id: &str) -> Self {
        match FasterFsr4Kind::from_id(id) {
            FasterFsr4Kind::Exact => Self::Exact,
            FasterFsr4Kind::Lossy => Self::Lossy,
            FasterFsr4Kind::LiteExact => Self::LiteExact,
            FasterFsr4Kind::LiteLossy => Self::LiteLossy,
        }
    }
}

impl From<FasterKind> for FasterFsr4Kind {
    fn from(k: FasterKind) -> Self {
        match k {
            FasterKind::Exact => Self::Exact,
            FasterKind::Lossy => Self::Lossy,
            FasterKind::LiteExact => Self::LiteExact,
            FasterKind::LiteLossy => Self::LiteLossy,
        }
    }
}

/// An imported AMD driver file, picked by name and version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriverRef {
    /// `amdxcffx64.dll` or `amdvkffx64.dll`.
    pub file: String,
    pub version: String,
}

/// Everything one install needs, as plain data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InstallRequest {
    /// A game id, or a name (see [`super::resolve_game`]).
    pub game: String,
    /// An OptiScaler version; `None` is the latest stable.
    pub version: Option<String>,
    pub backend: BackendKind,
    /// For [`BackendKind::Int8`]: a version from OptiScaler-Extras; `None` is the latest.
    pub int8_version: Option<String>,
    /// An id from the upscaler catalogue: `auto`, `ffx`, `dlss`, `xess`, `fsr22`, `fsr21`.
    pub upscaler: String,
    /// For `ffx`: which provider, 0 being the newest.
    pub ffx_provider_index: Option<i32>,
    pub add_fakenvapi: bool,
    pub add_nukem_fg: bool,
    pub spoof: SpoofKind,
    pub fsr4_model: ModelKind,
    /// Run FSR 4 even on a GPU OptiScaler does not list.
    pub fsr4_force: bool,
    pub fsr4_watermark: bool,
    pub driver_files: Vec<DriverRef>,
    /// An OptiScaler.ini profile by name; `None` keeps OptiScaler's own default.
    pub profile: Option<String>,
    pub faster_kind: FasterKind,
    /// For [`BackendKind::Omniloader`]: build ids (see [`super::Session::omni_build_options`]).
    pub omni_builds: Vec<String>,
    /// The user was told the game has anti-cheat and agreed to change it anyway. Without
    /// it such a game is refused.
    pub allow_anti_cheat: bool,
}

impl Default for InstallRequest {
    fn default() -> Self {
        Self {
            game: String::new(),
            version: None,
            backend: BackendKind::Default,
            int8_version: None,
            upscaler: crate::components::upscaler_choice::AUTO_ID.to_string(),
            ffx_provider_index: None,
            add_fakenvapi: false,
            add_nukem_fg: false,
            spoof: SpoofKind::Off,
            fsr4_model: ModelKind::Auto,
            fsr4_force: false,
            fsr4_watermark: false,
            driver_files: Vec::new(),
            profile: None,
            faster_kind: FasterKind::Exact,
            omni_builds: Vec::new(),
            allow_anti_cheat: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IniKey {
    pub section: String,
    pub key: String,
    pub value: String,
}

impl From<&IniKeyChange> for IniKey {
    fn from(k: &IniKeyChange) -> Self {
        Self {
            section: k.section.clone(),
            key: k.key.clone(),
            value: k.value.clone(),
        }
    }
}

/// What an install would do, before it does anything.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct InstallPreviewReport {
    pub game: String,
    /// The OptiScaler version that would be installed, when it is known without a download.
    pub version: Option<String>,
    /// Every file written next to the game's executable.
    pub files: Vec<String>,
    /// Every OptiScaler.ini key the Manager sets.
    pub ini_keys: Vec<IniKey>,
    /// Components that cannot go together.
    pub conflicts: Vec<String>,
    /// Why the install would be refused right now. Empty when it would go ahead.
    pub problems: Vec<String>,
    /// Things worth knowing that do not stop it.
    pub notes: Vec<String>,
    /// The anti-cheat the game ships, if any: ask before passing `allow_anti_cheat`.
    pub anti_cheat: Option<String>,
}

impl InstallPreviewReport {
    pub fn can_install(&self) -> bool {
        self.problems.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct InstallReport {
    pub game: String,
    pub game_dir: String,
    pub optiscaler_version: Option<String>,
    pub files_installed: usize,
    pub files_backed_up: usize,
    /// Builds skipped, profiles that did not apply and the like.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RemoveReport {
    pub game: String,
    pub deleted: usize,
    pub restored: usize,
    pub missing_backups: Vec<String>,
    pub failed: Vec<String>,
    pub deleted_files: Vec<String>,
    pub restored_files: Vec<String>,
    /// Files kept in `moved_to` because they may be the player's or the game's.
    pub moved_aside: Vec<String>,
    pub moved_to: Option<String>,
    /// Libraries whose owner is in doubt, the game or OptiScaler.
    pub uncertain: Vec<String>,
    /// Files changed since the install by something else, a game update or a file check:
    /// left in the game as they are. A stored older original of one is in `moved_to`.
    pub kept_newer: Vec<String>,
    /// Set when the game's files are in real doubt: what to do, in one sentence.
    pub advice: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RepairSummary {
    pub game: String,
    pub recovered_incomplete_install: bool,
    /// Recorded files that are gone (`missing`) or changed.
    pub issues: Vec<RepairIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepairIssue {
    pub path: String,
    pub missing: bool,
}

// ---------------------------------------------------------------------------------------
// Swaps
// ---------------------------------------------------------------------------------------

/// A build of a swappable DLL that could go into a game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BuildInfo {
    pub file_name: String,
    pub version: String,
    /// `library`, `game`, `optiscaler` or `archive`.
    pub kind: String,
    /// "in your library", "in Cyberpunk 2077", "in the DLSS Swapper archive".
    pub source: String,
    /// How the version reads for a person (FSR builds name their FSR version).
    pub display: String,
    /// Already in the library, so it can be installed without any copy or download.
    pub in_library: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SwapReport {
    pub game: String,
    pub file_name: String,
    pub version: String,
    pub source: String,
    pub copies: usize,
    /// Where an undo put the files it was about to overwrite and could not say this app
    /// wrote.
    pub kept: Vec<String>,
}

/// A build strictly newer than what a game holds for one swappable DLL: what swapping to
/// "latest" would install. A DLL with none has no row, so no Update is offered for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NewerBuild {
    pub file_name: String,
    pub version: String,
    /// True when it has to be downloaded from the archive first.
    pub download: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SwapStandingReport {
    pub file_name: String,
    pub standing: SwapStanding,
}

/// What a game's page needs to know to offer FSR 4 without OptiScaler.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Fsr4Overview {
    /// The FidelityFX files in the game; empty while a set is in place.
    pub game_files: Vec<Fsr4GameFile>,
    /// The set this app wrote, if any: its build label.
    pub active_build: Option<String>,
    pub standing: Option<SwapStanding>,
    pub optiscaler_installed: bool,
    /// The game ships something FSR 4 can replace and nothing stands in the way.
    pub offered: bool,
    /// What stands in the way right now.
    pub refusal: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Fsr4GameFile {
    pub path: String,
    pub role: String,
    pub version: String,
}

/// The three headings that are not a third party's name.
pub const OPTISCALER_OWN: &str = "OptiScaler\u{2019}s own";
pub const AMD_DRIVER_FILES: &str = "Your AMD driver files";
pub const IMPORTED_DLLS: &str = "Your imported DLLs";

/// One build the omniloader, or the FSR 4 swap, could use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OmniBuildOption {
    /// `optiscaler`, `faster:exact|lossy|lite-exact|lite-lossy`, `extras:<tag>`, `custom:<file>`,
    /// `driver:<version>`.
    pub id: String,
    /// The build's name as its source publishes it.
    pub label: String,
    /// Where it comes from: "OptiScaler's own", "Your AMD driver files", "Your imported
    /// DLLs", or the third-party source's own name.
    pub group: String,
    /// What the source itself says about the build (a release note, the archive's name).
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Fsr4PreviewReport {
    /// Files the build would write; empty when it cannot be used.
    pub steps: Vec<Fsr4Step>,
    pub summary: Vec<String>,
    pub warnings: Vec<String>,
    pub loses_frame_generation: bool,
    /// Why this cannot be done, or `None`.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Fsr4Step {
    pub directory: String,
    pub file_name: String,
    pub source: String,
    pub replaces: Option<String>,
}

// ---------------------------------------------------------------------------------------
// Storage, imports, updates
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StorageEntry {
    pub tier: crate::storage::StorageTier,
    pub group: String,
    pub label: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub size: String,
    pub note: Option<String>,
    pub can_delete: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ImportReport {
    /// What was added: file names, with versions where there are any.
    pub added: Vec<String>,
    /// Sources that could not be used, each with the reason.
    pub failed: Vec<String>,
    /// Things worth saying that are not failures.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProfileInfo {
    pub name: String,
    pub description: String,
    pub built_in: bool,
    pub keys: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppUpdateInfo {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    /// The offered version is a testing build, not a release.
    pub latest_is_testing: bool,
    pub releases_url: String,
    /// The app can replace itself in place (Unix).
    pub in_place_update: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AmdDriverInfo {
    pub file: String,
    pub version: String,
    /// The FSR 4 versions the file provides, newest first.
    pub fsr_versions: Vec<String>,
    pub signed: bool,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CustomDllInfo {
    pub name: String,
    pub file_version: Option<String>,
    pub signed: bool,
}
