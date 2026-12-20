// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Plain data the UI works with. The core crate will fill these in later; for now
//! `sample.rs` does.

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
            Status::Update => "Update",
            Status::Installed => "Installed",
            Status::Ready => "Ready",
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

#[derive(Debug, Clone)]
pub struct Game {
    pub name: String,
    /// Title on the placeholder cover.
    pub short: String,
    pub bg: u32,
    pub fg: u32,
    pub store: String,
    /// "Steam · Proton 10.0"
    pub runtime: String,
    /// Upscalers found in the game, for the list column.
    pub has_list: String,
    /// The same as tags: (colour kind, text).
    pub has: Vec<(i32, String)>,
    pub installed: Option<String>,
    /// FSR 4 source shown in the list.
    pub fsr_from: String,
    pub anti_cheat: bool,
    pub has_upscaler: bool,
}

/// The version the device recipe wants.
pub const RECIPE_VERSION: &str = "0.9.5";

impl Game {
    pub fn status(&self) -> Status {
        if self.anti_cheat {
            Status::AntiCheat
        } else if !self.has_upscaler {
            Status::NoUpscaler
        } else {
            match &self.installed {
                None => Status::Ready,
                Some(v) if v != RECIPE_VERSION => Status::Update,
                Some(_) => Status::Installed,
            }
        }
    }

    /// Short store name used by the store filter: Steam, Heroic or Lutris.
    pub fn store_group(&self) -> &str {
        self.store.split(" · ").next().unwrap_or("")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Stable,
    Beta,
    Nightly,
}

impl Channel {
    pub fn label(self) -> &'static str {
        match self {
            Channel::Stable => "Stable",
            Channel::Beta => "Beta",
            Channel::Nightly => "Nightly",
        }
    }
    /// Theme colour kind: stable green, beta amber, nightly blue.
    pub fn kind(self) -> i32 {
        match self {
            Channel::Stable => 1,
            Channel::Beta => 2,
            Channel::Nightly => 5,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Version {
    pub channel: Channel,
    pub name: &'static str,
    pub note: &'static str,
    pub date: &'static str,
}
