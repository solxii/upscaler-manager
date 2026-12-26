// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Focus movement for the whole app. Controller, keyboard and mouse all use it.
//!
//! Every control that can be used has a number (its focus id). A screen describes itself as
//! a [`Layout`]: a top bar row plus side-by-side regions made of rows of ids. Moving the
//! D-pad is then a plain lookup, which also makes it easy to test without a window.

pub type Id = i32;

/// Ids of the controls that never change. Keep in step with `ui/ids.slint` (a test checks).
pub mod ids {
    use super::Id;
    pub const SEC_LIBRARY: Id = 1;
    // 2 was the Installed tab and 3 the Updates tab; both are now filters in the filter bar.
    // 4 was the Doctor tab; device checks are in Settings, game checks on each game.
    pub const VIEW_GALLERY: Id = 5;
    pub const VIEW_GRID: Id = 6;
    pub const VIEW_LIST: Id = 7;
    pub const SETTINGS: Id = 8;
    pub const SEC_RECIPES: Id = 9;
    pub const HERO_MAIN: Id = 100;
    pub const HERO_DROP: Id = 101;
    pub const HERO_CUSTOMISE: Id = 102;
    /// Stops a running download on the gallery hero.
    pub const HERO_CANCEL: Id = 103;
    /// The recipe selector on the gallery hero.
    pub const HERO_RECIPE: Id = 104;
    pub const SEARCH: Id = 200;
    pub const FILTER_STORE: Id = 201;
    pub const FILTER_ANTICHEAT: Id = 202;
    pub const FILTER_NOUP: Id = 203;
    // 204 was Update all in the grid; bulk actions are in the list view only.
    /// The "More filters" button that opens the filters which did not fit in the row.
    pub const FILTER_MORE: Id = 207;
    pub const FILTER_INSTALLED: Id = 205;
    pub const FILTER_UPDATES: Id = 206;
    pub const LIST_SORT: Id = 210;
    pub const LIST_SELECTED: Id = 211;
    pub const LIST_UPDATE: Id = 212;
    /// Grid side panel fields: SIDE_FIELD + 0..5.
    pub const SIDE_FIELD: Id = 310;
    pub const SIDE_MAIN: Id = 320;
    pub const SIDE_DROP: Id = 321;
    pub const SIDE_INI: Id = 322;
    /// Stops a running download in the grid side panel.
    pub const SIDE_CANCEL: Id = 323;
    /// The recipe selector in the grid side panel.
    pub const SIDE_RECIPE: Id = 324;
    /// Recipes in an open recipe selector: RECIPE_PICK + 0..6.
    pub const RECIPE_PICK: Id = 350;
    /// The banner on a game that shows what the last change did: its action, Details, Dismiss.
    pub const RESULT_ACTION: Id = 340;
    pub const RESULT_DETAILS: Id = 341;
    pub const RESULT_DISMISS: Id = 342;
    /// The toast's View button, and a click on the toast itself (never focused).
    pub const TOAST_VIEW: Id = 343;
    pub const TOAST_CLOSE: Id = 344;
    pub const RESULT_CHOOSE: Id = 345;
    pub const GAME_BACK: Id = 390;
    pub const GAME_RESET: Id = 391;
    /// The recipe selector at the top of the game page's install settings.
    pub const GAME_RECIPE: Id = 392;
    pub const VER_ROW: Id = 400;
    /// Channel chips: CHIP + 0..4 (All, Stable, Beta, Nightly).
    pub const CHIP: Id = 401;
    /// Version list items: VERSION + 0..7.
    pub const VERSION: Id = 410;
    pub const UP_PREV: Id = 421;
    pub const UP_NEXT: Id = 422;
    pub const SRC_ROW: Id = 430;
    /// "Several builds, switchable in-game", under the FSR 4 list.
    pub const OMNI_TOGGLE: Id = 423;
    // 431 to 449 were the FSR 4 source items; they moved to SOURCE so the list can be longer.
    pub const ADV_ROW: Id = 450;
    /// FSR 4 source items, single or several: SOURCE + 0..40.
    pub const SOURCE: Id = 950;
    /// Advanced rows: ADV + 0..
    pub const ADV: Id = 460;
    pub const GAME_MAIN: Id = 500;
    pub const GAME_DROP: Id = 501;
    /// Stops a running download on the game page.
    pub const OP_CANCEL: Id = 505;
    /// Pop-up menu items: MENU + 0..6.
    pub const MENU: Id = 510;
    pub const SET_BACK: Id = 600;
    /// Settings sections: SET_TAB + 0..4 (General, OptiScaler, Network, About).
    pub const SET_TAB: Id = 660;
    /// Lines of "This device": SET_CHECK + 0..8.
    pub const SET_CHECK: Id = 690;
    /// Colour choices: SET_THEME + 0..3.
    pub const SET_THEME: Id = 601;
    /// Text size choices: SET_SIZE + 0..3.
    pub const SET_SIZE: Id = 604;
    /// Update channel choices: SET_CHANNEL + 0..2 (Stable, Testing).
    pub const SET_CHANNEL: Id = 607;
    /// Network switches: SET_NET + 0..9.
    pub const SET_NET: Id = 610;
    pub const SET_UPDATE_NOW: Id = 620;
    pub const SET_DONATE: Id = 621;
    pub const SET_UPDATE_APPLY: Id = 622;
    pub const SET_LOGS: Id = 623;
    pub const SET_WELCOME: Id = 624;
    pub const SET_UNUSED: Id = 625;
    pub const SET_PAD: Id = 630;
    /// The Animations switch.
    pub const SET_ANIMATIONS: Id = 632;
    /// The games block: scan again, the folder path, Browse, Add.
    pub const SET_SCAN: Id = 626;
    pub const SET_FOLDER_PATH: Id = 627;
    pub const SET_FOLDER_BROWSE: Id = 628;
    pub const SET_FOLDER_ADD: Id = 629;
    /// "Scan again" where the library is empty.
    pub const EMPTY_SCAN: Id = 631;
    /// The player's game folders: SET_FOLDER + 0..FOLDER_ROWS.
    pub const SET_FOLDER: Id = 760;
    /// Recipe cards in the Recipes section: RCP + 0..7.
    pub const RCP: Id = 670;
    pub const RCP_NEW: Id = 677;
    pub const RCP_NAME: Id = 680;
    pub const RCP_DEFAULT: Id = 681;
    pub const RCP_DELETE: Id = 682;
    pub const RCP_DUP: Id = 683;
    pub const WELCOME_PAD: Id = 710;
    pub const WELCOME_GO: Id = 711;
    pub const WELCOME_BACK: Id = 712;
    pub const WELCOME_SKIP: Id = 713;
    /// The setup's choices: text size + 0..3, menu key + 0..6, version + 0..3,
    /// upscaler + 0..8.
    pub const WELCOME_SIZE: Id = 540;
    pub const WELCOME_KEY: Id = 544;
    pub const WELCOME_VERSION: Id = 552;
    pub const WELCOME_UPSCALER: Id = 556;
    /// The install confirmation in the list view.
    pub const BULK_SETUP: Id = 720;
    pub const BULK_CUSTOM: Id = 721;
    pub const BULK_CANCEL: Id = 722;
    pub const BULK_GO: Id = 723;
    /// Stops a running batch (on the strip above the games).
    pub const BULK_STOP: Id = 724;
    /// The list of how each game of a batch went.
    pub const RESULTS_CLOSE: Id = 745;
    /// The small yes-or-no dialog.
    pub const CONFIRM_CANCEL: Id = 740;
    pub const CONFIRM_GO: Id = 741;
    /// The top bar menu that offers an app update: Update, Hide this notice, Settings.
    pub const APP_MENU_UPDATE: Id = 750;
    pub const APP_MENU_HIDE: Id = 751;
    pub const APP_MENU_SETTINGS: Id = 752;
    /// Recipes in the confirmation's picker: BULK_PICK + 0..7.
    pub const BULK_PICK: Id = 730;
    /// "Each game's own recipe" in the confirmation's picker.
    pub const BULK_PICK_OWN: Id = 737;
    /// Overlay key choices: SET_KEY + 0..9.
    pub const SET_KEY: Id = 640;
    /// Import buttons: SET_IMPORT + 0..5 (AMD driver files, Nukem, custom DLLs, swap DLLs, ini).
    pub const SET_IMPORT: Id = 650;
    pub const SET_PATH: Id = 656;
    pub const SET_BROWSE: Id = 657;
    /// Storage remove buttons: STORAGE + 0..90.
    pub const STORAGE: Id = 800;
    /// Upscaler files buttons on the game page: SWAP + 2 * row (+ 1 for the second button).
    pub const SWAP: Id = 900;
    /// Gallery and grid tiles: TILE + position in the shown list.
    pub const TILE: Id = 1000;
    /// List rows: LIST_ROW + 4 * position + column (0 tick, 1 open, 2 action, 3 more).
    pub const LIST_ROW: Id = 2000;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

/// What can be focused on the current screen.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layout {
    /// Top bar, left to right. Empty on screens without one.
    pub top: Vec<Id>,
    /// Where Up from the first row of a region lands.
    pub top_hint: Id,
    /// Regions left to right; each is rows top to bottom; each row is ids left to right.
    pub regions: Vec<Vec<Vec<Id>>>,
    /// An open pop-up menu: only these rows can be reached.
    pub modal: Option<Vec<Vec<Id>>>,
    /// Where focus starts when the screen opens, when that is not the first control.
    pub start: Option<Id>,
}

