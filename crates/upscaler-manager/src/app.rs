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

use slint::{Color, ComponentHandle, ModelRc, SharedString, VecModel};
use upscaler_core::input::{GamepadAction, GamepadEvent, GamepadSource};
use upscaler_core::models::AppConfiguration;
use upscaler_core::models::UpscalerFilterMode;
use upscaler_core::net::connections;
use upscaler_core::session::{
    AppUpdateInfo, CancelToken, ComponentUpdates, DoctorReport, GameInfo, InstallPreviewReport,
    InstallRequest, Progress, Session, SessionError, StorageEntry, VersionEntry,
};

use crate::glue::{self, CoverPixels, Device};
use crate::model::{Game, Status, channel_kind, channel_label};
use crate::nav::{Dir, Id, Layout, ids};
use crate::page::{CHANNELS, Options, Page, SourceKind, SwapAction, default_request, swap_rows};
use crate::worker::{post, spawn};
use crate::{
    AdvItem, AppWindow, CheckItem, ChipItem, ChoiceItem, DeviceInfo, GameItem, LabelValue,
    MenuItem, Nav, NetItem, PageData, Recipe, SourceItem, StorageItem, SwapItem, TagItem, Theme,
    VersionItem,
};

/// The version this build calls itself: set by the build for testing builds.
pub fn app_version() -> &'static str {
    option_env!("UPSCALER_MANAGER_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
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

const IMPORT_NOTE: &str = "Files the app cannot download: AMD driver files (AMD does not allow sharing them), Nukem's DLL, your own FSR 4 DLLs, DLLs to swap into games, and OptiScaler.ini profiles. Type or paste a path, then say what it is.";

/// A change to the settings, applied to the app's copy at once and to config.json on a
/// worker thread, so a download holding the component lock never freezes a switch.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Change {
    Theme(&'static str),
    TextSize(&'static str),
    /// A network switch, by the config field's JSON name.
    Net(&'static str, bool),
    Pad(bool),
    OverlayKey(Option<&'static str>),
    HideAntiCheat(bool),
    HideNoUpscaler(bool),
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
            Change::Pad(on) => c.gamepad_navigation = *on,
            Change::OverlayKey(k) => c.menu_shortcut_key = k.map(str::to_string),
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

struct MenuState {
    game: usize,
    /// Position in the shown list (list view) so the pop-up sits under its row.
    row: usize,
}

pub struct App {
    ui: slint::Weak<AppWindow>,
    session: Arc<Session>,
    games: Vec<Game>,
    covers: HashMap<String, slint::Image>,
    versions: Vec<VersionEntry>,
    /// The newest stable OptiScaler the last release check knows.
    target: Option<String>,
    opts: Options,
    device: Device,
    device_lines: Vec<String>,
    cfg: AppConfiguration,
    checked: HashSet<usize>,
    /// Games with a change running, by id, and what it is.
    busy: HashMap<String, String>,
    screen: Screen,
    view: View,
    section: usize,
    search: String,
    store: usize,
    hide_anticheat: bool,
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
    status: String,
    source: Option<GamepadSource>,
    scanning: bool,
    app_update: Option<AppUpdateInfo>,
    updating: bool,
    update_line: String,
    storage: Vec<StorageEntry>,
    armed: Option<usize>,
    import_path: String,
    import_result: String,
    can_browse: bool,
}

impl App {
    pub fn new(ui: &AppWindow) -> Self {
        let session = Arc::new(make_session());
        let cfg = session.settings();
        let opts = Options::basic(None);
        let page = Page::new(0, &opts);
        let mut app = App {
            ui: ui.as_weak(),
            session,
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
            device_lines: Vec::new(),
            checked: HashSet::new(),
            busy: HashMap::new(),
            screen: Screen::Home,
            view: View::Gallery,
            section: 0,
            search: String::new(),
            store: 0,
            hide_anticheat: cfg.scan_sources.hide_anti_cheat_games,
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
            status: "Starting...".into(),
            source: None,
            scanning: false,
            app_update: None,
            updating: false,
            update_line: String::new(),
            storage: Vec::new(),
            armed: None,
            import_path: String::new(),
            import_result: String::new(),
            can_browse: crate::pick::available(),
            cfg,
        };
        app.rebuild_visible();
        app.apply_look();
        app.sync();
        app
    }

    pub fn attach_gamepad(&mut self, source: GamepadSource) {
        self.source = Some(source);
        self.sync();
    }

    // ----- startup -------------------------------------------------------------------

    /// Starts everything that needs the machine: the scan, the release check, the device.
    /// Called once the window exists; every step runs on a worker thread.
    pub fn start(&mut self) {
        self.start_scan();
        self.load_device_and_options();
        self.check_releases();
        if self.cfg.check_app_updates {
            spawn(&self.session, |s| {
                let info = s.app_update_check_if_enabled();
                post(move |a| a.app_update_checked(info, false));
            });
        }
    }

    fn start_scan(&mut self) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        self.status = "Scanning your libraries...".into();
        self.sync();
        spawn(&self.session, |s| {
            s.scan_games(&mut |p: &Progress| {
                let message = p.message.clone();
                post(move |a| a.say_while_scanning(message));
            });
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
        });
    }

    fn load_device_and_options(&mut self) {
        spawn(&self.session, |s| {
            let gpu = s.primary_gpu();
            let generation = s.gpu_generation();
            let device =
                glue::device_of(gpu.as_ref(), generation, glue::machine_model().as_deref());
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
                s.is_backend_available(upscaler_core::session::BackendKind::Omniloader),
                Session::driver_files_needed(),
                gpu.as_ref(),
                s.nukem_fg_cached(),
            );
            opts.fsr4_build = fsr4_build;
            post(move |a| a.device_ready(device, opts, faster));
        });
    }

    fn check_releases(&mut self) {
        spawn(&self.session, |s| {
            let cancel = CancelToken::new();
            let updates = if s.settings().check_component_releases {
                s.check_for_updates(false, &cancel).ok()
            } else {
                None
            };
            let updates = updates.unwrap_or_else(|| s.component_updates());
            let versions = s.optiscaler_versions(None);
            post(move |a| a.releases_ready(updates, versions));
        });
    }

    // ----- results from worker threads -----------------------------------------------

    fn say_while_scanning(&mut self, message: String) {
        if self.scanning {
            self.status = message;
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
        let n = self.games.len();
        self.status = match n {
            0 => "No games found. Check Settings if a launcher is missing.".into(),
            1 => "1 game found.".into(),
            n => format!("{n} games found."),
        };
        self.sync_focus_after_change();
    }

    fn covers_ready(&mut self, covers: Vec<(String, CoverPixels)>) {
        for (id, px) in covers {
            self.covers.insert(id, image_of(&px));
        }
        self.sync();
    }

    fn device_ready(&mut self, device: Device, opts: Options, faster: Option<String>) {
        self.device = device;
        self.opts = opts;
        let faster_line = match faster {
            Some(why) => format!("The faster FSR 4.1.1 builds: {why}"),
            None => "The faster FSR 4.1.1 builds can be used on this GPU (switch them on in the FSR 4 source list).".to_string(),
        };
        let mut lines = vec![
            format!("{} \u{B7} {}", self.device.name, self.device.gpu_full),
            match self.device.generation {
                Some(g) => format!("AMD generation: {}", upscaler_core::gpu::describe(g)),
                None => "Not an AMD GPU: FSR 4 from AMD driver files does not apply.".into(),
            },
            faster_line,
        ];
        lines.push(match self.opts.drivers.first() {
            Some(d) => format!("AMD driver files imported: {}", d.label),
            None => "No AMD driver files imported yet (Settings, Files you import).".into(),
        });
        lines.push(format!(
            "Log file: {}",
            upscaler_core::logfile::log_file().display()
        ));
        self.device_lines = lines;
        if self.page.adv.len() != self.opts.adv.len() {
            self.page = Page::new(self.page.game, &self.opts);
        }
        self.sync();
    }

    fn releases_ready(&mut self, updates: ComponentUpdates, versions: Vec<VersionEntry>) {
        self.target = updates.latest_stable;
        self.versions = versions;
        self.rebuild_visible();
        self.sync();
    }

    fn app_update_checked(&mut self, info: Option<AppUpdateInfo>, asked: bool) {
        if let Some(i) = &info {
            self.update_line = if i.update_available {
                format!(
                    "Version {} is ready. It is only installed when you press Update now.",
                    i.latest_version.as_deref().unwrap_or("?")
                )
            } else {
                "You are up to date.".into()
            };
            if i.update_available && !asked {
                self.status = format!(
                    "Version {} of this app is ready (Settings, Update now).",
                    i.latest_version.as_deref().unwrap_or("?")
                );
            }
        } else if asked {
            self.update_line = "Could not check for updates.".into();
        }
        self.app_update = info;
        self.sync();
    }
}

fn make_session() -> Session {
    // The picture mode runs against a made-up home folder and GPU (see fixture.rs).
    #[cfg(feature = "screenshots")]
    if std::env::args().any(|a| a == "--screenshots") {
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

    fn target(&self) -> Option<&str> {
        self.target.as_deref()
    }

    fn status_of(&self, gi: usize) -> Status {
        self.games[gi].status(self.target())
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
                let section_ok = match self.section {
                    1 => g.installed.is_some(),
                    2 => st == Status::Update,
                    _ => true,
                };
                let store_ok = self.store == 0 || g.store == store;
                section_ok
                    && store_ok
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

    /// The version the page would install or keep: what was picked, else what is in the
    /// game, else the newest stable.
    fn picked_version(&self) -> Option<String> {
        let installed = self
            .games
            .get(self.page.game)
            .and_then(|g| g.installed.clone());
        self.page
            .picked
            .clone()
            .or(installed)
            .or_else(|| self.target.clone())
    }

    fn page_damaged(&self) -> bool {
        self.games
            .get(self.page.game)
            .is_some_and(|g| g.installed.is_some())
            && self.page.doctor.as_ref().is_some_and(|d| !d.healthy)
    }

    // ----- menus and labels ----------------------------------------------------------

    /// Main button text for a game on the home screens.
    fn home_primary(&self, game: usize) -> String {
        if self.busy.contains_key(&self.games[game].id) {
            return "Working...".into();
        }
        match self.status_of(game) {
            Status::Update => match &self.target {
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
        let target = self.picked_version().unwrap_or_else(|| "latest".into());
        match &g.installed {
            None => "Install".into(),
            Some(_) if self.page_damaged() => "Repair".into(),
            Some(v) if !v.eq_ignore_ascii_case(&target) => format!("Update to {target}"),
            Some(_) if self.page.dirty => "Apply changes".into(),
            Some(_) => "Play".into(),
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
                _ => (
                    "Reinstall".into(),
                    "Write the same files again",
                    "Reinstall",
                ),
            }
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
            m.push(item(0, main, hint, true, false, false));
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
            2,
            "Play".into(),
            "Start the game as it is now",
            false,
            false,
            false,
        ));
        m.push(item(
            3,
            "Check with Doctor".into(),
            "Look for missing or changed files",
            false,
            can_install,
            false,
        ));
        if g.installed.is_some() {
            m.push(item(
                4,
                "Remove OptiScaler".into(),
                "Put back every file it replaced",
                false,
                false,
                true,
            ));
        }
        m
    }

    // ----- layout --------------------------------------------------------------------

    pub fn layout(&self) -> Layout {
        let mut l = Layout::default();
        if let Some(m) = &self.menu {
            let page = self.screen == Screen::Game;
            l.modal = Some(
                self.build_menu(m.game, page)
                    .iter()
                    .map(|i| vec![i.id])
                    .collect(),
            );
            return l;
        }
        match self.screen {
            Screen::Home => {
                l.top = vec![
                    ids::SEC_LIBRARY,
                    ids::SEC_INSTALLED,
                    ids::SEC_UPDATES,
                    ids::SEC_DOCTOR,
                    ids::VIEW_GALLERY,
                    ids::VIEW_GRID,
                    ids::VIEW_LIST,
                    ids::SETTINGS,
                ];
                l.top_hint = ids::SEC_LIBRARY + self.section as Id;
                if self.section == 3 {
                    l.top_hint = ids::SEC_DOCTOR;
                    l.regions = vec![vec![vec![ids::DOCTOR_RUN]]];
                    return l;
                }
                let n = self.visible.len();
                let tiles: Vec<Id> = (0..n).map(|p| self.tile_id(p)).collect();
                match self.view {
                    View::Gallery => {
                        l.top_hint = ids::VIEW_GALLERY;
                        let mut rows = Vec::new();
                        if n > 0 {
                            rows.push(vec![ids::HERO_MAIN, ids::HERO_DROP, ids::HERO_CUSTOMISE]);
                            rows.push(tiles);
                        }
                        l.regions = vec![rows];
                    }
                    View::Grid => {
                        l.top_hint = ids::VIEW_GRID;
                        let mut main = vec![vec![
                            ids::SEARCH,
                            ids::FILTER_STORE,
                            ids::FILTER_ANTICHEAT,
                            ids::FILTER_NOUP,
                            ids::UPDATE_ALL,
                        ]];
                        main.extend(tiles.chunks(self.cols.max(1)).map(<[Id]>::to_vec));
                        let mut side: Vec<Vec<Id>> =
                            (0..5).map(|i| vec![ids::SIDE_FIELD + i]).collect();
                        side.push(vec![ids::SIDE_MAIN, ids::SIDE_DROP]);
                        side.push(vec![ids::SIDE_INI]);
                        l.regions = vec![main];
                        if n > 0 {
                            l.regions.push(side);
                        }
                    }
                    View::List => {
                        l.top_hint = ids::VIEW_LIST;
                        let mut rows = vec![vec![
                            ids::SEARCH,
                            ids::LIST_SORT,
                            ids::LIST_SELECTED,
                            ids::LIST_UPDATE,
                        ]];
                        rows.extend((0..n).map(|p| (0..4).map(|c| self.row_id(p, c)).collect()));
                        l.regions = vec![rows];
                    }
                }
            }
            Screen::Game => {
                let p = &self.page;
                let mut rows: Vec<Vec<Id>> = vec![vec![ids::GAME_BACK], vec![ids::VER_ROW]];
                if p.ver_open {
                    rows.push((0..4).map(|i| ids::CHIP + i).collect());
                    rows.extend(
                        (0..p.shown_versions(&self.versions).len())
                            .map(|i| vec![ids::VERSION + i as Id]),
                    );
                }
                rows.push(vec![ids::UP_PREV, ids::UP_NEXT]);
                if p.show_fsr(&self.opts) {
                    rows.push(vec![ids::SRC_ROW]);
                    if p.src_open {
                        rows.extend(
                            (0..self.opts.sources.len()).map(|i| vec![ids::SOURCE + i as Id]),
                        );
                    }
                }
                rows.push(vec![ids::ADV_ROW]);
                if p.adv_open {
                    rows.extend(
                        (0..p.shown_adv(&self.opts).len()).map(|i| vec![ids::ADV + i as Id]),
                    );
                }
                if let Some(info) = &p.info {
                    for (i, r) in swap_rows(info, self.opts.fsr4_build.as_deref())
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
                l.regions = vec![rows, vec![vec![ids::GAME_MAIN, ids::GAME_DROP]]];
            }
            Screen::Settings => {
                let mut rows = vec![
                    vec![ids::SET_BACK],
                    (0..3).map(|i| ids::SET_THEME + i).collect(),
                    (0..3).map(|i| ids::SET_SIZE + i).collect(),
                ];
                for (i, c) in connections().iter().enumerate() {
                    if c.setting.is_some() {
                        rows.push(vec![self.net_id(i)]);
                    }
                }
                let mut update = vec![ids::SET_UPDATE_NOW];
                if self.update_available() {
                    update.push(ids::SET_UPDATE_APPLY);
                }
                rows.push(update);
                rows.push(vec![ids::SET_PAD]);
                rows.push(
                    (0..OVERLAY_KEYS.len())
                        .map(|i| ids::SET_KEY + i as Id)
                        .collect(),
                );
                let mut path = vec![ids::SET_PATH];
                if self.can_browse {
                    path.push(ids::SET_BROWSE);
                }
                rows.push(path);
                rows.push((0..3).map(|i| ids::SET_IMPORT + i).collect());
                rows.push((3..5).map(|i| ids::SET_IMPORT + i).collect());
                for (i, e) in self.storage.iter().take(STORAGE_ROWS).enumerate() {
                    if e.can_delete {
                        rows.push(vec![ids::STORAGE + i as Id]);
                    }
                }
                rows.push(vec![ids::SET_LOGS, ids::SET_DONATE]);
                l.regions = vec![rows];
            }
        }
        l
    }

    /// Focus id of the `i`-th connection's switch (only the ones that have one).
    fn net_id(&self, i: usize) -> Id {
        let n = connections()
            .iter()
            .take(i)
            .filter(|c| c.setting.is_some())
            .count();
        ids::SET_NET + n as Id
    }

    fn update_available(&self) -> bool {
        self.app_update.as_ref().is_some_and(|u| u.update_available)
    }

    // ----- input ---------------------------------------------------------------------

    pub fn key(&mut self, text: &str, shift: bool) {
        self.ring = true;
        if let Some(c) = command_from_key(text, shift) {
            self.command(c);
        }
    }

    pub fn gamepad(&mut self, ev: GamepadEvent) {
        match ev {
            GamepadEvent::Input(i) if i.pressed => {
                if self.cfg.gamepad_navigation {
                    self.ring = true;
                    self.command(command_from_pad(i.action));
                }
            }
            GamepadEvent::DevicesChanged => self.sync(),
            _ => {}
        }
    }

    pub fn command(&mut self, cmd: Command) {
        match cmd {
            Command::Move(d) => {
                if self.editing && matches!(d, Dir::Left | Dir::Right) {
                    return;
                }
                let next = self.layout().step(self.focus, d);
                self.set_focus(next);
            }
            Command::Tab(fwd) => {
                let next = self.layout().step_linear(self.focus, fwd);
                self.set_focus(next);
            }
            Command::Activate => self.activate(self.focus),
            Command::Back => self.back(),
            Command::NextSection => self.step_section(1),
            Command::PrevSection => self.step_section(-1),
            Command::QuickInstall => self.quick_install(),
            Command::Play => self.play_current(),
            Command::ChangeView => {
                if self.screen == Screen::Home && self.menu.is_none() {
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
        if self.menu.take().is_some() {
            self.sync();
        }
    }

    pub fn click(&mut self, id: Id) {
        self.ring = false;
        if self.menu.is_some() && !self.layout().contains(id) {
            self.menu = None;
        }
        // In the gallery the first click on a tile only chooses it.
        let gallery_tile = self.screen == Screen::Home
            && self.view == View::Gallery
            && (ids::TILE..ids::TILE + 1000).contains(&id);
        let was = self.focus;
        self.set_focus(id);
        if gallery_tile && was != id {
            return;
        }
        self.activate(id);
    }

    fn set_focus(&mut self, id: Id) {
        if id != self.focus {
            if self.editing && id != ids::SEARCH && id != ids::SET_PATH {
                self.editing = false;
            }
            self.focus = id;
            self.note_focus();
        }
        self.sync();
    }

    /// Moving over a tile or a list row also chooses that game.
    fn note_focus(&mut self) {
        if self.screen != Screen::Home {
            return;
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
        if self.menu.is_some() {
            self.menu = None;
            self.restore_after_menu();
        } else if self.editing {
            self.editing = false;
        } else {
            match self.screen {
                Screen::Game | Screen::Settings => self.leave_screen(),
                Screen::Home if self.section != 0 => self.set_section(0),
                Screen::Home => {}
            }
        }
        self.sync();
    }

    fn restore_after_menu(&mut self) {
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
        if self.screen == Screen::Home && self.menu.is_none() {
            let n = ((self.section as i32 + d).rem_euclid(4)) as usize;
            self.set_section(n);
        }
    }

    fn set_section(&mut self, n: usize) {
        self.section = n;
        self.rebuild_visible();
        self.editing = false;
        self.sync_focus_after_change();
    }

    fn set_view(&mut self, v: View) {
        self.view = v;
        self.rebuild_visible();
        self.sync_focus_after_change();
    }

    /// Keep the focus on a control that still exists after the screen changed shape.
    fn sync_focus_after_change(&mut self) {
        if !self.layout().contains(self.focus) {
            let l = self.layout();
            self.focus = if l.top.contains(&self.focus) {
                self.focus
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
        } else if self.screen == Screen::Home && self.view != View::Gallery && self.menu.is_none() {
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
        self.focus = ids::SET_BACK;
        self.armed = None;
        self.status.clear();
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
        self.sync();
    }

    fn open_game(&mut self, game: usize) {
        if game >= self.games.len() {
            return;
        }
        self.return_focus = self.focus;
        self.selected = game;
        self.page = Page::new(game, &self.opts);
        self.screen = Screen::Game;
        self.menu = None;
        self.focus = ids::GAME_MAIN;
        self.status = "Choices you change here are written when you press the main button.".into();
        self.load_page();
        self.sync();
    }

    fn quick_install(&mut self) {
        match self.screen {
            Screen::Home if self.menu.is_none() => {
                let g = self.selected;
                if g >= self.games.len() {
                    return;
                }
                match self.status_of(g) {
                    Status::Update | Status::Ready => self.install_default(g, false),
                    _ => {
                        let name = self.games[g].name.clone();
                        self.say(format!("Nothing to install for {name}."));
                    }
                }
            }
            Screen::Game => {
                // X on the game page: go back to the default choices.
                let g = self.page.game;
                self.page = Page::new(g, &self.opts);
                self.say("Back to the default choices for this device.".into());
                self.load_page();
            }
            _ => {}
        }
    }

    fn play_current(&mut self) {
        let g = if self.screen == Screen::Game {
            self.page.game
        } else {
            self.selected
        };
        if self.screen != Screen::Settings && g < self.games.len() {
            self.play(g);
        }
    }
}

/// Storage rows the Settings page draws; the focus ids have room for 90.
const STORAGE_ROWS: usize = 40;

/// What a finished change tells the window.
struct Outcome {
    /// The plain-words result (or problem).
    message: Result<String, String>,
    /// The game as it is now.
    game: Option<Game>,
}

impl App {
    // ----- actions ---------------------------------------------------------------------

    fn say(&mut self, s: String) {
        self.status = s;
        self.sync();
    }

    /// Runs one change to a game on a worker thread, with progress and the result shown in
    /// plain words. One change per game at a time (the core refuses a second as well).
    fn run_op<F>(&mut self, gi: usize, working: &str, play_after: bool, job: F)
    where
        F: FnOnce(&Session, &mut dyn FnMut(&Progress)) -> Result<String, SessionError>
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
        self.busy.insert(id.clone(), working.to_string());
        self.set_notice(gi, 0, working.to_string());
        self.status = working.to_string();
        self.sync();
        spawn(&self.session, move |s| {
            let mut last: (String, i64) = (String::new(), -1);
            let result = {
                let id = id.clone();
                job(s, &mut |p: &Progress| {
                    let step = p.percent.map_or(-1, |x| (x / 2.0) as i64);
                    if p.message == last.0 && step == last.1 {
                        return;
                    }
                    last = (p.message.clone(), step);
                    let text = match p.percent {
                        Some(x) => format!("{} {:.0}%", p.message.trim_end_matches('.'), x),
                        None => p.message.clone(),
                    };
                    let id = id.clone();
                    post(move |a| a.op_progress(&id, text));
                })
            };
            let message = result.map_err(|e| plain_error(&e));
            // The game's folder may have changed even when the change failed halfway.
            let game = s
                .refresh_game(&id)
                .ok()
                .and_then(|_| s.game(&id).ok())
                .map(|g| glue::game_from_core(&g));
            post(move |a| a.op_finished(&id, Outcome { message, game }, play_after));
        });
    }

    fn set_notice(&mut self, gi: usize, kind: i32, text: String) {
        if self.screen == Screen::Game && self.page.game == gi {
            self.page.notice = Some((kind, text));
        }
    }

    fn op_progress(&mut self, id: &str, text: String) {
        if !self.busy.contains_key(id) {
            return;
        }
        if let Some(gi) = self.games.iter().position(|g| g.id == id) {
            self.set_notice(gi, 0, text.clone());
        }
        self.status = text;
        self.sync();
    }

    fn op_finished(&mut self, id: &str, outcome: Outcome, play_after: bool) {
        self.busy.remove(id);
        let Some(gi) = self.games.iter().position(|g| g.id == id) else {
            return self.sync();
        };
        if let Some(g) = outcome.game {
            self.games[gi] = g;
        }
        let ok = outcome.message.is_ok();
        let (kind, text) = match outcome.message {
            Ok(t) => (1, t),
            Err(t) => (2, t),
        };
        self.set_notice(gi, kind, text.clone());
        self.status = text;
        self.rebuild_visible();
        if self.screen == Screen::Game && self.page.game == gi {
            self.page.dirty = !ok && self.page.dirty;
            self.load_page();
        }
        if ok && play_after {
            self.play(gi);
        }
        self.sync_focus_after_change();
    }

    /// The default install for a game: newest stable, this machine's default FSR 4 source.
    fn install_default(&mut self, gi: usize, play: bool) {
        let Some(g) = self.games.get(gi) else { return };
        let req = default_request(&g.id, &self.opts);
        self.start_install(gi, req, play, "Installing");
    }

    /// The install the open page describes.
    fn install_page(&mut self, play: bool) {
        let gi = self.page.game;
        let Some(g) = self.games.get(gi) else { return };
        let req = self.page.request(&g.id, g.installed.as_deref(), &self.opts);
        let verb = match self.page_primary().as_str() {
            "Update to" => "Updating",
            "Apply changes" => "Applying",
            _ => "Installing",
        };
        self.start_install(gi, req, play, verb);
    }

    fn start_install(&mut self, gi: usize, req: InstallRequest, play: bool, verb: &str) {
        let name = self.games[gi].name.clone();
        let working = format!("{verb} OptiScaler in {name}...");
        self.run_op(gi, &working, play, move |s, progress| {
            let r = s.install(&req, progress, &CancelToken::new())?;
            let v = r
                .optiscaler_version
                .map(|v| format!("OptiScaler {v}"))
                .unwrap_or_else(|| "OptiScaler".into());
            let mut text = format!("{v} is on {name} ({} files written).", r.files_installed);
            if !r.notes.is_empty() {
                text.push(' ');
                text.push_str(&r.notes.join(" "));
            }
            Ok(text)
        });
    }

    fn repair(&mut self, gi: usize) {
        let Some(g) = self.games.get(gi) else { return };
        let req = self.page.request(&g.id, g.installed.as_deref(), &self.opts);
        let name = g.name.clone();
        let id = g.id.clone();
        self.run_op(
            gi,
            &format!("Repairing {name}..."),
            false,
            move |s, progress| {
                let summary = s.repair(&id)?;
                if summary.issues.is_empty() && !summary.recovered_incomplete_install {
                    return Ok(format!("Nothing to repair in {name}."));
                }
                // Missing or changed files are written again from the same install.
                s.install(&req, progress, &CancelToken::new())?;
                Ok(format!(
                    "Repaired {name}: {} file{} put back.",
                    summary.issues.len(),
                    if summary.issues.len() == 1 { "" } else { "s" }
                ))
            },
        );
    }

    fn play(&mut self, gi: usize) {
        let Some(g) = self.games.get(gi) else { return };
        let (id, name) = (g.id.clone(), g.name.clone());
        self.status = format!("Starting {name}...");
        self.sync();
        spawn(&self.session, move |s| {
            let text = match s.launch_game(&id) {
                Ok(_) => format!("Asked the launcher to start {name}."),
                Err(e) => plain_error(&e),
            };
            post(move |a| a.say(text));
        });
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
                let mut text = format!(
                    "OptiScaler removed from {name}. {} file{} put back.",
                    r.restored,
                    if r.restored == 1 { "" } else { "s" }
                );
                if !r.failed.is_empty() {
                    text.push_str(&format!(" Could not remove: {}.", r.failed.join(", ")));
                }
                if !r.missing_backups.is_empty() {
                    text.push_str(&format!(
                        " No backup was found for: {}.",
                        r.missing_backups.join(", ")
                    ));
                }
                Ok(text)
            },
        );
        self.page.dirty = false;
    }

    fn doctor(&mut self, gi: usize) {
        let Some(g) = self.games.get(gi) else { return };
        let (id, name) = (g.id.clone(), g.name.clone());
        self.status = format!("Checking {name}...");
        self.sync();
        spawn(&self.session, move |s| match s.doctor(&id) {
            Ok(report) => post(move |a| a.doctor_done(&id, report, true)),
            Err(e) => {
                let text = plain_error(&e);
                post(move |a| a.say(text));
            }
        });
    }

    fn doctor_done(&mut self, id: &str, report: DoctorReport, announce: bool) {
        let name = report.game.name.clone();
        if announce {
            let first = report
                .checks
                .iter()
                .find(|c| c.state != upscaler_core::session::CheckState::Ok);
            self.status = match first {
                None => format!("Doctor: {name} looks fine."),
                Some(c) => format!("Doctor: {}: {}", c.label, c.detail),
            };
        }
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
        let req = self.page.request(&g.id, g.installed.as_deref(), &self.opts);
        spawn(&self.session, move |s| {
            let info = s.game_info(&id).ok();
            let doctor = s.doctor(&id).ok();
            let preview = s.install_preview(&req).ok();
            post(move |a| a.page_loaded(seq, &id, info, doctor, preview));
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
        let req = self.page.request(&g.id, g.installed.as_deref(), &self.opts);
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
        self.page.info = info;
        self.page.doctor = doctor;
        if seq == self.page.seq {
            self.page.preview = preview;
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

    /// A batch of updates, one game after another on one worker thread.
    fn update_games(&mut self, list: Vec<usize>) {
        let list: Vec<(String, String)> = list
            .into_iter()
            .filter_map(|g| self.games.get(g))
            .filter(|g| !self.busy.contains_key(&g.id))
            .map(|g| (g.id.clone(), g.name.clone()))
            .collect();
        if list.is_empty() {
            return self.say("Nothing to update.".into());
        }
        for (id, _) in &list {
            self.busy.insert(id.clone(), "updating".into());
        }
        let total = list.len();
        self.status = format!(
            "Updating {total} game{}...",
            if total == 1 { "" } else { "s" }
        );
        self.sync();
        let opts = self.opts.clone();
        spawn(&self.session, move |s| {
            let mut done = 0;
            let mut failed: Vec<String> = Vec::new();
            for (n, (id, name)) in list.iter().enumerate() {
                let label = format!("Updating {} of {total}: {name}", n + 1);
                post({
                    let label = label.clone();
                    move |a| a.say(label)
                });
                let req = default_request(id, &opts);
                let shown = label.clone();
                let result = s.install(
                    &req,
                    &mut |p: &Progress| {
                        let t = format!("{shown} ({})", p.message.trim_end_matches('.'));
                        post(move |a| a.say(t));
                    },
                    &CancelToken::new(),
                );
                match result {
                    Ok(_) => done += 1,
                    Err(e) => failed.push(format!("{name}: {}", plain_error(&e))),
                }
                let game = s
                    .refresh_game(id)
                    .ok()
                    .and_then(|_| s.game(id).ok())
                    .map(|g| glue::game_from_core(&g));
                let id = id.clone();
                post(move |a| a.batch_step(&id, game));
            }
            let mut text = format!(
                "Updated {done} of {total} game{}.",
                if total == 1 { "" } else { "s" }
            );
            if !failed.is_empty() {
                text.push(' ');
                text.push_str(&failed.join(" "));
            }
            post(move |a| a.say(text));
        });
    }

    fn batch_step(&mut self, id: &str, game: Option<Game>) {
        self.busy.remove(id);
        if let (Some(gi), Some(g)) = (self.games.iter().position(|g| g.id == id), game) {
            self.games[gi] = g;
            self.checked.remove(&gi);
        }
        self.rebuild_visible();
        self.sync_focus_after_change();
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
            match self.status_of(g) {
                Status::Update | Status::Ready => self.install_default(g, play),
                _ => self.play(g),
            }
        }
    }

    fn run_menu(&mut self, k: Id) {
        let on_page = self.screen == Screen::Game;
        let g = self.menu.as_ref().map_or(self.selected, |m| m.game);
        self.menu = None;
        if on_page {
            self.focus = ids::GAME_DROP;
        }
        if g < self.games.len() {
            match (k, on_page) {
                (0, true) => self.run_primary(false),
                (1, true) => self.install_page(true),
                (0, false) => self.install_default(g, false),
                (1, false) => self.install_default(g, true),
                (2, _) => self.play(g),
                (3, _) => self.doctor(g),
                _ => self.remove(g),
            }
        }
        self.restore_after_menu();
        self.sync();
    }

    fn open_menu(&mut self, game: usize, row: usize) {
        self.menu = Some(MenuState { game, row });
        self.focus = self.layout().first();
        self.sync();
    }

    // ----- activation ------------------------------------------------------------------

    fn activate(&mut self, id: Id) {
        // Pop-up menu items.
        if (ids::MENU..ids::MENU + 8).contains(&id) {
            return self.run_menu(id - ids::MENU);
        }
        if self.menu.is_some() {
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
            ids::SEC_LIBRARY..=ids::SEC_DOCTOR => {
                self.set_section((id - ids::SEC_LIBRARY) as usize)
            }
            ids::VIEW_GALLERY => self.set_view(View::Gallery),
            ids::VIEW_GRID => self.set_view(View::Grid),
            ids::VIEW_LIST => self.set_view(View::List),
            ids::SETTINGS => self.open_settings(),
            ids::HERO_MAIN | ids::SIDE_MAIN => self.run_primary(false),
            ids::HERO_DROP | ids::SIDE_DROP => self.open_menu(sel, 0),
            ids::HERO_CUSTOMISE | ids::SIDE_INI => self.open_game(sel),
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
            ids::FILTER_NOUP => {
                self.hide_noup = !self.hide_noup;
                self.change(Change::HideNoUpscaler(self.hide_noup));
                self.rebuild_visible();
                self.sync_focus_after_change();
            }
            ids::UPDATE_ALL => {
                let list = self
                    .visible
                    .iter()
                    .copied()
                    .filter(|&g| self.status_of(g) == Status::Update)
                    .collect();
                self.update_games(list);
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
            ids::LIST_UPDATE => {
                let list = self
                    .visible
                    .iter()
                    .copied()
                    .filter(|g| self.checked.contains(g) && self.status_of(*g) == Status::Update)
                    .collect();
                self.update_games(list);
            }
            ids::DOCTOR_RUN => {
                self.status = "Checking this device and scanning again...".into();
                self.load_device_and_options();
                self.start_scan();
            }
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
                    2 => match self.status_of(g) {
                        Status::Update | Status::Ready => self.install_default(g, false),
                        _ => self.play(g),
                    },
                    _ => self.open_menu(g, pos),
                }
            }
            _ => {}
        }
    }

    fn activate_game(&mut self, id: Id) {
        let g = self.page.game;
        let mut changed = false;
        match id {
            ids::GAME_BACK => return self.leave_screen_and_sync(),
            ids::GAME_MAIN => return self.run_primary(false),
            ids::GAME_DROP => return self.open_menu(g, 0),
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
                    self.page.picked = Some(self.versions[v].version.clone());
                    self.page.ver_open = false;
                    self.focus = ids::VER_ROW;
                    changed = true;
                }
            }
            x if (ids::SOURCE..ids::SOURCE + 16).contains(&x) => {
                let i = (x - ids::SOURCE) as usize;
                if i < self.opts.sources.len() {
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

    /// Nukem's DLL cannot be downloaded; say so when the switch is turned on without it.
    fn note_unavailable_addon(&mut self, adv_index: usize) {
        use crate::page::AdvKind;
        if self.opts.adv[adv_index].kind == AdvKind::Nukem
            && self.page.adv[adv_index] == 1
            && !self.opts.nukem_cached
        {
            self.status =
                "Nukem's DLL has not been imported yet. Add it in Settings, Files you import."
                    .into();
        }
    }

    fn leave_screen_and_sync(&mut self) {
        self.leave_screen();
        self.sync();
    }

    fn run_swap_button(&mut self, k: Id) {
        let gi = self.page.game;
        let Some(info) = self.page.info.as_ref() else {
            return;
        };
        let rows = swap_rows(info, self.opts.fsr4_build.as_deref());
        let Some(row) = rows.get((k / 2) as usize) else {
            return;
        };
        let Some((_, action)) = (if k % 2 == 0 { &row.a } else { &row.b }).clone() else {
            return;
        };
        let Some(g) = self.games.get(gi) else { return };
        let (id, name) = (g.id.clone(), g.name.clone());
        let download = self.cfg.swap_repository_downloads;
        match action {
            SwapAction::Update(file) => {
                let working = format!("Updating {file} in {name}...");
                self.run_op(gi, &working, false, move |s, progress| {
                    let r = s.swap_dll(
                        &id,
                        &file,
                        "latest",
                        download,
                        progress,
                        &CancelToken::new(),
                    )?;
                    Ok(format!(
                        "{} is now {} ({}).",
                        r.file_name, r.version, r.source
                    ))
                });
            }
            SwapAction::Undo(file) => {
                let working = format!("Putting back {file} in {name}...");
                self.run_op(gi, &working, false, move |s, _| {
                    let r = s.undo_swap(&id, &file, false)?;
                    Ok(format!("{} is the game's own again.", r.file_name))
                });
            }
            SwapAction::Fsr4Apply(build) => {
                let working = format!("Setting up FSR 4 in {name}...");
                self.run_op(gi, &working, false, move |s, progress| {
                    s.fsr4_apply(&id, &build, progress, &CancelToken::new())?;
                    Ok(format!("FSR 4 is set up in {name}, without OptiScaler."))
                });
            }
            SwapAction::Fsr4Undo => {
                let working = format!("Putting back the game's FSR files in {name}...");
                self.run_op(gi, &working, false, move |s, _| {
                    s.fsr4_undo(&id, false)?;
                    Ok(format!("{name} has its own FSR files again."))
                });
            }
        }
    }

    // ----- settings ----------------------------------------------------------------------

    /// Applies a settings change to the app's copy now and to config.json in the background.
    fn change(&mut self, ch: Change) {
        ch.apply(&mut self.cfg);
        spawn(&self.session, move |s| {
            s.update_settings(|c| ch.apply(c));
        });
    }

    fn activate_settings(&mut self, id: Id) {
        match id {
            ids::SET_BACK => return self.leave_screen_and_sync(),
            x if (ids::SET_THEME..ids::SET_THEME + 3).contains(&x) => {
                self.change(Change::Theme(THEMES[(x - ids::SET_THEME) as usize].1));
                self.apply_look();
            }
            x if (ids::SET_SIZE..ids::SET_SIZE + 3).contains(&x) => {
                self.change(Change::TextSize(TEXT_SIZES[(x - ids::SET_SIZE) as usize].1));
                self.apply_look();
            }
            x if (ids::SET_NET..ids::SET_NET + 10).contains(&x) => {
                if let Some(name) = net_setting((x - ids::SET_NET) as usize) {
                    self.change(Change::Net(name, !net_value(&self.cfg, name)));
                }
            }
            ids::SET_PAD => self.change(Change::Pad(!self.cfg.gamepad_navigation)),
            x if (ids::SET_KEY..ids::SET_KEY + OVERLAY_KEYS.len() as Id).contains(&x) => {
                self.change(Change::OverlayKey(
                    OVERLAY_KEYS[(x - ids::SET_KEY) as usize].1,
                ));
            }
            ids::SET_UPDATE_NOW => {
                self.update_line = "Checking...".into();
                spawn(&self.session, |s| {
                    let info = s.app_update_check();
                    post(move |a| a.app_update_checked(Some(info), true));
                });
            }
            ids::SET_UPDATE_APPLY => self.apply_update(),
            ids::SET_PATH => self.editing = !self.editing,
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
            x if (ids::STORAGE..ids::STORAGE + 90).contains(&x) => {
                self.remove_storage((x - ids::STORAGE) as usize)
            }
            ids::SET_LOGS => {
                let dir = upscaler_core::logfile::log_directory();
                let _ = std::fs::create_dir_all(&dir);
                if upscaler_core::desktop::open_with_system(&dir.to_string_lossy()).is_err() {
                    self.status = format!("The log is in {}", dir.display());
                }
            }
            ids::SET_DONATE => {
                const DONATE: &str =
                    "https://github.com/solxii/upscaler-manager/blob/main/DONATE.md";
                if upscaler_core::desktop::open_with_system(DONATE).is_err() {
                    self.status = format!("Thank you. The ways to help are at {DONATE}");
                }
            }
            _ => {}
        }
        self.sync();
    }

    fn set_import_path(&mut self, p: String) {
        self.import_path = p;
        self.sync();
    }

    fn remove_storage(&mut self, i: usize) {
        let Some(entry) = self.storage.get(i).cloned() else {
            return;
        };
        if !entry.can_delete {
            return;
        }
        if self.armed != Some(i) {
            // A second press confirms: some of these are the only copy of a file you added.
            self.armed = Some(i);
            return;
        }
        self.armed = None;
        self.status = format!("Removing {}...", entry.label);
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
        self.import_result = text;
        self.storage_ready(list);
        // New files can change what the FSR 4 source list offers.
        self.load_device_and_options();
    }

    fn apply_update(&mut self) {
        if self.updating {
            return;
        }
        self.updating = true;
        self.update_line = "Updating. The app reopens by itself when it is done...".into();
        spawn(&self.session, |s| {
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
                self.update_line = e;
                self.sync();
            }
        }
    }

    pub fn set_search(&mut self, text: &str) {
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

    pub fn set_columns(&mut self, n: usize) {
        if n != self.cols && n > 0 {
            self.cols = n;
            self.sync();
        }
    }
}

/// An error as it is shown: the core writes them in plain words already.
fn plain_error(e: &SessionError) -> String {
    if e.is_cancelled() {
        "Cancelled.".to_string()
    } else if e.is_rate_limited() {
        "GitHub is limiting requests right now. Try again in a few minutes.".to_string()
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
        }
    }

    fn game_item(&self, gi: usize, pos: usize) -> GameItem {
        let g = &self.games[gi];
        let st = self.status_of(gi);
        let cover = self.covers.get(&g.id);
        GameItem {
            id: self.tile_id(pos),
            name: g.name.as_str().into(),
            short: g.short.as_str().into(),
            bg: rgb(g.bg),
            fg: rgb(g.fg),
            badge: st.label().into(),
            badge_kind: st.kind(),
            store: g.store.as_str().into(),
            runtime: g.runtime.as_str().into(),
            has: g.has_list.as_str().into(),
            opti: match (&g.installed, st, self.target()) {
                (Some(v), Status::Update, Some(t)) => format!("{v} \u{2192} {t}").into(),
                (Some(v), _, _) => v.as_str().into(),
                _ => "\u{2014}".into(),
            },
            fsr: g.fsr_from.as_str().into(),
            action: st.action().into(),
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
            let text = match (arrow, self.status_of(gi), self.target()) {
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

    /// The text of the default-install card: what a quick install writes on this device,
    /// since the core has no per-device recipe logic (see `Page`/`default_request`).
    fn recipe_texts(&self) -> (String, String) {
        let version = self.target.as_deref().unwrap_or("the newest stable");
        let source = self
            .opts
            .sources
            .get(self.opts.default_source)
            .map(|s| {
                if matches!(s.kind, SourceKind::OptiScaler) {
                    "OptiScaler\u{2019}s own FSR".to_string()
                } else {
                    format!("{} ({})", s.label, s.sub)
                }
            })
            .unwrap_or_default();
        let line =
            format!("OptiScaler {version} \u{B7} FSR 4 from {source} \u{B7} Default profile");
        let detail = match self.device.generation {
            Some(g) => format!(
                "What a quick install writes on {} ({}). Nothing is picked per game: change any of it on the game\u{2019}s page.",
                self.device.gpu,
                upscaler_core::gpu::describe(g)
            ),
            None => format!(
                "What a quick install writes on {}. Nothing is picked per game: change any of it on the game\u{2019}s page.",
                self.device.gpu
            ),
        };
        (line, detail)
    }

    fn swap_items(&self) -> Vec<SwapItem> {
        let Some(info) = &self.page.info else {
            return Vec::new();
        };
        swap_rows(info, self.opts.fsr4_build.as_deref())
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

    fn page_data(&self) -> PageData {
        let p = &self.page;
        let g = &self.games[p.game];
        let picked = self
            .picked_version()
            .unwrap_or_else(|| "latest stable".into());
        let entry = self
            .versions
            .iter()
            .find(|v| v.version.eq_ignore_ascii_case(&picked));
        let (ver_chan, ver_kind) = entry.map_or(("Stable", 1), |e| {
            (channel_label(e.channel), channel_kind(e.channel))
        });
        let chips: Vec<ChipItem> = ["All", "Stable", "Beta", "Nightly"]
            .iter()
            .enumerate()
            .map(|(i, l)| ChipItem {
                id: ids::CHIP + i as Id,
                label: (*l).into(),
                on: CHANNELS[i] == p.chan,
            })
            .collect();
        let versions: Vec<VersionItem> = p
            .shown_versions(&self.versions)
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
                if g.installed
                    .as_deref()
                    .is_some_and(|x| x.eq_ignore_ascii_case(&v.version))
                {
                    note.push("installed".into());
                }
                VersionItem {
                    id: ids::VERSION + i as Id,
                    chan: channel_label(v.channel).into(),
                    kind: channel_kind(v.channel),
                    name: v.version.as_str().into(),
                    note: note.join(" \u{B7} ").into(),
                    date: if v.downloaded {
                        "on this computer".into()
                    } else {
                        "".into()
                    },
                    picked: v.version.eq_ignore_ascii_case(&picked),
                }
            })
            .collect();
        let sources: Vec<SourceItem> = self
            .opts
            .sources
            .iter()
            .enumerate()
            .map(|(i, s)| SourceItem {
                id: ids::SOURCE + i as Id,
                label: s.label.as_str().into(),
                sub: s.sub.as_str().into(),
                picked: i == p.src,
            })
            .collect();
        let src = self.opts.sources.get(p.src);
        let shown = p.shown_adv(&self.opts);
        let adv: Vec<AdvItem> = shown
            .iter()
            .enumerate()
            .map(|(n, &i)| {
                let a = &self.opts.adv[i];
                let value = a.options.get(p.adv[i]).cloned().unwrap_or_default();
                let tone = match value.as_str() {
                    "On" => 1,
                    "Off" => 2,
                    _ => 0,
                };
                AdvItem {
                    id: ids::ADV + n as Id,
                    group: a.group.into(),
                    label: a.label.as_str().into(),
                    value: value.into(),
                    tone,
                }
            })
            .collect();
        let adv_summary = self.adv_summary();
        let mut checks: Vec<CheckItem> = match &p.doctor {
            Some(d) => d
                .checks
                .iter()
                .map(|c| CheckItem {
                    ok: c.state == upscaler_core::session::CheckState::Ok,
                    text: format!("{}: {}", c.label, c.detail).into(),
                })
                .collect(),
            None => vec![CheckItem {
                ok: true,
                text: "Checking this game...".into(),
            }],
        };
        checks.truncate(10);
        let (files, files_note) = self.files_card();
        let choice = p.choice(&self.opts);
        let mut upscaler_note = choice.note.to_string();
        if !p.show_fsr(&self.opts) {
            upscaler_note.push_str(" FSR 4 settings are hidden: they only matter when FSR runs.");
        }
        let swaps = self.swap_items();
        let (notice, notice_kind) = match &p.notice {
            Some((k, t)) => (t.as_str(), *k),
            None => ("", 0),
        };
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
                Some(v) => format!("OptiScaler {v} installed").into(),
                None => "OptiScaler not installed".into(),
            },
            ver_chan: ver_chan.into(),
            ver_kind,
            ver_name: picked.as_str().into(),
            ver_open: p.ver_open,
            chips: ModelRc::new(VecModel::from(chips)),
            versions: ModelRc::new(VecModel::from(versions)),
            upscaler: choice.label.into(),
            show_fsr: p.show_fsr(&self.opts),
            src_name: src
                .map(|s| format!("{} \u{B7} {}", s.label, s.sub))
                .unwrap_or_default()
                .into(),
            src_open: p.src_open,
            sources: ModelRc::new(VecModel::from(sources)),
            adv_open: p.adv_open,
            adv_summary: adv_summary.into(),
            adv: ModelRc::new(VecModel::from(adv)),
            primary: self.page_primary().into(),
            checks: ModelRc::new(VecModel::from(checks)),
            files: files.into(),
            files_note: files_note.into(),
            notice: notice.into(),
            notice_kind,
            busy: self.busy.contains_key(&g.id),
            upscaler_note: upscaler_note.into(),
            swaps: ModelRc::new(VecModel::from(swaps)),
            swaps_note: if self.cfg.swap_repository_downloads {
                "Swap a game's own DLL for a newer build. The game's file is backed up first and Undo puts it back.".into()
            } else {
                "Swap a game's own DLL for a newer build you already have. Downloads from the DLSS Swapper archive are off in Settings. Undo puts the game's file back.".into()
            },
        }
    }

    fn adv_summary(&self) -> String {
        use crate::page::AdvKind;
        let p = &self.page;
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
            note.push("Backed up first. Remove puts everything back.".to_string());
        }
        note.extend(pv.conflicts.iter().cloned());
        note.extend(pv.notes.iter().cloned());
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
        ui.set_update_count(self.update_count() as i32);
        ui.set_status(self.status.as_str().into());
        ui.set_device(DeviceInfo {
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
        ui.set_games(ModelRc::new(VecModel::from(items)));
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
            ui.set_hero_tags(ModelRc::new(VecModel::from(tags)));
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
                "No games found. Check Settings if a launcher is missing."
            } else {
                "No games match. Try another section or clear the search."
            }
            .into(),
        );
        let (recipe_line, recipe_detail) = self.recipe_texts();
        ui.set_recipe(Recipe {
            title: "Default install for this device".into(),
            line: recipe_line.as_str().into(),
            detail: recipe_detail.as_str().into(),
        });
        ui.set_update_ready(sel_ok && self.status_of(self.selected) == Status::Update);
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
        match &self.menu {
            Some(m) => {
                ui.set_menu(ModelRc::new(VecModel::from(
                    self.build_menu(m.game, on_page),
                )));
                ui.set_menu_row(m.row as i32);
            }
            None => ui.set_menu(ModelRc::new(VecModel::from(Vec::<MenuItem>::new()))),
        }
        ui.set_menu_open(self.menu.is_some());

        // Grid
        let sel_game = self.games.get(self.selected);
        ui.set_recipe_line(recipe_line.as_str().into());
        let default_source = self
            .opts
            .sources
            .get(self.opts.default_source)
            .map(|s| format!("{} \u{B7} {}", s.label, s.sub))
            .unwrap_or_default();
        let rows = [
            (
                "OptiScaler",
                match sel_game.and_then(|g| g.installed.as_deref()) {
                    Some(v) => format!("Installed {v}"),
                    None => format!("Stable {}", self.target().unwrap_or("(newest)")),
                },
            ),
            ("Upscaler", "Whatever OptiScaler picks".into()),
            ("FSR 4 from", default_source),
            ("FSR version", "Newest it can use".into()),
            (
                "Advanced",
                "Default profile \u{B7} nothing else changed".into(),
            ),
        ];
        ui.set_side_rows(ModelRc::new(VecModel::from(
            rows.map(|(l, v)| LabelValue {
                label: l.into(),
                value: v.into(),
            })
            .to_vec(),
        )));
        ui.set_doctor_line(
            match sel_game.map(|_| self.status_of(self.selected)) {
                Some(Status::Ready) => "Ready to install",
                Some(Status::Update) => "A newer OptiScaler is ready",
                Some(Status::Installed) => "OptiScaler is installed",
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
        let upd = self
            .visible
            .iter()
            .filter(|&&g| self.status_of(g) == Status::Update)
            .count();
        ui.set_update_all_label(format!("Update all ({upd})").into());
        ui.set_update_all_enabled(upd > 0);

        // List
        ui.set_sort_label(
            if self.sort_by_name {
                "Sort: name"
            } else {
                "Sort: needs attention first"
            }
            .into(),
        );
        let picked: Vec<usize> = self
            .visible
            .iter()
            .copied()
            .filter(|g| self.checked.contains(g))
            .collect();
        let upd_sel = picked
            .iter()
            .filter(|&&g| self.status_of(g) == Status::Update)
            .count();
        ui.set_selected_label(format!("{} selected", picked.len()).into());
        ui.set_update_label(format!("Update selected ({upd_sel})").into());
        ui.set_update_enabled(upd_sel > 0);

        if self.screen == Screen::Game && self.page.game < self.games.len() {
            ui.set_page(self.page_data());
        }

        // Settings
        ui.set_themes(choices(
            ids::SET_THEME,
            &THEMES.map(|t| t.0),
            self.theme_index(),
        ));
        ui.set_text_sizes(choices(
            ids::SET_SIZE,
            &TEXT_SIZES.map(|t| t.0),
            self.text_size_index(),
        ));
        ui.set_net(ModelRc::new(VecModel::from(self.net_rows())));
        let version = app_version();
        ui.set_update_text(
            format!(
                "You are on version {version}. {} New versions are offered here and never installed without you.",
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
        let key_now = self.cfg.menu_shortcut_key.as_deref();
        let key_on = OVERLAY_KEYS
            .iter()
            .position(|k| match (k.1, key_now) {
                (None, None) => true,
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                _ => false,
            })
            .unwrap_or(0);
        ui.set_overlay_keys(choices(ids::SET_KEY, &OVERLAY_KEYS.map(|k| k.0), key_on));
        ui.set_controllers(self.controllers_text().into());
        ui.set_version(version.into());
        ui.set_storage(ModelRc::new(VecModel::from(self.storage_items())));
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
        ui.set_import_result(self.import_result.as_str().into());
        ui.set_can_browse(self.can_browse);
        ui.set_doctor_lines(ModelRc::new(VecModel::from(
            self.device_lines
                .iter()
                .map(|s| SharedString::from(s.as_str()))
                .collect::<Vec<_>>(),
        )));
        ui.set_doctor_summary(
            "What the app found about this device. Per-game checks are on each game\u{2019}s page."
                .into(),
        );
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
            && !self.device_lines.is_empty()
    }
}

fn rgb(c: u32) -> Color {
    Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn choices(base: Id, labels: &[&str], on: usize) -> ModelRc<ChoiceItem> {
    ModelRc::new(VecModel::from(
        labels
            .iter()
            .enumerate()
            .map(|(i, l)| ChoiceItem {
                id: base + i as Id,
                label: (*l).into(),
                on: i == on,
            })
            .collect::<Vec<_>>(),
    ))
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
            assert_eq!(was, name != "SourceFsr4ShaderOverrides", "{name} default");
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
        Change::OverlayKey(Some("0x24")).apply(&mut c);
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
    fn the_version_is_a_real_version() {
        assert!(
            app_version()
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit())
        );
    }
}
