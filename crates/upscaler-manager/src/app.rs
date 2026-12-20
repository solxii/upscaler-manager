// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! UI state and behaviour. One `App` owns everything the window shows; Slint only draws it.
//! Mouse clicks, keys and the controller all end up in [`App::command`], so every way of
//! using the app behaves the same.
//!
//! The data behind it is sample data (`sample.rs`) until the core is plugged in.

use std::cell::RefCell;
use std::collections::HashSet;

use slint::{Color, ComponentHandle, ModelRc, SharedString, VecModel};
use upscaler_core::input::{GamepadAction, GamepadEvent, GamepadSource};

use crate::model::{Channel, Game, RECIPE_VERSION, Status, Version};
use crate::nav::{Dir, Id, Layout, ids};
use crate::sample;
use crate::{
    AdvItem, AppWindow, CheckItem, ChipItem, ChoiceItem, DeviceInfo, GameItem, LabelValue,
    MenuItem, Nav, NetItem, PageData, Recipe, SourceItem, TagItem, Theme, VersionItem,
};

const SAMPLE_NOTE: &str = " (sample)";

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

/// State of the game page.
struct Page {
    game: usize,
    ver_open: bool,
    chan: Option<Channel>,
    picked: usize,
    up: usize,
    src_open: bool,
    src: usize,
    adv_open: bool,
    adv: Vec<usize>,
    dirty: bool,
    doctor_ran: bool,
}

impl Page {
    fn new(game: usize, g: &Game, versions: &[Version]) -> Self {
        let picked = g
            .installed
            .as_deref()
            .and_then(|v| versions.iter().position(|x| x.name == v))
            .unwrap_or(sample::RECIPE_VERSION_INDEX);
        Page {
            game,
            ver_open: false,
            chan: None,
            picked,
            up: 1,
            src_open: false,
            src: sample::RECIPE_SOURCE,
            adv_open: false,
            adv: sample::ADVANCED.iter().map(|a| a.3).collect(),
            dirty: false,
            doctor_ran: false,
        }
    }

    fn show_fsr(&self) -> bool {
        self.up <= 1
    }

    /// Versions shown in the picker: filtered by channel, newest first, at most seven.
    fn shown_versions(&self, versions: &[Version]) -> Vec<usize> {
        versions
            .iter()
            .enumerate()
            .filter(|(_, v)| self.chan.is_none_or(|c| c == v.channel))
            .map(|(i, _)| i)
            .take(7)
            .collect()
    }

    /// Advanced rows that apply right now (FSR 4 rows hide when FSR does not run).
    fn shown_adv(&self) -> Vec<usize> {
        (0..sample::ADVANCED.len())
            .filter(|&i| self.show_fsr() || !sample::ADVANCED[i].4)
            .collect()
    }
}

struct Settings {
    theme: i32,
    text_size: usize,
    /// Update check at startup, online DLL archive, cover art.
    auto: [bool; 3],
}

const TEXT_SIZES: [(&str, f32); 3] = [("Small", 0.9), ("Default", 1.0), ("Large", 1.25)];

struct MenuState {
    game: usize,
    /// Position in the shown list (list view) so the pop-up sits under its row.
    row: usize,
    /// Which screen opened it, for placing it and for Back.
    owner: Id,
}

pub struct App {
    ui: slint::Weak<AppWindow>,
    games: Vec<Game>,
    versions: Vec<Version>,
    checked: HashSet<usize>,
    damaged: HashSet<usize>,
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
    menu: Option<MenuState>,
    cols: usize,
    page: Page,
    settings: Settings,
    status: String,
    source: Option<GamepadSource>,
}

const STORES: [&str; 4] = ["All stores", "Steam", "Heroic", "Lutris"];