enum Spot {
    Top(usize),
    Cell(usize, usize, usize),
}

impl Layout {
    fn find(&self, id: Id) -> Option<Spot> {
        if let Some(x) = self.top.iter().position(|&i| i == id) {
            return Some(Spot::Top(x));
        }
        for (r, rows) in self.regions.iter().enumerate() {
            for (y, row) in rows.iter().enumerate() {
                if let Some(x) = row.iter().position(|&i| i == id) {
                    return Some(Spot::Cell(r, y, x));
                }
            }
        }
        None
    }

    /// The control to focus when the screen opens.
    pub fn first(&self) -> Id {
        if let Some(m) = &self.modal {
            return m.first().and_then(|r| r.first()).copied().unwrap_or(0);
        }
        if let Some(s) = self.start.filter(|&s| self.find(s).is_some()) {
            return s;
        }
        self.regions
            .first()
            .and_then(|r| r.first())
            .and_then(|r| r.first())
            .copied()
            .or_else(|| self.top.first().copied())
            .unwrap_or(0)
    }

    pub fn contains(&self, id: Id) -> bool {
        match &self.modal {
            Some(m) => m.iter().any(|r| r.contains(&id)),
            None => self.find(id).is_some(),
        }
    }

    /// Every id in reading order (used for Tab).
    pub fn order(&self) -> Vec<Id> {
        if let Some(m) = &self.modal {
            return m.iter().flatten().copied().collect();
        }
        let mut v = self.top.clone();
        for reg in &self.regions {
            for row in reg {
                v.extend(row.iter().copied());
            }
        }
        v
    }

