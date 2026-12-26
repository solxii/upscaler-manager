// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! UI state and behaviour. One `App` owns everything the window shows; Slint only draws it.
//! Mouse clicks, keys and the controller all end up in [`App::command`], so every way of
//! using the app behaves the same.
//!
//! Everything real comes from the core's `Session`. A call that can wait on the disk or the
//! network runs on a worker thread (`worker.rs`) and its result comes back to the window
//! through `worker::post`; the UI thread only ever draws and changes its own state.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use slint::{Color, ComponentHandle, Model, ModelRc, SharedString, VecModel};
use upscaler_core::input::{GamepadAction, GamepadEvent, GamepadSource};
use upscaler_core::models::UpscalerFilterMode;
use upscaler_core::models::{AppConfiguration, InstallRecipe, UpdateChannel};
use upscaler_core::net::connections;
use upscaler_core::session::{
    AppUpdateInfo, CancelToken, ComponentUpdates, DoctorReport, GameInfo, InstallPreviewReport,
    InstallRequest, Progress, RemoveReport, Session, SessionError, StorageEntry, VersionEntry,
};

use crate::errors::{explain_error, is_missing_version};
use crate::glue::{self, CoverPixels, Device};
use crate::model::{Game, Status, channel_kind, channel_label};
use crate::nav::{Dir, Id, Layout, ids};
use crate::pad::PadGate;
use crate::page::{AdvKind, CHANNELS, OMNI_KEY, Options, Page, SwapAction, swap_rows};
use crate::plan::{self, Releases};
use crate::worker::{post, spawn};
use crate::writer::Writer;
use crate::{
    AdvItem, AppWindow, BulkData, BulkGame, CheckItem, ChipItem, ChoiceData, ChoiceItem,
    ConfirmData, DeviceInfo, DoctorRow, Filters, FolderItem, GameItem, LabelValue, MenuItem,
    Motion, Nav, NetItem, PageData, Pop, RecipeCard, RecipePick, RecipeSel, RecipesData,
    ResultData, ResultRow, ResultsData, SourceItem, StorageItem, SwapItem, TagItem, Theme,
    ToastData, VersionItem,
};

/// The version this build calls itself: set by the build for testing builds.
pub fn app_version() -> &'static str {
    option_env!("UPSCALER_MANAGER_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

/// How often the app asks again while it stays open.
const APP_UPDATE_RECHECK: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);

/// The update the top bar points at: one is on offer, it is not being installed now and
/// the person has not hidden that exact version. A newer version shows again.
fn update_to_show<'a>(
    info: Option<&'a AppUpdateInfo>,
    hidden: Option<&str>,
    updating: bool,
) -> Option<&'a AppUpdateInfo> {
    let i = info.filter(|i| i.update_available && !updating)?;
    match (hidden, i.latest_version.as_deref()) {
        (Some(h), Some(v)) if h == v => None,
        _ => Some(i),
    }
}

/// Switching the channel asks right away (when checking is on), because what was on offer
/// came from the other channel.
fn check_after_channel_change(old: UpdateChannel, new: UpdateChannel, checking_on: bool) -> bool {
    old != new && checking_on
}

fn ago_words(secs: u64) -> String {
    let plural = |n: u64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => plural(secs / 60, "minute"),
        3600..=86399 => plural(secs / 3600, "hour"),
        _ => plural(secs / 86400, "day"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Home,
    Game,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Gallery,
    Grid,
    List,
}

/// Everything a person can ask the app to do, whatever device it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Move(Dir),
    Activate,
    Back,
    NextSection,
    PrevSection,
    QuickInstall,
    Play,
    ChangeView,
    OpenSettings,
    FilterPrev,
    FilterNext,
    Tab(bool),
    /// Home and End: the first and the last of what the focus is in.
    First,
    Last,
}

/// Maps a key from Slint (`event.text`) to a command. Arrow keys, Enter and Esc are the
/// equivalents of D-pad, A and B.
pub fn command_from_key(text: &str, shift: bool) -> Option<Command> {
    Some(match text {
        "\u{f700}" => Command::Move(Dir::Up),
        "\u{f701}" => Command::Move(Dir::Down),
        "\u{f702}" => Command::Move(Dir::Left),
        "\u{f703}" => Command::Move(Dir::Right),
        "\n" | "\r" | " " => Command::Activate,
        "\u{1b}" | "\u{8}" => Command::Back,
        "\t" => Command::Tab(!shift),
        "\u{f72c}" | "[" => Command::PrevSection,
        "\u{f72d}" | "]" => Command::NextSection,
        "\u{f729}" => Command::First,
        "\u{f72b}" => Command::Last,
        "x" | "X" => Command::QuickInstall,
        "y" | "Y" => Command::Play,
        "v" | "V" => Command::ChangeView,
        "s" | "S" => Command::OpenSettings,
        "," => Command::FilterPrev,
        "." => Command::FilterNext,
        _ => return None,
    })
}

fn command_from_pad(a: GamepadAction) -> Command {
    match a {
        GamepadAction::Up => Command::Move(Dir::Up),
        GamepadAction::Down => Command::Move(Dir::Down),
        GamepadAction::Left => Command::Move(Dir::Left),
        GamepadAction::Right => Command::Move(Dir::Right),
        GamepadAction::Accept => Command::Activate,
        GamepadAction::Cancel => Command::Back,
        GamepadAction::NextSection => Command::NextSection,
        GamepadAction::PrevSection => Command::PrevSection,
        GamepadAction::West => Command::QuickInstall,
        GamepadAction::North => Command::Play,
        GamepadAction::PrevFilter => Command::FilterPrev,
        GamepadAction::NextFilter => Command::FilterNext,
        GamepadAction::View => Command::ChangeView,
        GamepadAction::Menu => Command::OpenSettings,
    }
}

const TEXT_SIZES: [(&str, &str, f32); 3] = [
    ("Small", "small", 0.9),
    ("Default", "default", 1.0),
    ("Large", "large", 1.25),
];
const UPDATE_CHANNELS: [(&str, UpdateChannel); 2] = [
    ("Stable", UpdateChannel::Stable),
    ("Testing", UpdateChannel::Testing),
];
const THEMES: [(&str, &str); 3] = [("System", "system"), ("Light", "light"), ("Dark", "dark")];

/// Overlay key choices: (label, the Windows virtual-key string OptiScaler's ini takes).
/// The first is "do not write one", which leaves OptiScaler's own key (Insert).
const OVERLAY_KEYS: [(&str, Option<&str>); 5] = [
    ("Default (Insert)", None),
    ("Home", Some("0x24")),
    ("End", Some("0x23")),
    ("Delete", Some("0x2E")),
    ("F9", Some("0x78")),
];
/// The choice after `OVERLAY_KEYS`: press any key to use it.
const OTHER_KEY: usize = OVERLAY_KEYS.len();

/// Default install version choices: (label, what config.json keeps).
/// At most this many recipes: they fit as tabs on one row.
const MAX_RECIPES: usize = 7;

const DEFAULT_CHANNELS: [(&str, Option<&str>); 3] = [
    ("Newest stable", None),
    ("Newest beta", Some("beta")),
    ("Newest nightly", Some("nightly")),
];

/// The Windows virtual-key code (as OptiScaler's ini takes it) for a key Slint reports.
fn vk_from_key(text: &str) -> Option<String> {
    let mut chars = text.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let code = match c {
        'a'..='z' => c as u32 - 'a' as u32 + 0x41,
        'A'..='Z' | '0'..='9' => c as u32,
        '\u{F704}'..='\u{F70F}' => 0x70 + (c as u32 - 0xF704),
        '\u{F727}' => 0x2D,
        '\u{F729}' => 0x24,
        '\u{F72B}' => 0x23,
        '\u{F72C}' => 0x21,
        '\u{F72D}' => 0x22,
        '\u{7F}' => 0x2E,
        '\u{F72F}' => 0x91,
        '\u{F730}' => 0x13,
        _ => return None,
    };
    Some(format!("0x{code:02X}"))
}

/// A key's name from its virtual-key code.
fn vk_name(vk: &str) -> String {
    let hex = vk.trim_start_matches("0x").trim_start_matches("0X");
    match u32::from_str_radix(hex, 16) {
        Ok(c @ (0x30..=0x39 | 0x41..=0x5A)) => {
            char::from_u32(c).map_or_else(String::new, String::from)
        }
        Ok(c @ 0x70..=0x7B) => format!("F{}", c - 0x6F),
        Ok(0x2D) => "Insert".into(),
        Ok(0x24) => "Home".into(),
        Ok(0x23) => "End".into(),
        Ok(0x21) => "Page Up".into(),
        Ok(0x22) => "Page Down".into(),
        Ok(0x2E) => "Delete".into(),
        Ok(0x91) => "Scroll Lock".into(),
        Ok(0x13) => "Pause".into(),
        _ => vk.to_string(),
    }
}

const IMPORT_NOTE: &str = "Files the app cannot download for you: your own FSR 4 DLLs, DLLs to swap into games, OptiScaler.ini profiles, Nukem's DLL and, if you want FSR 4 from AMD's own driver, AMD driver files (optional and bring-your-own: AMD does not allow sharing them, so the app never downloads them; community FSR 4 builds need none). Type or paste a path, then say what it is.";

/// A change to the settings, applied to the app's copy at once and to config.json on a
/// worker thread, so a download holding the component lock never freezes a switch.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Change {
    Theme(&'static str),
    TextSize(&'static str),
    Animations(bool),
    /// A network switch, by the config field's JSON name.
    Net(&'static str, bool),
    Pad(bool),
    OverlayKey(Option<String>),
    /// The whole recipe list and which one is the default.
    Recipes(Vec<InstallRecipe>, usize),
    /// The recipe a game installs with (by name); `None` goes back to the default one.
    GameRecipe(String, Option<String>),
    /// What was last installed in a game; `None` forgets it.
    LastInstall(String, Option<InstallRecipe>),
    /// A recipe was renamed: games that chose it keep it.
    RecipeRenamed(String, String),
    WelcomeShown,
    HideAntiCheat(bool),
    HideNoUpscaler(bool),
    Channel(UpdateChannel),
    /// Hide the app update notice for this version (None clears it).
    HideAppUpdate(Option<String>),
    /// Add (true) or drop a folder of games.
    GameFolder(String, bool),
}

impl Change {
    fn apply(&self, c: &mut AppConfiguration) {
        match self {
            Change::Theme(t) => {
                c.theme = if *t == "system" {
                    String::new()
                } else {
                    (*t).into()
                }
            }
            Change::TextSize(t) => {
                c.text_size = if *t == "default" {
                    String::new()
                } else {
                    (*t).into()
                }
            }
            Change::Net(name, on) => match *name {
                "CheckAppUpdates" => c.check_app_updates = *on,
                "CheckComponentReleases" => c.check_component_releases = *on,
                "SwapRepositoryDownloads" => c.swap_repository_downloads = *on,
                "DownloadCoverArt" => c.download_cover_art = *on,
                "SourceOptiScalerExtras" => c.source_opti_scaler_extras = *on,
                "SourceFsr4ShaderOverrides" => c.source_fsr4_shader_overrides = *on,
                _ => {}
            },
            Change::Channel(ch) => c.update_channel = *ch,
            Change::HideAppUpdate(v) => c.dismissed_app_update = v.clone(),
            Change::GameFolder(path, add) => {
                let folders = &mut c.scan_sources.custom_folders;
                folders.retain(|f| f != path);
                if *add {
                    folders.push(path.clone());
                }
            }
            Change::Pad(on) => c.gamepad_navigation = *on,
            Change::Animations(on) => c.animations_enabled = *on,
            Change::OverlayKey(k) => c.menu_shortcut_key = k.clone(),
            Change::Recipes(list, d) => {
                c.recipes = list.clone();
                c.default_recipe = *d;
            }
            Change::GameRecipe(id, name) => match name {
                Some(n) => {
                    c.game_recipes.insert(id.clone(), n.clone());
                }
                None => {
                    c.game_recipes.remove(id);
                }
            },
            Change::LastInstall(id, choices) => match choices {
                Some(r) => {
                    c.last_installs.insert(id.clone(), r.clone());
                }
                None => {
                    c.last_installs.remove(id);
                }
            },
            Change::RecipeRenamed(old, new) => {
                for n in c.game_recipes.values_mut().filter(|n| *n == old) {
                    n.clone_from(new);
                }
            }
            Change::WelcomeShown => c.welcome_shown = true,
            Change::HideAntiCheat(on) => c.scan_sources.hide_anti_cheat_games = *on,
            Change::HideNoUpscaler(on) => {
                c.scan_sources.upscaler_filter = if *on {
                    UpscalerFilterMode::HideWithoutUpscaler
                } else {
                    UpscalerFilterMode::ShowAll
                }
            }
        }
    }
}

fn net_value(c: &AppConfiguration, name: &str) -> bool {
    match name {
        "CheckAppUpdates" => c.check_app_updates,
        "CheckComponentReleases" => c.check_component_releases,
        "SwapRepositoryDownloads" => c.swap_repository_downloads,
        "DownloadCoverArt" => c.download_cover_art,
        "SourceOptiScalerExtras" => c.source_opti_scaler_extras,
        "SourceFsr4ShaderOverrides" => c.source_fsr4_shader_overrides,
        _ => false,
    }
}

/// The `Net` setting names, as `connections()` lists them, in order: switch `i` is the
/// `i`-th connection that has one.
fn net_setting(i: usize) -> Option<&'static str> {
    connections().iter().filter_map(|c| c.setting).nth(i)
}

/// The install confirmation for the ticked games in the list view.
struct BulkState {
    games: Vec<usize>,
    /// The recipe every game gets (index into the recipes); `None`: each game's own.
    recipe: Option<usize>,
    picker: bool,
    custom: bool,
    /// The custom choices, started from the recipe.
    page: Page,
    /// Where focus goes back to when the dialog closes.
    back_to: Id,
}

/// What the small yes-or-no dialog is about.
#[derive(Clone, Debug, PartialEq)]
enum ConfirmAction {
    /// Remove OptiScaler from game `.0`.
    Remove(usize),
    /// Put a swapped file back (the swap button number `.0`).
    Swap(Id),
    /// Install or update the open page's game, though it has anti-cheat.
    Anyway { play: bool, repair: bool },
    /// Run the swap button `.0`, though the game has anti-cheat.
    AnywaySwap(Id),
    /// Delete a kept backup, the only one that loses game files.
    Backup(StorageEntry),
}

struct ConfirmState {
    action: ConfirmAction,
    title: String,
    body: String,
    go: String,
    danger: bool,
    /// Where focus goes back to when the dialog closes.
    back_to: Id,
}

/// "Install" and "Update to ..." read "Install anyway" and "Update anyway" for a game with
/// anti-cheat. Other labels (Play, Repair, Apply changes) stay as they are.
fn anyway_label(label: &str) -> Option<&'static str> {
    if label == "Install" {
        Some("Install anyway")
    } else if label.starts_with("Update") {
        Some("Update anyway")
    } else {
        None
    }
}

/// What the Remove dialog says: `record` is how many original files the backup record
/// lists, or `None` when the app has no record for the game.
fn remove_body(record: Option<usize>) -> String {
    match record {
        None => "This app has no backup for this game, so only OptiScaler's own files are removed; the game's original files can't be put back.".into(),
        Some(0) => "Files OptiScaler replaced are put back from the backup.".into(),
        Some(1) => "1 original file is put back from the backup.".into(),
        Some(n) => format!("{n} original files are put back from the backup."),
    }
}

const CLOSING_SOON: &str = "The app is about to close. Do this after it opens again.";
const BATCH_RUNNING: &str = "A batch is still running.";

/// The first install in a game with anti-cheat each run asks once.
fn needs_anyway_confirm(anti_cheat: bool, asked: &HashSet<String>, id: &str) -> bool {
    anti_cheat && !asked.contains(id)
}

struct MenuState {
    /// The top bar menu that offers an app update (no game).
    app: bool,
    game: usize,
    /// The control that opened it; focus goes back there when it closes.
    back_to: Id,
    /// Position in the shown list (list view) so the pop-up sits under its row.
    row: usize,
    kind: MenuKind,
}

/// What the open pop-up menu lists.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MenuKind {
    /// The main action's menu (Install, Play, Remove...).
    Actions,
    /// The recipes, to choose the one this game installs with.
    Recipes,
    /// The filters that did not fit in the filter row.
    Filters,
}

pub struct App {
    ui: slint::Weak<AppWindow>,
    session: Arc<Session>,
    /// Settings are written through this, in order.
    writer: Writer,
    games: Vec<Game>,
    covers: HashMap<String, slint::Image>,
    versions: Vec<VersionEntry>,
    /// The newest stable OptiScaler the last release check knows.
    target: Option<String>,
    opts: Options,
    device: Device,
    /// The device has been read (the Doctor's device checks can be shown).
    device_known: bool,
    /// The release lists have been read, or could not be.
    releases_known: bool,
    /// Why the community FSR 4.1.2 builds cannot be used here, or None when they can.
    faster_refusal: Option<String>,
    /// The Doctor's verdict on each installed game: (game id, worst state, what to say).
    health: Vec<(String, u8, String)>,
    /// The installed games are being checked.
    health_busy: bool,
    cfg: AppConfiguration,
    checked: HashSet<usize>,
    /// Games with a change running, by id, and what it is.
    busy: HashMap<String, String>,
    screen: Screen,
    /// The Settings section shown, kept while the app is open.
    tab: usize,
    view: View,
    section: usize,
    /// The Library's own control that last held the focus, for coming back to it.
    library_focus: Id,
    search: String,
    store: usize,
    hide_anticheat: bool,
    /// The filter bar's "Installed only"; not kept between runs.
    installed_only: bool,
    /// The filter bar's "Updates only"; not kept between runs.
    updates_only: bool,
    hide_noup: bool,
    sort_by_name: bool,
    visible: Vec<usize>,
    selected: usize,
    focus: Id,
    return_focus: Id,
    editing: bool,
    /// The last input was a key or a controller, so the focus ring is drawn.
    ring: bool,
    menu: Option<MenuState>,
    cols: usize,
    page: Page,
    /// The hint bar's right-hand text: the scan as it goes, then how many games were found.
    footer_note: String,
    /// What the last change to a game said, by game id: shown with that game only.
    results: HashMap<String, GameResult>,
    /// How far a running change to a game is, by game id: the words and the percent if known.
    ops: HashMap<String, Op>,
    /// The way to stop a running change that can be stopped (its downloads), by game id.
    cancels: HashMap<String, CancelToken>,
    /// The last change that finished well: a counter, the game and when, so its button can
    /// show a check mark for a moment.
    done_seq: i32,
    done_game: String,
    done_at: Option<std::time::Instant>,
    /// What an install would be again, by game id, for Retry when it fails.
    retry_of: HashMap<String, Retry>,
    /// The toast showing now, if any. One at a time: a newer one replaces it.
    toast: Option<Toast>,
    toast_seq: i32,
    toast_timer: slint::Timer,
    /// How often a game page was loaded; see `newer_loaded`.
    page_loads: u64,
    /// The batch results toast (kind, words) until it is viewed or closed, so a later
    /// note does not lose it.
    kept_results: Option<(i32, String)>,
    /// A batch of installs running, and how each game of the last one went.
    bulk_run: Option<BulkRun>,
    /// The window was closed while a change was running: the app closes when it is done.
    closing: bool,
    summary: Option<BulkSummary>,
    results_open: bool,
    /// Which controller presses count.
    pad: PadGate,
    results_back_to: Id,
    source: Option<GamepadSource>,
    scanning: bool,
    app_update: Option<AppUpdateInfo>,
    /// When the last check answered, and whether it reached the server.
    last_check: Option<(std::time::Instant, bool)>,
    update_timer: slint::Timer,
    /// A note about an app update waiting for a quiet moment (not while scanning or while
    /// the welcome shows), and the version already announced so it is told once.
    update_toast: Option<String>,
    update_announced: Option<String>,
    updating: bool,
    update_line: String,
    storage: Vec<StorageEntry>,
    armed: Option<usize>,
    import_path: String,
    /// The folder of games being typed in Settings.
    folder_path: String,
    /// A scan has finished at least once.
    scanned: bool,
    import_result: String,
    can_browse: bool,
    latest_beta: Option<String>,
    latest_nightly: Option<String>,
    /// The next key pressed becomes the overlay key.
    key_capture: bool,
    /// The welcome screen is open.
    welcome: bool,
    /// The step of the setup the welcome screen is on.
    welcome_step: usize,
    /// A line on that step about the menu key.
    welcome_note: String,
    /// The setup may still suggest FSR: a first run, an untouched recipe, nothing picked.
    suggest_fsr: bool,
    /// The recipe open in the Recipes section, and its choices as a page.
    recipe_sel: usize,
    /// The recipe name being typed, not yet given to the recipe.
    recipe_draft: Option<String>,
    rpage: Page,
    /// Set by `page_choice`: the press changed what would be installed.
    page_choice_changed: bool,
    /// How many filter buttons did not fit in the filter row (the window reports it).
    filters_hidden: usize,
    /// Where focus goes back to when the welcome screen closes.
    welcome_return: Id,
    /// The install confirmation, when it is open.
    bulk: Option<BulkState>,
    /// The small yes-or-no dialog, when it is open.
    confirm: Option<ConfirmState>,
    /// Games with anti-cheat whose install was already confirmed in this run.
    anyway_asked: HashSet<String>,
    /// Nothing was pressed yet, so focus follows the first cover as the library loads.
    fresh_focus: bool,
}

impl App {
    pub fn new(ui: &AppWindow) -> Self {
        Self::with_session(ui, make_session())
    }

    fn with_session(ui: &AppWindow, session: Session) -> Self {
        let session = Arc::new(session);
        let writer = Writer::new(&session);
        let cfg = session.settings();
        let opts = Options::basic(None);
        let page = Page::new(0, &opts);
        let mut app = App {
            ui: ui.as_weak(),
            session,
            writer,
            games: Vec::new(),
            covers: HashMap::new(),
            versions: Vec::new(),
            target: None,
            opts,
            device: Device {
                name: "This computer".into(),
                gpu: "Looking...".into(),
                ..Default::default()
            },
            device_known: false,
            releases_known: false,
            faster_refusal: None,
            health: Vec::new(),
            health_busy: false,
            checked: HashSet::new(),
            busy: HashMap::new(),
            screen: Screen::Home,
            tab: settings_nav::GENERAL,
            view: View::Gallery,
            section: 0,
            library_focus: ids::HERO_MAIN,
            search: String::new(),
            store: 0,
            hide_anticheat: cfg.scan_sources.hide_anti_cheat_games,
            installed_only: false,
            updates_only: false,
            hide_noup: cfg.scan_sources.upscaler_filter == UpscalerFilterMode::HideWithoutUpscaler,
            sort_by_name: false,
            visible: Vec::new(),
            selected: 0,
            focus: ids::HERO_MAIN,
            return_focus: ids::HERO_MAIN,
            editing: false,
            ring: true,
            menu: None,
            cols: 5,
            page,
            footer_note: "Starting...".into(),
            results: HashMap::new(),
            ops: HashMap::new(),
            cancels: HashMap::new(),
            done_seq: 0,
            done_game: String::new(),
            done_at: None,
            retry_of: HashMap::new(),
            toast: None,
            toast_seq: 0,
            toast_timer: slint::Timer::default(),
            kept_results: None,
            page_loads: 0,
            bulk_run: None,
            closing: false,
            summary: None,
            results_open: false,
            pad: PadGate::default(),
            results_back_to: ids::HERO_MAIN,
            source: None,
            scanning: false,
            app_update: None,
            last_check: None,
            update_timer: slint::Timer::default(),
            update_toast: None,
            update_announced: None,
            updating: false,
            update_line: String::new(),
            storage: Vec::new(),
            armed: None,
            import_path: String::new(),
            folder_path: String::new(),
            scanned: false,
            import_result: String::new(),
            can_browse: crate::pick::available(),
            latest_beta: None,
            latest_nightly: None,
            key_capture: false,
            welcome: false,
            welcome_step: 0,
            welcome_note: String::new(),
            suggest_fsr: false,
            recipe_draft: None,
            recipe_sel: 0,
            rpage: Page::new(0, &Options::basic(None)),
            page_choice_changed: false,
            filters_hidden: 0,
            welcome_return: ids::HERO_MAIN,
            bulk: None,
            confirm: None,
            anyway_asked: HashSet::new(),
            fresh_focus: true,
            cfg,
        };
        app.recipe_sel = app.default_recipe();
        if !app.cfg.welcome_shown {
            // Controllers are on unless the person turns them off on the welcome screen.
            app.change(Change::Pad(true));
            app.open_welcome();
        }
        app.rebuild_visible();
        app.park_focus_on_cover();
        app.apply_look();
        app.sync();
        app
    }

    /// The control of a game's cover (gallery, grid) or row (list) in the current view.
    fn cover_focus(&self, game: usize) -> Id {
        let pos = self.pos_of(game);
        match self.view {
            View::List => self.row_id(pos, 1),
            _ => self.tile_id(pos),
        }
    }

    /// Before anything is pressed, focus sits on the selected game's cover, never on an
    /// Install or Update button; the welcome screen gives it back there when it closes.
    fn park_focus_on_cover(&mut self) {
        if !self.fresh_focus || self.screen != Screen::Home || self.section == 4 {
            return;
        }
        let c = self.cover_focus(self.selected);
        self.return_focus = c;
        if self.welcome {
            self.welcome_return = c;
        } else if self.confirm.is_none() && self.bulk.is_none() {
            self.focus = c;
        }
    }

    pub fn attach_gamepad(&mut self, source: GamepadSource) {
        self.source = Some(source);
        self.sync();
    }

    // ----- startup -------------------------------------------------------------------

    /// Starts everything that needs the machine: the scan, the release check, the device.
    /// Called once the window exists; every step runs on a worker thread.
    pub fn start(&mut self) {
        if let Some(notice) = self.session.config_notice().map(str::to_string) {
            self.toast(2, notice);
        }
        self.start_scan(false);
        self.load_device_and_options();
        self.check_releases();
        if self.cfg.check_app_updates {
            self.run_app_check(false);
        }
        // Left open for days, the app still hears about a new build.
        self.update_timer
            .start(slint::TimerMode::Repeated, APP_UPDATE_RECHECK, || {
                with_app(|a| {
                    if a.cfg.check_app_updates {
                        a.run_app_check(false);
                    }
                });
            });
    }

    /// Asks GitHub on a worker thread. `asked`: the person pressed the button or changed the
    /// channel, so the answer is shown in Settings and no toast is made.
    fn run_app_check(&mut self, asked: bool) {
        self.run_app_check_after(asked, None);
    }

    /// Like `run_app_check`, after saving a setting the check reads (the channel), in the
    /// same worker so the order is certain.
    fn run_app_check_after(&mut self, asked: bool, first: Option<Change>) {
        #[cfg(feature = "screenshots")]
        if let Some(info) = crate::fixture::app_update() {
            if let Some(ch) = first {
                self.change(ch);
            }
            return post(move |a| a.app_update_checked(Some(info), asked));
        }
        let check = move |s: &Session| {
            let info = s.app_update_check();
            post(move |a| a.app_update_checked(Some(info), asked));
        };
        match first {
            // Read back only once it is written, after the writes queued before it.
            Some(ch) => self.writer.write(move |s| {
                s.update_settings(|c| ch.apply(c));
                spawn(s, check);
            }),
            None => spawn(&self.session, check),
        }
    }

    /// `asked`: the person pressed "Scan again", so every game folder is read again.
    fn start_scan(&mut self, asked: bool) {
        self.start_scan_after(asked, None);
    }

