// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! SAMPLE DATA. Everything in this file is made up so the interface can be built and
//! reviewed before the core install logic is ported. Nothing here is read from disk.
//! Replace the callers of these functions with core calls; do not ship it as real data.

use crate::model::{Channel, Game, Version};

pub const DEVICE_NAME: &str = "Steam Deck";
pub const DEVICE_GPU: &str = "FSR 4 Lite";
pub const BATTERY: &str = "Playing on battery · 71%";
pub const RECIPE_LINE: &str =
    "OptiScaler 0.9.5 · FSR 4.1.2 INT8 Lite · fakenvapi · Handheld profile";
pub const RECIPE_DETAIL: &str = "Picked for 800p on an RDNA 2 APU. The Handheld profile starts at Balanced with frame generation off.";
pub const GRID_RECIPE_LINE: &str =
    "OptiScaler 0.9.5 · FSR 4.1.2 from AMD driver files · fakenvapi · Default profile";

struct Row(
    &'static str,
    &'static str,
    u32,
    u32,
    &'static str,
    &'static str,
    &'static str,
    &'static [(i32, &'static str)],
    Option<&'static str>,
    &'static str,
    u8,
);

const DLSS: i32 = 1;
const XESS: i32 = 4;

// name, cover title, cover colours, store, runtime, list text, tags, installed, FSR 4 from,
// flags (1 anti-cheat, 2 no upscaler)
const ROWS: &[Row] = &[
    Row(
        "Cyberpunk 2077",
        "CYBERPUNK",
        0xE9E33A,
        0x12141A,
        "Steam",
        "Steam · Proton 10.0",
        "DLSS 310.2 · XeSS 1.3",
        &[
            (DLSS, "DLSS 310.2.1"),
            (XESS, "XeSS 1.3.1"),
            (DLSS, "DLSS FG"),
        ],
        Some("0.9.4"),
        "AMD driver 4.1.2",
        0,
    ),
    Row(
        "Stellar Blade",
        "STELLAR BLADE",
        0x2B3A55,
        0xF2EFE6,
        "Steam",
        "Steam · Proton 10.0",
        "DLSS 310.9 · XeSS 2.0",
        &[(DLSS, "DLSS 310.2.1"), (XESS, "XeSS 1.3.1")],
        Some("0.9.5"),
        "AMD driver 4.1.2",
        0,
    ),
    Row(
        "Hogwarts Legacy",
        "HOGWARTS",
        0x3F4A3A,
        0xEFE7CF,
        "Heroic · Epic",
        "Heroic · Proton-GE 10-4",
        "DLSS 3.5 · XeSS 1.3",
        &[(DLSS, "DLSS 3.5"), (XESS, "XeSS 1.3")],
        None,
        "\u{2014}",
        0,
    ),
    Row(
        "Hades II",
        "HADES II",
        0x3A1420,
        0xF5C66B,
        "Steam",
        "Steam · Proton 10.0",
        "none found",
        &[],
        None,
        "\u{2014}",
        2,
    ),
    Row(
        "Hunt: Showdown 1896",
        "HUNT 1896",
        0x2A2520,
        0xD9CBB0,
        "Steam",
        "Steam · Proton 10.0",
        "DLSS 3.7",
        &[(DLSS, "DLSS 3.7")],
        None,
        "\u{2014}",
        1,
    ),
    Row(
        "Elden Ring Nightreign",
        "NIGHTREIGN",
        0x1D2230,
        0xD7C08A,
        "Steam",
        "Steam · Proton 10.0",
        "DLSS 310.4",
        &[(DLSS, "DLSS 310.4")],
        Some("0.9.5"),
        "OptiScaler\u{2019}s own",
        0,
    ),
    Row(
        "Clair Obscur: Expedition 33",
        "EXPEDITION 33",
        0x2D2338,
        0xEADFC8,
        "Steam",
        "Steam · Proton 10.0",
        "DLSS 310.1 · FSR 3.1",
        &[(DLSS, "DLSS 310.1"), (0, "FSR 3.1")],
        Some("0.9.4"),
        "OptiScaler\u{2019}s own",
        0,
    ),
    Row(
        "Black Myth: Wukong",
        "WUKONG",
        0x2B2016,
        0xE8C98E,
        "Steam",
        "Steam · Proton 10.0",
        "DLSS 310.1 · FSR 3.1",
        &[(DLSS, "DLSS 310.1"), (0, "FSR 3.1")],
        None,
        "\u{2014}",
        0,
    ),
    Row(
        "Alan Wake 2",
        "ALAN WAKE 2",
        0x1A2A2E,
        0xE6EEF0,
        "Heroic · Epic",
        "Heroic · Proton-GE 10-4",
        "DLSS 310.2 · FSR 3.1",
        &[(DLSS, "DLSS 310.2"), (0, "FSR 3.1")],
        Some("0.9.3"),
        "AMD driver 4.1.2",
        0,
    ),
    Row(
        "The Witcher 3",
        "WITCHER 3",
        0x33281C,
        0xEADBC0,
        "Lutris · GOG",
        "Lutris · Wine-GE 8",
        "DLSS 3.1 · FSR 2.2",
        &[(DLSS, "DLSS 3.1"), (0, "FSR 2.2")],
        None,
        "\u{2014}",
        0,
    ),
    Row(
        "Baldur\u{2019}s Gate 3",
        "BALDUR\u{2019}S GATE 3",
        0x2A1F33,
        0xE8D9B5,
        "Steam",
        "Steam · Proton 10.0",
        "DLSS 3.7 · FSR 2.2",
        &[(DLSS, "DLSS 3.7"), (0, "FSR 2.2")],
        None,
        "\u{2014}",
        0,
    ),
    Row(
        "Starfield",
        "STARFIELD",
        0x1B2733,
        0xDCE6EE,
        "Steam",
        "Steam · Proton 10.0",
        "DLSS 3.5 · FSR 3.0",
        &[(DLSS, "DLSS 3.5"), (0, "FSR 3.0")],
        Some("0.9.5"),
        "AMD driver 4.1.2",
        0,
    ),
    Row(
        "Horizon Forbidden West",
        "HORIZON",
        0x3A2A22,
        0xF0DCC8,
        "Steam",
        "Steam · Proton 10.0",
        "DLSS 310.1 · XeSS 1.3",
        &[(DLSS, "DLSS 310.1"), (XESS, "XeSS 1.3")],
        None,
        "\u{2014}",
        0,
    ),
    Row(
        "God of War Ragnar\u{F6}k",
        "RAGNAR\u{D6}K",
        0x23303A,
        0xDDE7EE,
        "Steam",
        "Steam · Proton 10.0",
        "DLSS 310.2 · FSR 3.1",
        &[(DLSS, "DLSS 310.2"), (0, "FSR 3.1")],
        None,
        "\u{2014}",
        0,
    ),
];