impl App {
    pub fn new(ui: &AppWindow) -> Self {
        let games = sample::games();
        let versions = sample::versions();
        let checked = games
            .iter()
            .enumerate()
            .filter(|(_, g)| g.status() == Status::Update)
            .map(|(i, _)| i)
            .collect();
        let damaged = games
            .iter()
            .position(|g| g.name.starts_with("Elden Ring"))
            .into_iter()
            .collect();
        let page = Page::new(0, &games[0], &versions);
        let mut app = App {
            ui: ui.as_weak(),
            games,
            versions,
            checked,
            damaged,
            screen: Screen::Home,
            view: View::Gallery,
            section: 0,
            search: String::new(),
            store: 0,
            hide_anticheat: false,
            hide_noup: false,
            sort_by_name: false,
            visible: Vec::new(),
            selected: 0,
            focus: ids::HERO_MAIN,
            return_focus: ids::HERO_MAIN,
            editing: false,
            menu: None,
            cols: 5,
            page,
            settings: Settings {
                theme: 0,
                text_size: 1,
                auto: [true; 3],
            },
            status: sample::BATTERY.into(),
            source: None,
        };
        app.rebuild_visible();
        app.selected = app.visible.first().copied().unwrap_or(0);
        app.apply_look();
        app.sync();
        app
    }

    pub fn attach_gamepad(&mut self, source: GamepadSource) {
        self.source = Some(source);
        self.sync();
    }

    // ----- state helpers -------------------------------------------------------------

