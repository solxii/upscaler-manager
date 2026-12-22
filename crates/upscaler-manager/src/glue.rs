// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Turns what the core knows into what the screens show: game rows, cover pixels, the device
//! chip. No Slint types here, so all of it can be built on a worker thread and tested.

use std::path::Path;

use upscaler_core::gpu::{GpuInfo, GpuVendor, RadeonGeneration};
use upscaler_core::models::Game as CoreGame;
use upscaler_core::session::GameSummary;

use crate::model::Game;

/// The store's name as a person writes it.
pub fn store_label(platform: &str) -> &'static str {
    match platform {
        "steam" => "Steam",
        "epic" => "Epic",
        "gog" => "GOG",
        "xbox" => "Xbox",
        "ea" => "EA",
        "battlenet" => "Battle.net",
        "ubisoft" => "Ubisoft",
        "manual" => "Added by you",
        "custom" => "Custom folder",
        "amazon" => "Amazon",
        "lutris" => "Lutris",
        _ => "Other",
    }
}

/// The cover title for a game with no art: the part before a colon or dash, upper case, and
/// short enough to sit on a tile.
pub fn short_title(name: &str) -> String {
    let head = name
        .split([':', '\u{2013}', '\u{2014}'])
        .next()
        .unwrap_or(name)
        .split(" - ")
        .next()
        .unwrap_or(name)
        .trim();
    let head = if head.is_empty() { name.trim() } else { head };
    let mut out = String::new();
    for word in head.split_whitespace() {
        if !out.is_empty() && out.chars().count() + 1 + word.chars().count() > 22 {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out.to_uppercase()
}

/// A calm background and a readable ink for a game, the same every time for the same name.
pub fn cover_colours(name: &str) -> (u32, u32) {
    let hash = name.bytes().fold(2166136261u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(16777619)
    });
    let hue = (hash % 360) as f32;
    (hsl(hue, 0.30, 0.20), hsl(hue, 0.40, 0.86))
}

fn hsl(h: f32, s: f32, l: f32) -> u32 {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let ch = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    (ch(r) << 16) | (ch(g) << 8) | ch(b)
}

/// A scanned game as the screens show it.
pub fn game_from_core(g: &CoreGame) -> Game {
    let s = GameSummary::of(g);
    let store = store_label(&s.platform);
    let mut has = Vec::new();
    if let Some(v) = &s.dlss_version {
        has.push((1, format!("DLSS {v}")));
    }
    if s.dlss_frame_gen_version.is_some() {
        has.push((1, "DLSS FG".to_string()));
    }
    if let Some(v) = &s.fsr_version {
        has.push((0, format!("FSR {v}")));
    }
    if let Some(v) = &s.xess_version {
        has.push((4, format!("XeSS {v}")));
    }
    let has_list = if has.is_empty() {
        "none found".to_string()
    } else {
        has.iter()
            .map(|(_, t)| t.as_str())
            .collect::<Vec<_>>()
            .join(" \u{B7} ")
    };
    let fsr_from = if !s.optiscaler_installed {
        "\u{2014}".to_string()
    } else if let Some(v) = &g.custom_fsr4_dll_version {
        format!("{v} \u{B7} {}", upscaler_core::session::IMPORTED_DLLS)
    } else if let Some(v) = &g.fsr4_extra_version {
        format!(
            "{v} \u{B7} {}",
            upscaler_core::components::extras_builds::REPO_NAME
        )
    } else if let Some(v) = &g.fsr4_shader_build {
        format!("{v} \u{B7} community shader overrides")
    } else {
        upscaler_core::session::OPTISCALER_OWN.to_string()
    };
    let (bg, fg) = cover_colours(&s.name);
    Game {
        id: s.id.clone(),
        short: short_title(&s.name),
        bg,
        fg,
        store: store.to_string(),
        runtime: match &s.anti_cheat {
            Some(a) => format!("{store} \u{B7} {a}"),
            None => store.to_string(),
        },
        has_list,
        has,
        installed: s
            .optiscaler_installed
            .then(|| s.optiscaler_version.clone().unwrap_or_else(|| "?".into())),
        fsr_from,
        anti_cheat: s.anti_cheat.is_some(),
        anti_cheat_name: s.anti_cheat.clone().unwrap_or_default(),
        has_upscaler: s.has_upscaler,
        launchable: s.launchable,
        path: s.install_path.clone(),
        name: s.name,
    }
}

/// Cover art ready to become a Slint image: decoded and made small enough that a whole
/// library of them stays light.
pub struct CoverPixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub fn decode_cover(path: &Path) -> Option<CoverPixels> {
    let img = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let img = img.thumbnail(300, 450).to_rgba8();
    Some(CoverPixels {
        width: img.width(),
        height: img.height(),
        rgba: img.into_raw(),
    })
}

/// What the top bar says about this computer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Device {
    /// "Steam Deck", the machine's model, or "This computer".
    pub name: String,
    /// The graphics chip in few words: "RX 7900 XTX".
    pub gpu: String,
    /// The whole name, for the Doctor page.
    pub gpu_full: String,
    pub generation: Option<RadeonGeneration>,
}