    /// Next or previous control in reading order, wrapping round.
    pub fn step_linear(&self, cur: Id, forward: bool) -> Id {
        let o = self.order();
        if o.is_empty() {
            return cur;
        }
        match o.iter().position(|&i| i == cur) {
            None => o[0],
            Some(p) => {
                let n = o.len();
                o[if forward {
                    (p + 1) % n
                } else {
                    (p + n - 1) % n
                }]
            }
        }
    }

    /// Where the focus goes when `dir` is pressed on `cur`. Stays put at the edges.
    pub fn step(&self, cur: Id, dir: Dir) -> Id {
        if let Some(m) = &self.modal {
            return Self::step_rows(m, cur, dir).unwrap_or(cur);
        }
        let Some(spot) = self.find(cur) else {
            return self.first();
        };
        match spot {
            Spot::Top(x) => match dir {
                Dir::Left => self.top[x.saturating_sub(1)],
                Dir::Right => self.top[(x + 1).min(self.top.len() - 1)],
                Dir::Up => cur,
                Dir::Down => self.first_below_top(),
            },
            Spot::Cell(r, y, x) => {
                let rows = &self.regions[r];
                match dir {
                    Dir::Left => {
                        if x > 0 {
                            rows[y][x - 1]
                        } else if r > 0 {
                            // With no top bar (a game page) the side column is at the bottom:
                            // its neighbour is the content's last row.
                            let row = if self.top.is_empty() { usize::MAX } else { y };
                            self.enter_region(r - 1, row, false).unwrap_or(cur)
                        } else {
                            cur
                        }
                    }
                    Dir::Right => {
                        if x + 1 < rows[y].len() {
                            rows[y][x + 1]
                        } else if r + 1 < self.regions.len() {
                            self.enter_region(r + 1, y, true).unwrap_or(cur)
                        } else {
                            cur
                        }
                    }
                    Dir::Up => {
                        if y > 0 {
                            let up = &rows[y - 1];
                            up[x.min(up.len() - 1)]
                        } else if self.top.is_empty() {
                            // From the top of the side column: the content's last row.
                            r.checked_sub(1)
                                .and_then(|p| self.enter_region(p, usize::MAX, false))
                                .unwrap_or(cur)
                        } else if self.top.contains(&self.top_hint) {
                            self.top_hint
                        } else {
                            self.top[0]
                        }
                    }
                    Dir::Down => {
                        if y + 1 < rows.len() {
                            let dn = &rows[y + 1];
                            dn[x.min(dn.len() - 1)]
                        } else {
                            cur
                        }
                    }
                }
            }
        }
    }

