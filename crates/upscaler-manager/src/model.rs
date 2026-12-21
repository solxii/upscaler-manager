// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Plain data the UI works with, built from the core's `GameSummary` (see `glue.rs`).

use upscaler_core::models::version_order::{self, Version};
use upscaler_core::session::Channel;

/// Status shown on a game. Worked out from the game, never stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Update,
    Installed,
    Ready,
    NoUpscaler,
    AntiCheat,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Update => "Update available",
            Status::Installed => "Installed",
            Status::Ready => "Not installed",
            Status::NoUpscaler => "No upscaler",
            Status::AntiCheat => "Anti-cheat",
        }
    }

    /// Colour kind used by the Slint theme (1 good, 2 warning, 3 problem, 0 plain).
    pub fn kind(self) -> i32 {
        match self {
            Status::Update => 2,
            Status::Installed => 1,
            Status::AntiCheat => 3,
            _ => 0,
        }
    }

    /// Button text in the list.
    pub fn action(self) -> &'static str {
        match self {
            Status::Update => "Update",
            Status::Ready => "Install",
            _ => "Play",
        }
    }

    /// Sort rank for "needs attention first".
    pub fn rank(self) -> u8 {
        match self {
            Status::Update => 0,
            Status::Installed => 1,
            Status::Ready => 2,
            _ => 3,
        }
    }
}

/// One game as the screens show it.
#[derive(Debug, Clone, PartialEq)]
pub struct Game {
    /// The core's game id (`steam:1091500`).
    pub id: String,
    pub name: String,
    /// Title on the placeholder cover.
    pub short: String,
    pub bg: u32,
    pub fg: u32,
    /// "Steam", "Epic", "GOG" and so on; the store filter works on this.
    pub store: String,
    /// The heading line: the store and where the game sits.
    pub runtime: String,
    /// Upscalers found in the game, for the list column.
    pub has_list: String,
    /// The same as tags: (colour kind, text).
    pub has: Vec<(i32, String)>,
    /// The OptiScaler version this app installed (or found).
    pub installed: Option<String>,
    /// Where FSR 4 comes from, for the list column.
    pub fsr_from: String,
    pub anti_cheat: bool,
    /// Which anti-cheat was found (empty without one).
    pub anti_cheat_name: String,
    pub has_upscaler: bool,
    pub launchable: bool,
    /// The game's folder, for "Open folder".
    pub path: String,
}

impl Game {
    /// `target` is the newest stable OptiScaler the last release check knows about. A
    /// nightly or a version that does not read as a number is never called out of date.
    pub fn status(&self, target: Option<&str>) -> Status {
        if self.anti_cheat {
            Status::AntiCheat
        } else if !self.has_upscaler {
            Status::NoUpscaler
        } else {
            match &self.installed {
                None => Status::Ready,
                Some(v)
                    if version_order::base_version(Some(v)) > Version::new(0, 0)
                        && version_order::is_newer(target, Some(v)) =>
                {
                    Status::Update
                }
                Some(_) => Status::Installed,
            }
        }
    }

    /// The game can take an install: it ships something to upscale and no anti-cheat.
    pub fn can_install(&self) -> bool {
        self.has_upscaler && !self.anti_cheat
    }
}

pub fn channel_label(c: Channel) -> &'static str {
    match c {
        Channel::Stable => "Stable",
        Channel::Beta => "Beta",
        Channel::Nightly => "Nightly",
    }
}

/// Theme colour kind: stable green, beta amber, nightly blue.
pub fn channel_kind(c: Channel) -> i32 {
    match c {
        Channel::Stable => 1,
        Channel::Beta => 2,
        Channel::Nightly => 5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(installed: Option<&str>, anti: bool, upscaler: bool) -> Game {
        Game {
            id: "steam:1".into(),
            name: "A".into(),
            short: "A".into(),
            bg: 0,
            fg: 0,
            store: "Steam".into(),
            runtime: "Steam".into(),
            has_list: String::new(),
            has: Vec::new(),
            installed: installed.map(Into::into),
            fsr_from: String::new(),
            anti_cheat: anti,
            anti_cheat_name: if anti {
                "Easy Anti-Cheat".into()
            } else {
                String::new()
            },
            has_upscaler: upscaler,
            launchable: true,
            path: String::new(),
        }
    }

    #[test]
    fn one_name_per_state() {
        assert_eq!(Status::Ready.label(), "Not installed");
        assert_eq!(Status::Installed.label(), "Installed");
        assert_eq!(Status::Update.label(), "Update available");
        assert_eq!(Status::NoUpscaler.label(), "No upscaler");
        assert_eq!(Status::AntiCheat.label(), "Anti-cheat");
    }

    #[test]
    fn status_follows_the_game_and_the_newest_stable() {
        assert_eq!(game(None, false, true).status(Some("0.9.5")), Status::Ready);
        assert_eq!(
            game(Some("0.9.4"), false, true).status(Some("0.9.5")),
            Status::Update
        );
        assert_eq!(
            game(Some("0.9.5"), false, true).status(Some("0.9.5")),
            Status::Installed
        );
        // Newer than the newest stable (a beta) is not an update.
        assert_eq!(
            game(Some("0.9.6-pre1"), false, true).status(Some("0.9.5")),
            Status::Installed
        );
        // A nightly (not a number) is never nagged about.
        assert_eq!(
            game(Some("a41c9e2"), false, true).status(Some("0.9.5")),
            Status::Installed
        );
        // Nothing known about releases: never claims an update.
        assert_eq!(
            game(Some("0.9.4"), false, true).status(None),
            Status::Installed
        );
        assert_eq!(game(None, true, true).status(None), Status::AntiCheat);
        assert_eq!(game(None, false, false).status(None), Status::NoUpscaler);
    }
}