    /// Like `start_scan`, after saving a setting the scan reads (the game folders): the scan
    /// starts from the writer, so it cannot run ahead of what it has to read.
    fn start_scan_after(&mut self, asked: bool, first: Option<Change>) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        self.footer_note = "Scanning your libraries...".into();
        self.announce("Scanning your libraries...");
        self.sync();
        let scan = move |s: &Session| {
            let mut progress = |p: &Progress| {
                let message = p.message.clone();
                post(move |a| a.say_while_scanning(message));
            };
            if asked {
                s.rescan_games(&mut progress);
            } else {
                s.scan_games(&mut progress);
            }
            let games: Vec<Game> = s.games().iter().map(glue::game_from_core).collect();
            // Art Steam already has on disk: decoded here, shown with the games.
            let covers: Vec<(String, CoverPixels)> = games
                .iter()
                .filter_map(|g| {
                    let path = s.local_cover_path(&g.id).ok().flatten()?;
                    Some((g.id.clone(), glue::decode_cover(&path)?))
                })
                .collect();
            let wanted: Vec<String> = games
                .iter()
                .filter(|g| !covers.iter().any(|(id, _)| *id == g.id))
                .map(|g| g.id.clone())
                .collect();
            post(move |a| a.scan_done(games, covers));
            fetch_covers(s, wanted);
        };
        match first {
            Some(ch) => self.writer.write(move |s| {
                s.update_settings(|c| ch.apply(c));
                spawn(s, scan);
            }),
            None => spawn(&self.session, scan),
        }
    }

    fn load_device_and_options(&mut self) {
        spawn(&self.session, read_device_and_options);
    }

    fn check_releases(&mut self) {
        spawn(&self.session, |s| {
            let (updates, versions) = read_releases(s);
            post(move |a| a.releases_ready(updates, versions));
        });
    }

    // ----- results from worker threads -----------------------------------------------

    fn say_while_scanning(&mut self, message: String) {
        if self.scanning {
            self.footer_note = message;
            self.sync();
        }
    }

    fn scan_done(&mut self, games: Vec<Game>, covers: Vec<(String, CoverPixels)>) {
        let kept_id = self.games.get(self.selected).map(|g| g.id.clone());
        let page_id = (self.screen == Screen::Game)
            .then(|| self.games.get(self.page.game).map(|g| g.id.clone()))
            .flatten();
        self.games = games;
        self.checked.clear();
        for (id, px) in covers {
            self.covers.insert(id, image_of(&px));
        }
        self.scanning = false;
        self.scanned = true;
        self.selected = kept_id
            .and_then(|id| self.games.iter().position(|g| g.id == id))
            .unwrap_or(0);
        if let Some(id) = page_id {
            match self.games.iter().position(|g| g.id == id) {
                Some(i) => self.page.game = i,
                None => self.screen = Screen::Home,
            }
        }
        self.rebuild_visible();
        if self.visible.is_empty() {
            self.selected = 0;
        } else if !self.visible.contains(&self.selected) {
            self.selected = self.visible[0];
        }
        self.check_games();
        self.park_focus_on_cover();
        let n = self.games.len();
        self.footer_note = match n {
            0 => "No games found.".into(),
            1 => "1 game found.".into(),
            n => format!("{n} games found."),
        };
        self.announce(&self.footer_note.clone());
        self.sync_focus_after_change();
        self.flush_update_toast();
    }

    fn covers_ready(&mut self, covers: Vec<(String, CoverPixels)>) {
        for (id, px) in covers {
            self.covers.insert(id, image_of(&px));
        }
        self.sync();
    }

    fn device_ready(&mut self, device: Device, opts: Options, faster: Option<String>) {
        self.device = device;
        let before = std::mem::replace(&mut self.opts, opts);
        self.apply_defaults();
        self.faster_refusal = faster;
        self.device_known = true;
        self.rebuild_page(&before);
        self.rebuild_visible();
        self.sync();
    }

    /// An open page was filled from less than is known now. Untouched, it is filled again;
    /// changed, its choices are kept by name in the new lists.
    fn rebuild_page(&mut self, before: &Options) {
        let gi = self.page.game;
        if gi >= self.games.len() {
            self.page = Page::new(gi, &self.opts);
            return;
        }
        let page = if self.page.dirty {
            let keep = self.page.choices(before, self.target());
            let mut page = self.recipe_page(gi, &keep);
            page.picked = self.page.picked.clone();
            page.follow_spec = self.page.follow_spec.clone();
            page.follow = self.page.follow.clone();
            page
        } else {
            self.effective_page(gi)
        };
        let mut page = page;
        page.ver_open = self.page.ver_open;
        page.chan = self.page.chan;
        page.src_open = self.page.src_open;
        page.adv_open = self.page.adv_open;
        let dirty = self.page.dirty;
        self.replace_page(page, dirty);
        if self.screen == Screen::Game {
            self.load_page();
        }
    }

    fn releases_ready(&mut self, updates: ComponentUpdates, versions: Vec<VersionEntry>) {
        self.target = updates.latest_stable;
        self.latest_beta = updates.latest_beta;
        self.latest_nightly = updates.latest_nightly;
        self.versions = versions;
        self.releases_known = true;
        self.apply_defaults();
        let same = self.opts.clone();
        self.rebuild_page(&same);
        self.rebuild_visible();
        self.sync();
    }

    fn app_update_checked(&mut self, info: Option<AppUpdateInfo>, asked: bool) {
        let Some(mut i) = info else {
            if asked {
                self.update_line = "Could not check for updates.".into();
                self.announce("Could not check for updates.");
                self.sync();
            }
            return;
        };
        // No version back means the server was not reached. What was on offer stays.
        let reached = i.latest_version.is_some();
        self.last_check = Some((std::time::Instant::now(), reached));
        if !reached {
            if let Some(old) = self.app_update.clone().filter(|o| o.update_available) {
                i = old;
            }
            self.update_line = if i.update_available {
                "The last check could not reach GitHub; the update found before is still on offer."
                    .into()
            } else {
                "Could not reach GitHub, so nothing new was found.".into()
            };
            self.app_update = Some(i);
            if asked {
                self.announce(&self.update_line.clone());
            }
            self.sync();
            return;
        }
        let latest = i.latest_version.clone().unwrap_or_default();
        self.update_line = if i.update_available && i.latest_is_testing {
            format!(
                "Testing build {latest} is available (not recommended). It is only installed when you press Update to {latest}."
            )
        } else if i.update_available {
            format!(
                "Version {latest} is ready. It is only installed when you press Update to {latest}."
            )
        } else {
            "You are up to date.".into()
        };
        if asked {
            self.announce(&self.update_line.clone());
        }
        let shown =
            update_to_show(Some(&i), self.cfg.dismissed_app_update.as_deref(), false).is_some();
        if shown && !asked && self.update_announced.as_deref() != Some(latest.as_str()) {
            self.update_announced = Some(latest.clone());
            self.update_toast = Some(if i.latest_is_testing {
                format!(
                    "Testing build {latest} of this app is available (not recommended). See the menu top right."
                )
            } else {
                format!("Version {latest} of this app is ready. See the menu top right.")
            });
        }
        self.app_update = Some(i);
        self.flush_update_toast();
        self.sync();
    }

    /// Shows the update note once nothing else is going on at the top of the app: after the
    /// scan and after the welcome, so neither hides it.
    fn flush_update_toast(&mut self) {
        if self.scanning || self.welcome {
            return;
        }
        if let Some(text) = self.update_toast.take() {
            self.toast(4, text);
        }
    }

    /// The top bar menu for an app update.
    fn build_app_menu(&self) -> Vec<MenuItem> {
        let Some(i) = update_to_show(
            self.app_update.as_ref(),
            self.cfg.dismissed_app_update.as_deref(),
            self.updating,
        ) else {
            return Vec::new();
        };
        let v = i.latest_version.as_deref().unwrap_or("the new version");
        let item = |id: Id, label: String, hint: &str, sep: bool| MenuItem {
            id,
            label: label.into(),
            hint: hint.into(),
            sep,
            on: false,
            danger: false,
        };
        vec![
            item(
                ids::APP_MENU_UPDATE,
                format!("Update app to {v}"),
                &if i.latest_is_testing {
                    "Testing build, not recommended".to_string()
                } else {
                    format!("Opens Settings, where you press Update to {v}")
                },
                false,
            ),
            item(
                ids::APP_MENU_HIDE,
                "Hide this notice".into(),
                "Until a newer version comes out",
                false,
            ),
            item(ids::APP_MENU_SETTINGS, "Settings".into(), "", true),
        ]
    }

    fn open_app_menu(&mut self) {
        self.menu = Some(MenuState {
            app: true,
            game: 0,
            row: 0,
            back_to: self.focus,
            kind: MenuKind::Actions,
        });
        self.focus = self.layout().first();
        self.sync();
    }

    fn run_app_menu(&mut self, id: Id) {
        let opener = self.menu.take().map(|m| m.back_to);
        match id {
            ids::APP_MENU_UPDATE => {
                // App updates are in General.
                self.tab = settings_nav::GENERAL;
                self.open_settings();
                if self.update_available() {
                    self.focus = ids::SET_UPDATE_APPLY;
                }
            }
            ids::APP_MENU_HIDE => {
                let v = self
                    .app_update
                    .as_ref()
                    .and_then(|u| u.latest_version.clone());
                self.change(Change::HideAppUpdate(v));
                self.restore_after_menu(opener);
            }
            _ => self.open_settings(),
        }
        self.sync();
    }
}

/// The release lists: from the network when checks are on and it answers, else what is on
/// disk. Always comes back, so nothing waits for it forever.
pub fn read_releases(s: &Session) -> (ComponentUpdates, Vec<VersionEntry>) {
    let cancel = CancelToken::new();
    let updates = if s.settings().check_component_releases {
        s.check_for_updates(false, &cancel).ok()
    } else {
        None
    };
    let updates = updates.unwrap_or_else(|| s.component_updates());
    (updates, s.optiscaler_versions(None))
}

/// Reads the GPU and every build and file the install choices can offer, then hands them
/// to the app.
fn read_device_and_options(s: &Session) {
    let (device, opts, faster) = read_options(s);
    post(move |a| a.device_ready(device, opts, faster));
}

/// What this computer offers an install; the command line reads it the same way.
pub fn read_options(s: &Session) -> (Device, Options, Option<String>) {
    let gpu = s.primary_gpu();
    let generation = s.gpu_generation();
    let device = glue::device_of(gpu.as_ref(), generation, glue::machine_model().as_deref());
    let faster = s.faster_fsr4_refusal();
    let builds = s.omni_build_options();
    let drivers = s.amd_driver_files();
    let profiles: Vec<String> = s
        .ini_profiles()
        .into_iter()
        .filter(|p| !p.built_in)
        .map(|p| p.name)
        .collect();
    let fsr4_build = s.fsr4_build_options().first().map(|o| o.id.clone());
    let mut opts = Options::from_session(
        &builds,
        drivers,
        profiles,
        s.is_backend_available(upscaler_core::session::BackendKind::Omniloader)
            || fixture_has_omniloader(),
        Session::driver_files_needed(),
        gpu.as_ref(),
        s.nukem_fg_cached(),
    );
    opts.fsr4_build = fsr4_build;
    (device, opts, faster)
}

/// The picture mode shows the several-builds switch even where the omniloader DLL was not
/// built into this copy of the app.
fn fixture_has_omniloader() -> bool {
    cfg!(feature = "screenshots")
        && std::env::args().any(|a| a == "--fixture" || a == "--screenshots")
}

fn make_session() -> Session {
    // The picture mode runs against a made-up home folder and GPU (see fixture.rs).
    #[cfg(feature = "screenshots")]
    if std::env::args().any(|a| a == "--screenshots" || a == "--fixture") {
        return crate::fixture::session();
    }
    Session::new()
}

fn image_of(px: &CoverPixels) -> slint::Image {
    slint::Image::from_rgba8(
        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
            &px.rgba, px.width, px.height,
        ),
    )
}

/// Cover art that has to come from the Steam CDN (or its cache), one game at a time, handed
/// to the window in small batches. The session leaves it to the settings whether to go out.
fn fetch_covers(s: &Session, wanted: Vec<String>) {
    if !s.settings().download_cover_art {
        return;
    }
    let cancel = CancelToken::new();
    let mut batch: Vec<(String, CoverPixels)> = Vec::new();
    for id in wanted {
        if let Ok(Some(path)) = s.cover_path(&id, &cancel)
            && let Some(px) = glue::decode_cover(&path)
        {
            batch.push((id, px));
        }
        if batch.len() >= 8 {
            let b = std::mem::take(&mut batch);
            post(move |a| a.covers_ready(b));
        }
    }
    if !batch.is_empty() {
        post(move |a| a.covers_ready(batch));
    }
}

impl App {
    // ----- state helpers -------------------------------------------------------------

    fn recipes(&self) -> Vec<InstallRecipe> {
        self.cfg.recipes_or_standard()
    }

    fn default_recipe(&self) -> usize {
        self.cfg
            .default_recipe
            .min(self.recipes().len().saturating_sub(1))
    }

