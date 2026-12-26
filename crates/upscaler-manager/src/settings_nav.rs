// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Settings' sections: which one is shown, what can be focused in it and how the D-pad moves
//! between the list of sections and their content.

use super::*;
use crate::SettingsTab;

pub(super) const GENERAL: usize = 0;
pub(super) const OPTISCALER: usize = 1;
pub(super) const NETWORK: usize = 2;
pub(super) const ABOUT: usize = 3;

/// The sections in order: (name, what is in it).
pub(super) const SECTIONS: [(&str, &str); 4] = [
    ("General", "Look, games, controller, app updates"),
    ("OptiScaler", "Menu key, files you import"),
    ("Network", "What goes online"),
    ("About", "This device, storage, support"),
];

/// The section a focus id names, if it is one of the list.
pub(super) fn tab_of(id: Id) -> Option<usize> {
    (ids::SET_TAB..ids::SET_TAB + SECTIONS.len() as Id)
        .contains(&id)
        .then(|| (id - ids::SET_TAB) as usize)
}

impl App {
    /// The focus moves by Settings' own rules: the screen is shown with nothing over it.
    pub(super) fn in_settings(&self) -> bool {
        self.screen == Screen::Settings && self.layout().modal.is_none()
    }

    pub(super) fn tab_id(&self) -> Id {
        ids::SET_TAB + self.tab as Id
    }

    /// The focus is on the list of sections (or Back), not in a section's content.
    pub(super) fn on_tab_list(&self) -> bool {
        self.focus == ids::SET_BACK || tab_of(self.focus).is_some()
    }

    fn narrow_settings(&self) -> bool {
        self.ui.upgrade().is_some_and(|u| u.get_settings_narrow())
    }

    pub(super) fn set_tab(&mut self, t: usize) {
        if t != self.tab {
            self.tab = t;
            // A press that was waiting belongs to the section left behind.
            self.armed = None;
            self.key_capture = false;
        }
    }

    /// L1 and R1: the section before or after, round again at the ends.
    pub(super) fn step_tab(&mut self, d: i32) {
        let t = (self.tab as i32 + d).rem_euclid(SECTIONS.len() as i32);
        self.editing = false;
        self.set_focus(ids::SET_TAB + t);
    }

    /// A on a section: into its first control.
    pub(super) fn enter_tab(&mut self) {
        if let Some(&first) = self.section_rows().first().and_then(|r| r.first()) {
            self.set_focus(first);
        }
    }

    /// The focus rows of the section shown.
    fn section_rows(&self) -> Vec<Vec<Id>> {
        let mut rows: Vec<Vec<Id>> = Vec::new();
        match self.tab {
            GENERAL => {
                rows.push((0..3).map(|i| ids::SET_THEME + i).collect());
                rows.push((0..3).map(|i| ids::SET_SIZE + i).collect());
                rows.push(vec![ids::SET_ANIMATIONS]);
                rows.push(vec![ids::SET_SCAN]);
                let folders = self.cfg.scan_sources.custom_folders.len();
                rows.extend((0..folders.min(FOLDER_ROWS)).map(|i| vec![ids::SET_FOLDER + i as Id]));
                let mut add = vec![ids::SET_FOLDER_PATH];
                if self.can_browse {
                    add.push(ids::SET_FOLDER_BROWSE);
                }
                add.push(ids::SET_FOLDER_ADD);
                rows.push(add);
                rows.push(vec![ids::SET_PAD]);
                rows.push((0..2).map(|i| ids::SET_CHANNEL + i).collect());
                let mut update = vec![ids::SET_UPDATE_NOW];
                if self.update_available() && !self.updating {
                    update.push(ids::SET_UPDATE_APPLY);
                }
                rows.push(update);
            }
            OPTISCALER => {
                rows.push((0..=OTHER_KEY).map(|i| ids::SET_KEY + i as Id).collect());
                let mut path = vec![ids::SET_PATH];
                if self.can_browse {
                    path.push(ids::SET_BROWSE);
                }
                rows.push(path);
                // As shown: your own files first, AMD's driver files last.
                rows.push([2, 3, 4].map(|i| ids::SET_IMPORT + i).to_vec());
                rows.push([1, 0].map(|i| ids::SET_IMPORT + i).to_vec());
            }
            NETWORK => {
                let switches = connections().iter().filter(|c| c.setting.is_some());
                rows.extend((0..switches.count()).map(|i| vec![ids::SET_NET + i as Id]));
            }
            _ => {
                let checks = self.doctor_device_rows();
                rows.extend(checks.iter().map(|r| {
                    vec![if r.action.is_empty() {
                        r.id
                    } else {
                        r.action_id
                    }]
                }));
                if !self.unused_storage().is_empty() {
                    rows.push(vec![ids::SET_UNUSED]);
                }
                let shown = self.storage.len().min(STORAGE_ROWS);
                rows.extend((0..shown).map(|i| vec![ids::STORAGE + i as Id]));
                rows.push(vec![ids::SET_LOGS, ids::SET_WELCOME, ids::SET_DONATE]);
            }
        }
        rows
    }

