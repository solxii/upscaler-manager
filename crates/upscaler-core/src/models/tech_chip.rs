// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Models/TechChip.cs: the "DLSS" / "FSR" / "XeSS" tags on a game card.
//!
//! Presence only, deliberately no version: a card cannot say which of several files
//! under one technology will actually load.

use super::game::{Game, TechRole};

/// Who makes a technology, which decides the colour it is shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TechVendor {
    Other,
    Nvidia,
    Amd,
    Intel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TechChip {
    pub label: String,
    pub vendor: TechVendor,
}

impl TechChip {
    /// One chip per technology present in the game, from the per-file detection
    /// (so files this app installed still count). Upscalers first, then frame
    /// generation; a stable order.
    pub fn for_game(game: &Game) -> Vec<TechChip> {
        let mut chips: Vec<TechChip> = Vec::new();
        for c in game
            .detected_components
            .iter()
            .filter(|c| matches!(c.role, TechRole::Upscaler | TechRole::FrameGeneration))
        {
            let label = short_name(&c.technology);
            if !chips.iter().any(|chip| chip.label == label) {
                chips.push(TechChip {
                    label,
                    vendor: vendor_of(&c.vendor),
                });
            }
        }
        chips.sort_by_key(|chip| order(&chip.label));
        chips
    }
}

/// Chip-sized names; the catalogue's full names are written for the details page.
pub fn short_name(technology: &str) -> String {
    let lower = technology.to_lowercase();
    let starts = |prefix: &str| lower.starts_with(&prefix.to_lowercase());
    let short = if starts("DLSS Frame Generation") {
        "DLSS FG"
    } else if starts("DLSS Ray Reconstruction") {
        "DLSS RR"
    } else if starts("DLSS") {
        "DLSS"
    } else if starts("XeSS Frame Generation") {
        "XeSS FG"
    } else if starts("XeSS") {
        "XeSS"
    } else if starts("FSR Frame Generation") {
        "FSR FG"
    } else if starts("FSR") {
        "FSR"
    } else if starts("Nukem") {
        "Nukem FG"
    } else {
        return technology.to_string();
    };
    short.to_string()
}

fn order(short_name: &str) -> u8 {
    match short_name {
        "DLSS" => 0,
        "FSR" => 1,
        "XeSS" => 2,
        "DLSS RR" => 3,
        "DLSS FG" => 4,
        "FSR FG" => 5,
        "XeSS FG" => 6,
        "Nukem FG" => 7,
        _ => 8,
    }
}