    fn releases(&self) -> Releases<'_> {
        Releases {
            stable: self.target.as_deref(),
            beta: self.latest_beta.as_deref(),
            nightly: self.latest_nightly.as_deref(),
        }
    }

    /// `opts` with a recipe's choices as its defaults.
    fn resolve(&self, r: &InstallRecipe, o: Options) -> Options {
        plan::resolve(r, o, self.releases())
    }

    /// Position in `DEFAULT_CHANNELS` of the open recipe's version; `None` when it keeps to
    /// one version.
    fn recipe_channel(&self) -> Option<usize> {
        let list = self.recipes();
        let now = list
            .get(self.recipe_sel)
            .and_then(|r| r.opti_scaler_version.clone());
        DEFAULT_CHANNELS
            .iter()
            .position(|c| match (c.1, now.as_deref()) {
                (None, None | Some("" | "auto" | "stable")) => true,
                (Some(a), Some(b)) => a == b,
                _ => false,
            })
    }

    /// A page holding a recipe's choices (the recipe editor, and a game's page before
    /// anything is changed on it).
    fn recipe_page(&self, game: usize, r: &InstallRecipe) -> Page {
        plan::recipe_page(game, r, &self.opts, self.releases())
    }

    /// The recipe Install uses for game `gi`: the one chosen for it, else the default.
    fn game_recipe(&self, gi: usize) -> usize {
        match self.games.get(gi) {
            Some(g) => self.cfg.recipe_for_game(&g.id),
            None => self.default_recipe(),
        }
    }

    /// A game page holding recipe `i`'s choices.
    fn page_for_recipe(&self, game: usize, i: usize) -> Page {
        let list = self.recipes();
        self.recipe_page(game, &list[i.min(list.len() - 1)])
    }

    /// The choices a game keeps: what was last installed in it, else its recipe.
    fn effective(&self, gi: usize) -> InstallRecipe {
        match self.games.get(gi) {
            Some(g) => plan::effective(&self.cfg, &g.id, g.installed.is_some()),
            None => self.recipes()[self.default_recipe()].clone(),
        }
    }

    /// A game page as it opens, and what Update, Reinstall and Repair go by.
    fn effective_page(&self, gi: usize) -> Page {
        self.recipe_page(gi, &self.effective(gi))
    }

    /// The version in the game, when it is known.
    fn installed_version(&self, gi: usize) -> Option<&str> {
        self.games
            .get(gi)?
            .installed
            .as_deref()
            .filter(|v| *v != "?")
    }

    /// The update on offer for game `gi` with choices that follow `spec`.
    fn offer_for(&self, gi: usize, spec: Option<&str>) -> Option<String> {
        let g = self.games.get(gi)?;
        if g.anti_cheat || !g.has_upscaler {
            return None;
        }
        plan::offered(self.installed_version(gi), spec, self.releases())
    }

    /// The update the library offers for game `gi`.
    fn offer(&self, gi: usize) -> Option<String> {
        self.offer_for(gi, self.effective(gi).opti_scaler_version.as_deref())
    }

    /// Why nothing can be installed yet, in a few words: the recipes are only known to be
    /// what they say once this computer and the release lists are read.
    fn waiting(&self) -> Option<&'static str> {
        if !self.device_known {
            Some("Reading this computer...")
        } else if !self.releases_known {
            Some("Reading versions...")
        } else {
            None
        }
    }

    /// What recipe `r` names that is not here, once that can be known.
    fn missing(&self, r: &InstallRecipe) -> Vec<String> {
        match self.waiting() {
            Some(_) => Vec::new(),
            None => plan::missing(r, &self.opts, self.releases()),
        }
    }

    /// The version the open page's main button writes, `None` for the newest stable.
    fn page_version(&self) -> Option<String> {
        let gi = self.page.game;
        let installed = self.installed_version(gi);
        if self.page_damaged() {
            return self.page.repair_version(installed);
        }
        let offer = self.offer_for(gi, self.page.follow_spec.as_deref());
        self.page.version(installed, offer)
    }

    /// The open page's choices differ from its recipe.
    fn page_custom(&self) -> bool {
        let gi = self.page.game;
        let recipe = self.page_for_recipe(gi, self.game_recipe(gi));
        self.differ(&self.page, &recipe)
    }

    /// What was last installed in game `gi` differs from its recipe.
    fn record_differs(&self, gi: usize) -> bool {
        let recipe = self.page_for_recipe(gi, self.game_recipe(gi));
        self.differ(&self.effective_page(gi), &recipe)
    }

    fn differ(&self, a: &Page, b: &Page) -> bool {
        a.choices(&self.opts, self.target()) != b.choices(&self.opts, self.target())
    }

    /// The install of `page` into game `gi`, and what to remember of it.
    fn planned(&self, gi: usize, page: &Page) -> Option<(InstallRequest, InstallRecipe)> {
        let g = self.games.get(gi)?;
        let offer = self.offer_for(gi, page.follow_spec.as_deref());
        let version = page.version(self.installed_version(gi), offer);
        let request = page.request(&g.id, version, &self.opts);
        let mut keep = page.choices(&self.opts, self.target());
        keep.fsr4_source_placed = plan::placed(&request);
        Some((request, keep))
    }

    /// Puts the default recipe into the options quick installs read.
    fn apply_defaults(&mut self) {
        let list = self.recipes();
        let r = &list[self.default_recipe()];
        self.opts = self.resolve(r, self.opts.clone());
        // The editor's rows depend on what the session offers.
        self.load_recipe_page(true);
    }

    /// Changes the recipe open in Settings.
    fn edit_recipe(&mut self, f: impl FnOnce(&mut InstallRecipe, &Options)) {
        let mut list = self.recipes();
        let sel = self.recipe_sel.min(list.len() - 1);
        let o = self.resolve(&list[sel], self.opts.clone());
        f(&mut list[sel], &o);
        let d = self.default_recipe();
        self.change(Change::Recipes(list, d));
        self.apply_defaults();
    }

    fn target(&self) -> Option<&str> {
        self.target.as_deref()
    }

    fn status_of(&self, gi: usize) -> Status {
        match self.games[gi].status(None) {
            Status::Installed if self.offer(gi).is_some() => Status::Update,
            s => s,
        }
    }

    fn updates_label(&self) -> String {
        match self.update_count() {
            0 => "Updates only".to_string(),
            n => format!("Updates ({n})"),
        }
    }

    /// The stores in the library, for the store filter: "All stores" first.
    fn stores(&self) -> Vec<String> {
        let mut s: Vec<String> = self.games.iter().map(|g| g.store.clone()).collect();
        s.sort();
        s.dedup();
        s.insert(0, "All stores".into());
        s
    }

    fn rebuild_visible(&mut self) {
        let q = self.search.trim().to_lowercase();
        let stores = self.stores();
        if self.store >= stores.len() {
            self.store = 0;
        }
        let store = stores[self.store].clone();
        let mut v: Vec<usize> = (0..self.games.len())
            .filter(|&i| {
                let g = &self.games[i];
                let st = self.status_of(i);
                let store_ok = self.store == 0 || g.store == store;
                store_ok
                    && !(self.updates_only && st != Status::Update)
                    && !(self.installed_only && g.installed.is_none())
                    && !(self.hide_anticheat && st == Status::AntiCheat)
                    && !(self.hide_noup && st == Status::NoUpscaler)
                    && (q.is_empty() || g.name.to_lowercase().contains(&q))
            })
            .collect();
        if self.view == View::List {
            if self.sort_by_name {
                v.sort_by_key(|&a| self.games[a].name.to_lowercase());
            } else {
                v.sort_by_key(|&i| self.status_of(i).rank());
            }
        }
        self.visible = v;
        if !self.visible.contains(&self.selected)
            && let Some(&f) = self.visible.first()
        {
            self.selected = f;
        }
    }

    fn pos_of(&self, game: usize) -> usize {
        self.visible.iter().position(|&g| g == game).unwrap_or(0)
    }

    fn tile_id(&self, pos: usize) -> Id {
        ids::TILE + pos as Id
    }

    fn row_id(&self, pos: usize, col: Id) -> Id {
        ids::LIST_ROW + 4 * pos as Id + col
    }

    fn update_count(&self) -> usize {
        (0..self.games.len())
            .filter(|&i| self.status_of(i) == Status::Update)
            .count()
    }

    fn page_damaged(&self) -> bool {
        // An install that stopped halfway may not read as installed, and still needs undoing.
        self.page
            .doctor
            .as_ref()
            .is_some_and(|d| d.unfinished_install)
            || self
                .games
                .get(self.page.game)
                .is_some_and(|g| g.installed.is_some())
                && (self.page.doctor.as_ref().is_some_and(|d| !d.healthy)
                    || self.broken(self.page.game))
    }

    // ----- menus and labels ----------------------------------------------------------

    /// Main button text for a game on the home screens.
    fn home_primary(&self, game: usize) -> String {
        if self.busy.contains_key(&self.games[game].id) {
            return "Working...".into();
        }
        if let Some(why) = self.waiting()
            && (self.broken(game) || matches!(self.status_of(game), Status::Update | Status::Ready))
        {
            return why.into();
        }
        if self.broken(game) {
            return "Repair".into();
        }
        match self.status_of(game) {
            Status::Update => match self.offer(game) {
                Some(t) => format!("Update to {t}"),
                None => "Update".into(),
            },
            Status::Ready => "Install".into(),
            _ => "Play".into(),
        }
    }

    fn page_primary(&self) -> String {
        let Some(g) = self.games.get(self.page.game) else {
            return "Install".into();
        };
        if self.busy.contains_key(&g.id) {
            return "Working...".into();
        }
        if let Some(why) = self.waiting()
            && (g.installed.is_none() || self.page_damaged() || self.page.dirty)
        {
            return why.into();
        }
        match &g.installed {
            _ if self.page_damaged() => "Repair".into(),
            None => "Install".into(),
            // The button names the version it writes (see `page_version`).
            Some(v) => match self.page_version() {
                Some(to) if !to.eq_ignore_ascii_case(v) => format!("Update to {to}"),
                _ if self.page.dirty => "Apply changes".into(),
                _ => "Play".into(),
            },
        }
    }

    /// Menu rows. Ids are MENU + k: 0 main, 1 main and play, 2 play, 3 Doctor, 4 remove.
    fn build_menu(&self, game: usize, on_page: bool) -> Vec<MenuItem> {
        let Some(g) = self.games.get(game) else {
            return Vec::new();
        };
        let (main, hint, verb) = if on_page {
            let label = self.page_primary();
            match label.as_str() {
                "Install" => (
                    "Install".to_string(),
                    "Back up the files it replaces, then install",
                    "Install",
                ),
                "Repair" => (
                    "Repair".into(),
                    "Put back the files that went missing",
                    "Repair",
                ),
                "Apply changes" => (
                    "Apply changes".into(),
                    "Write your new choices to the game",
                    "Apply",
                ),
                "Play" | "Working..." => (
                    "Reinstall".into(),
                    "Write the same files again",
                    "Reinstall",
                ),
                other => (
                    other.to_string(),
                    "Keep your settings, swap in the new files",
                    "Update",
                ),
            }
        } else {
            match self.status_of(game) {
                _ if self.broken(game) => (
                    "Repair".into(),
                    "Open the game to put back what is missing",
                    "Repair",
                ),
                Status::Update => (
                    self.home_primary(game),
                    "Keep your settings, swap in the new files",
                    "Update",
                ),
                Status::Ready => (
                    "Install".into(),
                    "Back up the files it replaces, then install",
                    "Install",
                ),
                _ if g.installed.is_none() => (
                    "Install".into(),
                    "Back up the files it replaces, then install",
                    "Install",
                ),
                _ => (
                    "Reinstall".into(),
                    "Write the same files again",
                    "Reinstall",
                ),
            }
        };
        // A recipe that keeps to another version than the game's: say which gets written.
        let other = (verb == "Reinstall")
            .then(|| {
                let page = if on_page {
                    &self.page
                } else {
                    &self.effective_page(game)
                };
                self.planned(game, page).and_then(|p| p.0.version)
            })
            .flatten()
            .filter(|v| {
                g.installed
                    .as_deref()
                    .is_some_and(|i| !i.eq_ignore_ascii_case(v))
            });
        let hint = match other {
            Some(v) => format!("Write OptiScaler {v}"),
            None => hint.to_string(),
        };
        let item = |k: Id, label: String, hint: &str, on: bool, sep: bool, danger: bool| MenuItem {
            id: ids::MENU + k,
            label: label.into(),
            hint: hint.into(),
            sep,
            on,
            danger,
        };
        let can_install = g.can_install();
        let mut m = Vec::new();
        if can_install {
            m.push(item(0, main, &hint, true, false, false));
            m.push(item(
                1,
                format!("{verb} and play"),
                "Then start the game through its launcher",
                false,
                false,
                false,
            ));
        }
        m.push(item(
            3,
            "Check health".into(),
            "Look for missing or changed files",
            false,
            can_install,
            false,
        ));
        // On the game page the recipe selector does this.
        if can_install && !on_page {
            let d = self.game_recipe(game);
            let mut first = true;
            for (i, r) in self.recipes().iter().enumerate() {
                if i == d {
                    continue;
                }
                let o = self.resolve(r, self.opts.clone());
                let line = recipe_line(&o, self.target.as_deref());
                let label = format!("Install with recipe: {}", r.name);
                m.push(item(10 + i as Id, label, &line, false, first, false));
                first = false;
            }
        }
        m.push(item(
            2,
            "Play".into(),
            "Start the game as it is now",
            false,
            false,
            false,
        ));
        if g.installed.is_some() {
            // Without a record (an install this app did not make) there is nothing to put back.
            let hint = match self.session.backup_record_files(&g.id) {
                Some(_) => "Put back every file it replaced",
                None => "Takes out OptiScaler's own files",
            };
            m.push(item(
                4,
                "Remove OptiScaler".into(),
                hint,
                false,
                false,
                true,
            ));
        }
        m
    }

    /// The recipes as menu rows, for the selector of game `game`.
    fn recipe_menu(&self, game: usize) -> Vec<MenuItem> {
        let cur = self.game_recipe(game);
        let d = self.default_recipe();
        self.recipes()
            .iter()
            .take(MAX_RECIPES)
            .enumerate()
            .map(|(i, r)| {
                let o = self.resolve(r, self.opts.clone());
                MenuItem {
                    id: ids::RECIPE_PICK + i as Id,
                    label: if i == d {
                        format!("{} (default)", r.name)
                    } else {
                        r.name.clone()
                    }
                    .into(),
                    hint: recipe_line(&o, self.target.as_deref()).into(),
                    sep: false,
                    on: i == cur,
                    danger: false,
                }
            })
            .collect()
    }

    /// The filter buttons, in the order they drop out of a narrow row (last first).
    const FILTER_CHIPS: [Id; 5] = [
        ids::FILTER_STORE,
        ids::FILTER_INSTALLED,
        ids::FILTER_UPDATES,
        ids::FILTER_ANTICHEAT,
        ids::FILTER_NOUP,
    ];

    fn filters_hidden(&self) -> usize {
        self.filters_hidden.min(Self::FILTER_CHIPS.len())
    }

    /// The filter buttons that are in the "More filters" menu now.
    fn hidden_filters(&self) -> &[Id] {
        &Self::FILTER_CHIPS[Self::FILTER_CHIPS.len() - self.filters_hidden()..]
    }

    fn filter_is_on(&self, id: Id) -> bool {
        match id {
            ids::FILTER_STORE => self.store != 0,
            ids::FILTER_INSTALLED => self.installed_only,
            ids::FILTER_UPDATES => self.updates_only,
            ids::FILTER_ANTICHEAT => self.hide_anticheat,
            ids::FILTER_NOUP => self.hide_noup,
            _ => false,
        }
    }

    /// The search box, the filter buttons that fit, and "More filters" when some do not.
    fn filter_row(&self) -> Vec<Id> {
        let mut row = vec![ids::SEARCH];
        row.extend(&Self::FILTER_CHIPS[..Self::FILTER_CHIPS.len() - self.filters_hidden()]);
        if self.filters_hidden() > 0 {
            row.push(ids::FILTER_MORE);
        }
        row
    }

    /// The filters that did not fit, as menu rows (they keep their own focus ids).
    fn filter_menu(&self) -> Vec<MenuItem> {
        let stores = self.stores();
        self.hidden_filters()
            .iter()
            .map(|&id| {
                let (label, hint) = match id {
                    ids::FILTER_STORE => (
                        stores[self.store.min(stores.len() - 1)].clone(),
                        "Press to show the next store".to_string(),
                    ),
                    ids::FILTER_INSTALLED => (
                        "Installed only".to_string(),
                        "Only games with OptiScaler in them".to_string(),
                    ),
                    ids::FILTER_UPDATES => (
                        self.updates_label(),
                        "Only games that have an update".to_string(),
                    ),
                    ids::FILTER_ANTICHEAT => (
                        "Hide anti-cheat".to_string(),
                        "Leave out games with anti-cheat".to_string(),
                    ),
                    _ => (
                        "Hide no upscaler".to_string(),
                        "Leave out games with no upscaler".to_string(),
                    ),
                };
                MenuItem {
                    id,
                    label: label.into(),
                    hint: hint.into(),
                    sep: false,
                    on: self.filter_is_on(id),
                    danger: false,
                }
            })
            .collect()
    }

    // ----- layout --------------------------------------------------------------------

    pub fn layout(&self) -> Layout {
        let mut l = self.screen_layout();
        // The toast's View button can be reached last, in a region of its own. The toast
        // never takes the focus by itself.
        if l.modal.is_none() && self.toast.as_ref().is_some_and(|t| t.view) {
            l.regions
                .push(vec![vec![ids::TOAST_CLOSE, ids::TOAST_VIEW]]);
        }
        l
    }

    fn screen_layout(&self) -> Layout {
        let mut l = Layout::default();
        if self.welcome {
            l.modal = Some(self.welcome_layout());
            return l;
        }
        if self.confirm.is_some() {
            l.modal = Some(vec![vec![ids::CONFIRM_CANCEL, ids::CONFIRM_GO]]);
            return l;
        }
        if self.results_open {
            l.modal = Some(vec![vec![ids::RESULTS_CLOSE]]);
            return l;
        }
        if let Some(b) = &self.bulk {
            let mut rows = vec![vec![ids::BULK_SETUP]];
            if b.picker {
                rows.push(vec![ids::BULK_PICK_OWN]);
                rows.extend((0..self.recipes().len()).map(|i| vec![ids::BULK_PICK + i as Id]));
            }
            rows.push(vec![ids::BULK_CUSTOM]);
            if b.custom {
                rows.extend(self.choice_rows(&b.page, 0));
            }
            rows.push(vec![ids::BULK_CANCEL, ids::BULK_GO]);
            l.modal = Some(rows);
            return l;
        }
        if let Some(m) = &self.menu {
            let page = self.screen == Screen::Game;
            let items = match m.kind {
                MenuKind::Actions if m.app => self.build_app_menu(),
                MenuKind::Actions => self.build_menu(m.game, page),
                MenuKind::Recipes => self.recipe_menu(m.game),
                MenuKind::Filters => self.filter_menu(),
            };
            l.modal = Some(items.iter().map(|i| vec![i.id]).collect());
            return l;
        }
        match self.screen {
            Screen::Home => {
                // The view selector is the Library's: Recipes has none to reach.
                l.top = vec![ids::SEC_LIBRARY, ids::SEC_RECIPES];
                if self.section == 0 {
                    l.top
                        .extend([ids::VIEW_GALLERY, ids::VIEW_GRID, ids::VIEW_LIST]);
                }
                l.top.push(ids::SETTINGS);
                l.top_hint = ids::SEC_LIBRARY + self.section as Id;
                if self.section == 4 {
                    l.top_hint = ids::SEC_RECIPES;
                    let n = self.recipes().len();
                    let mut left: Vec<Vec<Id>> = (0..n).map(|i| vec![ids::RCP + i as Id]).collect();
                    if n < MAX_RECIPES {
                        left.push(vec![ids::RCP_NEW]);
                    }
                    let mut right = vec![vec![ids::RCP_NAME]];
                    let mut acts = Vec::new();
                    if self.recipe_sel != self.default_recipe() {
                        acts.push(ids::RCP_DEFAULT);
                    }
                    if n < MAX_RECIPES {
                        acts.push(ids::RCP_DUP);
                    }
                    if n > 1 {
                        acts.push(ids::RCP_DELETE);
                    }
                    if !acts.is_empty() {
                        right.push(acts);
                    }
                    right.extend(self.choice_rows(&self.rpage, 3));
                    l.regions = vec![left, right];
                    return l;
                }
                let n = self.visible.len();
                let tiles: Vec<Id> = (0..n).map(|p| self.tile_id(p)).collect();
                match self.view {
                    View::Gallery => {
                        l.top_hint = ids::VIEW_GALLERY;
                        let filters = self.filter_row();
                        l.regions = vec![if n > 0 {
                            // The selector is above the buttons, but a new screen starts on Install.
                            l.start = Some(ids::HERO_MAIN);
                            let mut rows = vec![
                                vec![ids::HERO_RECIPE],
                                vec![ids::HERO_MAIN, ids::HERO_DROP, ids::HERO_CUSTOMISE],
                            ];
                            if self.shown_op_cancellable() {
                                rows.push(vec![ids::HERO_CANCEL]);
                            }
                            let banner = self.banner_ids();
                            if !banner.is_empty() {
                                rows.push(banner);
                            }
                            rows.push(filters);
                            rows.push(tiles);
                            rows
                        } else if self.no_games() {
                            self.empty_row()
                        } else {
                            vec![filters]
                        }];
                    }
                    View::Grid => {
                        l.top_hint = ids::VIEW_GRID;
                        let mut main = Vec::new();
                        if !self.no_games() {
                            main.push(self.filter_row());
                        }
                        if self.bulk_can_stop() {
                            main.push(vec![ids::BULK_STOP]);
                        }
                        main.extend(tiles.chunks(self.cols.max(1)).map(<[Id]>::to_vec));
                        main.extend(self.empty_row());
                        let mut side: Vec<Vec<Id>> = vec![vec![ids::SIDE_RECIPE]];
                        side.extend((0..5).map(|i| vec![ids::SIDE_FIELD + i]));
                        let banner = self.banner_ids();
                        if !banner.is_empty() {
                            side.push(banner);
                        }
                        side.push(vec![ids::SIDE_MAIN, ids::SIDE_DROP]);
                        if self.shown_op_cancellable() {
                            side.push(vec![ids::SIDE_CANCEL]);
                        }
                        side.push(vec![ids::SIDE_INI]);
                        l.regions = vec![main];
                        if n > 0 {
                            l.regions.push(side);
                        }
                    }
                    View::List => {
                        l.top_hint = ids::VIEW_LIST;
                        let mut first = self.filter_row();
                        first.extend([ids::LIST_SORT, ids::LIST_SELECTED, ids::LIST_UPDATE]);
                        let mut rows = Vec::new();
                        if !self.no_games() {
                            rows.push(first);
                        }
                        if self.bulk_can_stop() {
                            rows.push(vec![ids::BULK_STOP]);
                        }
                        rows.extend((0..n).map(|p| (0..4).map(|c| self.row_id(p, c)).collect()));
                        rows.extend(self.empty_row());
                        l.regions = vec![rows];
                    }
                }
            }
            Screen::Game => {
                let p = &self.page;
                let mut rows: Vec<Vec<Id>> = vec![vec![ids::GAME_BACK]];
                let banner = self.banner_ids();
                if !banner.is_empty() {
                    rows.push(banner);
                }
                rows.push(if self.page_custom() {
                    vec![ids::GAME_RECIPE, ids::GAME_RESET]
                } else {
                    vec![ids::GAME_RECIPE]
                });
                rows.extend(self.choice_rows(p, 0));
                if let Some(info) = &p.info {
                    for (i, r) in swap_rows(info, self.opts.fsr4_build.as_deref(), &self.page.newer)
                        .iter()
                        .enumerate()
                    {
                        let row: Vec<Id> = [&r.a, &r.b]
                            .iter()
                            .enumerate()
                            .filter(|(_, b)| b.is_some())
                            .map(|(k, _)| ids::SWAP + 2 * i as Id + k as Id)
                            .collect();
                        if !row.is_empty() {
                            rows.push(row);
                        }
                    }
                }
                let mut foot = vec![vec![ids::GAME_MAIN, ids::GAME_DROP]];
                if self
                    .ops
                    .get(&self.games[p.game].id)
                    .is_some_and(|o| o.cancellable)
                {
                    foot.push(vec![ids::OP_CANCEL]);
                }
                l.regions = vec![rows, foot];
            }
            Screen::Settings => self.settings_layout(&mut l),
        }
        l
    }

    /// "Scan again", where the library has no game at all.
    fn no_games(&self) -> bool {
        self.games.is_empty() && self.scanned
    }

    fn empty_row(&self) -> Vec<Vec<Id>> {
        if self.no_games() {
            vec![vec![ids::EMPTY_SCAN]]
        } else {
            Vec::new()
        }
    }

    /// The focus rows of the choice rows. `extra` version rows come before the releases
    /// (the recipe editor's "always the newest" rows).
    fn choice_rows(&self, p: &Page, extra: usize) -> Vec<Vec<Id>> {
        let mut rows = vec![vec![ids::VER_ROW]];
        if p.ver_open {
            rows.push((0..4).map(|i| ids::CHIP + i).collect());
            rows.extend(
                (0..extra + p.shown_versions(&self.versions).len())
                    .map(|i| vec![ids::VERSION + i as Id]),
            );
        }
        rows.push(vec![ids::UP_PREV, ids::UP_NEXT]);
        if p.show_fsr(&self.opts) {
            rows.push(vec![ids::SRC_ROW]);
            if p.src_open {
                rows.extend(
                    (0..p.shown_sources(&self.opts).len()).map(|i| vec![ids::SOURCE + i as Id]),
                );
                if self.opts.omni_available {
                    rows.push(vec![ids::OMNI_TOGGLE]);
                }
            }
        }
        rows.push(vec![ids::ADV_ROW]);
        if p.adv_open {
            rows.extend((0..p.shown_adv(&self.opts).len()).map(|i| vec![ids::ADV + i as Id]));
        }
        rows
    }

    fn update_available(&self) -> bool {
        self.app_update.as_ref().is_some_and(|u| u.update_available)
    }

    // ----- input ---------------------------------------------------------------------

    pub fn key(&mut self, text: &str, shift: bool) {
        self.ring = true;
        if self.key_capture {
            self.key_capture = false;
            match (text, vk_from_key(text)) {
                ("\u{1b}", _) => self.menu_key_said(4, "OptiScaler menu key unchanged."),
                (_, Some(vk)) => {
                    let name = vk_name(&vk);
                    self.change(Change::OverlayKey(Some(vk)));
                    self.menu_key_said(
                        1,
                        format!("The OptiScaler menu opens with {name} in games set up from now on."),
                    );
                }
                _ => self.menu_key_said(2, "That key cannot open the menu. Pick a letter, a number, F1 to F12, or Insert, Home, End, Page Up, Page Down, Delete."),
            }
            self.sync();
            return;
        }
        // In a text field only the keys that move or leave do anything here; a letter that
        // did not reach the field must not act as a shortcut.
        if self.editing
            && !matches!(
                text,
                "\u{f700}" | "\u{f701}" | "\u{f702}" | "\u{f703}" | "\n" | "\r" | "\u{1b}" | "\t"
            )
        {
            return;
        }
        if let Some(c) = command_from_key(text, shift) {
            self.command(c);
        }
    }

    pub fn gamepad(&mut self, ev: GamepadEvent) {
        match ev {
            GamepadEvent::Input(i) => {
                if !self.pad.take(i.action, i.pressed) {
                    return;
                }
                if self.key_capture {
                    self.key_capture = false;
                    self.menu_key_said(4, "OptiScaler menu key unchanged.");
                } else if self.cfg.gamepad_navigation {
                    self.ring = true;
                    self.command(command_from_pad(i.action));
                }
            }
            GamepadEvent::DevicesChanged => {
                self.pad.devices_changed();
                self.sync();
            }
            GamepadEvent::Scroll(_) => {}
        }
    }

    pub fn window_focus(&mut self, focused: bool) {
        self.pad.window_focus(focused);
    }

    fn dialog_open(&self) -> bool {
        self.welcome || self.confirm.is_some() || self.results_open || self.bulk.is_some()
    }

    /// Which way a command scrolls the list of games in the batch or results dialog. Nothing
    /// in those lists takes focus. In the results the arrows do it too: there is one button.
    fn dialog_page(&self, cmd: Command) -> Option<i32> {
        if self.confirm.is_some() || self.welcome {
            return None;
        }
        let results = self.results_open;
        match cmd {
            Command::PrevSection if results || self.bulk.is_some() => Some(-1),
            Command::NextSection if results || self.bulk.is_some() => Some(1),
            Command::Move(Dir::Up) if results => Some(-1),
            Command::Move(Dir::Down) if results => Some(1),
            _ => None,
        }
    }

    /// A dialog, overlay or menu takes only movement, a press and Back: nothing may act on
    /// the screen behind it. The filter menu also takes L2 and R2, which change what it lists.
    fn reaches(&self, cmd: Command) -> bool {
        let dialog = self.dialog_open();
        let menu = self.menu.as_ref().map(|m| m.kind);
        if !dialog && menu.is_none() {
            return true;
        }
        match cmd {
            Command::Move(_) | Command::Tab(_) | Command::Activate | Command::Back => true,
            Command::First | Command::Last => true,
            Command::FilterPrev | Command::FilterNext => !dialog && menu == Some(MenuKind::Filters),
            _ => false,
        }
    }

    pub fn command(&mut self, cmd: Command) {
        self.fresh_focus = false;
        if let Some(step) = self.dialog_page(cmd) {
            if let Some(ui) = self.ui.upgrade() {
                ui.invoke_page_dialog(step);
            }
            return;
        }
        if !self.reaches(cmd) {
            return;
        }
        // Left and Right move inside a text field; everything else leaves or ends it.
        if !(self.editing && matches!(cmd, Command::Move(Dir::Left | Dir::Right))) {
            self.commit_recipe_name();
        }
        if self.editing
            && matches!(
                cmd,
                Command::QuickInstall | Command::Play | Command::ChangeView
            )
        {
            return;
        }
        match cmd {
            Command::Move(d) => {
                if self.editing && matches!(d, Dir::Left | Dir::Right) {
                    return;
                }
                let next = if self.welcome {
                    self.welcome_move(d)
                } else if self.in_settings() {
                    self.settings_step(d)
                } else {
                    self.layout().step(self.focus, d)
                };
                self.set_focus(next);
            }
            Command::Tab(fwd) => {
                let next = if self.in_settings() {
                    self.settings_tab_order(fwd)
                } else {
                    self.layout().step_linear(self.focus, fwd)
                };
                self.set_focus(next);
            }
            Command::Activate => self.activate(self.focus),
            Command::Back => self.back(),
            Command::First => self.go_to_end(false),
            Command::Last => self.go_to_end(true),
            Command::NextSection => self.step_section(1),
            Command::PrevSection => self.step_section(-1),
            Command::QuickInstall => self.quick_install(),
            Command::Play => self.play_current(),
            Command::ChangeView => {
                if self.screen == Screen::Home && self.menu.is_none() && self.section == 0 {
                    let v = match self.view {
                        View::Gallery => View::Grid,
                        View::Grid => View::List,
                        View::List => View::Gallery,
                    };
                    self.set_view(v);
                }
            }
            Command::OpenSettings => {
                if self.screen != Screen::Settings && !self.editing {
                    self.open_settings();
                }
            }
            Command::FilterPrev => self.step_filter(-1),
            Command::FilterNext => self.step_filter(1),
        }
    }

    /// Mouse click on a control: focus it and press it.
    /// A click on empty space: an open menu closes.
    pub fn dismiss(&mut self) {
        if let Some(m) = self.menu.take() {
            self.restore_after_menu(Some(m.back_to));
            self.sync();
        }
    }

    pub fn click(&mut self, id: Id) {
        if id != ids::RCP_NAME {
            self.commit_recipe_name();
        }
        // Assistive technology can press what is behind a dialog, which a pointer cannot.
        if self.dialog_open() && !self.layout().contains(id) && id != ids::TOAST_CLOSE {
            return;
        }
        self.fresh_focus = false;
        self.ring = false;
        // The toast is clicked, never focused: the focus stays where it was.
        if id == ids::TOAST_CLOSE {
            return self.close_toast();
        }
        if self.menu.is_some() && !self.layout().contains(id) {
            // Pressing the control that opened a recipe or filter menu closes it again.
            if let Some(m) = self
                .menu
                .take_if(|m| m.kind != MenuKind::Actions && m.back_to == id)
            {
                self.restore_after_menu(Some(m.back_to));
                return self.sync();
            }
            self.menu = None;
        }
        // In the gallery the first click on a tile only chooses it.
        let gallery_tile = self.screen == Screen::Home
            && self.view == View::Gallery
            && (ids::TILE..ids::TILE + 1000).contains(&id);
        let was = self.focus;
        self.set_focus(id);
        // A click on a section only shows it; A on it goes into it.
        if self.in_settings() && settings_nav::tab_of(id).is_some() {
            return;
        }
        if gallery_tile && was != id {
            return;
        }
        self.activate(id);
    }

    /// Assistive technology moved the keyboard focus to a control. Anything not on the
    /// screen now (behind a dialog, in a menu that is closing) is ignored.
    pub fn focused(&mut self, id: Id) {
        if id != self.focus && self.layout().contains(id) {
            self.ring = true;
            self.set_focus(id);
        }
    }

    /// Home and End. In the library they go to the first or last game; in a dialog or menu
    /// to its first or last entry; in Settings to the end of the section list or of the
    /// section, whichever has the focus; on other pages to the first or last control.
    fn go_to_end(&mut self, last: bool) {
        if self.editing {
            return;
        }
        let pick = |ids: &[Id]| if last { ids.last() } else { ids.first() }.copied();
        let l = self.screen_layout();
        let next = if l.modal.is_some() {
            pick(&l.order())
        } else if self.in_settings() {
            if self.focus == ids::SET_BACK || settings_nav::tab_of(self.focus).is_some() {
                let end = if last {
                    settings_nav::SECTIONS.len() - 1
                } else {
                    0
                };
                Some(ids::SET_TAB + end as Id)
            } else {
                self.settings_end(last)
            }
        } else if self.screen == Screen::Home && self.section == 0 && !self.visible.is_empty() {
            let pos = if last { self.visible.len() - 1 } else { 0 };
            Some(match self.view {
                // The same column of the row, or the game's name from anywhere else.
                View::List if (ids::LIST_ROW..ids::LIST_ROW + 4000).contains(&self.focus) => {
                    self.row_id(pos, (self.focus - ids::LIST_ROW) % 4)
                }
                View::List => self.row_id(pos, 1),
                _ => self.tile_id(pos),
            })
        } else {
            let content: Vec<Id> = l.regions.iter().flatten().flatten().copied().collect();
            pick(&content)
        };
        if let Some(id) = next {
            self.set_focus(id);
        }
    }

    fn set_focus(&mut self, id: Id) {
        if id != self.focus {
            if self.editing
                && id != ids::SEARCH
                && id != ids::SET_PATH
                && id != ids::SET_FOLDER_PATH
                && id != ids::RCP_NAME
            {
                self.editing = false;
            }
            self.focus = id;
            self.note_focus();
        }
        self.sync();
    }

    /// Moving over a tile or a list row also chooses that game.
    fn note_focus(&mut self) {
        // In Settings the section with the focus is the one shown.
        if self.screen == Screen::Settings
            && let Some(t) = settings_nav::tab_of(self.focus)
        {
            self.set_tab(t);
        }
        if self.screen != Screen::Home {
            return;
        }
        let bar = [
            ids::SEC_LIBRARY,
            ids::SEC_RECIPES,
            ids::VIEW_GALLERY,
            ids::VIEW_GRID,
            ids::VIEW_LIST,
            ids::SETTINGS,
            ids::TOAST_VIEW,
            ids::TOAST_CLOSE,
        ];
        if self.section == 0 && self.menu.is_none() && !bar.contains(&self.focus) {
            self.library_focus = self.focus;
        }
        let pos = if (ids::LIST_ROW..ids::LIST_ROW + 4000).contains(&self.focus) {
            Some(((self.focus - ids::LIST_ROW) / 4) as usize)
        } else if (ids::TILE..ids::TILE + 1000).contains(&self.focus) {
            Some((self.focus - ids::TILE) as usize)
        } else {
            None
        };
        if let Some(&g) = pos.and_then(|p| self.visible.get(p)) {
            self.selected = g;
        }
    }

    fn back(&mut self) {
        if self.welcome {
            return self.welcome_back();
        }
        if self.confirm.is_some() {
            return self.close_confirm();
        }
        if self.results_open {
            return self.close_results();
        }
        if let Some(b) = self.bulk.as_mut() {
            // One layer at a time: the picker first, then the dialog.
            if let Some(opener) = b.page.close_picker(self.focus) {
                self.focus = opener;
                return self.sync();
            }
            if b.picker {
                b.picker = false;
                self.focus = ids::BULK_SETUP;
                return self.sync();
            }
            return self.close_bulk();
        }
        if let Some(m) = self.menu.take() {
            self.restore_after_menu(Some(m.back_to));
        } else if self.editing {
            self.editing = false;
        } else {
            let screen = self.screen;
            let closed = match screen {
                Screen::Game => self.close_page_picker(),
                Screen::Home if self.section == 4 => self.close_recipe_picker(),
                _ => false,
            };
            if !closed {
                match screen {
                    // Out of a section's content first, then out of Settings.
                    Screen::Settings if !self.on_tab_list() => {
                        self.set_focus(self.tab_id());
                    }
                    Screen::Game | Screen::Settings => self.leave_screen(),
                    Screen::Home if self.section != 0 => self.set_section(0),
                    Screen::Home => {}
                }
            }
        }
        self.sync();
    }

    /// Back with a picker open on the game page closes just that picker.
    fn close_page_picker(&mut self) -> bool {
        match self.page.close_picker(self.focus) {
            Some(opener) => {
                self.focus = opener;
                true
            }
            None => false,
        }
    }

    fn close_recipe_picker(&mut self) -> bool {
        match self.rpage.close_picker(self.focus) {
            Some(opener) => {
                self.focus = opener;
                true
            }
            None => false,
        }
    }

    fn restore_after_menu(&mut self, opener: Option<Id>) {
        if let Some(b) = opener
            && self.layout().contains(b)
        {
            self.focus = b;
            return;
        }
        let l = self.layout();
        if !l.contains(self.focus) {
            self.focus = match self.screen {
                Screen::Game => ids::GAME_DROP,
                _ => self.menu_owner_focus(),
            };
        }
    }

    fn menu_owner_focus(&self) -> Id {
        match (self.screen, self.view) {
            (Screen::Home, View::Gallery) => ids::HERO_DROP,
            (Screen::Home, View::Grid) => ids::SIDE_DROP,
            _ => ids::HERO_DROP,
        }
    }

    fn leave_screen(&mut self) {
        self.key_capture = false;
        self.screen = Screen::Home;
        self.editing = false;
        self.armed = None;
        self.rebuild_visible();
        self.focus = self.return_focus;
        if !self.layout().contains(self.focus) {
            self.focus = self.layout().first();
        }
        self.note_focus();
    }

    fn step_section(&mut self, d: i32) {
        if self.screen == Screen::Settings {
            return self.step_tab(d);
        }
        if self.screen == Screen::Home && self.menu.is_none() {
            // Tab order: Library, Recipes.
            const ORDER: [usize; 2] = [0, 4];
            let at = ORDER.iter().position(|&x| x == self.section).unwrap_or(0) as i32;
            let n = ORDER[((at + d).rem_euclid(2)) as usize];
            self.set_section(n);
        }
    }

    fn set_section(&mut self, n: usize) {
        let back = n == 0 && self.section != 0;
        self.section = n;
        if n == 4 {
            self.load_recipe_page(false);
        }
        self.rebuild_visible();
        self.editing = false;
        // Coming back from a recipe lands where the Library was left, on the same game.
        if back && !self.layout().contains(self.focus) {
            self.focus = self.library_return();
        }
        self.sync_focus_after_change();
    }

    /// Where focus was in the Library; a cover or row is the selected game's, wherever the
    /// list has put it since.
    fn library_return(&self) -> Id {
        let f = self.library_focus;
        let pos = self.pos_of(self.selected);
        let f = if (ids::TILE..ids::TILE + 1000).contains(&f) {
            self.tile_id(pos)
        } else if (ids::LIST_ROW..ids::LIST_ROW + 4000).contains(&f) {
            self.row_id(pos, (f - ids::LIST_ROW) % 4)
        } else {
            f
        };
        if self.layout().contains(f) {
            f
        } else {
            self.layout().first()
        }
    }

    fn set_view(&mut self, v: View) {
        // The view is the Library's: nothing else is rebuilt or moved by it.
        if self.section != 0 {
            return;
        }
        let on_game = (ids::TILE..ids::TILE + 1000).contains(&self.focus)
            || (ids::LIST_ROW..ids::LIST_ROW + 4000).contains(&self.focus);
        self.view = v;
        self.rebuild_visible();
        // On to the same game in the new view, from it or from a control that left with the
        // old one: a controller would otherwise start again from the search field.
        if self.visible.contains(&self.selected) && (on_game || !self.layout().contains(self.focus))
        {
            let pos = self.pos_of(self.selected);
            self.focus = match v {
                View::List => self.row_id(pos, 1),
                _ => self.tile_id(pos),
            };
        }
        self.sync_focus_after_change();
    }

    /// Keep the focus on a control that still exists after the screen changed shape.
    fn sync_focus_after_change(&mut self) {
        if !self.layout().contains(self.focus) {
            let l = self.layout();
            self.focus = if self.section == 4
                && matches!(
                    self.focus,
                    ids::VIEW_GALLERY | ids::VIEW_GRID | ids::VIEW_LIST
                ) {
                // The view selector left with the Library: on to the section now shown.
                ids::SEC_RECIPES
            } else if matches!(
                self.focus,
                ids::OP_CANCEL | ids::HERO_CANCEL | ids::SIDE_CANCEL
            ) {
                // The Cancel button went (files started to go in): stay with the game's button.
                self.after_banner_focus()
            } else if self.focus == ids::BULK_STOP {
                self.after_bulk_focus()
            } else {
                l.first()
            };
        }
        self.note_focus();
        self.sync();
    }

    fn step_filter(&mut self, d: i32) {
        if self.screen == Screen::Game {
            // L2 / R2 pick the release channel (All, Stable, Beta, Nightly).
            let cur = CHANNELS
                .iter()
                .position(|c| *c == self.page.chan)
                .unwrap_or(0) as i32;
            self.page.chan = CHANNELS[(cur + d).rem_euclid(4) as usize];
            self.page.ver_open = true;
            self.sync();
        } else if self.screen == Screen::Home
            && self
                .menu
                .as_ref()
                .is_none_or(|m| m.kind == MenuKind::Filters)
        {
            let n = self.stores().len() as i32;
            self.store = ((self.store as i32 + d).rem_euclid(n)) as usize;
            self.rebuild_visible();
            self.sync_focus_after_change();
        }
    }

    fn open_settings(&mut self) {
        self.return_focus = self.focus;
        self.screen = Screen::Settings;
        self.menu = None;
        self.focus = self.tab_id();
        self.armed = None;
        self.load_storage();
        self.sync();
    }

    fn load_storage(&mut self) {
        spawn(&self.session, |s| {
            let list = s.storage_list();
            post(move |a| a.storage_ready(list));
        });
    }

    fn storage_ready(&mut self, list: Vec<StorageEntry>) {
        self.storage = list;
        self.armed = None;
        if self.screen == Screen::Settings && !self.layout().contains(self.focus) {
            self.focus = if self.tab == settings_nav::ABOUT {
                ids::SET_LOGS
            } else {
                self.tab_id()
            };
        }
        self.sync();
    }

    fn open_game(&mut self, game: usize) {
        if game >= self.games.len() {
            return;
        }
        self.selected = game;
        // Coming back lands on this game's cover or row, wherever it was opened from.
        self.return_focus = self.cover_focus(game);
        self.page = self.effective_page(game);
        self.screen = Screen::Game;
        self.menu = None;
        self.focus = ids::GAME_MAIN;
        self.load_page();
        self.sync();
    }

    fn quick_install(&mut self) {
        match self.screen {
            Screen::Home if self.menu.is_none() && self.section < 3 => {
                let g = self.selected;
                if g >= self.games.len() {
                    return;
                }
                match self.status_of(g) {
                    _ if self.broken(g) => self.open_game(g),
                    Status::Update | Status::Ready => self.install_default(g, false),
                    _ => {
                        let name = self.games[g].name.clone();
                        self.say(format!("Nothing to install for {name}."));
                    }
                }
            }
            Screen::Game => self.reset_page(),
            _ => {}
        }
    }

    /// The hint for X in the library: what `quick_install` would do to the chosen game.
    fn x_label(&self) -> &'static str {
        let g = self.selected;
        if g >= self.games.len()
            || self.busy.contains_key(&self.games[g].id)
            || self.waiting().is_some()
        {
            return "";
        }
        match self.status_of(g) {
            _ if self.broken(g) => "Repair",
            s @ (Status::Update | Status::Ready) => s.action(),
            _ => "",
        }
    }

    /// X or Reset on the game page: back to the choices of the game's recipe.
    fn reset_page(&mut self) {
        let g = self.page.game;
        self.replace_page(self.page_for_recipe(g, self.game_recipe(g)), true);
        if self.focus == ids::GAME_RESET {
            self.focus = ids::GAME_BACK;
            self.note_focus();
        }
        self.say("Back to the recipe's choices.".into());
        self.reload_preview();
    }

    /// Fills the open page again, keeping what was read about the game.
    fn replace_page(&mut self, mut page: Page, dirty: bool) {
        page.info = self.page.info.take();
        page.newer = std::mem::take(&mut self.page.newer);
        page.doctor = self.page.doctor.take();
        page.dirty = dirty;
        page.seq = self.page.seq;
        self.page = page;
    }

    /// What was installed in (or removed from) game `id` is kept, and its open page follows.
    fn remember(&mut self, id: &str, choices: Option<InstallRecipe>) {
        self.change(Change::LastInstall(id.to_string(), choices));
        let gi = self.page.game;
        if self.screen == Screen::Game && self.games.get(gi).is_some_and(|g| g.id == id) {
            self.replace_page(self.effective_page(gi), false);
        }
    }

    fn play_current(&mut self) {
        let g = if self.screen == Screen::Game {
            self.page.game
        } else {
            self.selected
        };
        let home_games = self.screen != Screen::Home || self.section < 3;
        if self.screen != Screen::Settings && home_games && g < self.games.len() {
            self.play(g);
        }
    }
}

/// Storage rows the Settings page draws; the focus ids have room for 90.
const STORAGE_ROWS: usize = 40;
/// Game folders Settings lists.
const FOLDER_ROWS: usize = 30;
/// A Doctor row's state: fine, worth knowing, worth a look, broken.
const DR_OK: u8 = 0;
const DR_NOTE: u8 = 1;
const DR_WARN: u8 = 2;
const DR_FAIL: u8 = 3;

/// What to say once OptiScaler has been removed from `name`.
fn removal_done(name: &str, r: &RemoveReport) -> Done {
    let mut details = format!(
        "{} file{} put back.",
        r.restored,
        if r.restored == 1 { "" } else { "s" }
    );
    if !r.failed.is_empty() {
        details.push_str(&format!(" Could not remove: {}.", r.failed.join(", ")));
    }
    if !r.missing_backups.is_empty() {
        details.push_str(&format!(
            " No backup was found for: {}.",
            r.missing_backups.join(", ")
        ));
    }
    if let Some(to) = &r.moved_to {
        details.push_str(&format!(
            " Kept in {to}, not deleted: {}.",
            r.moved_aside.join(", ")
        ));
    }
    if !r.kept_newer.is_empty() {
        details.push_str(&format!(
            " Changed since the install, by a game update or a file check, and left as they \
             are: {}.",
            r.kept_newer.join(", ")
        ));
    }
    if let Some(advice) = &r.advice {
        details.push_str(&format!(" {advice}"));
        if !r.uncertain.is_empty() {
            details.push_str(&format!(" ({})", r.uncertain.join(", ")));
        }
    }
    let warn = !r.failed.is_empty() || !r.missing_backups.is_empty();
    Done {
        text: if warn {
            format!("OptiScaler was removed from {name}, with something left over.")
        } else if let Some(advice) = &r.advice {
            format!("OptiScaler removed from {name}. {advice}")
        } else {
            format!("OptiScaler removed from {name}.")
        },
        details,
        // Advice alone is not a failure.
        warn,
    }
}

/// An undo's message, with where any changed file it overwrote was copied to.
fn undone(text: String, kept: &[String]) -> Done {
    if kept.is_empty() {
        return text.into();
    }
    Done {
        text,
        details: format!(
            "What was there had changed since. It was copied to {} before being replaced.",
            kept.join(", ")
        ),
        warn: true,
    }
}

/// What a change that worked says: one plain sentence, and more under Details.
struct Done {
    text: String,
    details: String,
    /// It worked, with something worth a look (shown as a warning).
    warn: bool,
}

impl From<String> for Done {
    fn from(text: String) -> Self {
        Done {
            text,
            details: String::new(),
            warn: false,
        }
    }
}

/// An install to run again from a failed one's banner.
#[derive(Clone)]
struct Retry {
    req: InstallRequest,
    /// What to remember for the game once it works.
    keep: InstallRecipe,
    verb: String,
    play: bool,
}

/// What the last change to one game said. Kept per game until dismissed or replaced.
/// kind: 1 done, 2 done with a warning, 3 failed.
#[derive(Clone, Default)]
struct GameResult {
    kind: i32,
    text: String,
    details: String,
    /// Details are open.
    open: bool,
    retry: Option<Retry>,
    /// There is no download for the version: the banner offers "Choose version".
    choose: bool,
    /// The game's folder can be opened from the banner.
    folder: bool,
    seq: i32,
}

impl GameResult {
    /// The banner's one action button, if it has one.
    fn action(&self) -> Option<&'static str> {
        if self.retry.is_some() {
            Some("Retry")
        } else if self.folder {
            Some("Open folder")
        } else {
            None
        }
    }
}

/// The toast: one at a time. kind: 1 done, 2 warning, 3 problem, 4 plain note.
struct Toast {
    kind: i32,
    text: String,
    /// It has a View button (the batch results).
    view: bool,
    seq: i32,
}

/// A change to a game that is running: the words for it, how far it is (percent, when the
/// length is known), the bytes done and expected, and whether stopping it is safe now (only
/// while it downloads: once files go into the game it runs to the end).
struct Op {
    text: String,
    pct: Option<f64>,
    cancellable: bool,
}

/// One game of a batch.
struct BulkGameJob {
    id: String,
    name: String,
    verb: &'static str,
    req: InstallRequest,
    keep: InstallRecipe,
}

/// A batch running: which game is being done, and how far the whole batch is.
struct BulkRun {
    n: usize,
    total: usize,
    verb: String,
    name: String,
    pct: Option<f64>,
    /// The game being done is still downloading, so stopping can drop it untouched.
    downloading: bool,
    ctl: Arc<BulkCtl>,
}

/// The stop button of a batch, shared with the worker. Stopping never interrupts files going
/// into a game: it takes effect after that game, or at once while its download runs.
struct BulkCtl {
    stop: std::sync::atomic::AtomicBool,
    current: std::sync::Mutex<CancelToken>,
}