    fn first_below_top(&self) -> Id {
        self.regions
            .first()
            .and_then(|r| r.first())
            .and_then(|r| r.first())
            .copied()
            .unwrap_or_else(|| self.top.first().copied().unwrap_or(0))
    }

    fn enter_region(&self, r: usize, row: usize, from_left: bool) -> Option<Id> {
        let rows = &self.regions[r];
        let y = row.min(rows.len().checked_sub(1)?);
        let line = rows.get(y)?;
        if from_left {
            line.first().copied()
        } else {
            line.last().copied()
        }
    }

    fn step_rows(rows: &[Vec<Id>], cur: Id, dir: Dir) -> Option<Id> {
        let (y, x) = rows
            .iter()
            .enumerate()
            .find_map(|(y, r)| r.iter().position(|&i| i == cur).map(|x| (y, x)))?;
        match dir {
            Dir::Up if y > 0 => Some(rows[y - 1][x.min(rows[y - 1].len() - 1)]),
            Dir::Down if y + 1 < rows.len() => Some(rows[y + 1][x.min(rows[y + 1].len() - 1)]),
            Dir::Left if x > 0 => Some(rows[y][x - 1]),
            Dir::Right if x + 1 < rows[y].len() => Some(rows[y][x + 1]),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Layout {
        Layout {
            top: vec![1, 2, 3],
            top_hint: 2,
            regions: vec![
                vec![vec![10, 11], vec![20, 21, 22], vec![30]],
                vec![vec![100], vec![101, 102]],
            ],
            modal: None,
            start: None,
        }
    }

    #[test]
    fn the_side_column_of_a_page_without_a_top_bar_reaches_the_content() {
        // A game page: the content's rows, then the main button and its menu at the bottom.
        let l = Layout {
            regions: vec![
                vec![vec![1], vec![2], vec![3, 4]],
                vec![vec![100, 101], vec![102]],
            ],
            ..Layout::default()
        };
        assert_eq!(l.step(100, Dir::Up), 4);
        assert_eq!(l.step(100, Dir::Left), 4);
        assert_eq!(l.step(102, Dir::Left), 4);
        assert_eq!(l.step(1, Dir::Right), 100);
        assert_eq!(l.step(1, Dir::Up), 1);
    }

    #[test]
    fn moves_inside_a_region() {
        let l = grid();
        assert_eq!(l.step(20, Dir::Right), 21);
        assert_eq!(
            l.step(22, Dir::Up),
            11,
            "column is clamped to the shorter row"
        );
        assert_eq!(l.step(21, Dir::Down), 30);
        assert_eq!(l.step(30, Dir::Down), 30, "stops at the bottom");
    }

    #[test]
    fn crosses_between_regions() {
        let l = grid();
        assert_eq!(l.step(22, Dir::Right), 101);
        assert_eq!(l.step(101, Dir::Left), 22);
        assert_eq!(l.step(10, Dir::Left), 10);
        assert_eq!(l.step(102, Dir::Right), 102);
    }

    #[test]
    fn top_bar_and_back_down() {
        let l = grid();
        assert_eq!(l.step(10, Dir::Up), 2);
        assert_eq!(l.step(2, Dir::Down), 10);
        assert_eq!(l.step(1, Dir::Left), 1);
        assert_eq!(l.step(3, Dir::Right), 3);
    }

    #[test]
    fn modal_traps_focus() {
        let mut l = grid();
        l.modal = Some(vec![vec![900], vec![901], vec![902]]);
        assert_eq!(l.step(900, Dir::Down), 901);
        assert_eq!(l.step(900, Dir::Up), 900);
        assert_eq!(l.step(902, Dir::Left), 902);
        assert_eq!(l.first(), 900);
        assert!(!l.contains(10));
    }

    #[test]
    fn tab_wraps() {
        let l = grid();
        assert_eq!(l.step_linear(102, true), 1);
        assert_eq!(l.step_linear(1, false), 102);
        assert_eq!(l.step_linear(999, true), 1);
    }

    #[test]
    fn unknown_focus_recovers() {
        assert_eq!(grid().step(555, Dir::Down), 10);
    }

    #[test]
    fn ids_match_the_slint_file() {
        let src = include_str!("../ui/ids.slint");
        let mut found = std::collections::HashMap::new();
        for line in src.lines() {
            if let Some(rest) = line.trim().strip_prefix("out property <int> ") {
                let (name, val) = rest.split_once(':').unwrap();
                let val: Id = val.trim().trim_end_matches(';').parse().unwrap();
                found.insert(name.trim().replace('-', "_").to_uppercase(), val);
            }
        }
        let expect: &[(&str, Id)] = &[
            ("SEC_LIBRARY", ids::SEC_LIBRARY),
            ("SEC_RECIPES", ids::SEC_RECIPES),
            ("VIEW_GALLERY", ids::VIEW_GALLERY),
            ("VIEW_GRID", ids::VIEW_GRID),
            ("VIEW_LIST", ids::VIEW_LIST),
            ("SETTINGS", ids::SETTINGS),
            ("HERO_MAIN", ids::HERO_MAIN),
            ("HERO_DROP", ids::HERO_DROP),
            ("HERO_CUSTOMISE", ids::HERO_CUSTOMISE),
            ("HERO_CANCEL", ids::HERO_CANCEL),
            ("SEARCH", ids::SEARCH),
            ("FILTER_STORE", ids::FILTER_STORE),
            ("FILTER_ANTICHEAT", ids::FILTER_ANTICHEAT),
            ("FILTER_INSTALLED", ids::FILTER_INSTALLED),
            ("FILTER_UPDATES", ids::FILTER_UPDATES),
            ("FILTER_NOUP", ids::FILTER_NOUP),
            ("FILTER_MORE", ids::FILTER_MORE),
            ("HERO_RECIPE", ids::HERO_RECIPE),
            ("SIDE_RECIPE", ids::SIDE_RECIPE),
            ("GAME_RECIPE", ids::GAME_RECIPE),
            ("LIST_SORT", ids::LIST_SORT),
            ("LIST_SELECTED", ids::LIST_SELECTED),
            ("LIST_UPDATE", ids::LIST_UPDATE),
            ("SIDE_MAIN", ids::SIDE_MAIN),
            ("SIDE_DROP", ids::SIDE_DROP),
            ("SIDE_INI", ids::SIDE_INI),
            ("SIDE_CANCEL", ids::SIDE_CANCEL),
            ("RESULT_ACTION", ids::RESULT_ACTION),
            ("RESULT_DETAILS", ids::RESULT_DETAILS),
            ("RESULT_DISMISS", ids::RESULT_DISMISS),
            ("TOAST_VIEW", ids::TOAST_VIEW),
            ("TOAST_CLOSE", ids::TOAST_CLOSE),
            ("RESULT_CHOOSE", ids::RESULT_CHOOSE),
            ("RESULTS_CLOSE", ids::RESULTS_CLOSE),
            ("GAME_BACK", ids::GAME_BACK),
            ("GAME_RESET", ids::GAME_RESET),
            ("VER_ROW", ids::VER_ROW),
            ("UP_PREV", ids::UP_PREV),
            ("UP_NEXT", ids::UP_NEXT),
            ("SRC_ROW", ids::SRC_ROW),
            ("OMNI_TOGGLE", ids::OMNI_TOGGLE),
            ("ADV_ROW", ids::ADV_ROW),
            ("GAME_MAIN", ids::GAME_MAIN),
            ("GAME_DROP", ids::GAME_DROP),
            ("OP_CANCEL", ids::OP_CANCEL),
            ("SET_BACK", ids::SET_BACK),
            ("SET_UPDATE_NOW", ids::SET_UPDATE_NOW),
            ("SET_DONATE", ids::SET_DONATE),
            ("SET_UPDATE_APPLY", ids::SET_UPDATE_APPLY),
            ("SET_LOGS", ids::SET_LOGS),
            ("TILE", ids::TILE),
            ("SET_PAD", ids::SET_PAD),
            ("SET_ANIMATIONS", ids::SET_ANIMATIONS),
            ("SET_WELCOME", ids::SET_WELCOME),
            ("SET_TAB", ids::SET_TAB),
            ("SET_CHECK", ids::SET_CHECK),
            ("SET_SCAN", ids::SET_SCAN),
            ("SET_FOLDER_PATH", ids::SET_FOLDER_PATH),
            ("SET_FOLDER_BROWSE", ids::SET_FOLDER_BROWSE),
            ("SET_FOLDER_ADD", ids::SET_FOLDER_ADD),
            ("EMPTY_SCAN", ids::EMPTY_SCAN),
            ("SET_UNUSED", ids::SET_UNUSED),
            ("RCP_NEW", ids::RCP_NEW),
            ("RCP_NAME", ids::RCP_NAME),
            ("RCP_DEFAULT", ids::RCP_DEFAULT),
            ("RCP_DELETE", ids::RCP_DELETE),
            ("RCP_DUP", ids::RCP_DUP),
            ("WELCOME_PAD", ids::WELCOME_PAD),
            ("WELCOME_GO", ids::WELCOME_GO),
            ("WELCOME_BACK", ids::WELCOME_BACK),
            ("WELCOME_SKIP", ids::WELCOME_SKIP),
            ("BULK_SETUP", ids::BULK_SETUP),
            ("BULK_CUSTOM", ids::BULK_CUSTOM),
            ("BULK_CANCEL", ids::BULK_CANCEL),
            ("BULK_GO", ids::BULK_GO),
            ("BULK_STOP", ids::BULK_STOP),
            ("CONFIRM_CANCEL", ids::CONFIRM_CANCEL),
            ("CONFIRM_GO", ids::CONFIRM_GO),
            ("APP_MENU_UPDATE", ids::APP_MENU_UPDATE),
            ("APP_MENU_HIDE", ids::APP_MENU_HIDE),
            ("APP_MENU_SETTINGS", ids::APP_MENU_SETTINGS),
            ("SET_IMPORT_AMD", ids::SET_IMPORT),
            ("SET_IMPORT_NUKEM", ids::SET_IMPORT + 1),
            ("SET_IMPORT_CUSTOM", ids::SET_IMPORT + 2),
            ("SET_IMPORT_SWAP", ids::SET_IMPORT + 3),
            ("SET_IMPORT_INI", ids::SET_IMPORT + 4),
            ("SET_PATH", ids::SET_PATH),
            ("SET_BROWSE", ids::SET_BROWSE),
        ];
        for (name, val) in expect {
            assert_eq!(found.get(*name), Some(val), "{name}");
        }
        assert_eq!(found.len(), expect.len(), "a Slint id has no Rust twin");
    }
}