/// "Navi 31 [Radeon RX 7900 XT/7900 XTX]" is "RX 7900 XT/7900 XTX"; "NVIDIA GeForce RTX 4070"
/// is "RTX 4070".
pub fn short_gpu_name(name: &str) -> String {
    let inner = match (name.rfind('['), name.rfind(']')) {
        (Some(a), Some(b)) if b > a + 1 => &name[a + 1..b],
        _ => name,
    };
    let mut s = inner.trim();
    for prefix in [
        "NVIDIA ",
        "AMD ",
        "Intel(R) ",
        "Intel ",
        "Radeon ",
        "GeForce ",
        "Graphics ",
    ] {
        // Twice, so "AMD Radeon RX 6800" loses both.
        s = s.strip_prefix(prefix).unwrap_or(s);
        s = s.strip_prefix(prefix).unwrap_or(s);
    }
    // Boards share one marketing name ("RX 7900 XT/7900 XTX/..."); the first is enough.
    let s = s.split(" (").next().unwrap_or(s);
    let s = s.split('/').next().unwrap_or(s).trim();
    if s.is_empty() {
        "Unknown GPU".to_string()
    } else {
        s.to_string()
    }
}

pub fn device_of(
    gpu: Option<&GpuInfo>,
    generation: RadeonGeneration,
    model: Option<&str>,
) -> Device {
    let steam_deck =
        generation == RadeonGeneration::SteamDeck || matches!(model, Some("Jupiter" | "Galileo"));
    let name = if steam_deck {
        "Steam Deck".to_string()
    } else {
        match model.map(str::trim) {
            Some(m)
                if !m.is_empty()
                    && !m.eq_ignore_ascii_case("System Product Name")
                    && !m.eq_ignore_ascii_case("To Be Filled By O.E.M.")
                    && !m.eq_ignore_ascii_case("Default string") =>
            {
                m.to_string()
            }
            _ => "This computer".to_string(),
        }
    };
    let (gpu_name, gpu_full) = match gpu {
        Some(g) => (short_gpu_name(&g.name), g.name.clone()),
        None => ("No GPU found".to_string(), "No GPU found".to_string()),
    };
    Device {
        name,
        gpu: gpu_name,
        gpu_full,
        generation: gpu
            .filter(|g| g.vendor == GpuVendor::Amd)
            .map(|_| generation),
    }
}