pub fn vendor_of(vendor: &str) -> TechVendor {
    let lower = vendor.to_lowercase();
    if lower.contains("nvidia") {
        TechVendor::Nvidia
    } else if lower.contains("amd") {
        TechVendor::Amd
    } else if lower.contains("intel") {
        TechVendor::Intel
    } else {
        TechVendor::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::game::{ComponentSource, DetectedComponent};

    fn game_with(parts: &[(&str, &str, TechRole, Option<&str>)]) -> Game {
        let mut game = Game {
            name: "Test".into(),
            install_path: "/games/test".into(),
            ..Game::default()
        };
        for (tech, vendor, role, version) in parts {
            game.detected_components.push(DetectedComponent {
                technology: tech.to_string(),
                vendor: vendor.to_string(),
                role: *role,
                version: version.map(str::to_string),
                file_name: format!("{tech}.dll"),
                ..DetectedComponent::default()
            });
        }
        game
    }

    fn labels(game: &Game) -> Vec<String> {
        TechChip::for_game(game)
            .into_iter()
            .map(|c| c.label)
            .collect()
    }

    #[test]
    fn an_upscaler_this_app_installed_still_appears() {
        let mut game = game_with(&[(
            "FSR (FidelityFX upscaler)",
            "AMD",
            TechRole::Upscaler,
            Some("4.0.2.1"),
        )]);
        game.detected_components[0].source = ComponentSource::Manager;
        let chips = TechChip::for_game(&game);
        assert_eq!(
            chips,
            [TechChip {
                label: "FSR".into(),
                vendor: TechVendor::Amd
            }]
        );
    }

    #[test]
    fn one_chip_per_technology_however_many_files_carry_it() {
        let game = game_with(&[
            (
                "FSR (FidelityFX upscaler)",
                "AMD",
                TechRole::Upscaler,
                Some("3.1.0"),
            ),
            (
                "FSR (FidelityFX upscaler)",
                "AMD",
                TechRole::Upscaler,
                Some("4.1.1.2740"),
            ),
            ("DLSS", "Nvidia", TechRole::Upscaler, Some("310.2.0")),
        ]);
        assert_eq!(labels(&game), ["DLSS", "FSR"]);
    }

    #[test]
    fn no_version_is_ever_put_on_a_chip() {
        let game = game_with(&[
            (
                "FSR (FidelityFX upscaler)",
                "AMD",
                TechRole::Upscaler,
                Some("4.0.2.1"),
            ),
            (
                "FSR 3 (older API)",
                "AMD",
                TechRole::Upscaler,
                Some("4.1.1.2740"),
            ),
        ]);
        assert_eq!(labels(&game), ["FSR"]);
    }

    #[test]
    fn a_file_with_no_version_still_gets_a_chip() {
        let game = game_with(&[("XeSS", "Intel", TechRole::Upscaler, None)]);
        assert_eq!(
            TechChip::for_game(&game),
            [TechChip {
                label: "XeSS".into(),
                vendor: TechVendor::Intel
            }]
        );
    }

    #[test]
    fn runtimes_and_latency_libraries_are_not_chips() {
        let game = game_with(&[
            (
                "FidelityFX runtime (DX12)",
                "AMD",
                TechRole::Runtime,
                Some("2.3.0"),
            ),
            ("XeLL", "Intel", TechRole::LatencyReduction, Some("1.3.0")),
            ("DLSS", "Nvidia", TechRole::Upscaler, Some("310.2")),
        ]);
        assert_eq!(labels(&game), ["DLSS"]);
    }

    #[test]
    fn upscalers_come_before_frame_generation() {
        let game = game_with(&[
            (
                "Nukem DLSSG-to-FSR3",
                "Nukem (mod)",
                TechRole::FrameGeneration,
                None,
            ),
            (
                "DLSS Frame Generation",
                "Nvidia",
                TechRole::FrameGeneration,
                Some("310.1"),
            ),
            ("XeSS", "Intel", TechRole::Upscaler, Some("2.0.2")),
            ("DLSS", "Nvidia", TechRole::Upscaler, Some("310.2")),
        ]);
        assert_eq!(labels(&game), ["DLSS", "XeSS", "DLSS FG", "Nukem FG"]);
    }

    #[test]
    fn a_game_with_nothing_detected_has_no_chips() {
        assert!(TechChip::for_game(&Game::default()).is_empty());
    }

    #[test]
    fn vendors_map_to_their_colour_group() {
        for (v, e) in [
            ("Nvidia", TechVendor::Nvidia),
            ("AMD", TechVendor::Amd),
            ("Intel", TechVendor::Intel),
            ("Nukem (mod)", TechVendor::Other),
            ("OptiScaler project", TechVendor::Other),
        ] {
            assert_eq!(vendor_of(v), e, "{v}");
        }
    }

    #[test]
    fn long_catalogue_names_shorten_for_a_chip() {
        for (full, e) in [
            ("DLSS Frame Generation", "DLSS FG"),
            ("DLSS Ray Reconstruction", "DLSS RR"),
            ("FSR (FidelityFX upscaler)", "FSR"),
            ("FSR 3 (older API)", "FSR"),
            ("XeSS Frame Generation", "XeSS FG"),
        ] {
            assert_eq!(short_name(full), e);
        }
    }
}