impl BulkCtl {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            stop: std::sync::atomic::AtomicBool::new(false),
            current: std::sync::Mutex::new(CancelToken::new()),
        })
    }

    /// A fresh token for the next game.
    fn next_game(&self) -> CancelToken {
        let t = CancelToken::new();
        *self.current.lock().unwrap_or_else(|e| e.into_inner()) = t.clone();
        t
    }

    /// Stop after this game; while it is still downloading, drop its download too.
    fn request_stop(&self, downloading: bool) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        if downloading {
            self.current
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .cancel();
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// How each game of the last batch went: (name, worked, why not). `total` is how many games the
/// batch was asked to do; it is more than the rows when the batch was stopped.
struct BulkSummary {
    rows: Vec<(String, bool, String)>,
    total: usize,
}

/// The words for a batch that was stopped: how many games it got through and how many it left
/// alone.
fn stopped_words(done: usize, failed: usize, total: usize) -> String {
    let left = total.saturating_sub(done);
    if done == 0 {
        return "Stopped. No game was changed.".to_string();
    }
    let mut t = format!("Stopped after {done} of {total} games.");
    if failed > 0 {
        t.push_str(&format!(" {failed} failed."));
    }
    t.push_str(&format!(
        " {left} {} not touched.",
        if left == 1 { "was" } else { "were" }
    ));
    t
}

/// What a finished change tells the window.
struct Outcome {
    /// The plain-words result, or the problem: (a sentence with a next step, the raw text).
    message: Result<Done, (String, String)>,
    /// The game as it is now.
    game: Option<Game>,
    /// The player stopped it.
    cancelled: bool,
}

impl App {
    // ----- actions ---------------------------------------------------------------------

    /// A plain note in a toast (see `toast`).
    fn say(&mut self, s: String) {
        self.toast(4, s);
    }

    /// Shows a toast: bottom centre, a few seconds, never takes focus. A newer one replaces
    /// the one showing. kind: 1 done, 2 warning, 3 problem, 4 plain note.
    fn toast(&mut self, kind: i32, text: impl Into<String>) {
        self.show_toast(kind, text.into(), false);
    }

    /// Has a screen reader say something that appeared by itself. Never each percent.
    fn announce(&mut self, text: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        // The same words again have to differ, or nothing changes and nothing is said.
        let mut text = text.to_string();
        if ui.get_announcement() == text.as_str() {
            text.push('\u{200b}');
        }
        ui.set_announcement(text.into());
    }

    fn show_toast(&mut self, kind: i32, text: String, view: bool) {
        self.announce(&text);
        self.toast_seq += 1;
        let seq = self.toast_seq;
        // The results stay up until they are viewed or closed.
        if view {
            self.kept_results = Some((kind, text.clone()));
            self.toast_timer.stop();
        } else {
            self.toast_timer.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::from_secs(5),
                move || {
                    with_app(|a| a.toast_expired(seq));
                },
            );
        }
        self.toast = Some(Toast {
            kind,
            text,
            view,
            seq,
        });
        self.sync();
    }

    fn toast_expired(&mut self, seq: i32) {
        if self.toast.as_ref().is_some_and(|t| t.seq == seq) {
            self.close_toast();
        }
    }

    fn close_toast(&mut self) {
        let closed = self.toast.take();
        self.toast_timer.stop();
        if closed.is_some_and(|t| t.view) {
            self.kept_results = None;
        } else if let Some((kind, text)) = self.kept_results.clone() {
            self.show_toast(kind, text, true);
        }
        self.sync_focus_after_change();
    }

    /// Keeps what a change to one game said, for that game's page (and the gallery and grid
    /// while that game is shown). Replaces the one before it.
    fn set_result(&mut self, id: &str, mut r: GameResult) {
        self.toast_seq += 1;
        r.seq = self.toast_seq;
        self.results.insert(id.to_string(), r);
    }

    /// A short finding about one game: no retry, no details.
    fn note_game(&mut self, id: &str, kind: i32, text: String) {
        self.announce(&text);
        self.set_result(
            id,
            GameResult {
                kind,
                text,
                ..GameResult::default()
            },
        );
        self.sync_focus_after_change();
    }

    /// The control that stays when the banner is gone.
    fn after_banner_focus(&self) -> Id {
        match (self.screen, self.view) {
            (Screen::Game, _) => ids::GAME_MAIN,
            (_, View::Grid) => ids::SIDE_MAIN,
            _ => ids::HERO_MAIN,
        }
    }

    /// The game the banner on screen is about: the open page's, or the one selected.
    fn banner_game(&self) -> Option<usize> {
        let g = if self.screen == Screen::Game {
            self.page.game
        } else {
            self.selected
        };
        (g < self.games.len()).then_some(g)
    }

    /// True when the banner of the game shown is on screen (the list has none).
    fn banner_on_screen(&self) -> bool {
        self.screen == Screen::Game || (self.screen == Screen::Home && self.view != View::List)
    }

    fn banner_result(&self) -> Option<&GameResult> {
        let g = self.banner_game()?;
        self.results.get(&self.games[g].id)
    }

    /// The banner's buttons that are showing, left to right.
    fn banner_ids(&self) -> Vec<Id> {
        let Some(r) = self.banner_result() else {
            return Vec::new();
        };
        let mut v = Vec::new();
        if r.action().is_some() {
            v.push(ids::RESULT_ACTION);
        }
        if r.choose {
            v.push(ids::RESULT_CHOOSE);
        }
        if !r.details.is_empty() {
            v.push(ids::RESULT_DETAILS);
        }
        v.push(ids::RESULT_DISMISS);
        v
    }

    fn activate_banner(&mut self, id: Id) {
        let Some(gi) = self.banner_game() else { return };
        let gid = self.games[gi].id.clone();
        match id {
            ids::RESULT_DISMISS => {
                self.results.remove(&gid);
                self.focus = self.after_banner_focus();
            }
            ids::RESULT_CHOOSE => {
                // The game's page with the OptiScaler version list open.
                self.results.remove(&gid);
                self.open_game(gi);
                self.page.ver_open = true;
                self.focus = ids::VER_ROW;
            }
            ids::RESULT_DETAILS => {
                if let Some(r) = self.results.get_mut(&gid) {
                    r.open = !r.open;
                }
            }
            _ => {
                let Some(r) = self.results.get(&gid).cloned() else {
                    return;
                };
                if let Some(rt) = r.retry {
                    let g = &self.games[gi];
                    if needs_anyway_confirm(g.anti_cheat, &self.anyway_asked, &gid) {
                        // Anti-cheat came with a game update since: ask where the choices show.
                        self.results.remove(&gid);
                        self.open_game(gi);
                        return self.ask_anyway(gi, "Install", rt.play, false);
                    }
                    self.start_install(gi, rt.req, rt.keep, rt.play, &rt.verb);
                    return;
                }
                if r.folder {
                    let path = self.games[gi].path.clone();
                    if upscaler_core::desktop::open_with_system(&path).is_err() {
                        self.toast(2, format!("The game's folder is {path}"));
                    }
                }
            }
        }
        self.sync_focus_after_change();
    }

    /// Runs one change to a game on a worker thread, with progress and the result shown in
    /// plain words. One change per game at a time (the core refuses a second as well).
    fn run_op<F>(&mut self, gi: usize, working: &str, play_after: bool, job: F)
    where
        F: FnOnce(&Session, &mut dyn FnMut(&Progress)) -> Result<Done, SessionError>
            + Send
            + 'static,
    {
        self.run_op_cancel(gi, working, play_after, move |s, p, _| job(s, p));
    }

    /// `run_op` for a change whose downloads can be stopped: the job gets the token to check.
    fn run_op_cancel<F>(&mut self, gi: usize, working: &str, play_after: bool, job: F)
    where
        F: FnOnce(&Session, &mut dyn FnMut(&Progress), &CancelToken) -> Result<Done, SessionError>
            + Send
            + 'static,
    {
        let Some(game) = self.games.get(gi) else {
            return;
        };
        let id = game.id.clone();
        if let Some(what) = self.busy.get(&id) {
            let msg = format!("{} is busy: {what}", game.name);
            return self.say(msg);
        }
        if self.updating || self.closing {
            return self.say(CLOSING_SOON.into());
        }
        self.busy.insert(id.clone(), working.to_string());
        self.announce(working);
        self.ops.insert(
            id.clone(),
            Op {
                text: working.to_string(),
                pct: None,
                cancellable: false,
            },
        );
        let cancel = CancelToken::new();
        self.cancels.insert(id.clone(), cancel.clone());
        // A new change clears what the last one said.
        self.results.remove(&id);
        self.sync_focus_after_change();
        spawn(&self.session, move |s| {
            let mut last: (String, i64) = (String::new(), -1);
            let result = {
                let id = id.clone();
                job(
                    s,
                    &mut |p: &Progress| {
                        let step = p.percent.map_or(-1, |x| (x / 2.0) as i64);
                        if p.message == last.0 && step == last.1 {
                            return;
                        }
                        last = (p.message.clone(), step);
                        let text = progress_words(p);
                        // Stopping is safe while it downloads, not once files go into the game.
                        let cancellable =
                            p.percent.is_some() || p.message.starts_with("Downloading");
                        let pct = p.percent;
                        let id = id.clone();
                        post(move |a| a.op_progress(&id, text, pct, cancellable));
                    },
                    &cancel,
                )
            };
            let cancelled = result.as_ref().err().is_some_and(|e| e.is_cancelled());
            let message = result.map_err(|e| {
                let raw = plain_error(&e);
                (explain_error(&raw), raw)
            });
            // The game's folder may have changed even when the change failed halfway.
            let game = s
                .refresh_game(&id)
                .ok()
                .and_then(|_| s.game(&id).ok())
                .map(|g| glue::game_from_core(&g));
            post(move |a| {
                a.op_finished(
                    &id,
                    Outcome {
                        message,
                        game,
                        cancelled,
                    },
                    play_after,
                );
                a.close_if_done();
            });
        });
    }

    fn op_progress(&mut self, id: &str, text: String, pct: Option<f64>, cancellable: bool) {
        if !self.busy.contains_key(id) {
            return;
        }
        // Once stopping was asked for, the words stay "Stopping".
        let stopping = self.cancels.get(id).is_some_and(|c| c.is_cancelled());
        self.ops.insert(
            id.to_string(),
            Op {
                text: if stopping { "Stopping...".into() } else { text },
                pct,
                cancellable: cancellable && !stopping,
            },
        );
        // The Cancel button goes once files start to go into the game.
        self.sync_focus_after_change();
    }

    /// Stops the running change to a game whose downloads can be stopped.
    fn cancel_op(&mut self, id: &str) {
        if let Some(c) = self.cancels.get(id) {
            c.cancel();
        }
        if let Some(op) = self.ops.get_mut(id) {
            op.text = "Stopping...".into();
            op.cancellable = false;
        }
        if matches!(
            self.focus,
            ids::OP_CANCEL | ids::HERO_CANCEL | ids::SIDE_CANCEL
        ) {
            self.focus = self.after_banner_focus();
        }
        self.sync_focus_after_change();
    }

    fn op_finished(&mut self, id: &str, outcome: Outcome, play_after: bool) {
        self.busy.remove(id);
        self.ops.remove(id);
        self.cancels.remove(id);
        let retry = self.retry_of.remove(id);
        let Some(gi) = self.games.iter().position(|g| g.id == id) else {
            return self.sync();
        };
        if let Some(g) = outcome.game {
            self.games[gi] = g;
        }
        if outcome.cancelled {
            // Stopped on purpose: no error to read, nothing was written to the game.
            self.rebuild_visible();
            if self.screen == Screen::Game && self.page.game == gi {
                self.load_page();
            }
            if self.screen == Screen::Game {
                self.focus = ids::GAME_MAIN;
            }
            self.toast(4, "Stopped. Nothing was changed in the game.");
            return self.sync_focus_after_change();
        }
        let ok = outcome.message.is_ok();
        if ok {
            self.done_seq += 1;
            self.done_game = id.to_string();
            self.done_at = Some(std::time::Instant::now());
        }
        let result = match outcome.message {
            Ok(d) => GameResult {
                kind: if d.warn { 2 } else { 1 },
                text: d.text,
                details: d.details,
                folder: retry.is_some(),
                ..GameResult::default()
            },
            Err((text, raw)) => GameResult {
                kind: 3,
                choose: is_missing_version(&raw),
                // Details only when the raw text says more than the sentence does.
                details: if raw == text { String::new() } else { raw },
                text,
                retry,
                ..GameResult::default()
            },
        };
        let name = &self.games[gi].name;
        let said = format!("{name}: {}", result.text);
        self.announce(&said);
        self.set_result(id, result);
        self.rebuild_visible();
        if self.screen == Screen::Game && self.page.game == gi {
            // The files changed: what was newer is asked again, and not offered meanwhile.
            self.page.newer.clear();
            self.page.dirty = !ok && self.page.dirty;
            self.load_page();
        }
        if ok && play_after {
            self.play(gi);
        }
        self.sync_focus_after_change();
    }

    /// The library's Install, Update and Reinstall: the game's own choices.
    fn install_default(&mut self, gi: usize, play: bool) {
        let recipe = self.effective(gi);
        self.library_install(gi, &recipe, play);
    }

    /// A quick install with one of the recipes.
    fn install_recipe(&mut self, gi: usize, i: usize) {
        let list = self.recipes();
        let recipe = list[i.min(list.len() - 1)].clone();
        self.library_install(gi, &recipe, false);
    }

    /// An install started away from the game's page, with these choices. A game with
    /// anti-cheat is opened first, so the question is asked where the choices show.
    fn library_install(&mut self, gi: usize, recipe: &InstallRecipe, play: bool) {
        if let Some(why) = self.waiting() {
            return self.say(why.into());
        }
        let Some(g) = self.games.get(gi) else { return };
        let page = self.recipe_page(gi, recipe);
        let gone = self.missing(recipe);
        if !gone.is_empty() {
            // Not installed with something else in its place: the page shows what would be.
            let what = gone.join(", ");
            self.open_game(gi);
            self.replace_page(page, false);
            self.load_page();
            return self.say(format!(
                "Not on this computer: {what}. Check the choices first."
            ));
        }
        if needs_anyway_confirm(g.anti_cheat, &self.anyway_asked, &g.id) {
            let verb = if g.installed.is_some() {
                "Reinstall"
            } else {
                "Install"
            };
            self.open_game(gi);
            self.replace_page(page, false);
            self.load_page();
            return self.ask_anyway(gi, verb, play, false);
        }
        let Some((req, keep)) = self.planned(gi, &page) else {
            return;
        };
        let verb = self.install_verb(gi, &req);
        self.start_install(gi, req, keep, play, verb);
    }

    /// What installing `req` is called while it runs.
    fn install_verb(&self, gi: usize, req: &InstallRequest) -> &'static str {
        match (self.installed_version(gi), req.version.as_deref()) {
            (None, _) if self.games[gi].installed.is_none() => "Installing",
            (Some(a), Some(b)) if !a.eq_ignore_ascii_case(b) => "Updating",
            _ => "Reinstalling",
        }
    }

    /// The recipe selector's choice: this game installs with recipe `i` from now on. On the
    /// game page its choices fill in the form again.
    fn pick_recipe(&mut self, i: usize) {
        let list = self.recipes();
        let Some(r) = list.get(i) else { return };
        let (game, opener) = match self.menu.take() {
            Some(m) => (m.game, Some(m.back_to)),
            None => (self.selected, None),
        };
        if let Some(g) = self.games.get(game) {
            let id = g.id.clone();
            let name = (i != self.default_recipe()).then(|| r.name.clone());
            self.change(Change::GameRecipe(id.clone(), name));
            // Picking a recipe replaces what was remembered from the last install.
            if self.cfg.last_installs.contains_key(&id) {
                self.change(Change::LastInstall(id, None));
            }
        }
        if self.screen == Screen::Game {
            self.replace_page(self.page_for_recipe(game, i), true);
            self.reload_preview();
        }
        self.restore_after_menu(opener);
        self.say(format!(
            "{} installs with the recipe {}.",
            self.games
                .get(game)
                .map_or("This game", |g| g.name.as_str()),
            r.name
        ));
        self.sync();
    }

    /// The install the open page describes.
    fn install_page(&mut self, play: bool) {
        if let Some(why) = self.waiting() {
            return self.say(why.into());
        }
        let gi = self.page.game;
        let Some(g) = self.games.get(gi) else { return };
        if needs_anyway_confirm(g.anti_cheat, &self.anyway_asked, &g.id) {
            let verb = if self.page_primary().starts_with("Update") {
                "Update"
            } else {
                "Install"
            };
            return self.ask_anyway(gi, verb, play, false);
        }
        let version = self.page_version();
        let req = self.page.request(&g.id, version, &self.opts);
        let keep = self.page.choices(&self.opts, self.target());
        let verb = if self.page_primary() == "Apply changes" {
            "Applying"
        } else {
            self.install_verb(gi, &req)
        };
        self.start_install(gi, req, keep, play, verb);
    }

    fn start_install(
        &mut self,
        gi: usize,
        mut req: InstallRequest,
        keep: InstallRecipe,
        play: bool,
        verb: &str,
    ) {
        let name = self.games[gi].name.clone();
        let id = self.games[gi].id.clone();
        // Every route comes through here; the ones for a game with anti-cheat ask first.
        req.allow_anti_cheat = self.anyway_asked.contains(&id);
        let working = format!("{verb} OptiScaler in {name}...");
        let again = Retry {
            req: req.clone(),
            keep: keep.clone(),
            verb: verb.to_string(),
            play,
        };
        if self.busy.contains_key(&id) {
            return self.say(format!("{name} is busy: {}", self.busy[&id]));
        }
        self.retry_of.insert(id.clone(), again);
        #[cfg(feature = "screenshots")]
        if crate::fixture::slow() {
            return self.run_op_cancel(gi, &working, play, move |_, progress, cancel| {
                crate::fixture::slow_job(progress, cancel, 6)?;
                post(move |a| a.remember(&id, Some(keep)));
                Ok(Done {
                    text: format!("OptiScaler is on {name}."),
                    details: "3 files written.".into(),
                    warn: false,
                })
            });
        }
        self.run_op_cancel(gi, &working, play, move |s, progress, cancel| {
            let r = s.install(&req, progress, cancel)?;
            post(move |a| a.remember(&id, Some(keep)));
            let v = r
                .optiscaler_version
                .map(|v| format!("OptiScaler {v}"))
                .unwrap_or_else(|| "OptiScaler".into());
            let mut details = format!(
                "{} file{} written.",
                r.files_installed,
                if r.files_installed == 1 { "" } else { "s" }
            );
            if !r.notes.is_empty() {
                details.push(' ');
                details.push_str(&r.notes.join(" "));
            }
            Ok(Done {
                text: format!("{v} is on {name}."),
                details,
                warn: !r.notes.is_empty(),
            })
        });
    }

    fn repair(&mut self, gi: usize) {
        if let Some(why) = self.waiting() {
            return self.say(why.into());
        }
        let Some(g) = self.games.get(gi) else { return };
        // Undoing an install that never finished adds nothing to the game, so there is
        // no ban to ask about; nothing is installed on this way.
        let rollback_only = g.installed.is_none()
            && self.page.game == gi
            && self
                .page
                .doctor
                .as_ref()
                .is_some_and(|d| d.unfinished_install);
        if !rollback_only && needs_anyway_confirm(g.anti_cheat, &self.anyway_asked, &g.id) {
            return self.ask_anyway(gi, "Repair", false, true);
        }
        let version = self.page.repair_version(self.installed_version(gi));
        let mut req = self.page.request(&g.id, version, &self.opts);
        req.allow_anti_cheat = self.anyway_asked.contains(&g.id);
        let mut keep = self.page.choices(&self.opts, self.target());
        keep.fsr4_source_placed = plan::placed(&req);
        let name = g.name.clone();
        let id = g.id.clone();
        let was_installed = g.installed.is_some();
        self.run_op_cancel(
            gi,
            &format!("Repairing {name}..."),
            false,
            move |s, progress, cancel| {
                let summary = s.repair(&id)?;
                if summary.recovered_incomplete_install && !was_installed {
                    return Ok(format!(
                        "The unfinished install in {name} is undone. The game's own files are back."
                    )
                    .into());
                }
                if rollback_only {
                    return Ok(format!("There is no unfinished install left in {name}.").into());
                }
                if summary.issues.is_empty() && !summary.recovered_incomplete_install {
                    return Ok(format!(
                        "No missing or changed files in {name}. The checks on its page say what else needs a look."
                    )
                    .into());
                }
                // Missing or changed files are written again from the same install.
                s.install(&req, progress, cancel)?;
                post(move |a| a.remember(&id, Some(keep)));
                Ok(format!(
                    "Repaired {name}: {} file{} put back.",
                    summary.issues.len(),
                    if summary.issues.len() == 1 { "" } else { "s" }
                )
                .into())
            },
        );
    }

    fn play(&mut self, gi: usize) {
        let Some(g) = self.games.get(gi) else { return };
        let (id, name) = (g.id.clone(), g.name.clone());
        self.toast(4, format!("Starting {name}..."));
        spawn(&self.session, move |s| match s.launch_game(&id) {
            Ok(_) => post(move |a| a.toast(1, format!("Asked the launcher to start {name}."))),
            Err(e) => {
                let raw = plain_error(&e);
                post(move |a| a.launch_failed(&id, &name, raw));
            }
        });
    }

    fn launch_failed(&mut self, id: &str, name: &str, raw: String) {
        self.set_result(
            id,
            GameResult {
                kind: 3,
                text: format!("Couldn\u{2019}t start {name}. Start it from its launcher instead."),
                details: raw,
                ..GameResult::default()
            },
        );
        self.toast = None;
        self.sync_focus_after_change();
    }

    // ----- the small yes-or-no dialog ----------------------------------------------------

    fn open_confirm(
        &mut self,
        action: ConfirmAction,
        title: String,
        body: &str,
        go: &str,
        danger: bool,
    ) {
        self.confirm = Some(ConfirmState {
            action,
            title,
            body: body.into(),
            go: go.into(),
            danger,
            back_to: self.focus,
        });
        // Cancel first: pressing Return by accident changes nothing.
        self.focus = ids::CONFIRM_CANCEL;
        self.sync();
    }

    fn close_confirm(&mut self) {
        if let Some(c) = self.confirm.take() {
            self.focus = c.back_to;
        }
        self.sync_focus_after_change();
    }

    fn activate_confirm(&mut self, id: Id) {
        match id {
            ids::CONFIRM_CANCEL => self.close_confirm(),
            ids::CONFIRM_GO => {
                let Some(c) = self.confirm.take() else { return };
                self.focus = c.back_to;
                match c.action {
                    ConfirmAction::Remove(g) => self.remove(g),
                    ConfirmAction::Swap(k) => self.run_swap(k, true),
                    ConfirmAction::Backup(e) => self.delete_backup(e),
                    ConfirmAction::AnywaySwap(k) => {
                        if let Some(g) = self.games.get(self.page.game) {
                            self.anyway_asked.insert(g.id.clone());
                        }
                        self.run_swap(k, false);
                    }
                    ConfirmAction::Anyway { play, repair } => {
                        let gi = self.page.game;
                        if let Some(g) = self.games.get(gi) {
                            self.anyway_asked.insert(g.id.clone());
                        }
                        if repair {
                            self.repair(gi);
                        } else {
                            self.install_page(play);
                        }
                    }
                }
                self.sync_focus_after_change();
            }
            _ => {}
        }
    }

    fn confirm_data(&self) -> ConfirmData {
        match &self.confirm {
            Some(c) => ConfirmData {
                title: c.title.as_str().into(),
                body: c.body.as_str().into(),
                go: c.go.as_str().into(),
                danger: c.danger,
            },
            None => ConfirmData::default(),
        }
    }

    fn ask_remove(&mut self, gi: usize) {
        let Some(g) = self.games.get(gi) else { return };
        let title = format!("Remove OptiScaler from {}?", g.name);
        let body = remove_body(self.session.backup_record_files(&g.id));
        self.open_confirm(ConfirmAction::Remove(gi), title, &body, "Remove", true);
    }

    /// The once-per-game question before writing OptiScaler into a game with anti-cheat.
    fn ask_anyway(&mut self, gi: usize, verb: &str, play: bool, repair: bool) {
        let Some(g) = self.games.get(gi) else { return };
        let title = format!("{verb} OptiScaler in {}?", g.name);
        let body = format!(
            "{} may treat the injected DLL as cheating, and you can be banned in online play. Files OptiScaler replaces are backed up first.",
            g.anti_cheat_name
        );
        let go = format!("{verb} anyway");
        self.open_confirm(
            ConfirmAction::Anyway { play, repair },
            title,
            &body,
            &go,
            false,
        );
    }

    fn remove(&mut self, gi: usize) {
        let Some(g) = self.games.get(gi) else { return };
        let (id, name) = (g.id.clone(), g.name.clone());
        self.run_op(
            gi,
            &format!("Removing OptiScaler from {name}..."),
            false,
            move |s, _| {
                let r = s.uninstall(&id)?;
                post(move |a| a.remember(&id, None));
                Ok(removal_done(&name, &r))
            },
        );
        self.page.dirty = false;
    }

    /// Runs the Doctor on every installed game, in the background.
    fn check_games(&mut self) {
        let ids: Vec<String> = self
            .games
            .iter()
            .filter(|g| g.installed.is_some())
            .map(|g| g.id.clone())
            .collect();
        self.health_busy = true;
        spawn(&self.session, move |s| {
            let out: Vec<(String, u8, String)> = ids
                .into_iter()
                .filter_map(|id| {
                    let r = s.doctor(&id).ok()?;
                    let (st, text) = health_line(&r);
                    Some((id, st, text))
                })
                .collect();
            post(move |a| a.games_checked(out));
        });
    }

    /// One game's check came back: its badge follows it.
    fn note_health(&mut self, id: &str, r: &DoctorReport) {
        let (st, text) = health_line(r);
        match self.health.iter_mut().find(|(g, _, _)| g == id) {
            Some(h) => *h = (id.to_string(), st, text),
            None => self.health.push((id.to_string(), st, text)),
        }
    }

    fn games_checked(&mut self, health: Vec<(String, u8, String)>) {
        self.health = health;
        self.health_busy = false;
        self.sync();
    }

    /// What the Doctor says about this device, one row per thing that matters.
    fn doctor_device_rows(&self) -> Vec<DoctorRow> {
        use upscaler_core::gpu::RadeonGeneration as G;
        let row = |state: u8, title: &str, detail: String| DoctorRow {
            id: 0,
            state: state as i32,
            title: title.into(),
            detail: detail.into(),
            action: SharedString::new(),
            action_id: 0,
        };
        let mut rows = Vec::new();
        if !self.device_known {
            rows.push(row(
                DR_NOTE,
                "This device",
                "Still reading this device...".into(),
            ));
            return rows;
        }
        let d = &self.device;
        let amd = d.generation.is_some_and(|g| g != G::NotRadeon);
        let no_gpu = d.gpu_full.is_empty() || d.gpu_full.contains("No GPU");
        rows.push(if no_gpu {
            row(
                DR_WARN,
                "Graphics card",
                "No graphics card was found. Upscalers still install, but the app cannot tell which ones suit this device.".into(),
            )
        } else {
            let generation = match d.generation {
                Some(g) if amd => format!(" \u{B7} {}", upscaler_core::gpu::describe(g)),
                _ => String::new(),
            };
            row(DR_OK, "Graphics card", format!("{}{generation}", d.gpu_full))
        });
        rows.push(match d.generation {
            Some(G::Rdna4) => row(
                DR_OK,
                "FSR 4",
                "Runs natively on this GPU.".into(),
            ),
            _ if !amd && !no_gpu => row(
                DR_NOTE,
                "FSR 4",
                "Needs an AMD Radeon GPU. OptiScaler still gives you XeSS, FSR 3 and, on NVIDIA, DLSS.".into(),
            ),
            _ if no_gpu => row(
                DR_NOTE,
                "FSR 4",
                "Unknown until a graphics card is found. FSR 4 needs an AMD Radeon GPU.".into(),
            ),
            _ => match &self.faster_refusal {
                None if self.cfg.source_fsr4_shader_overrides => row(
                    DR_OK,
                    "FSR 4",
                    "Community FSR 4 builds work on this GPU. Pick one in the FSR 4 source list of a game or recipe; they need no AMD driver files.".into(),
                ),
                None => row(
                    DR_NOTE,
                    "FSR 4",
                    "Community FSR 4 builds are made for this GPU and need no AMD driver files. Switch them on under Network to see them in the FSR 4 source list.".into(),
                ),
                Some(why) => row(DR_NOTE, "FSR 4", format!("Community FSR 4 builds are off. {why}")),
            },
        });
        // AMD's driver files are optional: only shown once some are imported, with their
        // versions, so an old import is noticed and replaced.
        if amd && !self.opts.drivers.is_empty() {
            // One entry per version: the DX12 and Vulkan files of one driver carry the same.
            let mut list: Vec<String> = Vec::new();
            for d in &self.opts.drivers {
                let item = match d.fsr_versions.first() {
                    Some(f) => format!("FSR {f} (driver files {})", d.version),
                    None => format!("driver files {}", d.version),
                };
                if !list.contains(&item) {
                    list.push(item);
                }
            }
            rows.push(row(
                DR_OK,
                "AMD driver files",
                format!(
                    "Imported: {}. To update, import the files of a newer AMD driver.",
                    list.join(", ")
                ),
            ));
        }
        for (i, r) in rows.iter_mut().enumerate() {
            r.id = ids::SET_CHECK + i as Id;
        }
        rows
    }

    fn doctor(&mut self, gi: usize) {
        let Some(g) = self.games.get(gi) else { return };
        let (id, name) = (g.id.clone(), g.name.clone());
        self.toast(4, format!("Checking {name}..."));
        self.results.remove(&id);
        spawn(&self.session, move |s| match s.doctor(&id) {
            Ok(report) => post(move |a| a.doctor_done(&id, report, true)),
            Err(e) => {
                let text = explain_error(&plain_error(&e));
                post(move |a| a.note_game(&id, 3, text));
            }
        });
    }

    fn doctor_done(&mut self, id: &str, report: DoctorReport, announce: bool) {
        let name = report.game.name.clone();
        if announce {
            let first = report.checks.iter().find(|c| {
                matches!(
                    c.state,
                    upscaler_core::session::CheckState::Warn
                        | upscaler_core::session::CheckState::Fail
                )
            });
            let (kind, text) = match first {
                None => (1, format!("Health: {name} looks fine.")),
                Some(c) => (2, format!("Health: {}: {}", c.label, c.detail)),
            };
            self.set_result(
                id,
                GameResult {
                    kind,
                    text,
                    ..GameResult::default()
                },
            );
        }
        self.note_health(id, &report);
        if self.screen == Screen::Game && self.games.get(self.page.game).is_some_and(|g| g.id == id)
        {
            self.page.doctor = Some(report);
        }
        self.sync();
    }

    /// Reads what the open game's page shows from the session: its folder, its Doctor
    /// report and what an install would write.
    fn load_page(&mut self) {
        let Some(g) = self.games.get(self.page.game) else {
            return;
        };
        self.page.seq += 1;
        let seq = self.page.seq;
        let id = g.id.clone();
        let req = self.page.request(&g.id, self.page_version(), &self.opts);
        self.page_loads += 1;
        let load = self.page_loads;
        let download = self.cfg.swap_repository_downloads;
        spawn(&self.session, move |s| {
            // Read again, so a game update (new anti-cheat included) shows.
            let _ = s.refresh_game(&id);
            let info = s.game_info(&id).ok();
            let doctor = s.doctor(&id).ok();
            let preview = s.install_preview(&req).ok();
            let shown = id.clone();
            post(move |a| a.page_loaded(seq, &shown, info, doctor, preview));
            // Asked last: with archive downloads on it may go to the network.
            let newer = s
                .newer_builds(&id, download, &CancelToken::new())
                .unwrap_or_default();
            let newer = newer.into_iter().map(|n| n.file_name).collect();
            post(move |a| a.newer_loaded(load, &id, newer));
        });
    }

    /// A choice changed: what an install would write is worked out again.
    fn reload_preview(&mut self) {
        let Some(g) = self.games.get(self.page.game) else {
            return;
        };
        self.page.seq += 1;
        let seq = self.page.seq;
        let id = g.id.clone();
        let req = self.page.request(&g.id, self.page_version(), &self.opts);
        spawn(&self.session, move |s| {
            let preview = s.install_preview(&req).ok();
            post(move |a| a.preview_loaded(seq, &id, preview));
        });
    }

    fn page_loaded(
        &mut self,
        seq: u64,
        id: &str,
        info: Option<GameInfo>,
        doctor: Option<DoctorReport>,
        preview: Option<InstallPreviewReport>,
    ) {
        if self.screen != Screen::Game
            || !self.games.get(self.page.game).is_some_and(|g| g.id == id)
        {
            return;
        }
        if let Some(info) = &info {
            let gi = self.page.game;
            self.games[gi] = glue::game_from_core(&info.game);
        }
        self.page.info = info;
        self.page.doctor = doctor;
        if seq == self.page.seq {
            self.page.preview = preview;
        }
        self.sync();
    }

    /// The archive can be slow: an answer to anything but the latest load is dropped.
    fn newer_loaded(&mut self, load: u64, id: &str, newer: Vec<String>) {
        if load != self.page_loads
            || self.screen != Screen::Game
            || !self.games.get(self.page.game).is_some_and(|g| g.id == id)
        {
            return;
        }
        self.page.newer = newer;
        // An Update button that is gone leaves focus on its row's Undo, or the main button.
        if (ids::SWAP..ids::SWAP + 100).contains(&self.focus) && !self.layout().contains(self.focus)
        {
            let undo = self.focus | 1;
            self.focus = if self.layout().contains(undo) {
                undo
            } else {
                ids::GAME_MAIN
            };
        }
        self.sync();
    }

    fn preview_loaded(&mut self, seq: u64, id: &str, preview: Option<InstallPreviewReport>) {
        if seq == self.page.seq
            && self.screen == Screen::Game
            && self.games.get(self.page.game).is_some_and(|g| g.id == id)
        {
            self.page.preview = preview;
            self.sync();
        }
    }

    /// A batch of updates, one game after another on one worker thread. The toolbar shows
    /// which game is being done; one toast tells how it went, with a list behind it.
    fn update_games(&mut self, list: Vec<(usize, InstallRequest, InstallRecipe)>) {
        if self.bulk_run.is_some() {
            return self.say(BATCH_RUNNING.into());
        }
        if self.updating || self.closing {
            return self.say(CLOSING_SOON.into());
        }
        let list: Vec<BulkGameJob> = list
            .into_iter()
            .filter(|(g, _, _)| {
                self.games
                    .get(*g)
                    .is_some_and(|g| !self.busy.contains_key(&g.id))
            })
            .map(|(g, req, keep)| BulkGameJob {
                id: self.games[g].id.clone(),
                name: self.games[g].name.clone(),
                verb: self.install_verb(g, &req),
                req,
                keep,
            })
            .collect();
        if list.is_empty() {
            return self.say("Nothing to install, update or reinstall.".into());
        }
        for job in &list {
            self.busy.insert(job.id.clone(), job.verb.to_lowercase());
            self.results.remove(&job.id);
        }
        let total = list.len();
        let games = if total == 1 { "game" } else { "games" };
        self.announce(&format!("{} {total} {games}", list[0].verb));
        let ctl = BulkCtl::new();
        self.bulk_run = Some(BulkRun {
            n: 1,
            total,
            verb: list[0].verb.to_string(),
            name: list[0].name.clone(),
            pct: None,
            downloading: false,
            ctl: ctl.clone(),
        });
        self.summary = None;
        self.kept_results = None;
        self.toast = self.toast.take().filter(|t| !t.view);
        self.sync();
        spawn(&self.session, move |s| {
            let mut rows: Vec<(String, bool, String)> = Vec::new();
            let mut done_as: Vec<&str> = Vec::new();
            for (n, job) in list.iter().enumerate() {
                let BulkGameJob {
                    id,
                    name,
                    verb,
                    req: template,
                    keep,
                } = job;
                if ctl.stopped() {
                    break;
                }
                let token = ctl.next_game();
                done_as.push(verb);
                post({
                    let (verb, name) = (verb.to_string(), name.clone());
                    move |a| a.bulk_started(n + 1, total, verb, name)
                });
                let req = InstallRequest {
                    game: id.clone(),
                    ..template.clone()
                };
                let mut last = (-1i64, false);
                let mut report = |p: &Progress| {
                    let step = p.percent.map_or(-1, |x| (x / 2.0) as i64);
                    let downloading = p.percent.is_some() || p.message.starts_with("Downloading");
                    if (step, downloading) == last {
                        return;
                    }
                    last = (step, downloading);
                    let pct = p.percent;
                    post(move |a| a.bulk_percent(pct, downloading));
                };
                #[cfg(feature = "screenshots")]
                let result = if crate::fixture::slow() {
                    crate::fixture::slow_job(&mut report, &token, 3)
                } else {
                    s.install(&req, &mut report, &token).map(|_| ())
                };
                #[cfg(not(feature = "screenshots"))]
                let result = s.install(&req, &mut report, &token).map(|_| ());
                if result.as_ref().err().is_some_and(|e| e.is_cancelled()) {
                    // Dropped while it downloaded: the game was not touched, and the games
                    // after it are not started.
                    break;
                }
                if result.is_ok() {
                    let (id, keep) = (id.clone(), keep.clone());
                    post(move |a| a.remember(&id, Some(keep)));
                }
                let failure = result.as_ref().err().map(|e| {
                    let raw = plain_error(e);
                    (explain_error(&raw), raw)
                });
                match &failure {
                    None => rows.push((name.clone(), true, String::new())),
                    Some((text, _)) => rows.push((name.clone(), false, text.clone())),
                }
                let game = s
                    .refresh_game(id)
                    .ok()
                    .and_then(|_| s.game(id).ok())
                    .map(|g| glue::game_from_core(&g));
                let (id, verb, keep) = (id.clone(), verb.to_string(), keep.clone());
                post(move |a| a.batch_step(&id, game, failure, req, keep, &verb));
            }
            // Games after the last one done were not touched.
            let left: Vec<String> = list.iter().skip(rows.len()).map(|g| g.id.clone()).collect();
            done_as.truncate(rows.len());
            let word = done_word(&done_as);
            post(move |a| {
                a.bulk_finished(rows, word, left, total);
                a.close_if_done();
            });
        });
    }

    fn bulk_started(&mut self, n: usize, total: usize, verb: String, name: String) {
        let Some(old) = self.bulk_run.take() else {
            return;
        };
        self.bulk_run = Some(BulkRun {
            n,
            total,
            verb,
            name,
            pct: None,
            downloading: false,
            ctl: old.ctl,
        });
        self.sync();
    }

    fn bulk_percent(&mut self, pct: Option<f64>, downloading: bool) {
        if let Some(b) = self.bulk_run.as_mut() {
            b.pct = pct;
            b.downloading = downloading;
            self.sync_focus_after_change();
        }
    }

    /// Cancel on the batch strip: stop after the game being done, or drop its download.
    fn stop_bulk(&mut self) {
        if let Some(b) = &self.bulk_run {
            b.ctl.request_stop(b.downloading);
        }
        self.focus = self.after_bulk_focus();
        self.sync_focus_after_change();
    }

    /// Where the focus goes when the batch strip's Cancel is gone.
    fn after_bulk_focus(&self) -> Id {
        if self.view == View::Grid {
            ids::SIDE_MAIN
        } else {
            ids::LIST_SORT
        }
    }

    /// The batch strip shows Cancel: a batch runs and has not been stopped yet.
    fn bulk_can_stop(&self) -> bool {
        self.bulk_run.as_ref().is_some_and(|b| !b.ctl.stopped())
    }

    /// One game of the batch is done: a failure is kept with that game, with Retry.
    fn batch_step(
        &mut self,
        id: &str,
        game: Option<Game>,
        failure: Option<(String, String)>,
        req: InstallRequest,
        keep: InstallRecipe,
        verb: &str,
    ) {
        self.busy.remove(id);
        let ok = failure.is_none();
        if let Some((text, raw)) = failure {
            self.set_result(
                id,
                GameResult {
                    kind: 3,
                    choose: is_missing_version(&raw),
                    details: if raw == text { String::new() } else { raw },
                    text,
                    retry: Some(Retry {
                        req,
                        keep,
                        verb: verb.to_string(),
                        play: false,
                    }),
                    ..GameResult::default()
                },
            );
        }
        if let (Some(gi), Some(g)) = (self.games.iter().position(|g| g.id == id), game) {
            self.games[gi] = g;
            // A game that did not work stays ticked, to try again.
            if ok {
                self.checked.remove(&gi);
            }
        }
        self.rebuild_visible();
        self.sync_focus_after_change();
    }

    /// The batch is over: one toast says how it went, and View lists each game.
    fn bulk_finished(
        &mut self,
        rows: Vec<(String, bool, String)>,
        word: &str,
        untouched: Vec<String>,
        total: usize,
    ) {
        self.bulk_run = None;
        // Games that were never started (or dropped while downloading) are free again.
        for id in &untouched {
            self.busy.remove(id);
        }
        let ok = rows.iter().filter(|r| r.1).count();
        let failed = rows.len() - ok;
        if !untouched.is_empty() {
            let kind = if failed > 0 { 2 } else { 4 };
            let many = !rows.is_empty();
            let text = stopped_words(rows.len(), failed, total);
            self.summary = many.then_some(BulkSummary { rows, total });
            self.rebuild_visible();
            self.show_toast(kind, text, many);
            return self.sync_focus_after_change();
        }
        let (kind, text) = match (ok, failed) {
            (_, 0) => (1, format!("{ok} {word}")),
            (0, _) => (3, format!("{failed} failed")),
            _ => (2, format!("{ok} {word}, {failed} failed")),
        };
        let many = rows.len() > 1;
        // One game that failed already has its banner with the way forward; saying it again
        // in a toast would be the same error twice. Where no banner is on screen (the list),
        // the toast says what went wrong.
        let single_fail = if let [(name, false, why)] = rows.as_slice() {
            Some((name.clone(), why.clone()))
        } else {
            None
        };
        self.summary = Some(BulkSummary { rows, total });
        match single_fail {
            Some((name, why)) if self.banner_on_screen() => {
                self.announce(&format!("{name}: {why}"));
                self.sync();
            }
            Some((name, why)) => self.show_toast(3, format!("{name}: {why}"), false),
            None => self.show_toast(kind, text, many),
        }
    }

    fn open_results(&mut self) {
        if self.summary.is_none() {
            return;
        }
        self.results_back_to = self.focus;
        self.results_open = true;
        self.kept_results = None;
        self.toast = None;
        self.toast_timer.stop();
        self.focus = ids::RESULTS_CLOSE;
        self.sync();
    }

    fn close_results(&mut self) {
        self.results_open = false;
        self.focus = self.results_back_to;
        self.sync_focus_after_change();
    }

    // ----- install confirmation (list view) ---------------------------------------------

    /// The ticked games that are shown, in list order.
    fn picked_games(&self) -> Vec<usize> {
        self.visible
            .iter()
            .copied()
            .filter(|g| self.checked.contains(g))
            .collect()
    }

    /// What installing `req` into game `gi` is: (word, tag tone).
    fn bulk_kind(&self, gi: usize, req: &InstallRequest) -> (&'static str, i32) {
        match self.install_verb(gi, req) {
            "Updating" => ("Update", 2),
            "Reinstalling" => ("Reinstall", 0),
            _ => ("Install", 0),
        }
    }

    /// What will happen to the games of `plan`, in words: "Install", "Update or reinstall".
    fn bulk_verbs(&self, plan: &[(usize, InstallRequest, InstallRecipe)]) -> String {
        let has = |k: &str| {
            plan.iter()
                .any(|(g, req, _)| self.bulk_kind(*g, req).0 == k)
        };
        verbs_for(has("Install"), has("Update"), has("Reinstall"))
    }

    /// The list button: "Install 2", "Update 3", "Reinstall 1".
    fn bulk_label(&self, picked: &[usize]) -> String {
        let plan: Vec<_> = picked
            .iter()
            .filter(|&&g| self.left_out(g, Some(&self.effective(g))).is_none())
            .filter_map(|&g| {
                let (req, keep) = self.planned(g, &self.effective_page(g))?;
                Some((g, req, keep))
            })
            .collect();
        if plan.is_empty() && !picked.is_empty() {
            // Only games a batch leaves out; the dialog says why.
            return "Review selection".into();
        }
        label_for(&self.bulk_verbs(&plan), plan.len())
    }

    /// The choices of recipe `i`, as a page for the confirmation's custom setup.
    fn bulk_page(&self, i: usize) -> Page {
        self.page_for_recipe(0, i)
    }

    fn open_bulk(&mut self) {
        if let Some(why) = self.waiting() {
            return self.say(why.into());
        }
        let games = self.picked_games();
        if games.is_empty() || self.bulk.is_some() {
            return;
        }
        if self.bulk_run.is_some() {
            return self.say(BATCH_RUNNING.into());
        }
        let page = self.bulk_page(self.default_recipe());
        self.bulk = Some(BulkState {
            games,
            recipe: None,
            picker: false,
            custom: false,
            page,
            back_to: self.focus,
        });
        self.focus = ids::BULK_SETUP;
        self.sync();
    }

    fn close_bulk(&mut self) {
        if let Some(b) = self.bulk.take() {
            self.focus = b.back_to;
        }
        self.sync_focus_after_change();
    }

    fn activate_bulk(&mut self, id: Id) {
        let n_recipes = self.recipes().len();
        match id {
            ids::BULK_CANCEL => return self.close_bulk(),
            ids::BULK_GO => return self.confirm_bulk(),
            ids::BULK_SETUP => {
                if let Some(b) = self.bulk.as_mut() {
                    b.picker = !b.picker;
                }
            }
            ids::BULK_CUSTOM => {
                let recipe = self.bulk.as_ref().and_then(|b| b.recipe);
                let page = self.bulk_page(recipe.unwrap_or_else(|| self.default_recipe()));
                if let Some(b) = self.bulk.as_mut() {
                    // Turning it on or off starts from the recipe again.
                    b.custom = !b.custom;
                    b.page = page;
                }
            }
            x if x == ids::BULK_PICK_OWN
                || (ids::BULK_PICK..ids::BULK_PICK + n_recipes as Id).contains(&x) =>
            {
                let i = (x != ids::BULK_PICK_OWN).then(|| (x - ids::BULK_PICK) as usize);
                let page = self.bulk_page(i.unwrap_or_else(|| self.default_recipe()));
                if let Some(b) = self.bulk.as_mut() {
                    b.recipe = i;
                    b.picker = false;
                    b.page = page;
                }
                self.focus = ids::BULK_SETUP;
            }
            _ => {
                // One of the choice rows: the same presses as on a game page.
                let Some(mut b) = self.bulk.take() else {
                    return;
                };
                if b.custom {
                    std::mem::swap(&mut self.page, &mut b.page);
                    self.page_choice(id);
                    std::mem::swap(&mut self.page, &mut b.page);
                }
                self.bulk = Some(b);
            }
        }
        if !self.layout().contains(self.focus) {
            self.focus = ids::BULK_CUSTOM;
        }
        self.sync();
    }

    /// What the open batch would install, game by game. Games with anti-cheat are left out:
    /// installing into one risks a ban, which is asked about one game at a time.
    fn bulk_plan(&self, b: &BulkState) -> Vec<(usize, InstallRequest, InstallRecipe)> {
        b.games
            .iter()
            .filter(|&&g| self.left_out(g, self.batch_recipe(b, g).as_ref()).is_none())
            .filter_map(|&g| {
                let (req, keep) = self.planned(g, &self.batch_page(b, g))?;
                Some((g, req, keep))
            })
            .collect()
    }

    /// Why a batch leaves game `g` alone, if it does. `recipe` is the one it would get;
    /// custom choices are made from what is here.
    fn left_out(&self, g: usize, recipe: Option<&InstallRecipe>) -> Option<&'static str> {
        if self.games[g].anti_cheat {
            Some("Anti-cheat found")
        } else if recipe.is_some_and(|r| !self.missing(r).is_empty()) {
            Some("Not on this computer")
        } else {
            None
        }
    }

    fn batch_recipe(&self, b: &BulkState, g: usize) -> Option<InstallRecipe> {
        match b.recipe {
            _ if b.custom => None,
            Some(i) => self.recipes().get(i).cloned(),
            None => Some(self.effective(g)),
        }
    }

    fn batch_page(&self, b: &BulkState, g: usize) -> Page {
        match b.recipe {
            _ if b.custom => b.page.clone(),
            Some(i) => self.page_for_recipe(g, i),
            None => self.effective_page(g),
        }
    }

    fn confirm_bulk(&mut self) {
        let Some(b) = &self.bulk else { return };
        let plan = self.bulk_plan(b);
        if plan.is_empty() {
            return;
        }
        self.focus = b.back_to;
        self.bulk = None;
        self.update_games(plan);
        self.sync_focus_after_change();
    }

    fn bulk_data(&self) -> BulkData {
        let Some(b) = &self.bulk else {
            return BulkData::default();
        };
        let list = self.recipes();
        let name = |i: usize| list.get(i).map_or("Standard", |r| r.name.as_str());
        let plan = self.bulk_plan(b);
        let n = plan.len();
        let verbs = self.bulk_verbs(&plan);
        let why = |g: usize| self.left_out(g, self.batch_recipe(b, g).as_ref());
        let (left_out, taken): (Vec<usize>, Vec<usize>) =
            b.games.iter().partition(|&&g| why(g).is_some());
        let games: Vec<BulkGame> = b
            .games
            .iter()
            .map(|&g| {
                let out = why(g);
                let (kind, tone) = match plan.iter().find(|p| p.0 == g) {
                    Some((_, req, _)) => self.bulk_kind(g, req),
                    None => ("Left out", 0),
                };
                let warn = match self.status_of(g) {
                    _ if out.is_some() => out.unwrap_or(""),
                    Status::NoUpscaler => "No upscaler found",
                    _ => "",
                };
                let recipe = match b.recipe {
                    _ if out.is_some() => String::new(),
                    None if self.record_differs(g) => "As last installed".to_string(),
                    None => name(self.game_recipe(g)).to_string(),
                    Some(_) => String::new(),
                };
                BulkGame {
                    name: self.games[g].name.as_str().into(),
                    kind: kind.into(),
                    kind_tone: tone,
                    note: warn.into(),
                    recipe: recipe.into(),
                }
            })
            .collect();
        let base = b.recipe.unwrap_or_else(|| self.default_recipe());
        let setup = match b.recipe {
            None => {
                let (kept, by_recipe): (Vec<usize>, Vec<usize>) =
                    taken.iter().partition(|&&g| self.record_differs(g));
                let groups = recipe_groups(by_recipe.iter().map(|&g| self.game_recipe(g)));
                let mut parts: Vec<String> = groups
                    .iter()
                    .map(|&(i, n)| format!("{n} with {}", name(i)))
                    .collect();
                if !kept.is_empty() {
                    parts.push(format!("{} as last installed", kept.len()));
                }
                parts.join(", ")
            }
            Some(i) if i == self.default_recipe() => {
                format!("The default recipe, {}", name(i))
            }
            Some(i) => format!("The recipe {}", name(i)),
        };
        let mut summary = if n == 0 {
            String::new()
        } else {
            "Games are done one after another. Files OptiScaler replaces are backed up first."
                .to_string()
        };
        let (cheats, gone): (Vec<usize>, Vec<usize>) =
            left_out.iter().partition(|&&g| self.games[g].anti_cheat);
        let names = |list: &[usize]| {
            let names: Vec<&str> = list.iter().map(|&g| self.games[g].name.as_str()).collect();
            names.join(", ")
        };
        if !cheats.is_empty() {
            summary.push_str(&format!(
                " Left out because of anti-cheat: {}. To install into {}, open its page.",
                names(&cheats),
                if cheats.len() == 1 {
                    "it"
                } else {
                    "one of them"
                },
            ));
        }
        if !gone.is_empty() {
            let mut what: Vec<String> = gone
                .iter()
                .filter_map(|&g| self.batch_recipe(b, g))
                .flat_map(|r| self.missing(&r))
                .collect();
            what.sort();
            what.dedup();
            summary.push_str(&format!(
                " Left out: {}. Not on this computer: {}.",
                names(&gone),
                what.join(", "),
            ));
        }
        let summary = summary.trim_start().to_string();
        let games_word = if n == 1 { "game" } else { "games" };
        BulkData {
            title: if n == 0 {
                "Nothing to install from this selection".into()
            } else {
                format!("{verbs} OptiScaler on {n} {games_word}").into()
            },
            summary: summary.into(),
            games: ModelRc::new(VecModel::from(games)),
            setup: setup.into(),
            picker_open: b.picker,
            recipes: ModelRc::new(VecModel::from(
                std::iter::once(ChoiceItem {
                    id: ids::BULK_PICK_OWN,
                    label: "Each game's own recipe".into(),
                    on: b.recipe.is_none(),
                })
                .chain(list.iter().enumerate().map(|(i, r)| ChoiceItem {
                    id: ids::BULK_PICK + i as Id,
                    label: if i == self.default_recipe() {
                        format!("{} (default)", r.name).into()
                    } else {
                        r.name.as_str().into()
                    },
                    on: Some(i) == b.recipe,
                }))
                .collect::<Vec<_>>(),
            )),
            custom: b.custom,
            custom_value: if b.custom { "On" } else { "Off" }.into(),
            custom_note: format!(
                "These choices start from {} and apply to every game above{}.",
                name(base),
                if left_out.is_empty() {
                    ""
                } else {
                    " that is not left out"
                }
            )
            .into(),
            choices: self.choice_data(&b.page, None, b.page.version(None, None), None),
            go: go_label(&verbs, n).into(),
            go_enabled: n > 0,
        }
    }

    /// The main button for the game that is selected (home) or open (page).
    fn run_primary(&mut self, play: bool) {
        if self.screen == Screen::Game {
            let g = self.page.game;
            match self.page_primary().as_str() {
                "Play" if !play => self.play(g),
                "Repair" => self.repair(g),
                "Working..." => {}
                _ => self.install_page(play),
            }
        } else {
            let g = self.selected;
            if g >= self.games.len() {
                return;
            }
            self.row_action(g, play);
        }
    }

    /// The primary action of a game on the library screens, the one its button says.
    fn row_action(&mut self, g: usize, play: bool) {
        if self.broken(g) {
            // Repair needs the game's own settings, which live on its page.
            return self.open_game(g);
        }
        match self.status_of(g) {
            Status::Update | Status::Ready => self.install_default(g, play),
            _ => self.play(g),
        }
    }

    fn run_menu(&mut self, k: Id) {
        let on_page = self.screen == Screen::Game;
        let g = self.menu.as_ref().map_or(self.selected, |m| m.game);
        let opener = self.menu.as_ref().map(|m| m.back_to);
        self.menu = None;
        self.restore_after_menu(opener);
        if on_page && !self.layout().contains(self.focus) {
            self.focus = ids::GAME_DROP;
        }
        if g < self.games.len() {
            match (k, on_page) {
                // With nothing to change the main button says Play; this row says Reinstall.
                (0, true) if self.page_primary() == "Play" => self.install_page(false),
                (0, true) => self.run_primary(false),
                (1, true) => self.install_page(true),
                (0, false) if self.broken(g) => self.open_game(g),
                (0, false) => self.install_default(g, false),
                (1, false) => self.install_default(g, true),
                (2, _) => self.play(g),
                (3, _) => self.doctor(g),
                (k @ 10..=19, false) => self.install_recipe(g, (k - 10) as usize),
                _ => self.ask_remove(g),
            }
        }
        if self.confirm.is_none() {
            self.restore_after_menu(None);
        }
        self.sync();
    }

    fn open_menu(&mut self, game: usize, row: usize) {
        self.open_pop(game, row, MenuKind::Actions);
    }

    /// Opens a pop-up menu: the main action's, the recipes, or the filters that did not fit.
    fn open_pop(&mut self, game: usize, row: usize, kind: MenuKind) {
        self.menu = Some(MenuState {
            app: false,
            game,
            row,
            back_to: self.focus,
            kind,
        });
        self.focus = self.layout().first();
        self.sync();
    }

    // ----- activation ------------------------------------------------------------------

    fn activate(&mut self, id: Id) {
        if self.welcome {
            return self.activate_welcome(id);
        }
        if self.confirm.is_some() {
            return self.activate_confirm(id);
        }
        if self.results_open {
            if id == ids::RESULTS_CLOSE {
                self.close_results();
            }
            return;
        }
        if self.bulk.is_some() {
            return self.activate_bulk(id);
        }
        match id {
            ids::TOAST_VIEW => return self.open_results(),
            ids::TOAST_CLOSE => return self.close_toast(),
            ids::RESULT_ACTION | ids::RESULT_CHOOSE | ids::RESULT_DETAILS | ids::RESULT_DISMISS => {
                return self.activate_banner(id);
            }
            _ => {}
        }
        if (ids::APP_MENU_UPDATE..=ids::APP_MENU_SETTINGS).contains(&id) {
            return self.run_app_menu(id);
        }
        // Pop-up menu items.
        if self
            .menu
            .as_ref()
            .is_some_and(|m| m.kind == MenuKind::Actions)
            && (ids::MENU..ids::MENU + 20).contains(&id)
        {
            return self.run_menu(id - ids::MENU);
        }
        if (ids::RECIPE_PICK..ids::RECIPE_PICK + MAX_RECIPES as Id).contains(&id)
            && self
                .menu
                .as_ref()
                .is_some_and(|m| m.kind == MenuKind::Recipes)
        {
            return self.pick_recipe((id - ids::RECIPE_PICK) as usize);
        }
        if let Some(m) = &self.menu {
            // A filter in the "More filters" menu works as it does in the row, and the menu
            // stays open so several can be changed.
            if m.kind == MenuKind::Filters && Self::FILTER_CHIPS.contains(&id) {
                return self.activate_home(id);
            }
            return;
        }
        match self.screen {
            Screen::Home => self.activate_home(id),
            Screen::Game => self.activate_game(id),
            Screen::Settings => self.activate_settings(id),
        }
    }

    fn activate_home(&mut self, id: Id) {
        let sel = self.selected;
        match id {
            ids::SEC_RECIPES => self.set_section(4),
            ids::SEC_LIBRARY => self.set_section(0),
            ids::VIEW_GALLERY => self.set_view(View::Gallery),
            ids::VIEW_GRID => self.set_view(View::Grid),
            ids::VIEW_LIST => self.set_view(View::List),
            ids::SETTINGS if !self.build_app_menu().is_empty() => self.open_app_menu(),
            ids::SETTINGS => self.open_settings(),
            ids::EMPTY_SCAN => self.start_scan(true),
            x if self.section == 4 => self.activate_recipes(x),
            ids::HERO_MAIN | ids::SIDE_MAIN => self.run_primary(false),
            ids::HERO_DROP | ids::SIDE_DROP => self.open_menu(sel, 0),
            ids::HERO_RECIPE | ids::SIDE_RECIPE => self.open_pop(sel, 0, MenuKind::Recipes),
            ids::FILTER_MORE => self.open_pop(sel, 0, MenuKind::Filters),
            ids::HERO_CUSTOMISE | ids::SIDE_INI => self.open_game(sel),
            ids::HERO_CANCEL | ids::SIDE_CANCEL => {
                if let Some(g) = self.banner_game() {
                    let id = self.games[g].id.clone();
                    self.cancel_op(&id);
                }
            }
            ids::BULK_STOP => self.stop_bulk(),
            ids::SEARCH => {
                self.editing = !self.editing;
                self.sync();
            }
            ids::FILTER_STORE => self.step_filter(1),
            ids::FILTER_ANTICHEAT => {
                self.hide_anticheat = !self.hide_anticheat;
                self.change(Change::HideAntiCheat(self.hide_anticheat));
                self.rebuild_visible();
                self.sync_focus_after_change();
            }
            ids::FILTER_INSTALLED => {
                self.installed_only = !self.installed_only;
                self.rebuild_visible();
                self.sync_focus_after_change();
            }
            ids::FILTER_UPDATES => {
                self.updates_only = !self.updates_only;
                self.rebuild_visible();
                self.sync_focus_after_change();
            }
            ids::FILTER_NOUP => {
                self.hide_noup = !self.hide_noup;
                self.change(Change::HideNoUpscaler(self.hide_noup));
                self.rebuild_visible();
                self.sync_focus_after_change();
            }
            ids::LIST_SORT => {
                self.sort_by_name = !self.sort_by_name;
                self.rebuild_visible();
                self.sync_focus_after_change();
            }
            ids::LIST_SELECTED => {
                self.checked.clear();
                self.sync();
            }
            ids::LIST_UPDATE => self.open_bulk(),
            x if (ids::SIDE_FIELD..ids::SIDE_FIELD + 5).contains(&x) => self.open_game(sel),
            x if (ids::TILE..ids::TILE + 1000).contains(&x) => {
                if let Some(&g) = self.visible.get((x - ids::TILE) as usize) {
                    self.open_game(g);
                }
            }
            x if x >= ids::LIST_ROW => {
                let pos = ((x - ids::LIST_ROW) / 4) as usize;
                let Some(&g) = self.visible.get(pos) else {
                    return;
                };
                match (x - ids::LIST_ROW) % 4 {
                    0 => {
                        if !self.checked.remove(&g) {
                            self.checked.insert(g);
                        }
                        self.sync();
                    }
                    1 => self.open_game(g),
                    2 => self.row_action(g, false),
                    _ => self.open_menu(g, pos),
                }
            }
            _ => {}
        }
    }

    fn activate_game(&mut self, id: Id) {
        let g = self.page.game;
        let mut changed = false;
        if self.page_choice(id).is_some() {
            changed = self.page_choice_changed;
        }
        match id {
            ids::GAME_BACK => return self.leave_screen_and_sync(),
            ids::GAME_RESET => return self.reset_page(),
            ids::GAME_RECIPE => return self.open_pop(g, 0, MenuKind::Recipes),
            ids::GAME_MAIN => return self.run_primary(false),
            ids::GAME_DROP => return self.open_menu(g, 0),
            ids::OP_CANCEL => {
                let id = self.games[g].id.clone();
                return self.cancel_op(&id);
            }
            x if (ids::SWAP..ids::SWAP + 40).contains(&x) => {
                return self.run_swap_button(x - ids::SWAP);
            }
            _ => {}
        }
        if changed {
            self.reload_preview();
        }
        self.sync();
    }

    /// A press on one of the choice rows of `self.page`. `None`: not one of them.
    fn page_choice(&mut self, id: Id) -> Option<()> {
        let mut changed = false;
        match id {
            ids::VER_ROW => {
                self.page.ver_open = !self.page.ver_open;
                self.page.src_open = false;
            }
            ids::UP_PREV | ids::UP_NEXT => {
                let n = self.opts.upscalers.len().max(1) as i32;
                let d = if id == ids::UP_PREV { -1 } else { 1 };
                self.page.up = ((self.page.up as i32 + d).rem_euclid(n)) as usize;
                self.page.src_open = false;
                self.page.dirty = true;
                changed = true;
            }
            ids::SRC_ROW => self.page.src_open = !self.page.src_open,
            ids::ADV_ROW => self.page.adv_open = !self.page.adv_open,
            x if (ids::CHIP..ids::CHIP + 4).contains(&x) => {
                self.page.chan = CHANNELS[(x - ids::CHIP) as usize];
            }
            x if (ids::VERSION..ids::VERSION + 7).contains(&x) => {
                let shown = self.page.shown_versions(&self.versions);
                if let Some(&v) = shown.get((x - ids::VERSION) as usize) {
                    let v = self.versions[v].version.clone();
                    self.page.dirty |= self.page_version().is_some_and(|now| now != v);
                    self.page.picked = Some(v);
                    self.page.ver_open = false;
                    self.focus = ids::VER_ROW;
                    changed = true;
                }
            }
            ids::OMNI_TOGGLE if self.opts.omni_available => {
                self.page.toggle_omni(&self.opts);
                self.page.dirty = true;
                changed = true;
            }
            x if (ids::SOURCE..ids::SOURCE + crate::page::SOURCE_IDS).contains(&x) => {
                let i = (x - ids::SOURCE) as usize;
                if self.page.omni {
                    // Several builds: a tick on or off, the list stays open.
                    changed = self.page.toggle_pick(i, &self.opts);
                    self.page.dirty |= changed;
                } else if i < self.opts.sources.len() {
                    self.page.src = i;
                    self.page.src_open = false;
                    self.page.dirty = true;
                    self.focus = ids::SRC_ROW;
                    changed = true;
                }
            }
            x if (ids::ADV..ids::ADV + 16).contains(&x) => {
                let shown = self.page.shown_adv(&self.opts);
                if let Some(&i) = shown.get((x - ids::ADV) as usize) {
                    let n = self.opts.adv[i].options.len().max(1);
                    self.page.adv[i] = (self.page.adv[i] + 1) % n;
                    self.page.dirty = true;
                    changed = true;
                    self.note_unavailable_addon(i);
                }
            }
            _ => return None,
        }
        self.page_choice_changed = changed;
        Some(())
    }

    /// Nukem's DLL cannot be downloaded; say so when the switch is turned on without it.
    fn note_unavailable_addon(&mut self, adv_index: usize) {
        use crate::page::AdvKind;
        if self.opts.adv[adv_index].kind == AdvKind::Nukem
            && self.page.adv[adv_index] == 1
            && !self.opts.nukem_cached
        {
            self.toast(
                2,
                "Nukem's DLL has not been imported yet. Add it in Settings, OptiScaler.",
            );
        }
    }

    fn leave_screen_and_sync(&mut self) {
        self.leave_screen();
        self.sync();
    }

    fn run_swap_button(&mut self, k: Id) {
        self.run_swap(k, false);
    }

    /// `confirmed`: the person already agreed to putting a file back.
    fn run_swap(&mut self, k: Id, confirmed: bool) {
        let gi = self.page.game;
        let Some(info) = self.page.info.as_ref() else {
            return;
        };
        let rows = swap_rows(info, self.opts.fsr4_build.as_deref(), &self.page.newer);
        let Some(row) = rows.get((k / 2) as usize) else {
            return;
        };
        let Some((_, action)) = (if k % 2 == 0 { &row.a } else { &row.b }).clone() else {
            return;
        };
        let Some(g) = self.games.get(gi) else { return };
        let (id, name) = (g.id.clone(), g.name.clone());
        let download = self.cfg.swap_repository_downloads;
        if !confirmed && let SwapAction::Undo(_) | SwapAction::Fsr4Undo = &action {
            let what = match &action {
                SwapAction::Undo(file) => file.clone(),
                _ => "the game's FSR files".into(),
            };
            self.open_confirm(
                ConfirmAction::Swap(k),
                format!("Put back {what} in {name}?"),
                "The game's own file is put back from the backup. The newer one is no longer used.",
                "Put back",
                false,
            );
            return;
        }
        if matches!(action, SwapAction::Update(_) | SwapAction::Fsr4Apply(_))
            && needs_anyway_confirm(g.anti_cheat, &self.anyway_asked, &g.id)
        {
            let body = format!(
                "{} may treat changed files as cheating, and you can be banned in online play. The game's own files are backed up first.",
                g.anti_cheat_name
            );
            let title = format!("Change files in {name}?");
            return self.open_confirm(
                ConfirmAction::AnywaySwap(k),
                title,
                &body,
                "Change anyway",
                false,
            );
        }
        let allow = self.anyway_asked.contains(&id);
        match action {
            SwapAction::Update(file) => {
                let working = format!("Updating {file} in {name}...");
                self.run_op_cancel(gi, &working, false, move |s, progress, cancel| {
                    let r = s.swap_dll(&id, &file, "latest", download, allow, progress, cancel)?;
                    Ok(format!("{} is now {} ({}).", r.file_name, r.version, r.source).into())
                });
            }
            SwapAction::Undo(file) => {
                let working = format!("Putting back {file} in {name}...");
                self.run_op(gi, &working, false, move |s, _| {
                    let r = s.undo_swap(&id, &file, false)?;
                    Ok(undone(
                        format!("{} is the game's own again.", r.file_name),
                        &r.kept,
                    ))
                });
            }
            SwapAction::Fsr4Apply(build) => {
                let working = format!("Setting up FSR 4 in {name}...");
                self.run_op_cancel(gi, &working, false, move |s, progress, cancel| {
                    s.fsr4_apply(&id, &build, allow, progress, cancel)?;
                    Ok(format!("FSR 4 is set up in {name}, without OptiScaler.").into())
                });
            }
            SwapAction::Fsr4Undo => {
                let working = format!("Putting back the game's FSR files in {name}...");
                self.run_op(gi, &working, false, move |s, _| {
                    let kept = s.fsr4_undo(&id, false)?;
                    Ok(undone(
                        format!("{name} has its own FSR files again."),
                        &kept,
                    ))
                });
            }
        }
    }

    // ----- settings ----------------------------------------------------------------------

    /// Applies a settings change to the app's copy now and to config.json in the background.
    fn change(&mut self, ch: Change) {
        ch.apply(&mut self.cfg);
        self.writer.write(move |s| {
            s.update_settings(|c| ch.apply(c));
        });
    }

    /// Everything changed so far is on disk when this returns.
    pub fn finish_writes(&self) {
        self.writer.flush();
    }

    fn activate_settings(&mut self, id: Id) {
        match id {
            ids::SET_BACK => return self.leave_screen_and_sync(),
            x if settings_nav::tab_of(x).is_some() => self.enter_tab(),
            x if (ids::SET_THEME..ids::SET_THEME + 3).contains(&x) => {
                self.change(Change::Theme(THEMES[(x - ids::SET_THEME) as usize].1));
                self.apply_look();
            }
            x if (ids::SET_SIZE..ids::SET_SIZE + 3).contains(&x) => {
                self.change(Change::TextSize(TEXT_SIZES[(x - ids::SET_SIZE) as usize].1));
                self.apply_look();
            }
            x if (ids::SET_CHANNEL..ids::SET_CHANNEL + 2).contains(&x) => {
                let channel = UPDATE_CHANNELS[(x - ids::SET_CHANNEL) as usize].1;
                if channel != self.cfg.update_channel {
                    let before = self.cfg.update_channel;
                    let ch = Change::Channel(channel);
                    // What was on offer came from the other channel: ask again at once.
                    self.app_update = None;
                    if check_after_channel_change(before, channel, self.cfg.check_app_updates) {
                        ch.apply(&mut self.cfg);
                        self.update_line = "Checking...".into();
                        self.run_app_check_after(true, Some(ch));
                    } else {
                        self.change(ch);
                        self.update_line =
                            "Checking for updates is off. Press Check now to ask once.".into();
                    }
                }
            }
            x if (ids::SET_NET..ids::SET_NET + 10).contains(&x) => {
                if let Some(name) = net_setting((x - ids::SET_NET) as usize) {
                    let ch = Change::Net(name, !net_value(&self.cfg, name));
                    if name.starts_with("Source") {
                        // A build source switch changes what the FSR 4 lists offer: write
                        // it, then read the lists again, in that order.
                        ch.apply(&mut self.cfg);
                        let extras_on = matches!(ch, Change::Net("SourceOptiScalerExtras", true));
                        self.writer.write(move |s| {
                            s.update_settings(|c| ch.apply(c));
                            spawn(s, move |s| {
                                if extras_on {
                                    s.refresh_extras(&CancelToken::new());
                                }
                                read_device_and_options(s);
                            });
                        });
                    } else {
                        self.change(ch);
                    }
                }
            }
            ids::SET_ANIMATIONS => {
                self.change(Change::Animations(!self.cfg.animations_enabled));
                self.apply_look();
            }
            ids::SET_PAD => self.change(Change::Pad(!self.cfg.gamepad_navigation)),
            x if x == ids::SET_KEY + OTHER_KEY as Id => {
                self.key_capture = true;
                self.toast(
                    4,
                    "Press the key to open the OptiScaler menu with. Esc cancels.",
                );
            }
            x if (ids::SET_KEY..ids::SET_KEY + OVERLAY_KEYS.len() as Id).contains(&x) => {
                self.change(Change::OverlayKey(
                    OVERLAY_KEYS[(x - ids::SET_KEY) as usize]
                        .1
                        .map(str::to_string),
                ));
            }
            ids::SET_WELCOME => self.open_welcome(),
            ids::SET_UPDATE_NOW => {
                self.update_line = "Checking...".into();
                self.run_app_check(true);
            }
            ids::SET_UPDATE_APPLY => self.apply_update(),
            ids::SET_PATH | ids::SET_FOLDER_PATH => self.editing = !self.editing,
            ids::SET_SCAN => self.start_scan(true),
            ids::SET_FOLDER_ADD => self.add_game_folder(),
            ids::SET_FOLDER_BROWSE => {
                spawn(&self.session, |_| {
                    if let Some(p) = crate::pick::pick_folder() {
                        post(move |a| {
                            a.folder_path = p.to_string_lossy().into_owned();
                            a.sync();
                        });
                    }
                });
            }
            x if (ids::SET_FOLDER..ids::SET_FOLDER + FOLDER_ROWS as Id).contains(&x) => {
                self.drop_game_folder((x - ids::SET_FOLDER) as usize)
            }
            ids::SET_BROWSE => {
                spawn(&self.session, |_| {
                    if let Some(p) = crate::pick::pick_file() {
                        post(move |a| a.set_import_path(p.to_string_lossy().into_owned()));
                    }
                });
            }
            x if (ids::SET_IMPORT..ids::SET_IMPORT + 5).contains(&x) => {
                self.import((x - ids::SET_IMPORT) as usize)
            }
            ids::SET_UNUSED => self.remove_unused(),
            // A row with nothing to remove only holds the focus.
            x if (ids::STORAGE..ids::STORAGE + 90).contains(&x)
                && self
                    .storage
                    .get((x - ids::STORAGE) as usize)
                    .is_some_and(|e| e.can_delete) =>
            {
                self.remove_storage((x - ids::STORAGE) as usize)
            }
            ids::SET_LOGS => {
                let dir = upscaler_core::logfile::log_directory();
                let _ = std::fs::create_dir_all(&dir);
                if upscaler_core::desktop::open_with_system(&dir.to_string_lossy()).is_err() {
                    self.toast(4, format!("The log is in {}", dir.display()));
                }
            }
            ids::SET_DONATE => {
                const DONATE: &str =
                    "https://github.com/solxii/upscaler-manager/blob/main/DONATE.md";
                if upscaler_core::desktop::open_with_system(DONATE).is_err() {
                    self.toast(4, format!("Thank you. The ways to help are at {DONATE}"));
                }
            }
            _ => {}
        }
        self.sync();
    }

    fn activate_recipes(&mut self, id: Id) {
        let mut list = self.recipes();
        let sel = self.recipe_sel.min(list.len() - 1);
        let d = self.default_recipe();
        match id {
            x if (ids::RCP..ids::RCP + MAX_RECIPES as Id).contains(&x) => {
                if ((x - ids::RCP) as usize) < list.len() {
                    self.recipe_sel = (x - ids::RCP) as usize;
                    self.load_recipe_page(false);
                }
            }
            ids::RCP_NEW | ids::RCP_DUP if list.len() < MAX_RECIPES => {
                let mut r = if id == ids::RCP_DUP {
                    list[sel].clone()
                } else {
                    InstallRecipe::default()
                };
                let base = if id == ids::RCP_DUP {
                    format!("{} copy", list[sel].name)
                } else {
                    "New recipe".to_string()
                };
                let mut name = base.clone();
                let mut n = 2;
                while list.iter().any(|x| x.name == name) {
                    name = format!("{base} {n}");
                    n += 1;
                }
                r.name = name;
                list.push(r);
                self.recipe_sel = list.len() - 1;
                self.change(Change::Recipes(list, d));
                self.load_recipe_page(false);
                self.focus = ids::RCP_NAME;
                self.toast(1, "Recipe added. Give it a name, then pick what it writes.");
            }
            ids::RCP_NAME => self.editing = !self.editing,
            ids::RCP_DEFAULT => {
                let name = list[sel].name.clone();
                self.change(Change::Recipes(list, sel));
                self.apply_defaults();
                self.focus = ids::RCP + sel as Id;
                self.toast(1, format!("{name} is now the default recipe."));
            }
            ids::RCP_DELETE if list.len() > 1 => {
                if self.armed != Some(usize::MAX - 1) {
                    // A second press confirms.
                    self.armed = Some(usize::MAX - 1);
                    self.sync();
                    return;
                }
                self.armed = None;
                let gone = list.remove(sel);
                let mut d = d;
                if d > sel || d == list.len() {
                    d = d.saturating_sub(1);
                }
                self.recipe_sel = sel.min(list.len() - 1);
                self.change(Change::Recipes(list, d));
                self.apply_defaults();
                self.load_recipe_page(false);
                self.focus = ids::RCP + self.recipe_sel as Id;
                self.toast(1, format!("Removed the recipe {}.", gone.name));
            }
            // "Always the newest" rows come first in the version list.
            x if (ids::VERSION..ids::VERSION + 3).contains(&x) => {
                let v = DEFAULT_CHANNELS[(x - ids::VERSION) as usize].1;
                self.edit_recipe(|r, _| r.opti_scaler_version = v.map(str::to_string));
                self.rpage.ver_open = false;
                self.load_recipe_page(true);
                self.focus = ids::VER_ROW;
            }
            x if (ids::VERSION + 3..ids::VERSION + 10).contains(&x) => {
                let shown = self.rpage.shown_versions(&self.versions);
                if let Some(&v) = shown.get((x - ids::VERSION - 3) as usize) {
                    let v = self.versions[v].version.clone();
                    self.edit_recipe(|r, _| r.opti_scaler_version = Some(v));
                    self.rpage.ver_open = false;
                    self.load_recipe_page(true);
                    self.focus = ids::VER_ROW;
                }
            }
            x => {
                std::mem::swap(&mut self.page, &mut self.rpage);
                let hit = self.page_choice(x);
                std::mem::swap(&mut self.page, &mut self.rpage);
                if hit.is_some() && self.page_choice_changed {
                    self.store_recipe_page();
                }
            }
        }
        if id != ids::RCP_DELETE {
            self.armed = None;
        }
        // A button that went away with the press (a recipe made the default, say).
        if !self.layout().contains(self.focus) {
            self.focus = ids::RCP + self.recipe_sel as Id;
        }
        self.sync();
    }

    /// Builds the editor page from the open recipe. `keep_open` keeps the sections that
    /// were open.
    fn load_recipe_page(&mut self, keep_open: bool) {
        let list = self.recipes();
        self.recipe_sel = self.recipe_sel.min(list.len() - 1);
        let r = &list[self.recipe_sel];
        let mut page = self.recipe_page(0, r);
        page.picked = match self.recipe_channel() {
            Some(_) => None,
            None => r.opti_scaler_version.clone(),
        };
        if keep_open {
            page.ver_open = self.rpage.ver_open;
            page.src_open = self.rpage.src_open;
            page.adv_open = self.rpage.adv_open;
            page.chan = self.rpage.chan;
        }
        self.rpage = page;
    }

    /// Writes the editor page's choices back into the open recipe.
    fn store_recipe_page(&mut self) {
        let p = self.rpage.clone();
        let o = self.opts.clone();
        self.edit_recipe(move |r, _| {
            let c = p.choices(&o, None);
            r.fsr4_source = c.fsr4_source;
            r.fsr4_builds = c.fsr4_builds;
            r.upscaler = c.upscaler;
            r.profile = c.profile;
            r.advanced = c.advanced;
        });
        self.load_recipe_page(true);
    }

    fn set_import_path(&mut self, p: String) {
        self.import_path = p;
        self.sync();
    }

    /// Keeps the folder list and scans again once it is written.
    fn keep_folders(&mut self, ch: Change) {
        ch.apply(&mut self.cfg);
        self.start_scan_after(true, Some(ch));
    }

    fn add_game_folder(&mut self) {
        let path = self.folder_path.trim().to_string();
        if path.is_empty() {
            return self.say("Type or paste the path of a folder first.".into());
        }
        if !std::path::Path::new(&path).is_dir() {
            return self.toast(2, format!("There is no folder at {path}."));
        }
        if self.scanning {
            return self.say("A scan is running. Add the folder when it is done.".into());
        }
        self.folder_path.clear();
        self.keep_folders(Change::GameFolder(path, true));
    }

    fn drop_game_folder(&mut self, i: usize) {
        let Some(path) = self.cfg.scan_sources.custom_folders.get(i).cloned() else {
            return;
        };
        if self.scanning {
            return self.say("A scan is running. Take the folder off when it is done.".into());
        }
        self.keep_folders(Change::GameFolder(path, false));
        // The row is gone: on to the one that moved up, or the path field.
        if !self.layout().contains(self.focus) {
            self.focus = ids::SET_FOLDER_PATH;
        }
        self.sync();
    }

    fn remove_storage(&mut self, i: usize) {
        let Some(entry) = self.storage.get(i).cloned() else {
            return;
        };
        if !entry.can_delete {
            return;
        }
        if entry.tier == upscaler_core::storage::StorageTier::KeptBackup {
            let title = format!("Delete the backup of {}?", entry.label);
            let body = "These are the game's original files, and this is the only copy the \
                        app has. After deleting it, the app cannot put the game back. If the \
                        game is still installed somewhere, have the launcher check its files.";
            self.open_confirm(
                ConfirmAction::Backup(entry),
                title,
                body,
                "Delete backup",
                true,
            );
            return;
        }
        if self.armed != Some(i) {
            // A second press confirms: some of these are the only copy of a file you added.
            self.armed = Some(i);
            return;
        }
        self.armed = None;
        spawn(&self.session, move |s| {
            let text = match s.storage_remove(&entry.path) {
                Ok(()) => format!("Removed {}.", entry.label),
                Err(e) => plain_error(&e),
            };
            let list = s.storage_list();
            post(move |a| {
                a.storage_ready(list);
                a.say(text);
            });
        });
    }

    fn delete_backup(&mut self, entry: StorageEntry) {
        spawn(&self.session, move |s| {
            let text = match s.storage_remove_confirmed(&entry.path) {
                Ok(()) => format!("Removed {}.", entry.label),
                Err(e) => plain_error(&e),
            };
            let list = s.storage_list();
            post(move |a| {
                a.storage_ready(list);
                a.say(text);
            });
        });
    }

    /// What "Remove unused" takes: backups no game relies on any more, and downloaded
    /// OptiScaler versions that no game has and a quick install would not use.
    fn unused_storage(&self) -> Vec<StorageEntry> {
        use upscaler_core::storage::StorageTier;
        let keep: HashSet<&str> = self
            .games
            .iter()
            .filter_map(|g| g.installed.as_deref())
            .chain(self.target.as_deref())
            .chain(self.opts.default_version.as_deref())
            .chain(
                self.cfg
                    .last_installs
                    .values()
                    .filter_map(|r| r.opti_scaler_version.as_deref()),
            )
            .collect();
        self.storage
            .iter()
            .filter(|e| match e.tier {
                StorageTier::SpentBackup => true,
                StorageTier::Downloaded if e.group == "OptiScaler" => e
                    .path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|v| !keep.contains(v)),
                _ => false,
            })
            .cloned()
            .collect()
    }

    fn remove_unused(&mut self) {
        let list = self.unused_storage();
        if list.is_empty() {
            return;
        }
        if self.armed != Some(usize::MAX) {
            self.armed = Some(usize::MAX);
            return;
        }
        self.armed = None;
        spawn(&self.session, move |s| {
            let mut failed = 0;
            for e in &list {
                if s.storage_remove(&e.path).is_err() {
                    failed += 1;
                }
            }
            let text = match failed {
                0 => format!("Removed {} unused item(s).", list.len()),
                n => format!(
                    "Removed {} unused item(s); {n} could not be removed (see the log).",
                    list.len() - n
                ),
            };
            let list = s.storage_list();
            post(move |a| {
                a.storage_ready(list);
                a.say(text);
            });
        });
    }

    fn import(&mut self, kind: usize) {
        let text = self
            .import_path
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .to_string();
        if text.is_empty() {
            self.import_result = "Type or paste the path of a file or folder first.".into();
            return;
        }
        let path = PathBuf::from(text);
        if !path.exists() {
            self.import_result = format!("{} does not exist.", path.display());
            return;
        }
        self.import_result = "Importing...".into();
        spawn(&self.session, move |s| {
            let report = |r: upscaler_core::session::ImportReport| {
                let mut parts = Vec::new();
                if !r.added.is_empty() {
                    parts.push(format!("Added {}.", r.added.join(", ")));
                }
                parts.extend(r.failed);
                parts.extend(r.notes);
                if parts.is_empty() {
                    "Nothing was added.".to_string()
                } else {
                    parts.join(" ")
                }
            };
            let text = match kind {
                0 => report(s.import_amd_driver_files(&[path], &mut |_| {})),
                1 => match s.import_nukem_fg(&path) {
                    Ok(()) => "Nukem's DLL is imported.".to_string(),
                    Err(e) => plain_error(&e),
                },
                2 => report(s.import_custom_dlls(&[path])),
                3 => report(s.import_swappable(&[path])),
                _ => {
                    let name = path
                        .file_stem()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    match s.import_ini_profile(&path, &name, "") {
                        Ok(p) => format!("Profile {} added ({} keys).", p.name, p.keys),
                        Err(e) => plain_error(&e),
                    }
                }
            };
            let list = s.storage_list();
            post(move |a| {
                a.import_done(text, list);
            });
        });
    }

    fn import_done(&mut self, text: String, list: Vec<StorageEntry>) {
        self.announce(&text);
        self.import_result = text;
        self.storage_ready(list);
        // New files can change what the FSR 4 source list offers.
        self.load_device_and_options();
    }

    fn apply_update(&mut self) {
        if self.updating {
            return;
        }
        if self.working() {
            // The update replaces the running app, which would stop the change halfway.
            return self.say("Wait until the change to your games is done, then update.".into());
        }
        self.updating = true;
        self.update_line = "Updating. The app reopens by itself when it is done...".into();
        self.announce(&self.update_line.clone());
        let writer = self.writer.clone();
        spawn(&self.session, move |s| {
            // The update replaces this program: what was changed has to be on disk first.
            writer.flush();
            let result = s.app_update_apply(
                &crate::selfupdate::Host,
                &mut |p: &Progress| {
                    let m = p.message.clone();
                    post(move |a| a.update_progress(m));
                },
                &CancelToken::new(),
            );
            // On Unix a good update never comes back (the process was replaced). On
            // Windows the updater script is running and the app has to quit.
            post(move |a| a.update_finished(result.map_err(|e| plain_error(&e))));
        });
    }

    /// A change to a game is running or waiting its turn.
    fn working(&self) -> bool {
        !self.busy.is_empty() || self.bulk_run.is_some()
    }

    /// The window was asked to close: whether it may now. A running change is finished
    /// first (downloads are stopped), and then the app closes by itself; asking again
    /// closes at once.
    pub fn request_close(&mut self) -> bool {
        self.commit_recipe_name();
        if self.closing || !self.working() {
            self.finish_writes();
            return true;
        }
        self.closing = true;
        for c in self.cancels.values() {
            c.cancel();
        }
        if let Some(b) = &self.bulk_run {
            b.ctl.request_stop(b.downloading);
        }
        self.toast(
            2,
            "Finishing the files of the running change, then closing. Close again to close now.",
        );
        self.sync();
        false
    }

    fn close_if_done(&mut self) {
        if self.closing && !self.working() {
            self.finish_writes();
            let _ = slint::quit_event_loop();
        }
    }

    fn update_progress(&mut self, m: String) {
        self.update_line = m;
        self.sync();
    }

    fn update_finished(&mut self, result: Result<(), String>) {
        self.updating = false;
        match result {
            Ok(()) => {
                let _ = slint::quit_event_loop();
            }
            Err(e) => {
                self.announce(&e);
                self.update_line = e;
                self.sync();
            }
        }
    }

    pub fn set_search(&mut self, text: &str) {
        if self.screen == Screen::Home && self.section == 4 && self.focus == ids::RCP_NAME {
            // Taken when the field is left: what is typed on the way passes through other
            // names, a recipe's own among them.
            self.recipe_draft = Some(text.to_string());
            return;
        }
        if self.screen == Screen::Settings && self.focus == ids::SET_FOLDER_PATH {
            self.folder_path = text.to_string();
            return;
        }
        if self.screen == Screen::Settings {
            if self.import_path != text {
                self.import_path = text.to_string();
            }
            return;
        }
        if self.search != text {
            self.search = text.to_string();
            self.rebuild_visible();
            self.sync();
        }
    }

    /// Renames the open recipe to what was typed, when the field is left.
    fn commit_recipe_name(&mut self) {
        let Some(name) = self.recipe_draft.take() else {
            return;
        };
        let name = name.trim().to_string();
        let list = self.recipes();
        let sel = self.recipe_sel.min(list.len() - 1);
        let old = list[sel].name.clone();
        if name.is_empty() || name == old {
            return;
        }
        let taken = list
            .iter()
            .enumerate()
            .any(|(i, r)| i != sel && r.name.to_lowercase() == name.to_lowercase());
        if taken {
            return self.say(format!("Another recipe is already called {name}."));
        }
        self.change(Change::RecipeRenamed(old, name.clone()));
        self.edit_recipe(|r, _| r.name = name);
        self.sync();
    }

    pub fn set_columns(&mut self, n: usize) {
        if n != self.cols && n > 0 {
            self.cols = n;
            self.sync();
        }
    }
}