    fn rebuild_visible(&mut self) {
        let q = self.search.trim().to_lowercase();
        let mut v: Vec<usize> = (0..self.games.len())
            .filter(|&i| {
                let g = &self.games[i];
                let st = g.status();
                let section_ok = match self.section {
                    1 => g.installed.is_some(),
                    2 => st == Status::Update,
                    _ => true,
                };
                let store_ok = self.store == 0 || g.store_group() == STORES[self.store];
                section_ok
                    && store_ok
                    && !(self.hide_anticheat && st == Status::AntiCheat)
                    && !(self.hide_noup && st == Status::NoUpscaler)
                    && (q.is_empty() || g.name.to_lowercase().contains(&q))
            })
            .collect();
        if self.view == View::List {
            if self.sort_by_name {
                v.sort_by(|&a, &b| self.games[a].name.cmp(&self.games[b].name));
            } else {
                v.sort_by_key(|&i| self.games[i].status().rank());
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
        self.games
            .iter()
            .filter(|g| g.status() == Status::Update)
            .count()
    }

    // ----- menus and labels ----------------------------------------------------------

    /// Main button text for a game on the home screens.
    fn home_primary(&self, game: usize) -> String {
        match self.games[game].status() {
            Status::Update => match self.view {
                View::Gallery => "Update to recipe".into(),
                _ => format!("Update to {RECIPE_VERSION}"),
            },
            Status::Ready => "Install".into(),
            _ => "Play".into(),
        }
    }

    fn page_primary(&self) -> String {
        let g = &self.games[self.page.game];
        let target = self.versions[self.page.picked].name;
        match &g.installed {
            None => "Install".into(),
            Some(_) if self.damaged.contains(&self.page.game) => "Repair".into(),
            Some(v) if v != target => format!("Update to {target}"),
            Some(_) if self.page.dirty => "Apply changes".into(),
            Some(_) => "Play".into(),
        }
    }

    /// Menu rows. Ids are MENU + k: 0 main, 1 main and play, 2 play, 3 Doctor, 4 remove.
    fn build_menu(&self, game: usize, on_page: bool) -> Vec<MenuItem> {
        let g = &self.games[game];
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
                "Play" => (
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
            match g.status() {
                Status::Update => (
                    format!("Update to {RECIPE_VERSION}"),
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
        let can_install = g.has_upscaler && !g.anti_cheat;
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
            "Repair missing or changed files",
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
                if p.show_fsr() {
                    rows.push(vec![ids::SRC_ROW]);
                    if p.src_open {
                        rows.extend(
                            (0..sample::SOURCES.len()).map(|i| vec![ids::SOURCE + i as Id]),
                        );
                    }
                }
                rows.push(vec![ids::ADV_ROW]);
                if p.adv_open {
                    rows.extend((0..p.shown_adv().len()).map(|i| vec![ids::ADV + i as Id]));
                }
                l.regions = vec![rows, vec![vec![ids::GAME_MAIN, ids::GAME_DROP]]];
            }
            Screen::Settings => {
                let mut rows = vec![
                    vec![ids::SET_BACK],
                    (0..3).map(|i| ids::SET_THEME + i).collect(),
                    (0..3).map(|i| ids::SET_SIZE + i).collect(),
                ];
                rows.extend((0..3).map(|i| vec![ids::SET_NET + i]));
                rows.push(vec![ids::SET_UPDATE_NOW]);
                rows.push(vec![ids::SET_DONATE]);
                l.regions = vec![rows];
            }
        }
        l
    }

    // ----- input ---------------------------------------------------------------------

    pub fn key(&mut self, text: &str, shift: bool) {
        if let Some(c) = command_from_key(text, shift) {
            self.command(c);
        }
    }

    pub fn gamepad(&mut self, ev: GamepadEvent) {
        match ev {
            GamepadEvent::Input(i) if i.pressed => self.command(command_from_pad(i.action)),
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
    pub fn click(&mut self, id: Id) {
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
            if self.editing && id != ids::SEARCH {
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
            let order = [
                None,
                Some(Channel::Stable),
                Some(Channel::Beta),
                Some(Channel::Nightly),
            ];
            let cur = order.iter().position(|c| *c == self.page.chan).unwrap_or(0) as i32;
            self.page.chan = order[(cur + d).rem_euclid(4) as usize];
            self.page.ver_open = true;
            self.sync();
        } else if self.screen == Screen::Home && self.view != View::Gallery && self.menu.is_none() {
            self.store = ((self.store as i32 + d).rem_euclid(STORES.len() as i32)) as usize;
            self.rebuild_visible();
            self.sync_focus_after_change();
        }
    }

    fn open_settings(&mut self) {
        self.return_focus = self.focus;
        self.screen = Screen::Settings;
        self.menu = None;
        self.focus = ids::SET_BACK;
        self.sync();
    }

    fn open_game(&mut self, game: usize) {
        self.return_focus = self.focus;
        self.selected = game;
        self.page = Page::new(game, &self.games[game], &self.versions);
        self.screen = Screen::Game;
        self.menu = None;
        self.focus = ids::GAME_MAIN;
        self.status = "Choices you change here are written when you press the main button.".into();
        self.sync();
    }

    fn quick_install(&mut self) {
        match self.screen {
            Screen::Home if self.menu.is_none() => {
                let g = self.selected;
                match self.games[g].status() {
                    Status::Update | Status::Ready => self.install(g, false),
                    _ => self.say(format!("Nothing to install for {}.", self.games[g].name)),
                }
            }
            Screen::Game => {
                // X on the game page: go back to what the recipe picks.
                let g = self.page.game;
                self.page = Page::new(g, &self.games[g], &self.versions);
                self.page.picked = sample::RECIPE_VERSION_INDEX;
                self.say("Back to what the recipe picks for this device.".into());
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
        if self.screen != Screen::Settings {
            self.play(g);
        }
    }

    // ----- actions (sample behaviour) ---------------------------------------------------

    fn say(&mut self, s: String) {
        self.status = s;
        self.sync();
    }

    fn install(&mut self, g: usize, play: bool) {
        let ver = if self.screen == Screen::Game && self.page.game == g {
            self.versions[self.page.picked].name
        } else {
            RECIPE_VERSION
        };
        self.games[g].installed = Some(ver.into());
        self.damaged.remove(&g);
        self.checked.remove(&g);
        if self.screen == Screen::Game {
            self.page.dirty = false;
        }
        let msg = format!(
            "OptiScaler {ver} is on {}{SAMPLE_NOTE}.",
            self.games[g].name
        );
        if play {
            self.play(g);
            self.status = format!("{msg} Started the game.");
        } else {
            self.status = msg;
        }
        self.rebuild_visible();
        self.sync();
    }

    fn play(&mut self, g: usize) {
        self.status = format!("Starting {}{SAMPLE_NOTE}.", self.games[g].name);
        self.sync();
    }

    fn remove(&mut self, g: usize) {
        self.games[g].installed = None;
        self.damaged.remove(&g);
        self.checked.remove(&g);
        self.page.dirty = false;
        self.status = format!(
            "OptiScaler removed from {}. Every file it replaced is back{SAMPLE_NOTE}.",
            self.games[g].name
        );
        self.rebuild_visible();
        self.sync();
    }

    fn doctor(&mut self, g: usize) {
        if self.screen == Screen::Game {
            self.page.doctor_ran = true;
        }
        let name = self.games[g].name.clone();
        self.status = if self.damaged.contains(&g) {
            format!("Doctor: {name} is missing a file. Use Repair{SAMPLE_NOTE}.")
        } else {
            format!("Doctor: {name} looks fine{SAMPLE_NOTE}.")
        };
        self.sync();
    }

    /// The main button for the game that is selected (home) or open (page).
    fn run_primary(&mut self, play: bool) {
        if self.screen == Screen::Game {
            let g = self.page.game;
            if self.page_primary() == "Play" && !play {
                self.play(g);
            } else {
                self.install(g, play);
            }
        } else {
            let g = self.selected;
            match self.games[g].status() {
                Status::Update | Status::Ready => self.install(g, play),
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
        match k {
            0 => self.install(g, false),
            1 => self.install(g, true),
            2 => self.play(g),
            3 => self.doctor(g),
            _ => self.remove(g),
        }
        self.restore_after_menu();
        self.sync();
    }

    fn open_menu(&mut self, game: usize, row: usize, owner: Id) {
        self.menu = Some(MenuState { game, row, owner });
        self.focus = self.layout().first();
        self.sync();
    }

    fn update_games(&mut self, list: Vec<usize>) {
        let n = list.len();
        for g in list {
            self.games[g].installed = Some(RECIPE_VERSION.into());
            self.checked.remove(&g);
        }
        self.status = if n == 0 {
            "Nothing to update.".into()
        } else {
            format!(
                "Updated {n} game{}{SAMPLE_NOTE}.",
                if n == 1 { "" } else { "s" }
            )
        };
        self.rebuild_visible();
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
            ids::HERO_DROP => self.open_menu(sel, 0, id),
            ids::SIDE_DROP => self.open_menu(sel, 0, id),
            ids::HERO_CUSTOMISE | ids::SIDE_INI => {
                if id == ids::SIDE_INI {
                    self.say(format!(
                        "OptiScaler.ini editing is not connected yet{SAMPLE_NOTE}."
                    ));
                } else {
                    self.open_game(sel);
                }
            }
            ids::SEARCH => {
                self.editing = !self.editing;
                self.sync();
            }
            ids::FILTER_STORE => self.step_filter(1),
            ids::FILTER_ANTICHEAT => {
                self.hide_anticheat = !self.hide_anticheat;
                self.rebuild_visible();
                self.sync_focus_after_change();
            }
            ids::FILTER_NOUP => {
                self.hide_noup = !self.hide_noup;
                self.rebuild_visible();
                self.sync_focus_after_change();
            }
            ids::UPDATE_ALL => {
                let list = self
                    .visible
                    .iter()
                    .copied()
                    .filter(|&g| self.games[g].status() == Status::Update)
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
                    .filter(|g| {
                        self.checked.contains(g) && self.games[*g].status() == Status::Update
                    })
                    .collect();
                self.update_games(list);
            }
            ids::DOCTOR_RUN => self.say(format!("Checked this device: all fine{SAMPLE_NOTE}.")),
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
                    2 => match self.games[g].status() {
                        Status::Update | Status::Ready => self.install(g, false),
                        _ => self.play(g),
                    },
                    _ => self.open_menu(g, pos, x),
                }
            }
            _ => {}
        }
    }

    fn activate_game(&mut self, id: Id) {
        let g = self.page.game;
        match id {
            ids::GAME_BACK => self.leave_screen(),
            ids::GAME_MAIN => self.run_primary(false),
            ids::GAME_DROP => self.open_menu(g, 0, id),
            ids::VER_ROW => {
                self.page.ver_open = !self.page.ver_open;
                self.page.src_open = false;
            }
            ids::UP_PREV | ids::UP_NEXT => {
                let n = sample::UPSCALERS.len() as i32;
                let d = if id == ids::UP_PREV { -1 } else { 1 };
                self.page.up = ((self.page.up as i32 + d).rem_euclid(n)) as usize;
                self.page.src_open = false;
                self.page.dirty = true;
            }
            ids::SRC_ROW => self.page.src_open = !self.page.src_open,
            ids::ADV_ROW => self.page.adv_open = !self.page.adv_open,
            x if (ids::CHIP..ids::CHIP + 4).contains(&x) => {
                self.page.chan = [
                    None,
                    Some(Channel::Stable),
                    Some(Channel::Beta),
                    Some(Channel::Nightly),
                ][(x - ids::CHIP) as usize];
            }
            x if (ids::VERSION..ids::VERSION + 7).contains(&x) => {
                let shown = self.page.shown_versions(&self.versions);
                if let Some(&v) = shown.get((x - ids::VERSION) as usize) {
                    self.page.picked = v;
                    self.page.ver_open = false;
                    self.focus = ids::VER_ROW;
                }
            }
            x if (ids::SOURCE..ids::SOURCE + 6).contains(&x) => {
                self.page.src = (x - ids::SOURCE) as usize;
                self.page.src_open = false;
                self.page.dirty = true;
                self.focus = ids::SRC_ROW;
            }
            x if (ids::ADV..ids::ADV + 16).contains(&x) => {
                let shown = self.page.shown_adv();
                if let Some(&i) = shown.get((x - ids::ADV) as usize) {
                    let n = sample::ADVANCED[i].2.len();
                    self.page.adv[i] = (self.page.adv[i] + 1) % n;
                    self.page.dirty = true;
                }
            }
            _ => {}
        }
        self.sync();
    }

    fn activate_settings(&mut self, id: Id) {
        match id {
            ids::SET_BACK => self.leave_screen(),
            x if (ids::SET_THEME..ids::SET_THEME + 3).contains(&x) => {
                self.settings.theme = x - ids::SET_THEME;
                self.apply_look();
            }
            x if (ids::SET_SIZE..ids::SET_SIZE + 3).contains(&x) => {
                self.settings.text_size = (x - ids::SET_SIZE) as usize;
                self.apply_look();
            }
            x if (ids::SET_NET..ids::SET_NET + 3).contains(&x) => {
                let i = (x - ids::SET_NET) as usize;
                self.settings.auto[i] = !self.settings.auto[i];
            }
            ids::SET_UPDATE_NOW => {
                self.status = format!("Checking for updates is not connected yet{SAMPLE_NOTE}.");
            }
            ids::SET_DONATE => {
                self.status = "Thank you. This would open the support page in your browser.".into();
            }
            _ => {}
        }
        self.sync();
    }

    pub fn set_search(&mut self, text: &str) {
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

    // ----- pushing state to Slint ------------------------------------------------------

    fn apply_look(&self) {
        if let Some(ui) = self.ui.upgrade() {
            let t = ui.global::<Theme>();
            t.set_mode(self.settings.theme);
            t.set_user_scale(TEXT_SIZES[self.settings.text_size].1);
        }
    }

    fn game_item(&self, gi: usize, pos: usize) -> GameItem {
        let g = &self.games[gi];
        let st = g.status();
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
            opti: match (&g.installed, st) {
                (Some(v), Status::Update) => format!("{v} \u{2192} {RECIPE_VERSION}").into(),
                (Some(v), _) => v.as_str().into(),
                _ => "\u{2014}".into(),
            },
            fsr: g.fsr_from.as_str().into(),
            action: st.action().into(),
            checked: self.checked.contains(&gi),
            selected: gi == self.selected,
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
            let text = if arrow && g.status() == Status::Update {
                format!("OptiScaler {v} \u{2192} {RECIPE_VERSION}")
            } else {
                format!("OptiScaler {v}")
            };
            t.push(TagItem {
                text: text.into(),
                kind: 5,
            });
        }
        t
    }

    fn page_data(&self) -> PageData {
        let p = &self.page;
        let g = &self.games[p.game];
        let ver = &self.versions[p.picked];
        let chips: Vec<ChipItem> = ["All", "Stable", "Beta", "Nightly"]
            .iter()
            .enumerate()
            .map(|(i, l)| ChipItem {
                id: ids::CHIP + i as Id,
                label: (*l).into(),
                on: [
                    None,
                    Some(Channel::Stable),
                    Some(Channel::Beta),
                    Some(Channel::Nightly),
                ][i] == p.chan,
            })
            .collect();
        let versions: Vec<VersionItem> = p
            .shown_versions(&self.versions)
            .iter()
            .enumerate()
            .map(|(i, &vi)| {
                let v = &self.versions[vi];
                VersionItem {
                    id: ids::VERSION + i as Id,
                    chan: v.channel.label().into(),
                    kind: v.channel.kind(),
                    name: v.name.into(),
                    note: v.note.into(),
                    date: v.date.into(),
                    picked: vi == p.picked,
                }
            })
            .collect();
        let sources: Vec<SourceItem> = sample::SOURCES
            .iter()
            .enumerate()
            .map(|(i, (l, s))| SourceItem {
                id: ids::SOURCE + i as Id,
                label: (*l).into(),
                sub: (*s).into(),
                picked: i == p.src,
            })
            .collect();
        let shown = p.shown_adv();
        let adv: Vec<AdvItem> = shown
            .iter()
            .enumerate()
            .map(|(n, &i)| {
                let a = &sample::ADVANCED[i];
                let value = a.2[p.adv[i]];
                AdvItem {
                    id: ids::ADV + n as Id,
                    group: a.0.into(),
                    label: a.1.into(),
                    value: value.into(),
                    tone: match value {
                        "On" => 1,
                        "Off" => 2,
                        _ => 0,
                    },
                }
            })
            .collect();
        let addon_on = p.adv[3] == 1;
        let profile = sample::ADVANCED[6].2[p.adv[6]];
        let adv_summary = format!(
            "fakenvapi {} \u{B7} {profile} profile \u{B7} {} more at their defaults",
            if addon_on { "on" } else { "off" },
            shown.len().saturating_sub(2)
        );
        let mut checks: Vec<CheckItem> = sample::DOCTOR_CHECKS
            .iter()
            .map(|(ok, t)| CheckItem {
                ok: *ok,
                text: (*t).into(),
            })
            .collect();
        if self.damaged.contains(&p.game) {
            checks.push(CheckItem {
                ok: false,
                text: "OptiScaler.ini is missing. Repair puts it back".into(),
            });
        }
        if p.doctor_ran && !self.damaged.contains(&p.game) {
            checks.push(CheckItem {
                ok: true,
                text: "Checked just now: files match what was written".into(),
            });
        }
        let mut files =
            String::from("dxgi.dll \u{B7} OptiScaler.ini\namd_fidelityfx_upscaler_dx12.dll");
        if addon_on {
            files.push_str("\nnvapi64.dll");
        }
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
            subtitle: format!("{} \u{B7} DirectX 12", g.runtime).into(),
            installed_label: match &g.installed {
                Some(v) => format!("OptiScaler {v} installed").into(),
                None => "OptiScaler not installed".into(),
            },
            ver_chan: ver.channel.label().into(),
            ver_kind: ver.channel.kind(),
            ver_name: ver.name.into(),
            ver_open: p.ver_open,
            chips: ModelRc::new(VecModel::from(chips)),
            versions: ModelRc::new(VecModel::from(versions)),
            upscaler: sample::UPSCALERS[p.up].into(),
            show_fsr: p.show_fsr(),
            src_name: sample::SOURCE_TITLES[p.src].into(),
            src_open: p.src_open,
            sources: ModelRc::new(VecModel::from(sources)),
            adv_open: p.adv_open,
            adv_summary: adv_summary.into(),
            adv: ModelRc::new(VecModel::from(adv)),
            primary: self.page_primary().into(),
            checks: ModelRc::new(VecModel::from(checks)),
            files: files.into(),
            files_note: "Backed up first. Remove puts everything back.".into(),
        }
    }

    /// Push everything to the window. Called after every change; it does nothing in between,
    /// so an idle app does no work.
    pub fn sync(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        ui.global::<Nav>().set_focus_id(self.focus);
        ui.global::<Nav>().set_editing(self.editing);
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
            name: sample::DEVICE_NAME.into(),
            gpu: sample::DEVICE_GPU.into(),
            battery: sample::BATTERY.into(),
        });

        let items: Vec<GameItem> = self
            .visible
            .iter()
            .enumerate()
            .map(|(pos, &g)| self.game_item(g, pos))
            .collect();
        ui.set_games(ModelRc::new(VecModel::from(items)));
        if !self.visible.is_empty() {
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
        ui.set_found(
            if self.visible.len() == total {
                format!("{total} found \u{B7} Steam, Heroic, Lutris")
            } else {
                format!("{} of {total} shown", self.visible.len())
            }
            .into(),
        );
        ui.set_recipe(Recipe {
            title: "Recipe for this device".into(),
            line: sample::RECIPE_LINE.into(),
            detail: sample::RECIPE_DETAIL.into(),
        });
        ui.set_update_ready(self.games[self.selected].status() == Status::Update);
        ui.set_primary(self.home_primary(self.selected).into());
        ui.set_search_placeholder(format!("Search {total} games").into());
        if ui.get_search().as_str() != self.search {
            ui.set_search(self.search.as_str().into());
        }

        // Pop-up menu
        let on_page = self.screen == Screen::Game;
        match &self.menu {
            Some(m) => {
                ui.set_menu(ModelRc::new(VecModel::from(
                    self.build_menu(m.game, on_page),
                )));
                ui.set_menu_row(m.row as i32);
                let _ = m.owner;
            }
            None => ui.set_menu(ModelRc::new(VecModel::from(Vec::<MenuItem>::new()))),
        }
        ui.set_menu_open(self.menu.is_some());

        // Grid
        let sel = &self.games[self.selected];
        ui.set_recipe_line(sample::GRID_RECIPE_LINE.into());
        let rows = [
            (
                "OptiScaler",
                format!(
                    "Stable {}",
                    sel.installed.as_deref().unwrap_or(RECIPE_VERSION)
                ),
            ),
            ("Upscaler", "FSR 4".into()),
            ("FSR 4 from", "AMD driver files \u{B7} FSR 4.1.2".into()),
            ("FSR version", "Newest available".into()),
            ("Advanced", "fakenvapi on \u{B7} 5 more unchanged".into()),
        ];
        ui.set_side_rows(ModelRc::new(VecModel::from(
            rows.map(|(l, v)| LabelValue {
                label: l.into(),
                value: v.into(),
            })
            .to_vec(),
        )));
        ui.set_doctor_line(
            match sel.status() {
                Status::Ready => "Doctor: ready to install",
                Status::Update => "Doctor: ready to update",
                Status::Installed => "Doctor: all files match",
                Status::AntiCheat => "Doctor: anti-cheat found, installing is not advised",
                Status::NoUpscaler => "Doctor: no upscaler in this game",
            }
            .into(),
        );
        ui.set_driver_line("Driver files imported Dec 12 \u{B7} FSR 4.1.2".into());
        ui.set_store_label(STORES[self.store].into());
        ui.set_hide_anticheat(self.hide_anticheat);
        ui.set_hide_noup(self.hide_noup);
        let upd = self
            .visible
            .iter()
            .filter(|&&g| self.games[g].status() == Status::Update)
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
            .filter(|&&g| self.games[g].status() == Status::Update)
            .count();
        ui.set_selected_label(format!("{} selected", picked.len()).into());
        ui.set_update_label(format!("Update selected ({upd_sel})").into());
        ui.set_update_enabled(upd_sel > 0);

        if self.screen == Screen::Game {
            ui.set_page(self.page_data());
        }

        // Settings
        ui.set_themes(choices(
            ids::SET_THEME,
            &["System", "Light", "Dark"],
            self.settings.theme as usize,
        ));
        ui.set_text_sizes(choices(
            ids::SET_SIZE,
            &["Small", "Default", "Large"],
            self.settings.text_size,
        ));
        ui.set_net(ModelRc::new(VecModel::from(self.net_rows())));
        ui.set_update_text(
            format!(
                "You are on version {}. New versions are offered here and never installed without you.",
                env!("CARGO_PKG_VERSION")
            )
            .into(),
        );
        ui.set_controllers(self.controllers_text().into());
        ui.set_version(env!("CARGO_PKG_VERSION").into());
        ui.set_doctor_lines(ModelRc::new(VecModel::from(
            sample::DEVICE_CHECKS
                .iter()
                .map(|s| SharedString::from(*s))
                .collect::<Vec<_>>(),
        )));
        ui.set_doctor_summary("What the app found about this device.".into());
    }

    fn net_rows(&self) -> Vec<NetItem> {
        let a = self.settings.auto;
        let row = |i: usize, host: &str, purpose: &str, when: &str, auto: bool| NetItem {
            id: if auto { ids::SET_NET + i as Id } else { -1 },
            host: host.into(),
            purpose: purpose.into(),
            when: when.into(),
            automatic: auto,
            on: auto && a[i.min(2)],
        };
        vec![
            row(
                0,
                "api.github.com \u{B7} github.com",
                "OptiScaler, add-ons and app updates",
                "Looks for a new version of this app at startup. Downloads start when you press install.",
                true,
            ),
            row(
                1,
                "beeradmoore.github.io",
                "DLSS Swapper archive: old DLSS, FSR and XeSS versions",
                "When you pick a version that is not on your disk. Every download is checked against the archive\u{2019}s checksums.",
                true,
            ),
            row(
                2,
                "cdn.cloudflare.steamstatic.com",
                "Steam image server: cover art",
                "When the library opens, for the games you have.",
                true,
            ),
            row(
                3,
                "github.com (Agustinm28/OptiScaler-Extras)",
                "FSR 4 INT8 community builds for cards without FSR 4",
                "When you choose that build as the FSR 4 source and install.",
                false,
            ),
        ]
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
        self.settings.theme = mode;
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
/// controller thread) go through here on the UI thread.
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
    fn pad_actions_map_to_commands() {
        assert_eq!(command_from_pad(GamepadAction::Accept), Command::Activate);
        assert_eq!(command_from_pad(GamepadAction::Cancel), Command::Back);
        assert_eq!(
            command_from_pad(GamepadAction::NextSection),
            Command::NextSection
        );
    }

    #[test]
    fn sample_has_every_status() {
        let g = sample::games();
        for s in [
            Status::Update,
            Status::Installed,
            Status::Ready,
            Status::NoUpscaler,
            Status::AntiCheat,
        ] {
            assert!(g.iter().any(|x| x.status() == s), "{s:?}");
        }
        assert_eq!(g.len(), 14);
    }

    #[test]
    fn versions_are_newest_first_and_filter_by_channel() {
        let v = sample::versions();
        let games = sample::games();
        let mut p = Page::new(0, &games[0], &v);
        assert_eq!(p.shown_versions(&v).len(), 7);
        p.chan = Some(Channel::Beta);
        assert!(
            p.shown_versions(&v)
                .iter()
                .all(|&i| v[i].channel == Channel::Beta)
        );
        assert_eq!(v[sample::RECIPE_VERSION_INDEX].name, RECIPE_VERSION);
    }

    #[test]
    fn fsr_rows_hide_when_fsr_does_not_run() {
        let v = sample::versions();
        let games = sample::games();
        let mut p = Page::new(0, &games[0], &v);
        assert!(p.show_fsr());
        let with = p.shown_adv().len();
        p.up = 2; // XeSS
        assert!(!p.show_fsr());
        assert_eq!(p.shown_adv().len(), with - 3);
        p.up = 0; // Whatever OptiScaler picks counts as FSR
        assert!(p.show_fsr());
    }
}
