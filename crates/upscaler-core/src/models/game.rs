// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Models/Game.cs and Models/DetectedComponent.cs.
//!
//! Not carried over: the computed JSON properties `IsManual`, `HasUpscaler`,
//! `VersionText` and `FidelityFxRole`. C# writes them but ignores them on read, so
//! omitting them is lossless; `is_manual()` / `has_upscaler()` are methods here, and
//! the FidelityFX ones belong to the components module (`Components.FidelityFxLayout`).

use super::serde_util::int_enum;
use serde::{Deserialize, Serialize};

int_enum! {
    #[allow(clippy::upper_case_acronyms)]
    pub enum GamePlatform {
        Steam = 0,
        Epic = 1,
        GOG = 2,
        Xbox = 3,
        EA = 4,
        BattleNet = 5,
        Ubisoft = 6,
        Manual = 7,
        Custom = 8,
        /// Amazon Games, as listed by Heroic (nile). Added for the Linux scanners.
        Amazon = 9,
        /// A game installed through Lutris. Added for the Linux scanners.
        Lutris = 10,
    }
    default Steam
}

int_enum! {
    /// What a detected file does, in the terms a player thinks in.
    pub enum TechRole {
        /// Renders at a lower resolution and scales it up.
        Upscaler = 0,
        /// Invents extra frames between rendered ones.
        FrameGeneration = 1,
        /// Reduces input latency.
        LatencyReduction = 2,
        /// A support library the above need in order to work.
        Runtime = 3,
    }
    default Upscaler
}

int_enum! {
    /// Whether this app is responsible for a file being where it is. Only `Manager`
    /// can be proven (from the install manifest); everything else is `Unattributed`.
    pub enum ComponentSource {
        /// This app did not put the file here. Who did is unknown.
        Unattributed = 0,
        /// Placed there by this app, according to the install manifest.
        Manager = 1,
    }
    default Unattributed
}

/// One upscaling/frame-gen component found next to a game, with its on-disk version.
///
/// `vendor` stays a plain string ("Nvidia", "AMD", "Intel", or a mod author).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct DetectedComponent {
    /// Display name, e.g. "DLSS" or "FSR (FidelityFX upscaler)".
    pub technology: String,
    /// The file this was read from, e.g. "nvngx_dlss.dll".
    pub file_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The FSR version this provides, for FidelityFX runtimes whose version
    /// resource is an SDK build number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fsr_version: Option<String>,
    /// Where it sits, relative to the game folder.
    pub relative_path: String,
    pub role: TechRole,
    pub source: ComponentSource,
    pub vendor: String,
    /// One plain sentence explaining what it is.
    pub explanation: String,
}

/// What a launcher needs to start a game later. New in the Rust app: older files do not
/// have it and the C# app ignores it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct LaunchInfo {
    /// "steam", "heroic", "lutris" or "epic".
    pub launcher: String,
    /// Steam appid, Heroic app name, Lutris numeric id, Epic app name.
    pub id: String,
    /// Heroic runner ("legendary", "gog", "nile") or Lutris runner ("wine", "linux"...).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runner: Option<String>,
    /// Lutris slug.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    /// True when the launcher is the Flatpak build.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub flatpak: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Game {
    pub name: String,
    pub install_path: String,
    pub platform: GamePlatform,
    /// Steam AppId or Epic ItemId.
    pub app_id: String,
    /// Path to the main .exe (if detectable).
    pub executable_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover_image_url: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub dlss_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dlss_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dlss_frame_gen_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dlss_frame_gen_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fsr_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fsr_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xess_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xess_path: Option<String>,

    // C# spells these with a lower-case "s": IsOptiscalerInstalled, OptiscalerVersion.
    pub is_optiscaler_installed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optiscaler_version: Option<String>,

    /// The kernel-level anti-cheat the game ships ("Easy Anti-Cheat", "BattlEye"...).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anti_cheat: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fsr4_extra_version: Option<String>,
    /// The community shader override build installed here, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fsr4_shader_build: Option<String>,
    /// Label of the user-imported custom amdxcffx64.dll installed here, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_fsr4_dll_version: Option<String>,
    /// Label of the user-imported custom FSR SDK upscaler DLL installed here, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_fsr_sdk_version: Option<String>,

    /// Every upscaling/frame-gen component found next to the game, individually.
    pub detected_components: Vec<DetectedComponent>,

    /// How to start the game through its launcher (set by the scanners).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch: Option<LaunchInfo>,

    // UI customization (not set by the scanner).
    pub is_hidden: bool,
    pub display_order: i32,
}

impl Game {
    pub fn is_manual(&self) -> bool {
        self.platform == GamePlatform::Manual
    }

    pub fn has_upscaler(&self) -> bool {
        self.dlss_path.is_some()
            || self.dlss_frame_gen_path.is_some()
            || self.fsr_path.is_some()
            || self.xess_path.is_some()
            || self.is_optiscaler_installed
    }
}

#[cfg(test)]
mod launch_tests {
    use super::*;

    #[test]
    fn a_game_written_without_launch_info_loads_and_saves_without_it() {
        let json = r#"{"Name":"G","InstallPath":"/g","Platform":1,"AppId":"x"}"#;
        let game: Game = serde_json::from_str(json).unwrap();
        assert!(game.launch.is_none());
        let out = serde_json::to_value(&game).unwrap();
        assert!(out.get("Launch").is_none());
    }

    #[test]
    fn launch_info_round_trips_and_omits_empty_fields() {
        let game = Game {
            launch: Some(LaunchInfo {
                launcher: "heroic".into(),
                id: "Sugar".into(),
                runner: Some("legendary".into()),
                ..LaunchInfo::default()
            }),
            platform: GamePlatform::Amazon,
            ..Game::default()
        };
        let out = serde_json::to_value(&game).unwrap();
        assert_eq!(out["Launch"]["Launcher"], "heroic");
        assert!(out["Launch"].get("Slug").is_none());
        assert!(out["Launch"].get("Flatpak").is_none());
        assert_eq!(out["Platform"], 9);
        assert_eq!(serde_json::from_value::<Game>(out).unwrap(), game);
    }
}