/// The words under a running change: the step, and how far a download is. With the length
/// known it says "Downloading OptiScaler 0.9.5 · 4.2 of 18 MB"; with only a percentage, "42%".
fn progress_words(p: &Progress) -> String {
    let step = p.message.trim_end_matches('.').trim_end_matches('\u{2026}');
    match (p.bytes, p.steps, p.percent) {
        (Some((done, total)), _, _) if total > 0 => {
            format!("{step} \u{00B7} {}", bytes_of(done, total))
        }
        (_, Some((n, of)), _) => step_words(n, of, step),
        (_, _, Some(x)) => format!("{step} {x:.0}%"),
        _ => p.message.clone(),
    }
}

/// "Installing \u{00B7} step 3 of 5: Writing OptiScaler.ini". The step's own words lose a leading
/// "Installing", which the start of the line already says.
fn step_words(n: u32, of: u32, step: &str) -> String {
    let rest = step.strip_prefix("Installing ").unwrap_or(step);
    let mut c = rest.chars();
    let rest = match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect::<String>(),
        None => String::new(),
    };
    format!("Installing \u{00B7} step {n} of {of}: {rest}")
}

/// "4.2 of 18 MB": both in the unit of the total, one decimal below 10.
fn bytes_of(done: u64, total: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    if total < 1024 * 1024 {
        let kb = |n: u64| (n as f64 / 1024.0).round() as u64;
        return format!("{} of {} KB", kb(done), kb(total));
    }
    let n = |v: u64| {
        let m = v as f64 / MB;
        if total as f64 / MB < 10.0 {
            format!("{m:.1}")
        } else {
            format!("{m:.0}")
        }
    };
    format!("{} of {} MB", n(done), n(total))
}