    /// The list of sections beside their content, or in a row above it when the window is
    /// narrow.
    pub(super) fn settings_layout(&self, l: &mut Layout) {
        let tabs: Vec<Id> = (0..SECTIONS.len() as Id)
            .map(|i| ids::SET_TAB + i)
            .collect();
        let content = self.section_rows();
        let mut list = vec![vec![ids::SET_BACK]];
        if self.narrow_settings() {
            list.push(tabs);
            list.extend(content);
            l.regions = vec![list];
        } else {
            list.extend(tabs.into_iter().map(|t| vec![t]));
            l.regions = vec![list, content];
        }
        l.start = Some(self.tab_id());
    }

    /// Where the D-pad goes. In a list beside the content: Up and Down change section, Right
    /// goes in and Left comes back. In a row on top the same, turned a quarter.
    pub(super) fn settings_step(&self, dir: Dir) -> Id {
        let (cur, tab) = (self.focus, self.tab_id());
        let l = self.layout();
        let narrow = self.narrow_settings();
        let into = self.section_rows().first().map_or(tab, |r| r[0]);
        if cur == ids::SET_BACK {
            return match dir {
                Dir::Down => tab,
                Dir::Right if !narrow => into,
                _ => cur,
            };
        }
        if tab_of(cur).is_some() {
            return match dir {
                Dir::Right if !narrow => into,
                Dir::Down if narrow => into,
                _ => l.step(cur, dir),
            };
        }
        let next = l.step(cur, dir);
        let to_list = next == ids::SET_BACK || tab_of(next).is_some();
        // The list is beside the content, so Up never leads there.
        if to_list && dir == Dir::Up && !narrow {
            return cur;
        }
        // Left from the first control of a line comes back to the section it is in.
        if to_list || (dir == Dir::Left && next == cur) {
            tab
        } else {
            next
        }
    }

    /// The first or last control of the section shown.
    pub(super) fn settings_end(&self, last: bool) -> Option<Id> {
        let rows = self.section_rows();
        let row = if last { rows.last() } else { rows.first() };
        row.and_then(|r| r.first()).copied()
    }

    /// Tab goes Back, the section shown, its controls: the other sections are one arrow (or
    /// L1 and R1) away, and passing them does not change what is shown.
    pub(super) fn settings_tab_order(&self, forward: bool) -> Id {
        let mut one = Layout::default();
        let mut rows = vec![vec![ids::SET_BACK], vec![self.tab_id()]];
        rows.extend(self.section_rows());
        one.regions = vec![rows];
        one.step_linear(self.focus, forward)
    }

    pub(super) fn settings_tabs(&self) -> Vec<SettingsTab> {
        SECTIONS
            .iter()
            .enumerate()
            .map(|(i, &(label, line))| SettingsTab {
                id: ids::SET_TAB + i as Id,
                label: label.into(),
                line: line.into(),
                on: i == self.tab,
            })
            .collect()
    }
}