pub fn games() -> Vec<Game> {
    ROWS.iter()
        .map(|r| Game {
            name: r.0.into(),
            short: r.1.into(),
            bg: r.2,
            fg: r.3,
            store: r.4.into(),
            runtime: r.5.into(),
            has_list: r.6.into(),
            has: r.7.iter().map(|(k, t)| (*k, (*t).to_string())).collect(),
            installed: r.8.map(Into::into),
            fsr_from: r.9.into(),
            anti_cheat: r.10 & 1 != 0,
            has_upscaler: r.10 & 2 == 0,
        })
        .collect()
}

pub fn versions() -> Vec<Version> {
    use Channel::*;
    let v = |channel, name, note, date| Version {
        channel,
        name,
        note,
        date,
    };
    vec![
        v(
            Nightly,
            "a41c9e2",
            "master · OptiSharpen, ASI providers",
            "Dec 18",
        ),
        v(
            Nightly,
            "7be0d15",
            "master · frame generation fixes",
            "Dec 11",
        ),
        v(
            Beta,
            "0.9.6-pre1",
            "release/0.9 · testing for 0.9.6",
            "Dec 2",
        ),
        v(Nightly, "10.0.0-pre1", "first 10.0 nightly", "Nov 16"),
        v(Stable, "0.9.5", "latest stable · recipe", "Nov 15"),
        v(Beta, "0.9.5-pre5", "last beta before 0.9.5", "Nov 4"),
        v(Stable, "0.9.4", "", "Jul 21"),
        v(Stable, "0.9.3", "", "Jun 2"),
        v(Stable, "0.9.2a", "", "May 8"),
    ]
}