/// An error as it is shown: the core writes them in plain words already.
fn plain_error(e: &SessionError) -> String {
    if e.is_cancelled() {
        "Cancelled.".to_string()
    } else if e.is_rate_limited() {
        "GitHub is limiting requests right now. Try again in a few minutes.".to_string()
    } else if let SessionError::AntiCheat { game, anti_cheat } = e {
        format!(
            "{game} now has {anti_cheat}, so nothing was changed. Try again to choose whether to go on."
        )
    } else {
        e.to_string()
    }
}

impl App {
    // ----- pushing state to Slint ------------------------------------------------------

    fn text_size_index(&self) -> usize {
        TEXT_SIZES
            .iter()
            .position(|t| t.1 == self.cfg.text_size)
            .unwrap_or(1)
    }

    fn theme_index(&self) -> usize {
        THEMES
            .iter()
            .position(|t| t.1 == self.cfg.theme)
            .unwrap_or(0)
    }

    fn apply_look(&self) {
        if let Some(ui) = self.ui.upgrade() {
            let t = ui.global::<Theme>();
            t.set_mode(self.theme_index() as i32);
            t.set_user_scale(TEXT_SIZES[self.text_size_index()].2);
            ui.global::<Motion>()
                .set_app_reduce(!self.cfg.animations_enabled);
        }
    }

    /// True for an installed game whose health check failed: the only thing that shows
    /// "Needs attention" (warnings and notes stay on the game's page).
    fn broken(&self, gi: usize) -> bool {
        let g = &self.games[gi];
        g.installed.is_some()
            && self
                .health
                .iter()
                .any(|(id, st, _)| *id == g.id && *st == DR_FAIL)
    }

    /// The FSR 4 source named by a page's choices.
    fn page_source_label(&self, page: &Page) -> String {
        let mut o = self.opts.clone();
        o.default_source = page.src;
        o.default_omni = page.omni.then(|| page.picks.clone());
        source_label(&o)
    }

    /// The name of the FSR 4 files an install placed, whether or not they are on offer now.
    fn placed_label(&self, key: &str, builds: Option<&[String]>) -> String {
        if key == OMNI_KEY {
            let picks = self.opts.multi_positions(builds.unwrap_or_default());
            return match picks.is_empty() {
                true => "Several builds".into(),
                false => self.opts.picks_summary(&picks),
            };
        }
        match self.opts.sources.iter().find(|s| s.kind.key() == key) {
            Some(s) => s.full(),
            None => plan::source_words(key),
        }
    }

    /// Where game `gi`'s FSR 4 comes from: by what was last installed in it when the app
    /// remembers that, else by what its files show.
    fn fsr_from(&self, gi: usize) -> String {
        let g = &self.games[gi];
        if let Some(r) = self.cfg.last_installs.get(&g.id)
            && g.installed.is_some()
            && self.waiting().is_none()
            && let Some(key) = r.fsr4_source_placed.as_deref()
        {
            return self.placed_label(key, r.fsr4_builds.as_deref());
        }
        if g.installed.is_some()
            && self.waiting().is_none()
            && self.cfg.last_installs.contains_key(&g.id)
            && self.missing(&self.effective(gi)).is_empty()
        {
            self.page_source_label(&self.effective_page(gi))
        } else {
            g.fsr_from.clone()
        }
    }

    /// The grid's side panel: what is in the selected game when that is known, else what
    /// Install would write.
    fn side_rows(&self) -> Vec<(&'static str, String)> {
        let gi = self.selected;
        let Some(g) = self.games.get(gi) else {
            return Vec::new();
        };
        let page = self.effective_page(gi);
        let version = match (&g.installed, page.follow_spec.as_deref()) {
            (Some(v), _) => format!("Installed {v}"),
            (None, None) => format!("Stable {}", self.target().unwrap_or("(newest)")),
            (None, Some(spec)) => match (spec, page.follow.as_deref()) {
                ("beta", Some(v)) => format!("Beta {v}"),
                ("beta", None) => "Newest beta".into(),
                ("nightly", Some(v)) => v.into(),
                ("nightly", None) => "Newest nightly".into(),
                (pinned, _) => pinned.into(),
            },
        };
        let upscaler = self
            .opts
            .upscalers
            .get(page.up)
            .map_or("Whatever OptiScaler picks", |c| c.label);
        let source = if g.installed.is_some() {
            self.fsr_from(gi)
        } else {
            self.page_source_label(&page)
        };
        let mut profile = 0;
        let mut changed = 0;
        for (def, &v) in self.opts.adv.iter().zip(&page.adv) {
            if def.kind == AdvKind::Profile {
                profile = v;
            } else if v != 0 {
                changed += 1;
            }
        }
        let rest = match changed {
            0 => "nothing else changed".to_string(),
            1 => "1 other change".to_string(),
            n => format!("{n} other changes"),
        };
        vec![
            ("OptiScaler", version),
            ("Upscaler", upscaler.to_string()),
            ("FSR 4 from", source),
            ("FSR version", "Newest it can use".into()),
            (
                "Advanced",
                format!("{} \u{B7} {rest}", profile_label(&self.opts, profile)),
            ),
        ]
    }