/// The machine's model name where the system says it (Linux).
pub fn machine_model() -> Option<String> {
    std::fs::read_to_string("/sys/devices/virtual/dmi/id/product_name")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_names_fsr_4_files_as_their_source_does() {
        let mut g = CoreGame {
            is_optiscaler_installed: true,
            ..Default::default()
        };
        assert_eq!(game_from_core(&g).fsr_from, "OptiScaler\u{2019}s own");
        g.fsr4_extra_version = Some("FSR_4.1.1b".into());
        assert_eq!(
            game_from_core(&g).fsr_from,
            "FSR_4.1.1b \u{B7} OptiScaler-Extras"
        );
        g.fsr4_extra_version = None;
        g.custom_fsr4_dll_version = Some("4.1.2".into());
        assert_eq!(
            game_from_core(&g).fsr_from,
            "4.1.2 \u{B7} Your imported DLLs"
        );
        g.is_optiscaler_installed = false;
        assert_eq!(game_from_core(&g).fsr_from, "\u{2014}");
    }

    #[test]
    fn cover_titles_are_short_and_upper_case() {
        assert_eq!(short_title("Cyberpunk 2077"), "CYBERPUNK 2077");
        assert_eq!(short_title("Clair Obscur: Expedition 33"), "CLAIR OBSCUR");
        assert_eq!(
            short_title("A Very Long Name That Does Not Fit On A Tile At All"),
            "A VERY LONG NAME THAT"
        );
        assert_eq!(short_title(": odd"), ": ODD");
    }

    #[test]
    fn colours_are_stable_and_readable() {
        assert_eq!(cover_colours("Hades II"), cover_colours("Hades II"));
        assert_ne!(cover_colours("Hades II"), cover_colours("Stellar Blade"));
        let (bg, fg) = cover_colours("Anything");
        let lum = |c: u32| ((c >> 16) & 255) + ((c >> 8) & 255) + (c & 255);
        assert!(lum(fg) > lum(bg) + 300);
    }

    #[test]
    fn gpu_names_are_shortened() {
        assert_eq!(
            short_gpu_name("Navi 31 [Radeon RX 7900 XT/7900 XTX/7900 GRE/7900M]"),
            "RX 7900 XT"
        );
        assert_eq!(short_gpu_name("NVIDIA GeForce RTX 4070"), "RTX 4070");
        assert_eq!(short_gpu_name("AMD Radeon RX 6800 XT"), "RX 6800 XT");
        assert_eq!(short_gpu_name(""), "Unknown GPU");
    }

    #[test]
    fn the_steam_deck_is_named() {
        let d = device_of(None, RadeonGeneration::SteamDeck, None);
        assert_eq!(d.name, "Steam Deck");
        let d = device_of(None, RadeonGeneration::Unknown, Some("Jupiter"));
        assert_eq!(d.name, "Steam Deck");
        let d = device_of(
            None,
            RadeonGeneration::Unknown,
            Some("To Be Filled By O.E.M."),
        );
        assert_eq!(d.name, "This computer");
        assert_eq!(d.gpu, "No GPU found");
    }

    #[test]
    fn a_scanned_game_becomes_a_row() {
        let mut g = CoreGame {
            name: "Test Game".into(),
            app_id: "42".into(),
            dlss_version: Some("310.2.1".into()),
            dlss_path: Some("x/nvngx_dlss.dll".into()),
            xess_version: Some("1.3.1".into()),
            ..Default::default()
        };
        let row = game_from_core(&g);
        assert_eq!(row.id, "steam:42");
        assert_eq!(row.has_list, "DLSS 310.2.1 \u{B7} XeSS 1.3.1");
        assert!(row.has_upscaler && !row.anti_cheat && row.installed.is_none());
        g.is_optiscaler_installed = true;
        g.optiscaler_version = Some("0.9.5".into());
        g.anti_cheat = Some("BattlEye".into());
        let row = game_from_core(&g);
        assert_eq!(row.installed.as_deref(), Some("0.9.5"));
        assert_eq!(row.runtime, "Steam \u{B7} BattlEye");
        assert!(row.anti_cheat);
    }
}