/// Index into [`versions`] that the recipe picks.
pub const RECIPE_VERSION_INDEX: usize = 4;

pub const UPSCALERS: &[&str] = &[
    "Whatever OptiScaler picks",
    "FSR (FidelityFX)",
    "XeSS",
    "FSR 2.2",
    "FSR 2.1",
];

/// (label, note) for the "FSR 4 from" choices.
pub const SOURCES: &[(&str, &str)] = &[
    ("AMD driver files", "FSR 4.1.2 · 2.4.0.4370"),
    ("OptiScaler\u{2019}s own", "as it ships"),
    ("Your custom DLLs", "imported Dec 3"),
    ("FSR 4 INT8 community build", "Lite 4.1.2 · recipe"),
    ("Faster FSR 4.1.1 (shader overrides)", "balanced"),
    ("Several builds, switchable in-game", "experimental"),
];
pub const RECIPE_SOURCE: usize = 3;
pub const SOURCE_TITLES: &[&str] = &[
    "AMD driver files \u{B7} FSR 4.1.2",
    "OptiScaler\u{2019}s own \u{B7} as it ships",
    "Your custom DLLs \u{B7} imported Dec 3",
    "FSR 4 INT8 community build \u{B7} Lite 4.1.2",
    "Faster FSR 4.1.1 (shader overrides) \u{B7} balanced",
    "Several builds, switchable in-game \u{B7} experimental",
];

/// Advanced rows: (group, label, options, start index, applies only when FSR runs).
pub const ADVANCED: &[(&str, &str, &[&str], usize, bool)] = &[
    ("FSR 4", "Model", &["Auto", "Newest", "Balanced"], 0, true),
    (
        "FSR 4",
        "Run FSR 4 where OptiScaler says this GPU can\u{2019}t",
        &["Off", "On"],
        0,
        true,
    ),
    ("FSR 4", "Show the FSR 4 watermark", &["Off", "On"], 0, true),
    (
        "Add-ons",
        "fakenvapi \u{B7} Reflex to Anti-Lag 2 or LatencyFlex",
        &["Off", "On"],
        1,
        false,
    ),
    (
        "Add-ons",
        "Nukem DLSSG-to-FSR3 frame generation",
        &["Off", "On"],
        0,
        false,
    ),
    (
        "Nvidia override",
        "Report an Nvidia GPU to the game",
        &["Auto", "Always", "Never"],
        0,
        false,
    ),
    (
        "OptiScaler.ini",
        "Profile",
        &["Default", "Handheld", "Quality"],
        1,
        false,
    ),
];

pub const DOCTOR_CHECKS: &[(bool, &str)] = &[
    (true, "Proton prefix found, game launched once"),
    (true, "No anti-cheat \u{B7} 214 MB needed, 31 GB free"),
    (
        false,
        "dxgi.dll from ReShade is already there; it is backed up first",
    ),
    (
        false,
        "Game ships DLSS only: FSR 4 runs through OptiScaler\u{2019}s DLSS input",
    ),
];

pub const DEVICE_CHECKS: &[&str] = &[
    "Steam Deck (RDNA 2 APU), SteamOS 3.7",
    "FSR 4 runs here through the INT8 build (Lite)",
    "AMD driver files imported Dec 12 \u{B7} FSR 4.1.2",
    "Proton 10.0 and Proton-GE 10-4 found",
    "Controllers: Steam Input is handling input",
];