    fn game_item(&self, gi: usize, pos: usize) -> GameItem {
        let g = &self.games[gi];
        let st = self.status_of(gi);
        let cover = self.covers.get(&g.id);
        let broken = self.broken(gi);
        GameItem {
            id: self.tile_id(pos),
            name: g.name.as_str().into(),
            short: g.short.as_str().into(),
            short_longest: g
                .short
                .split_whitespace()
                .map(|w| w.chars().count())
                .max()
                .unwrap_or(0) as i32,
            bg: rgb(g.bg),
            fg: rgb(g.fg),
            badge: st.shown(broken).0.into(),
            badge_kind: st.shown(broken).1,
            store: g.store.as_str().into(),
            runtime: g.runtime.as_str().into(),
            has: g.has_list.as_str().into(),
            opti: match (&g.installed, self.offer(gi)) {
                (Some(v), Some(t)) if st == Status::Update => format!("{v} \u{2192} {t}").into(),
                (Some(v), _) => v.as_str().into(),
                _ => "\u{2014}".into(),
            },
            fsr: self.fsr_from(gi).into(),
            action: st.primary(broken).into(),
            checked: self.checked.contains(&gi),
            selected: gi == self.selected,
            cover: cover.cloned().unwrap_or_default(),
            has_cover: cover.is_some(),
        }
    }

    fn tags(&self, gi: usize, arrow: bool, with_opti: bool) -> Vec<TagItem> {
        let g = &self.games[gi];
        let mut t: Vec<TagItem> = g
            .has
            .iter()
            .map(|(k, s)| TagItem {
                text: s.as_str().into(),
                kind: *k,
            })
            .collect();
        if with_opti && let Some(v) = &g.installed {
            let text = match (arrow, self.status_of(gi), self.offer(gi)) {
                (true, Status::Update, Some(target)) => {
                    format!("OptiScaler {v} \u{2192} {target}")
                }
                _ => format!("OptiScaler {v}"),
            };
            t.push(TagItem {
                text: text.into(),
                kind: 5,
            });
        }
        t
    }

    /// What the recipe selector shows for game `gi`. `changed`: the game page's choices were
    /// changed by hand since the recipe filled them in.
    fn recipe_sel(&self, gi: usize, changed: Option<bool>, with_line: bool) -> RecipeSel {
        let list = self.recipes();
        let i = self.game_recipe(gi).min(list.len() - 1);
        let line = if with_line {
            recipe_line(
                &self.resolve(&list[i], self.opts.clone()),
                self.target.as_deref(),
            )
        } else {
            String::new()
        };
        let changed = changed.unwrap_or_else(|| self.record_differs(gi));
        let (tag, tag_kind) = if changed {
            ("Changed", 2)
        } else if i == self.default_recipe() {
            ("Default", 0)
        } else {
            ("", 0)
        };
        RecipeSel {
            name: list[i].name.as_str().into(),
            tag: tag.into(),
            tag_kind,
            line: line.into(),
        }
    }

    /// The window-level pop-up (recipes or filters) and the recipe selectors' texts.
    fn sync_pop(&self, ui: &AppWindow) {
        let pick = ui.global::<RecipePick>();
        pick.set_home(self.recipe_sel(self.selected, None, true));
        if self.screen == Screen::Game {
            pick.set_page(self.recipe_sel(self.page.game, Some(self.page_custom()), false));
        }
        let hidden_on = self
            .hidden_filters()
            .iter()
            .filter(|&&id| self.filter_is_on(id))
            .count();
        let f = ui.global::<Filters>();
        f.set_more_label(
            if hidden_on > 0 {
                format!("Filters ({hidden_on} on)")
            } else {
                "More filters".to_string()
            }
            .into(),
        );
        f.set_more_active(hidden_on > 0);
        let pop = ui.global::<Pop>();
        let items = match &self.menu {
            Some(m) if m.kind == MenuKind::Recipes => self.recipe_menu(m.game),
            Some(m) if m.kind == MenuKind::Filters => self.filter_menu(),
            _ => Vec::new(),
        };
        let open = !items.is_empty();
        pop.set_owner(self.menu.as_ref().map_or(-1, |m| m.back_to));
        pop.set_right_edge(
            self.menu
                .as_ref()
                .is_some_and(|m| m.kind == MenuKind::Filters),
        );
        pop.set_label(
            match self.menu.as_ref().map(|m| m.kind) {
                Some(MenuKind::Filters) => "More filters",
                _ => "Recipes",
            }
            .into(),
        );
        pop.set_items(ModelRc::new(VecModel::from(items)));
        pop.set_open(open);
    }

    /// The filter row reports how many of its buttons did not fit.
    pub fn set_filters_hidden(&mut self, n: usize) {
        if n == self.filters_hidden {
            return;
        }
        self.filters_hidden = n;
        if n == 0
            && self
                .menu
                .as_ref()
                .is_some_and(|m| m.kind == MenuKind::Filters)
        {
            let opener = self.menu.take().map(|m| m.back_to);
            self.restore_after_menu(opener);
        }
        if Self::FILTER_CHIPS.contains(&self.focus) && !self.layout().contains(self.focus) {
            // The focused filter moved into the menu.
            self.focus = ids::FILTER_MORE;
        }
        self.sync();
    }

    fn swap_items(&self) -> Vec<SwapItem> {
        let Some(info) = &self.page.info else {
            return Vec::new();
        };
        swap_rows(info, self.opts.fsr4_build.as_deref(), &self.page.newer)
            .into_iter()
            .enumerate()
            .map(|(i, r)| SwapItem {
                title: r.title.into(),
                detail: r.detail.into(),
                a_id: r.a.as_ref().map_or(-1, |_| ids::SWAP + 2 * i as Id),
                a_label: r.a.map(|b| b.0).unwrap_or_default().into(),
                b_id: r.b.as_ref().map_or(-1, |_| ids::SWAP + 2 * i as Id + 1),
                b_label: r.b.map(|b| b.0).unwrap_or_default().into(),
            })
            .collect()
    }

    /// The choice rows for a page. `recipe` is the open recipe's version setting when the
    /// page edits a recipe: it adds "always the newest" rows to the version list.
    fn choice_data(
        &self,
        p: &Page,
        installed: Option<&str>,
        writes: Option<String>,
        recipe: Option<Option<&str>>,
    ) -> ChoiceData {
        let channel_spec = recipe.map(|v| match v {
            None | Some("" | "auto" | "stable") => Some(0),
            Some("beta") => Some(1),
            Some("nightly") => Some(2),
            Some(_) => None,
        });
        let picked = match recipe {
            Some(_) => p.picked.clone().or_else(|| self.target.clone()),
            None => writes.or_else(|| self.target.clone()),
        }
        .unwrap_or_else(|| "latest stable".into());
        let entry = self
            .versions
            .iter()
            .find(|v| v.version.eq_ignore_ascii_case(&picked));
        let (mut ver_chan, mut ver_kind) = entry.map_or(("Stable".to_string(), 1), |e| {
            (
                channel_label(e.channel).to_string(),
                channel_kind(e.channel),
            )
        });
        let newest = [
            self.target.as_deref(),
            self.latest_beta.as_deref(),
            self.latest_nightly.as_deref(),
        ];
        let mut ver_name = picked.clone();
        if let Some(Some(k)) = channel_spec {
            ver_chan = ["Stable", "Beta", "Nightly"][k].into();
            ver_kind = [1, 2, 3][k];
            ver_name = match newest[k] {
                Some(v) => format!("Always the newest, now {v}"),
                None => "Always the newest".into(),
            };
        }
        let chips: Vec<ChipItem> = ["All", "Stable", "Beta", "Nightly"]
            .iter()
            .enumerate()
            .map(|(i, l)| ChipItem {
                id: ids::CHIP + i as Id,
                label: (*l).into(),
                on: CHANNELS[i] == p.chan,
            })
            .collect();
        let mut versions: Vec<VersionItem> = Vec::new();
        if let Some(spec) = channel_spec {
            for (k, chan) in ["Stable", "Beta", "Nightly"].iter().enumerate() {
                versions.push(VersionItem {
                    id: ids::VERSION + k as Id,
                    chan: (*chan).into(),
                    kind: [1, 2, 3][k],
                    name: "Always the newest".into(),
                    note: newest[k]
                        .map(|v| format!("now {v}"))
                        .unwrap_or_else(|| "none listed yet".into())
                        .into(),
                    date: "".into(),
                    picked: spec == Some(k),
                });
            }
        }
        let offset = versions.len();
        versions.extend(
            p.shown_versions(&self.versions)
                .iter()
                .enumerate()
                .map(|(i, &vi)| {
                    let v = &self.versions[vi];
                    let mut note = Vec::new();
                    if v.latest {
                        note.push(format!(
                            "latest {}",
                            channel_label(v.channel).to_lowercase()
                        ));
                    }
                    if v.label != v.version {
                        note.push(v.label.clone());
                    }
                    if installed.is_some_and(|x| x.eq_ignore_ascii_case(&v.version)) {
                        note.push("installed".into());
                    }
                    VersionItem {
                        id: ids::VERSION + (offset + i) as Id,
                        chan: channel_label(v.channel).into(),
                        kind: channel_kind(v.channel),
                        name: v.version.as_str().into(),
                        note: note.join(" \u{B7} ").into(),
                        date: if v.downloaded {
                            "on this computer".into()
                        } else {
                            "".into()
                        },
                        picked: channel_spec.is_none_or(|c| c.is_none())
                            && v.version.eq_ignore_ascii_case(&picked),
                    }
                }),
        );
        let mut sources: Vec<SourceItem> = Vec::new();
        let mut group = "";
        for (i, s) in p.shown_sources(&self.opts).iter().enumerate() {
            if s.group != group {
                group = &s.group;
                sources.push(SourceItem {
                    id: -1,
                    label: s.group.as_str().into(),
                    sub: "".into(),
                    picked: false,
                });
            }
            sources.push(SourceItem {
                id: ids::SOURCE + i as Id,
                label: s.label.as_str().into(),
                sub: s.sub.as_str().into(),
                picked: if p.omni {
                    p.picks.contains(&i)
                } else {
                    i == p.src
                },
            });
        }
        let adv: Vec<AdvItem> = p
            .shown_adv(&self.opts)
            .iter()
            .enumerate()
            .map(|(n, &i)| {
                let a = &self.opts.adv[i];
                let value = a.options.get(p.adv[i]).cloned().unwrap_or_default();
                AdvItem {
                    id: ids::ADV + n as Id,
                    group: a.group.into(),
                    label: a.label.as_str().into(),
                    value: value.into(),
                }
            })
            .collect();
        let choice = p.choice(&self.opts);
        let mut upscaler_note = choice.note.to_string();
        if !p.show_fsr(&self.opts) {
            upscaler_note.push_str(" FSR 4 settings are hidden: they only matter when FSR runs.");
        }
        ChoiceData {
            ver_chan: ver_chan.into(),
            ver_kind,
            ver_name: ver_name.into(),
            ver_open: p.ver_open,
            chips: ModelRc::new(VecModel::from(chips)),
            versions: ModelRc::new(VecModel::from(versions)),
            upscaler: choice.label.into(),
            show_fsr: p.show_fsr(&self.opts),
            src_name: p.source_name(&self.opts).into(),
            src_open: p.src_open,
            omni_available: self.opts.omni_available,
            omni_on: p.omni,
            sources: ModelRc::new(VecModel::from(sources)),
            adv_open: p.adv_open,
            adv_summary: self.adv_summary(p).into(),
            adv: ModelRc::new(VecModel::from(adv)),
            upscaler_note: upscaler_note.into(),
        }
    }

    fn recipes_data(&self) -> RecipesData {
        let list = self.recipes();
        let d = self.default_recipe();
        let sel = self.recipe_sel.min(list.len() - 1);
        let cards: Vec<RecipeCard> = list
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let o = self.resolve(r, self.opts.clone());
                let mut line = recipe_line(&o, self.target.as_deref());
                let extra = r.advanced.len();
                if extra > 0 {
                    line.push_str(&format!(
                        " \u{B7} {extra} advanced change{}",
                        if extra == 1 { "" } else { "s" }
                    ));
                }
                RecipeCard {
                    id: ids::RCP + i as Id,
                    name: r.name.as_str().into(),
                    line: line.into(),
                    is_default: i == d,
                    on: i == sel,
                }
            })
            .collect();
        let spec = list[sel].opti_scaler_version.as_deref();
        RecipesData {
            cards: ModelRc::new(VecModel::from(cards)),
            is_default: sel == d,
            can_add: list.len() < MAX_RECIPES,
            can_delete: list.len() > 1,
            delete_armed: self.armed == Some(usize::MAX - 1),
            choices: self.choice_data(&self.rpage, None, None, Some(spec)),
        }
    }

    /// Where the open page's choices come from, in one line.
    fn page_origin(&self) -> String {
        let gi = self.page.game;
        let list = self.recipes();
        let name = list
            .get(self.game_recipe(gi))
            .map_or("Standard", |r| r.name.as_str());
        let remembered = !self.page.dirty
            && self
                .games
                .get(gi)
                .is_some_and(|g| self.cfg.last_installs.contains_key(&g.id));
        if !self.page.dirty {
            let gone = self.missing(&self.effective(gi));
            if !gone.is_empty() {
                let what = gone.join(", ");
                let who = if remembered {
                    "What was last installed here".to_string()
                } else {
                    format!("The recipe {name}")
                };
                return format!(
                    "{who} names {what}, not on this computer. The choices below are what would be installed instead."
                );
            }
        }
        match (self.page_custom(), remembered) {
            (true, true) => format!(
                "Filled in with what was last installed here, which differs from the recipe {name}."
            ),
            (true, false) => format!("Changed for this game, starting from the recipe {name}."),
            (false, _) => {
                format!("Filled in from the recipe {name}. Change anything before you install.")
            }
        }
    }

    fn page_data(&self) -> PageData {
        let p = &self.page;
        let g = &self.games[p.game];
        let label = self.page_primary();
        // A game with anti-cheat: the warning is shown and the button is a secondary one.
        let warn = g.anti_cheat && !matches!(label.as_str(), "Play" | "Working...");
        let shown_primary = match anyway_label(&label) {
            Some(l) if warn => l.to_string(),
            _ => label,
        };
        let anti_name = if warn {
            g.anti_cheat_name.clone()
        } else {
            String::new()
        };
        let mut checks: Vec<CheckItem> = match &p.doctor {
            Some(d) => {
                use upscaler_core::session::CheckState;
                // What needs a look first; the checks that passed fold into one line.
                let mut v: Vec<CheckItem> = d
                    .checks
                    .iter()
                    .filter(|c| matches!(c.state, CheckState::Warn | CheckState::Fail))
                    .map(|c| CheckItem {
                        ok: false,
                        note: false,
                        text: format!("{}: {}", c.label, c.detail).into(),
                    })
                    .collect();
                let problems = v.len();
                // Notes are nothing to fix: shown after the problems, with a tick.
                v.extend(
                    d.checks
                        .iter()
                        .filter(|c| c.state == CheckState::Note)
                        .map(|c| CheckItem {
                            ok: true,
                            note: true,
                            text: format!("{}: {}", c.label, c.detail).into(),
                        }),
                );
                let passed = d
                    .checks
                    .iter()
                    .filter(|c| c.state == CheckState::Ok)
                    .count();
                v.push(CheckItem {
                    ok: true,
                    note: false,
                    text: match (problems == 0, passed) {
                        (true, _) => format!("No problems found ({passed} checks)."),
                        (false, 1) => "1 other check passed.".to_string(),
                        (false, n) => format!("{n} other checks passed."),
                    }
                    .into(),
                });
                v
            }
            None => vec![CheckItem {
                ok: true,
                note: false,
                text: "Checking this game...".into(),
            }],
        };
        checks.truncate(10);
        let (files, files_note) = self.files_card();
        // The same rows keep the same controls: a rebuilt button is never told it has the
        // focus, so the area would not scroll to it.
        let new = self.swap_items();
        let shown = self.ui.upgrade().map(|ui| ui.get_page().swaps);
        let swaps = match shown {
            Some(old) if old.iter().eq(new.iter().cloned()) => old,
            _ => ModelRc::new(VecModel::from(new)),
        };
        let (progress, progress_text) = self.op_state(&g.id);
        PageData {
            game: self.game_item(p.game, self.pos_of(p.game)),
            tags: ModelRc::new(VecModel::from(
                g.has
                    .iter()
                    .map(|(k, s)| TagItem {
                        text: s.as_str().into(),
                        kind: *k,
                    })
                    .collect::<Vec<_>>(),
            )),
            subtitle: g.runtime.as_str().into(),
            installed_label: match &g.installed {
                Some(v) => format!(
                    "{} \u{B7} OptiScaler {v}",
                    self.status_of(p.game).shown(self.broken(p.game)).0
                )
                .into(),
                None => "Not installed".into(),
            },
            origin: self.page_origin().into(),
            can_reset: self.page_custom(),
            choices: self.choice_data(p, g.installed.as_deref(), self.page_version(), None),
            primary: shown_primary.into(),
            anti_name: anti_name.into(),
            checks: ModelRc::new(VecModel::from(checks)),
            files: files.into(),
            files_note: files_note.into(),
            result: self.result_data(&g.id),
            busy: self.busy.contains_key(&g.id),
            progress,
            progress_text: progress_text.into(),
            can_cancel: self.ops.get(&g.id).is_some_and(|o| o.cancellable),
            done_seq: self.done_seq_for(&g.id),
            swaps,
            swaps_note: if self.cfg.swap_repository_downloads {
                "Swap a game's own DLL for a newer build. The game's file is backed up first and Undo puts it back.".into()
            } else {
                "Swap a game's own DLL for a newer build you already have. Downloads from the DLSS Swapper archive are off in Settings, Network. Undo puts the game's file back.".into()
            },
        }
    }

    /// How far the running change to a game is (0 to 1, or -1 when its length is unknown),
    /// and the words for it.
    fn shown_op_cancellable(&self) -> bool {
        self.banner_game().is_some_and(|g| {
            self.ops
                .get(&self.games[g].id)
                .is_some_and(|o| o.cancellable)
        })
    }

    fn op_state(&self, id: &str) -> (f32, String) {
        match self.ops.get(id) {
            Some(op) => (
                op.pct.map_or(-1.0, |p| (p / 100.0).clamp(0.0, 1.0) as f32),
                op.text.clone(),
            ),
            None => (-1.0, String::new()),
        }
    }

    /// The counter that makes a game's main button show a check mark: it is the current one
    /// only for the game that just finished well, for a second, so a page opened later does
    /// not flash.
    fn done_seq_for(&self, id: &str) -> i32 {
        match self.done_at {
            Some(t) if self.done_game == id && t.elapsed() < std::time::Duration::from_secs(1) => {
                self.done_seq
            }
            _ => 0,
        }
    }

    /// What the last change to a game said, for its banner.
    fn result_data(&self, id: &str) -> ResultData {
        match self.results.get(id) {
            Some(r) => ResultData {
                kind: r.kind,
                text: r.text.as_str().into(),
                details: r.details.as_str().into(),
                details_open: r.open && !r.details.is_empty(),
                action: r.action().unwrap_or("").into(),
                choose: if r.choose { "Choose version" } else { "" }.into(),
                seq: r.seq,
            },
            None => ResultData::default(),
        }
    }

    fn adv_summary(&self, p: &Page) -> String {
        use crate::page::AdvKind;
        let value = |k: AdvKind| {
            self.opts
                .adv
                .iter()
                .position(|a| a.kind == k)
                .map(|i| (i, p.adv.get(i).copied().unwrap_or(0)))
        };
        let fake = value(AdvKind::Fakenvapi).is_some_and(|(_, v)| v == 1);
        let profile = value(AdvKind::Profile)
            .and_then(|(i, v)| self.opts.adv[i].options.get(v).cloned())
            .unwrap_or_else(|| "Default".into());
        let others = self
            .opts
            .adv
            .iter()
            .enumerate()
            .filter(|(i, a)| {
                !matches!(a.kind, AdvKind::Fakenvapi | AdvKind::Profile)
                    && (p.show_fsr(&self.opts) || !a.fsr_only)
                    && p.adv.get(*i).copied().unwrap_or(0) != 0
            })
            .count();
        format!(
            "fakenvapi {} \u{B7} {profile} profile \u{B7} {}",
            if fake { "on" } else { "off" },
            if others == 0 {
                "the rest at their defaults".to_string()
            } else {
                format!("{others} more changed")
            }
        )
    }

    /// The "Files written" card: what the session says an install would write.
    fn files_card(&self) -> (String, String) {
        let Some(pv) = &self.page.preview else {
            return ("Working out what would be written...".into(), String::new());
        };
        let mut lines: Vec<String> = pv.files.iter().take(10).cloned().collect();
        if pv.files.len() > 10 {
            lines.push(format!("...and {} more", pv.files.len() - 10));
        }
        let mut note = Vec::new();
        if !pv.problems.is_empty() {
            note.push(format!("Cannot install yet: {}", pv.problems.join(" ")));
        } else {
            note.push(
                "Install backs up the files it replaces, so Remove can put them back.".to_string(),
            );
        }
        note.extend(pv.conflicts.iter().cloned());
        // The anti-cheat warning has its own band above the button.
        note.extend(
            pv.notes
                .iter()
                .filter(|n| !n.contains("can get you banned in online play"))
                .cloned(),
        );
        (lines.join("\n"), note.join(" "))
    }

    /// Push everything to the window. Called after every change; it does nothing in between,
    /// so an idle app does no work.
    pub fn sync(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        ui.global::<Nav>().set_focus_id(self.focus);
        ui.global::<Nav>().set_editing(self.editing);
        ui.global::<Nav>().set_pad(self.cfg.gamepad_navigation);
        ui.global::<Nav>().set_ring(self.ring);
        // After the models above are rebuilt, so the new controls exist.
        let weak = self.ui.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                let nav = ui.global::<Nav>();
                if !nav.get_editing() {
                    nav.set_refocus(nav.get_refocus().wrapping_add(1));
                }
            }
        });
        ui.set_screen(match self.screen {
            Screen::Home => 0,
            Screen::Game => 1,
            Screen::Settings => 2,
        });
        ui.set_view(match self.view {
            View::Gallery => 0,
            View::Grid => 1,
            View::List => 2,
        });
        ui.set_section(self.section as i32);
        ui.set_updates_label(self.updates_label().into());
        ui.set_updates_only(self.updates_only);
        ui.set_footer_note(self.footer_note.as_str().into());
        let shown = self.banner_game().map(|g| self.games[g].id.clone());
        ui.set_hero_result(
            shown
                .as_deref()
                .map_or_else(ResultData::default, |id| self.result_data(id)),
        );
        let (progress, progress_text) = shown
            .as_deref()
            .map_or((-1.0, String::new()), |id| self.op_state(id));
        ui.set_hero_busy(
            shown
                .as_deref()
                .is_some_and(|id| self.busy.contains_key(id)),
        );
        ui.set_hero_progress(progress);
        ui.set_hero_progress_text(progress_text.into());
        ui.set_hero_can_cancel(self.shown_op_cancellable());
        ui.set_hero_done(shown.as_deref().map_or(0, |id| self.done_seq_for(id)));
        match &self.bulk_run {
            Some(b) => {
                let line = if b.ctl.stopped() {
                    if b.downloading {
                        "Stopping...".to_string()
                    } else {
                        format!("Finishing {}, then stopping", b.name)
                    }
                } else {
                    let games = if b.total == 1 { "game" } else { "games" };
                    format!("{} {} of {} {games}: {}", b.verb, b.n, b.total, b.name)
                };
                // The bar is the finished games plus how far this one is.
                let done = (b.n - 1) as f64 + b.pct.map_or(0.0, |p| p / 100.0);
                ui.set_bulk_text(line.into());
                ui.set_bulk_value((done / b.total.max(1) as f64) as f32);
                ui.set_bulk_can_stop(!b.ctl.stopped());
            }
            None => {
                ui.set_bulk_text(SharedString::new());
                ui.set_bulk_value(-1.0);
                ui.set_bulk_can_stop(false);
            }
        }
        ui.set_toast(match &self.toast {
            Some(t) => ToastData {
                kind: t.kind,
                text: t.text.as_str().into(),
                view: if t.view { "View" } else { "" }.into(),
                seq: t.seq,
            },
            None => ToastData::default(),
        });
        ui.set_results_open(self.results_open);
        if let (true, Some(sum)) = (self.results_open, &self.summary) {
            let ok = sum.rows.iter().filter(|r| r.1).count();
            let failed = sum.rows.len() - ok;
            let left = sum.total.saturating_sub(sum.rows.len());
            ui.set_results(ResultsData {
                title: match (ok, failed) {
                    _ if left > 0 => format!("Stopped after {} of {} games", sum.rows.len(), sum.total),
                    (_, 0) => format!("All {ok} games went through"),
                    (0, _) => format!("None of the {failed} games went through"),
                    _ => format!("{ok} done, {failed} failed"),
                }
                .into(),
                summary: if left > 0 {
                    format!(
                        "{left} {} not touched and stay ticked, ready for another go.",
                        if left == 1 { "was" } else { "were" }
                    )
                } else if failed > 0 {
                    "Games that failed are still ticked. Open one to see what happened and try again.".to_string()
                } else {
                    "Each game is done one after another. Files OptiScaler replaces are backed up first.".to_string()
                }
                .into(),
                rows: ModelRc::new(VecModel::from(
                    sum.rows
                        .iter()
                        .map(|(name, ok, why)| ResultRow {
                            name: name.as_str().into(),
                            ok: *ok,
                            reason: why.as_str().into(),
                        })
                        .collect::<Vec<_>>(),
                )),
            });
        }
        ui.set_x_label(self.x_label().into());
        ui.set_device(DeviceInfo {
            found: self.device_known && self.device.gpu_full != "No GPU found",
            name: self.device.name.as_str().into(),
            gpu: self.device.gpu.as_str().into(),
            battery: SharedString::new(),
        });

        let items: Vec<GameItem> = self
            .visible
            .iter()
            .enumerate()
            .map(|(pos, &g)| self.game_item(g, pos))
            .collect();
        if let Some(m) = fill_model(&ui.get_games(), items) {
            ui.set_games(m);
        }
        let sel_ok = !self.visible.is_empty() && self.selected < self.games.len();
        if sel_ok {
            let sel = self.selected;
            ui.set_hero(self.game_item(sel, self.pos_of(sel)));
            let arrow = self.view == View::Gallery;
            let mut tags = self.tags(sel, arrow, true);
            if self.view == View::Grid && tags.len() > 2 {
                // The side panel is narrow: first upscaler found and the OptiScaler version.
                let last = tags.pop();
                tags.truncate(1);
                tags.extend(last);
            }
            if let Some(m) = fill_model(&ui.get_hero_tags(), tags) {
                ui.set_hero_tags(m);
            }
        }
        let total = self.games.len();
        let stores = {
            let mut s = self.stores();
            s.remove(0);
            s.join(", ")
        };
        ui.set_found(
            if self.scanning && total == 0 {
                "Scanning...".to_string()
            } else if total == 0 {
                String::new()
            } else if self.visible.len() == total {
                format!("{total} found \u{B7} {stores}")
            } else {
                format!("{} of {total} shown", self.visible.len())
            }
            .into(),
        );
        ui.set_empty_text(
            if self.scanning && total == 0 {
                "Scanning your libraries..."
            } else if total == 0 {
                "No games found. The app looks in your Steam, Epic, GOG and other launcher libraries. After you install a game, press Scan again. For games from anywhere else, add their folder in Settings, General."
            } else {
                "No games match. Clear the search or a filter."
            }
            .into(),
        );
        ui.set_can_scan(self.no_games());
        ui.set_scanning(self.scanning);
        self.sync_pop(&ui);
        ui.set_update_ready(
            sel_ok
                && self.status_of(self.selected) == Status::Update
                && !self.broken(self.selected),
        );
        ui.set_primary(if sel_ok {
            self.home_primary(self.selected).into()
        } else {
            SharedString::new()
        });
        ui.set_search_placeholder(format!("Search {total} games").into());
        if ui.get_search().as_str() != self.search {
            ui.set_search(self.search.as_str().into());
        }
        if ui.get_import_path().as_str() != self.import_path {
            ui.set_import_path(self.import_path.as_str().into());
        }

        // Pop-up menu
        let on_page = self.screen == Screen::Game;
        let game_menu = self
            .menu
            .as_ref()
            .filter(|m| m.kind == MenuKind::Actions && !m.app);
        match game_menu {
            Some(m) => {
                ui.set_menu(ModelRc::new(VecModel::from(
                    self.build_menu(m.game, on_page),
                )));
                ui.set_menu_row(m.row as i32);
            }
            None => ui.set_menu(ModelRc::new(VecModel::from(Vec::<MenuItem>::new()))),
        }
        ui.set_menu_open(game_menu.is_some());
        let app_menu = self.menu.as_ref().is_some_and(|m| m.app);
        ui.set_app_menu_open(app_menu);
        if app_menu {
            ui.set_app_menu(ModelRc::new(VecModel::from(self.build_app_menu())));
        }
        ui.set_app_update_dot(
            update_to_show(
                self.app_update.as_ref(),
                self.cfg.dismissed_app_update.as_deref(),
                self.updating,
            )
            .is_some(),
        );

        // Grid
        let sel_game = self.games.get(self.selected);
        ui.set_side_rows(ModelRc::new(VecModel::from(
            self.side_rows()
                .into_iter()
                .map(|(l, v)| LabelValue {
                    label: l.into(),
                    value: v.into(),
                })
                .collect::<Vec<_>>(),
        )));
        ui.set_doctor_line(
            match sel_game.map(|_| self.status_of(self.selected)) {
                Some(_) if self.broken(self.selected) => "Needs attention",
                Some(Status::Ready) => "Not installed",
                Some(Status::Update) => "Update available",
                Some(Status::Installed) => "Installed",
                Some(Status::AntiCheat) => "Anti-cheat found, installing is not advised",
                Some(Status::NoUpscaler) => "No upscaler in this game",
                None => "",
            }
            .into(),
        );
        ui.set_driver_line(
            match self.opts.drivers.first() {
                Some(d) => format!("Driver files imported \u{B7} {}", d.label),
                None => "No AMD driver files imported".to_string(),
            }
            .into(),
        );
        let stores = self.stores();
        ui.set_store_label(stores[self.store.min(stores.len() - 1)].as_str().into());
        ui.set_hide_anticheat(self.hide_anticheat);
        ui.set_hide_noup(self.hide_noup);
        ui.set_installed_only(self.installed_only);

        // List
        ui.set_sort_label(
            if self.sort_by_name {
                "Sort: name"
            } else {
                "Sort: needs attention first"
            }
            .into(),
        );
        let picked = self.picked_games();
        ui.set_selected_label(if picked.is_empty() {
            "None selected".into()
        } else {
            format!("Clear selection ({})", picked.len()).into()
        });
        ui.set_update_label(self.bulk_label(&picked).into());
        ui.set_update_enabled(!picked.is_empty() && self.bulk_run.is_none());
        ui.set_bulk_open(self.bulk.is_some());
        ui.set_confirm_open(self.confirm.is_some());
        if self.confirm.is_some() {
            ui.set_confirm(self.confirm_data());
        }
        if self.bulk.is_some() {
            ui.set_bulk(self.bulk_data());
        }

        if self.screen == Screen::Game && self.page.game < self.games.len() {
            ui.set_page(self.page_data());
        }

        // Settings. Rows are updated where they are: a row made anew already holds the focus,
        // so the list would not scroll to it.
        macro_rules! rows {
            ($get:ident, $set:ident, $new:expr) => {
                if let Some(m) = fill_model(&ui.$get(), $new) {
                    ui.$set(m);
                }
            };
        }
        ui.set_settings_tab(self.tab as i32);
        rows!(get_settings_tabs, set_settings_tabs, self.settings_tabs());
        ui.set_settings_in_list(self.on_tab_list());
        rows!(
            get_themes,
            set_themes,
            choices(ids::SET_THEME, &THEMES.map(|t| t.0), self.theme_index(),)
        );
        rows!(
            get_text_sizes,
            set_text_sizes,
            choices(
                ids::SET_SIZE,
                &TEXT_SIZES.map(|t| t.0),
                self.text_size_index(),
            )
        );
        rows!(
            get_update_channels,
            set_update_channels,
            choices(
                ids::SET_CHANNEL,
                &UPDATE_CHANNELS.map(|t| t.0),
                UPDATE_CHANNELS
                    .iter()
                    .position(|t| t.1 == self.cfg.update_channel)
                    .unwrap_or(0),
            )
        );
        ui.set_update_channel_note(
            if self.cfg.update_channel == UpdateChannel::Testing {
                "Testing builds are for trying changes early. They are not recommended and may break."
            } else {
                ""
            }
            .into(),
        );
        ui.set_update_testing(
            self.app_update
                .as_ref()
                .is_some_and(|u| u.latest_is_testing),
        );
        rows!(get_net, set_net, self.net_rows());
        let version = app_version();
        let channel = match self.cfg.update_channel {
            UpdateChannel::Testing => "Testing",
            _ => "Stable",
        };
        let checked = match self.last_check {
            Some((at, true)) => format!("Last checked {}. ", ago_words(at.elapsed().as_secs())),
            Some((at, false)) => format!("Last tried {}. ", ago_words(at.elapsed().as_secs())),
            None if self.cfg.check_app_updates && self.update_line.is_empty() => {
                "Not checked yet. ".to_string()
            }
            None => String::new(),
        };
        ui.set_update_text(
            format!(
                "You are on version {version}, {channel} updates.\n{checked}{}\nNew versions are offered here and never installed without you.",
                self.update_line
            )
            .into(),
        );
        ui.set_update_available(self.update_available() && !self.updating);
        ui.set_update_apply_label(
            match self
                .app_update
                .as_ref()
                .and_then(|u| u.latest_version.as_deref())
            {
                Some(v) if cfg!(unix) => format!("Update to {v}"),
                Some(v) => format!("Update to {v} (reopens)"),
                None => "Update now".to_string(),
            }
            .into(),
        );
        ui.set_pad_on(self.cfg.gamepad_navigation);
        ui.set_animations_on(self.cfg.animations_enabled);
        ui.set_welcome(self.welcome);
        // Left as it was while the dialog fades out.
        if self.welcome {
            self.sync_welcome(&ui);
        }
        let (keys, key_on) = self.menu_keys();
        let key_labels: Vec<&str> = keys.iter().map(String::as_str).collect();
        rows!(
            get_overlay_keys,
            set_overlay_keys,
            choices(ids::SET_KEY, &key_labels, key_on)
        );
        let unused = self.unused_storage();
        let bytes: u64 = unused.iter().map(|e| e.bytes).sum();
        ui.set_unused_label(
            if unused.is_empty() {
                "Nothing unused".to_string()
            } else if self.armed == Some(usize::MAX) {
                format!("Press again to remove {} item(s)", unused.len())
            } else {
                format!(
                    "Remove unused ({})",
                    upscaler_core::storage::format_size(bytes)
                )
            }
            .into(),
        );
        ui.set_unused_enabled(!unused.is_empty());
        ui.set_unused_armed(self.armed == Some(usize::MAX));
        ui.set_controllers(self.controllers_text().into());
        ui.set_version(version.into());
        rows!(get_storage, set_storage, self.storage_items());
        ui.set_storage_note(
            if self.storage.len() > STORAGE_ROWS {
                format!(
                    "What the app keeps on disk. Showing {STORAGE_ROWS} of {}.",
                    self.storage.len()
                )
            } else if self.storage.is_empty() {
                "What the app keeps on disk. Nothing yet.".into()
            } else {
                "What the app keeps on disk. Backups a game still relies on cannot be removed here."
                    .into()
            }
            .into(),
        );
        ui.set_import_note(IMPORT_NOTE.into());
        if ui.get_folder_path().as_str() != self.folder_path {
            ui.set_folder_path(self.folder_path.as_str().into());
        }
        let folders: Vec<FolderItem> = self
            .cfg
            .scan_sources
            .custom_folders
            .iter()
            .take(FOLDER_ROWS)
            .enumerate()
            .map(|(i, f)| FolderItem {
                id: ids::SET_FOLDER + i as Id,
                path: f.as_str().into(),
            })
            .collect();
        // In place: a rebuilt button is never told it has the focus, so it would not be
        // scrolled to.
        if let Some(model) = fill_model(&ui.get_game_folders(), folders) {
            ui.set_game_folders(model);
        }
        ui.set_import_result(self.import_result.as_str().into());
        ui.set_can_browse(self.can_browse);
        if self.screen == Screen::Home && self.section == 4 {
            ui.set_recipes(self.recipes_data());
            if !(self.editing && self.focus == ids::RCP_NAME) {
                let list = self.recipes();
                let name = &list[self.recipe_sel.min(list.len() - 1)].name;
                if ui.get_recipe_name().as_str() != name {
                    ui.set_recipe_name(name.as_str().into());
                }
            }
        }
        if self.screen == Screen::Settings {
            rows!(
                get_device_checks,
                set_device_checks,
                self.doctor_device_rows()
            );
        }
    }

    /// The menu key buttons' words and which of them is chosen.
    fn menu_keys(&self) -> (Vec<String>, usize) {
        let key_now = self.cfg.menu_shortcut_key.as_deref();
        let key_on = OVERLAY_KEYS.iter().position(|k| match (k.1, key_now) {
            (None, None) => true,
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => false,
        });
        let other = match (self.key_capture, key_on, key_now) {
            (true, _, _) => "Press a key...".to_string(),
            (false, None, Some(k)) => format!("Other: {}", vk_name(k)),
            _ => "Other key...".to_string(),
        };
        let mut labels: Vec<String> = OVERLAY_KEYS.iter().map(|k| k.0.to_string()).collect();
        labels.push(other);
        (labels, key_on.unwrap_or(OTHER_KEY))
    }

    fn storage_items(&self) -> Vec<StorageItem> {
        self.storage
            .iter()
            .take(STORAGE_ROWS)
            .enumerate()
            .map(|(i, e)| StorageItem {
                id: ids::STORAGE + i as Id,
                label: format!("{} \u{B7} {}", e.group, e.label).into(),
                size: e.size.as_str().into(),
                note: e.note.clone().unwrap_or_default().into(),
                can_delete: e.can_delete,
                armed: self.armed == Some(i),
            })
            .collect()
    }

    /// The network list, straight from the core's list of every connection the app can
    /// make. A switch is shown for each one that has a setting.
    fn net_rows(&self) -> Vec<NetItem> {
        let mut switch = 0;
        connections()
            .iter()
            .map(|c| {
                let id = match c.setting {
                    Some(_) => {
                        let id = ids::SET_NET + switch as Id;
                        switch += 1;
                        id
                    }
                    None => -1,
                };
                NetItem {
                    id,
                    host: c.hosts.join(" \u{B7} ").into(),
                    purpose: c.purpose.into(),
                    when: c.when.into(),
                    automatic: c.setting.is_some(),
                    on: c.setting.is_some_and(|s| net_value(&self.cfg, s)),
                }
            })
            .collect()
    }

    fn controllers_text(&self) -> String {
        match &self.source {
            Some(s) => {
                let d = s.connected_devices();
                if !d.is_empty() {
                    format!(
                        "Connected: {}. D-pad or left stick moves, A selects, B goes back.",
                        d.join(", ")
                    )
                } else if s.permission_denied() {
                    "A controller was found but the app is not allowed to read it. Check the permissions of /dev/input.".into()
                } else {
                    "No controller found. Keyboard and mouse work everywhere.".into()
                }
            }
            None => "No controller found. Keyboard and mouse work everywhere.".into(),
        }
    }

    // ----- screenshot helpers (used by the hidden --screenshots mode) ------------------

    #[cfg(feature = "screenshots")]
    pub fn debug_show(&mut self, view: View, section: usize) {
        self.screen = Screen::Home;
        self.menu = None;
        self.view = view;
        self.section = section;
        self.rebuild_visible();
        self.focus = self.layout().first();
        self.note_focus();
        self.sync();
    }

    #[cfg(feature = "screenshots")]
    pub fn debug_theme(&mut self, mode: i32) {
        self.cfg.theme = THEMES[mode.clamp(0, 2) as usize].1.to_string();
        self.apply_look();
        self.sync();
    }

    #[cfg(feature = "screenshots")]
    pub fn debug_select(&mut self, name: &str) {
        if let Some(g) = self.games.iter().position(|g| g.name == name) {
            self.selected = g;
            if self.screen == Screen::Home {
                self.focus = match self.view {
                    View::List => self.row_id(self.pos_of(g), 1),
                    _ => self.tile_id(self.pos_of(g)),
                };
            }
            self.sync();
        }
    }

    #[cfg(feature = "screenshots")]
    pub fn debug_open_game(&mut self, name: &str) {
        if let Some(g) = self.games.iter().position(|g| g.name == name) {
            self.open_game(g);
        }
    }

    #[cfg(feature = "screenshots")]
    pub fn debug_focus(&mut self, id: Id) {
        self.set_focus(id);
    }

    /// True while the scan, the release check and the page loads are still running.
    #[cfg(feature = "screenshots")]
    pub fn debug_ready(&self) -> bool {
        !self.scanning
            && !self.games.is_empty()
            && self.target.is_some()
            && self.device_known
            && self.releases_known
    }
}

/// A game's Doctor report in one line: its worst state and what to say about it.
fn health_line(r: &DoctorReport) -> (u8, String) {
    use upscaler_core::session::CheckState;
    let worst = r
        .checks
        .iter()
        .find(|c| c.state == CheckState::Fail)
        .or_else(|| r.checks.iter().find(|c| c.state == CheckState::Warn));
    match worst {
        None => (DR_OK, "Looks fine".to_string()),
        Some(c) => (
            if c.state == CheckState::Fail {
                DR_FAIL
            } else {
                DR_WARN
            },
            format!("{}: {}", c.label, c.detail),
        ),
    }
}

/// Brings the rows of `current` to `new` without replacing the model: only rows whose data
/// changed are set, and rows are pushed or removed at the end when the length differs. Slint
/// then updates just those rows, so a focus change does not rebuild every row. Returns a
/// fresh model only when `current` is not a `VecModel` (the first call), for the caller to set.
fn fill_model<T: Clone + PartialEq + 'static>(
    current: &ModelRc<T>,
    new: Vec<T>,
) -> Option<ModelRc<T>> {
    match current.as_any().downcast_ref::<VecModel<T>>() {
        Some(vm) => {
            diff_rows(vm, new);
            None
        }
        None => Some(ModelRc::new(VecModel::from(new))),
    }
}

/// The in-place part of `fill_model`.
fn diff_rows<T: Clone + PartialEq + 'static>(vm: &VecModel<T>, new: Vec<T>) {
    let have = vm.row_count();
    let keep = have.min(new.len());
    let mut new = new.into_iter();
    for (i, row) in new.by_ref().take(keep).enumerate() {
        if vm.row_data(i).as_ref() != Some(&row) {
            vm.set_row_data(i, row);
        }
    }
    for _ in keep..have {
        vm.remove(vm.row_count() - 1);
    }
    for row in new {
        vm.push(row);
    }
}

fn rgb(c: u32) -> Color {
    Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// What a quick install takes FSR 4 from, named as the source names it.
fn source_label(o: &Options) -> String {
    match &o.default_omni {
        Some(picks) => o.picks_summary(picks),
        None => o
            .sources
            .get(o.default_source)
            .map(|s| s.full())
            .unwrap_or_default(),
    }
}

/// The name of ini profile `i` as `Options::default_profile` counts them.
fn profile_label(o: &Options, i: usize) -> String {
    match i.checked_sub(1).and_then(|n| o.profiles.get(n)) {
        Some(p) => format!("{p} profile"),
        None => "Default profile".into(),
    }
}

/// One line saying what a recipe writes.
/// How many of the games use each recipe, in the order the recipes first appear.
fn recipe_groups(recipes: impl Iterator<Item = usize>) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for r in recipes {
        match out.iter_mut().find(|(i, _)| *i == r) {
            Some((_, n)) => *n += 1,
            None => out.push((r, 1)),
        }
    }
    out
}

fn recipe_line(o: &Options, newest_stable: Option<&str>) -> String {
    let version = match (o.default_version.as_deref(), newest_stable) {
        (Some(v), _) | (None, Some(v)) => format!("OptiScaler {v}"),
        (None, None) => "The newest OptiScaler".to_string(),
    };
    let mut parts = vec![version];
    if o.default_upscaler != 0
        && let Some(c) = o.upscalers.get(o.default_upscaler)
    {
        parts.push(c.label.to_string());
    }
    let source = source_label(o);
    parts.push(if source.starts_with("FSR 4") {
        source
    } else {
        format!("FSR 4 from {source}")
    });
    parts.push(profile_label(o, o.default_profile));
    parts.join(" \u{B7} ")
}

fn choices(base: Id, labels: &[&str], on: usize) -> Vec<ChoiceItem> {
    labels
        .iter()
        .enumerate()
        .map(|(i, l)| ChoiceItem {
            id: base + i as Id,
            label: (*l).into(),
            on: i == on,
        })
        .collect()
}

/// The words for what a bulk install will do, from the kinds of game ticked.
fn verbs_for(install: bool, update: bool, reinstall: bool) -> String {
    match (install, update, reinstall) {
        (false, false, false) => "",
        (true, false, false) => "Install",
        (false, true, false) => "Update",
        (false, false, true) => "Reinstall",
        (true, true, false) => "Install or update",
        (false, true, true) => "Update or reinstall",
        // An update is an install that replaces older files, so one pair of words does.
        _ => "Install or reinstall",
    }
    .into()
}

/// The list button's text for `n` ticked games: the first verb and the count ("Install 3",
/// "Update 2"). Short enough to stay whole in a narrow window; the confirmation says it all.
fn label_for(verbs: &str, n: usize) -> String {
    match verbs.split(" or ").next().unwrap_or("") {
        "" => "Tick games to install".into(),
        v => format!("{v} {n}"),
    }
}

/// The dialog's button: "Install on 3 games", "Update 2 games", "Reinstall".
fn go_label(verbs: &str, n: usize) -> String {
    match (verbs, n) {
        (_, 0) => "Install".into(),
        (v, 1) => v.into(),
        ("Update", n) => format!("Update {n} games"),
        (v, n) => format!("{v} on {n} games"),
    }
}

/// What a finished batch did, from the verb of each game done: "updated", "installed",
/// "reinstalled", or "done" for a mix.
fn done_word(verbs: &[&str]) -> &'static str {
    match verbs.first() {
        Some(&first) if verbs.iter().all(|v| *v == first) => match first {
            "Updating" => "updated",
            "Reinstalling" => "reinstalled",
            _ => "installed",
        },
        _ => "done",
    }
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

pub fn install(app: App) {
    APP.with(|a| *a.borrow_mut() = Some(app));
}

/// Runs `f` on the app if it is not busy already. All entry points (clicks, keys, the
/// controller thread, results from worker threads) go through here on the UI thread.
pub fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removal_names_the_newer_files_it_left() {
        let mut report = RemoveReport {
            restored: 1,
            kept_newer: vec!["libxess.dll".into(), "dxgi.dll".into()],
            ..Default::default()
        };
        let done = removal_done("Game", &report);
        assert!(
            done.details
                .contains("left as they are: libxess.dll, dxgi.dll."),
            "{}",
            done.details
        );
        report.kept_newer.clear();
        assert!(
            !removal_done("Game", &report)
                .details
                .contains("left as they")
        );
    }

    #[test]
    fn an_undo_says_where_the_changed_file_went() {
        let done = undone("Back.".into(), &["/kept/nvngx_dlss.dll".into()]);
        assert!(done.warn && done.details.contains("/kept/nvngx_dlss.dll"));
        assert!(undone("Back.".into(), &[]).details.is_empty());
    }
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn bulk_groups_count_games_per_recipe() {
        assert_eq!(
            recipe_groups([0, 2, 0, 0, 2, 1].into_iter()),
            vec![(0, 3), (2, 2), (1, 1)]
        );
        assert!(recipe_groups(std::iter::empty()).is_empty());
    }

    #[test]
    fn a_games_recipe_is_kept_renamed_and_cleared() {
        let mut c = AppConfiguration {
            recipes: ["Standard", "Lean"]
                .map(|n| InstallRecipe {
                    name: n.into(),
                    ..InstallRecipe::default()
                })
                .to_vec(),
            ..AppConfiguration::default()
        };
        assert_eq!(c.recipe_for_game("g"), 0, "no choice: the default recipe");
        Change::GameRecipe("g".into(), Some("Lean".into())).apply(&mut c);
        assert_eq!(c.recipe_for_game("g"), 1);
        assert_eq!(c.recipe_for_game("other"), 0);
        Change::RecipeRenamed("Lean".into(), "Slim".into()).apply(&mut c);
        c.recipes[1].name = "Slim".into();
        assert_eq!(
            c.recipe_for_game("g"),
            1,
            "a rename keeps the game's choice"
        );
        Change::GameRecipe("g".into(), None).apply(&mut c);
        assert!(c.game_recipes.is_empty());
    }

    #[test]
    fn a_stopped_batch_says_how_far_it_got() {
        assert_eq!(
            stopped_words(3, 0, 8),
            "Stopped after 3 of 8 games. 5 were not touched."
        );
        assert_eq!(
            stopped_words(7, 0, 8),
            "Stopped after 7 of 8 games. 1 was not touched."
        );
        assert_eq!(
            stopped_words(3, 1, 8),
            "Stopped after 3 of 8 games. 1 failed. 5 were not touched."
        );
        assert_eq!(stopped_words(0, 0, 8), "Stopped. No game was changed.");
    }

    #[test]
    fn stopping_while_files_go_in_waits_for_the_game() {
        let ctl = BulkCtl::new();
        let token = ctl.next_game();
        assert!(!ctl.stopped());
        // Not downloading: the game runs to the end, the next one never starts.
        ctl.request_stop(false);
        assert!(ctl.stopped());
        assert!(!token.is_cancelled());
    }

    #[test]
    fn stopping_while_downloading_drops_that_download_only() {
        let ctl = BulkCtl::new();
        let first = ctl.next_game();
        let second = ctl.next_game();
        ctl.request_stop(true);
        assert!(ctl.stopped());
        assert!(second.is_cancelled(), "the game being downloaded stops");
        assert!(!first.is_cancelled(), "an earlier game is not touched");
        // A game that would start now gets a token of its own, and the worker checks
        // `stopped()` before using it.
        assert!(!ctl.next_game().is_cancelled());
    }

    #[test]
    fn step_words_read_as_one_line() {
        let p = Progress::numbered("Writing OptiScaler.ini", 3, 5);
        assert_eq!(
            progress_words(&p),
            "Installing \u{B7} step 3 of 5: Writing OptiScaler.ini"
        );
        // A step that already starts with "Installing" is not said twice.
        let p = Progress::numbered("Installing faster FSR 4.1.1", 4, 5);
        assert_eq!(
            progress_words(&p),
            "Installing \u{B7} step 4 of 5: Faster FSR 4.1.1"
        );
        let p = Progress::step("Scanning your libraries...");
        assert_eq!(progress_words(&p), "Scanning your libraries...");
    }

    /// Records which rows a model tells its view about.
    #[derive(Default)]
    struct Heard(RefCell<Vec<String>>);
    impl slint::private_unstable_api::re_exports::ModelChangeListener for Heard {
        fn row_changed(self: std::pin::Pin<&Self>, row: usize) {
            self.0.borrow_mut().push(format!("changed {row}"));
        }
        fn row_added(self: std::pin::Pin<&Self>, index: usize, count: usize) {
            self.0.borrow_mut().push(format!("added {index}+{count}"));
        }
        fn row_removed(self: std::pin::Pin<&Self>, index: usize, count: usize) {
            self.0.borrow_mut().push(format!("removed {index}+{count}"));
        }
        fn reset(self: std::pin::Pin<&Self>) {
            self.0.borrow_mut().push("reset".into());
        }
    }

    #[test]
    fn rows_change_in_place() {
        use slint::Model as _;
        let vm = Rc::new(VecModel::from(vec![1, 2, 3]));
        let heard = Box::pin(
            slint::private_unstable_api::re_exports::ModelChangeListenerContainer::new(
                Heard::default(),
            ),
        );
        vm.model_tracker()
            .attach_peer(std::pin::Pin::as_ref(&heard).model_peer());
        let m: ModelRc<i32> = ModelRc::from(vm.clone());
        // Nothing changed: nothing is told.
        assert!(fill_model(&m, vec![1, 2, 3]).is_none());
        assert!(heard.as_ref().get().0.borrow().is_empty());
        // One row changed: only that row is told.
        diff_rows(&vm, vec![1, 9, 3]);
        assert_eq!(*heard.as_ref().get().0.borrow(), ["changed 1"]);
        assert_eq!(vm.iter().collect::<Vec<_>>(), [1, 9, 3]);
        // Longer and shorter: rows are added or removed at the end.
        heard.as_ref().get().0.borrow_mut().clear();
        diff_rows(&vm, vec![1, 9, 3, 4, 5]);
        assert_eq!(*heard.as_ref().get().0.borrow(), ["added 3+1", "added 4+1"]);
        heard.as_ref().get().0.borrow_mut().clear();
        diff_rows(&vm, vec![1]);
        assert_eq!(vm.iter().collect::<Vec<_>>(), [1]);
        assert!(
            heard
                .as_ref()
                .get()
                .0
                .borrow()
                .iter()
                .all(|e| e.starts_with("removed"))
        );
        diff_rows(&vm, vec![]);
        assert_eq!(vm.row_count(), 0);
        // A model that is not a VecModel is replaced.
        let other: ModelRc<i32> = ModelRc::default();
        assert!(fill_model(&other, vec![1]).is_some());
    }

    #[test]
    fn remove_text_follows_the_backup_record() {
        assert!(remove_body(None).contains("no backup"));
        assert_eq!(
            remove_body(Some(0)),
            "Files OptiScaler replaced are put back from the backup."
        );
        assert_eq!(
            remove_body(Some(1)),
            "1 original file is put back from the backup."
        );
        assert_eq!(
            remove_body(Some(3)),
            "3 original files are put back from the backup."
        );
    }

    #[test]
    fn anti_cheat_games_say_anyway() {
        assert_eq!(anyway_label("Install"), Some("Install anyway"));
        assert_eq!(anyway_label("Update to 0.9.6"), Some("Update anyway"));
        assert_eq!(anyway_label("Play"), None);
        assert_eq!(anyway_label("Repair"), None);
    }

    #[test]
    fn anti_cheat_install_asks_once_per_game() {
        let mut asked = HashSet::new();
        assert!(needs_anyway_confirm(true, &asked, "steam:1"));
        assert!(!needs_anyway_confirm(false, &asked, "steam:1"));
        asked.insert("steam:1".to_string());
        assert!(!needs_anyway_confirm(true, &asked, "steam:1"));
        assert!(needs_anyway_confirm(true, &asked, "steam:2"));
    }

    #[test]
    fn bulk_button_says_what_will_happen() {
        assert_eq!(
            label_for(&verbs_for(false, false, false), 0),
            "Tick games to install"
        );
        assert_eq!(label_for(&verbs_for(true, false, false), 2), "Install 2");
        assert_eq!(label_for(&verbs_for(false, true, false), 3), "Update 3");
        assert_eq!(label_for(&verbs_for(false, false, true), 1), "Reinstall 1");
        assert_eq!(label_for(&verbs_for(true, false, true), 4), "Install 4");
        assert_eq!(label_for(&verbs_for(false, true, true), 5), "Update 5");
        assert_eq!(verbs_for(true, true, true), "Install or reinstall");
    }

    fn offered(v: &str, testing: bool) -> AppUpdateInfo {
        AppUpdateInfo {
            current_version: "0.1.0".into(),
            latest_version: Some(v.into()),
            update_available: true,
            latest_is_testing: testing,
            releases_url: String::new(),
            in_place_update: true,
        }
    }

    #[test]
    fn the_indicator_shows_while_an_update_is_on_offer() {
        let i = offered("0.2.0", false);
        assert!(update_to_show(Some(&i), None, false).is_some());
        assert!(update_to_show(None, None, false).is_none());
        // Being installed now, or nothing newer: no dot.
        assert!(update_to_show(Some(&i), None, true).is_none());
        let none = AppUpdateInfo {
            update_available: false,
            ..i
        };
        assert!(update_to_show(Some(&none), None, false).is_none());
    }

    #[test]
    fn hiding_a_version_hides_only_that_version() {
        let i = offered("0.2.0-test.5", true);
        assert!(update_to_show(Some(&i), Some("0.2.0-test.5"), false).is_none());
        assert!(update_to_show(Some(&i), Some("0.2.0-test.4"), false).is_some());
        let newer = offered("0.2.0-test.6", true);
        assert!(update_to_show(Some(&newer), Some("0.2.0-test.5"), false).is_some());
        // The choice is kept in the config and cleared by None.
        let mut c = AppConfiguration::default();
        Change::HideAppUpdate(Some("0.2.0-test.5".into())).apply(&mut c);
        assert_eq!(c.dismissed_app_update.as_deref(), Some("0.2.0-test.5"));
        assert!(update_to_show(Some(&i), c.dismissed_app_update.as_deref(), false).is_none());
        Change::HideAppUpdate(None).apply(&mut c);
        assert!(update_to_show(Some(&i), c.dismissed_app_update.as_deref(), false).is_some());
    }

    #[test]
    fn changing_the_channel_checks_at_once_when_checking_is_on() {
        use UpdateChannel::{Stable, Testing};
        assert!(check_after_channel_change(Stable, Testing, true));
        assert!(check_after_channel_change(Testing, Stable, true));
        assert!(!check_after_channel_change(Stable, Stable, true));
        assert!(!check_after_channel_change(Stable, Testing, false));
    }

    #[test]
    fn the_last_check_reads_in_plain_words() {
        assert_eq!(ago_words(5), "just now");
        assert_eq!(ago_words(60), "1 minute ago");
        assert_eq!(ago_words(600), "10 minutes ago");
        assert_eq!(ago_words(7200), "2 hours ago");
        assert_eq!(ago_words(3 * 86400), "3 days ago");
    }

    #[test]
    fn keys_map_to_commands() {
        assert_eq!(
            command_from_key("\u{f701}", false),
            Some(Command::Move(Dir::Down))
        );
        assert_eq!(command_from_key("\n", false), Some(Command::Activate));
        assert_eq!(command_from_key("\u{1b}", false), Some(Command::Back));
        assert_eq!(command_from_key("\t", true), Some(Command::Tab(false)));
        assert_eq!(command_from_key("q", false), None);
    }

    #[test]
    fn pad_buttons_map_to_commands() {
        assert_eq!(command_from_pad(GamepadAction::Accept), Command::Activate);
        assert_eq!(command_from_pad(GamepadAction::West), Command::QuickInstall);
        assert_eq!(command_from_pad(GamepadAction::View), Command::ChangeView);
        assert_eq!(command_from_pad(GamepadAction::Menu), Command::OpenSettings);
        assert_eq!(
            command_from_pad(GamepadAction::NextSection),
            Command::NextSection
        );
    }

    #[test]
    fn every_switch_in_the_network_list_has_a_setting_that_changes_something() {
        let mut c = AppConfiguration::default();
        for (i, conn) in connections()
            .iter()
            .filter(|c| c.setting.is_some())
            .enumerate()
        {
            let name = net_setting(i).unwrap();
            assert_eq!(Some(name), conn.setting);
            let was = net_value(&c, name);
            // The optional third-party sources are off in a new install.
            let optional = ["SourceOptiScalerExtras", "SourceFsr4ShaderOverrides"];
            assert_eq!(was, !optional.contains(&name), "{name} default");
            Change::Net(name, !was).apply(&mut c);
            assert_eq!(net_value(&c, name), !was, "{name} changes");
        }
    }

    #[test]
    fn look_and_pad_changes_round_trip_through_the_config() {
        let mut c = AppConfiguration::default();
        Change::Theme("dark").apply(&mut c);
        Change::TextSize("large").apply(&mut c);
        Change::Pad(false).apply(&mut c);
        Change::OverlayKey(Some("0x24".into())).apply(&mut c);
        assert_eq!(c.theme, "dark");
        assert_eq!(c.text_size, "large");
        assert!(!c.gamepad_navigation);
        assert_eq!(c.menu_shortcut_key.as_deref(), Some("0x24"));
        Change::Theme("system").apply(&mut c);
        Change::OverlayKey(None).apply(&mut c);
        assert_eq!(c.theme, "");
        assert_eq!(c.menu_shortcut_key, None);
    }

    #[test]
    fn overlay_keys_read_back_by_name() {
        assert_eq!(vk_from_key("k").as_deref(), Some("0x4B"));
        assert_eq!(vk_from_key("7").as_deref(), Some("0x37"));
        assert_eq!(vk_from_key("\u{F70A}").as_deref(), Some("0x76"));
        assert_eq!(vk_from_key("\u{1b}"), None);
        assert_eq!(vk_name("0x76"), "F7");
        assert_eq!(vk_name("0x4B"), "K");
        assert_eq!(vk_name("0x2D"), "Insert");
    }

    #[test]
    fn recipes_start_from_the_older_defaults_and_round_trip() {
        let mut c = AppConfiguration {
            default_opti_scaler_version: Some("nightly".into()),
            ..Default::default()
        };
        let list = c.recipes_or_standard();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].opti_scaler_version.as_deref(), Some("nightly"));
        assert_eq!(list[0].profile, None);
        let mut two = list.clone();
        two.push(InstallRecipe {
            name: "Handheld".into(),
            ..Default::default()
        });
        Change::Recipes(two.clone(), 1).apply(&mut c);
        assert_eq!(c.recipes_or_standard(), two);
        assert_eq!(c.default_recipe, 1);
    }

    #[test]
    fn the_version_is_a_real_version() {
        assert!(
            app_version()
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit())
        );
    }
}

#[path = "wizard.rs"]
mod wizard;

#[cfg(test)]
#[path = "wizard_tests.rs"]
mod wizard_tests;

#[path = "settings_nav.rs"]
mod settings_nav;

#[cfg(test)]
#[path = "settings_tests.rs"]
mod settings_tests;

#[cfg(test)]
#[path = "app_tests.rs"]
mod app_tests;

#[cfg(test)]
#[path = "a11y_tests.rs"]
mod a11y_tests;
