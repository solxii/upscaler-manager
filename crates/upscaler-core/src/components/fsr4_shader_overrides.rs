// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces the pure parts of Services/Fsr4ShaderOverrides.cs: which build fits which GPU,
//! why one is refused, and what OptiScaler's overlay calls it. The download and zip
//! extraction (ComponentManagementService) belong to the network/installer modules.
//!
//! The FSR 4.1.1 builds from zgauthier2000/fsr4-shader-performance-overrides: AMD's own
//! `amd_fidelityfx_upscaler_dx12.dll` with its slowest shaders rewritten.
//!
//! why the generation matters: every build lifts AMD's GPU check, and RX 9000 runs a
//! different FSR 4 model - so on an RX 9000 a build would run the RDNA 3 model in place of
//! the one the card is meant to run.

use crate::gpu::RadeonGeneration;

/// Which of the faster FSR 4.1.1 builds: the one with AMD's image, or the faster one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FasterFsr4Kind {
    /// AMD's image byte for byte, about 25-30% cheaper at 4K on RX 7000.
    #[default]
    Exact,
    /// About twice as fast as AMD's; softer, with frame times that alternate.
    Lossy,
}

pub const REPO_OWNER: &str = "zgauthier2000";
pub const REPO_NAME: &str = "fsr4-shader-performance-overrides";
pub const DLL_NAME: &str = "amd_fidelityfx_upscaler_dx12.dll";

/// The only AMD build the rewritten shaders are matched to. Any other version has different
/// shaders, and the replacement would not be the same upscaler.
pub const REQUIRED_BASE_VERSION: &str = "4.1.1.2740";

const CARD_ASSET: &str = "fsr4.1.1-cyboman.zip";
const IGPU_ASSET: &str = "fsr4.1.1-igpu-cyboman.zip";

/// The release asset for a GPU, or `None` when none is built for it. Since release
/// dll-2026-10-09 there are two: one for RX 7000 and RX 6000 cards, one for graphics built
/// into the processor, the Steam Deck's included. Each holds an exact and a lossy build.
pub fn asset_for(generation: RadeonGeneration) -> Option<&'static str> {
    match generation {
        RadeonGeneration::Rdna3 | RadeonGeneration::Rdna2 => Some(CARD_ASSET),
        RadeonGeneration::Rdna3Integrated
        | RadeonGeneration::Rdna2Integrated
        | RadeonGeneration::SteamDeck => Some(IGPU_ASSET),
        _ => None,
    }
}

/// The path of the chosen build inside either zip.
pub fn entry_for(kind: FasterFsr4Kind) -> String {
    format!(
        "{}/{DLL_NAME}",
        if kind == FasterFsr4Kind::Lossy {
            "lossy"
        } else {
            "exact"
        }
    )
}

/// Why a GPU is offered nothing, or `None` when it is offered both builds.
pub fn refusal_for(generation: RadeonGeneration) -> Option<&'static str> {
    match generation {
        RadeonGeneration::Rdna4 => Some(
            "Not for RX 9000: these builds lift AMD's GPU check, and an RX 9000 would run the RDNA 3 model instead of its own.",
        ),
        RadeonGeneration::NotRadeon => Some("Built for Radeon cards only."),
        RadeonGeneration::Unknown => Some(
            "Could not tell which Radeon generation this GPU is, so no build can be chosen safely.",
        ),
        _ => None,
    }
}

/// What OptiScaler's overlay names the upscaler when the build is the one loaded.
pub fn overlay_label(generation: RadeonGeneration, kind: FasterFsr4Kind) -> &'static str {
    let integrated = asset_for(generation) == Some(IGPU_ASSET);
    match (integrated, kind) {
        (true, FasterFsr4Kind::Lossy) => "4.1.1-igpu-lossy-cyboman",
        (true, _) => "4.1.1-igpu-cyboman",
        (false, FasterFsr4Kind::Lossy) => "4.1.1-lossy-cyboman",
        _ => "4.1.1-cyboman",
    }
}

/// Why the upscaler OptiScaler installed cannot be replaced, or `None` when it can: the
/// rewritten shaders are matched to [`REQUIRED_BASE_VERSION`] only.
pub fn base_mismatch(installed_file_version: Option<&str>) -> Option<String> {
    match installed_file_version {
        Some(v) if v == REQUIRED_BASE_VERSION => None,
        None => Some(format!(
            "This OptiScaler release ships no {DLL_NAME}, and the faster builds replace that file."
        )),
        Some(v) => Some(format!(
            "This OptiScaler release ships FSR {v}; the faster builds are made from {REQUIRED_BASE_VERSION} only."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use RadeonGeneration::*;

    #[test]
    fn cards_and_integrated_graphics_get_their_own_zip() {
        for (generation, asset) in [
            (Rdna3, "fsr4.1.1-cyboman.zip"),
            (Rdna2, "fsr4.1.1-cyboman.zip"),
            (SteamDeck, "fsr4.1.1-igpu-cyboman.zip"),
            (Rdna3Integrated, "fsr4.1.1-igpu-cyboman.zip"),
            (Rdna2Integrated, "fsr4.1.1-igpu-cyboman.zip"),
        ] {
            assert_eq!(asset_for(generation), Some(asset));
            assert_eq!(refusal_for(generation), None);
        }
    }

    #[test]
    fn everything_else_is_refused_with_a_reason() {
        for generation in [Rdna4, NotRadeon, Unknown] {
            assert!(refusal_for(generation).is_some());
            assert_eq!(asset_for(generation), None);
        }
        assert!(refusal_for(Rdna4).unwrap().contains("RX 9000"));
    }

    #[test]
    fn the_overlay_label_is_the_one_the_author_publishes() {
        for (generation, kind, label) in [
            (Rdna3, FasterFsr4Kind::Exact, "4.1.1-cyboman"),
            (Rdna2, FasterFsr4Kind::Lossy, "4.1.1-lossy-cyboman"),
            (SteamDeck, FasterFsr4Kind::Exact, "4.1.1-igpu-cyboman"),
            (
                Rdna3Integrated,
                FasterFsr4Kind::Lossy,
                "4.1.1-igpu-lossy-cyboman",
            ),
        ] {
            assert_eq!(overlay_label(generation, kind), label);
        }
    }

    #[test]
    fn the_folder_in_the_zip_picks_the_build() {
        assert_eq!(
            entry_for(FasterFsr4Kind::Exact),
            "exact/amd_fidelityfx_upscaler_dx12.dll"
        );
        assert_eq!(
            entry_for(FasterFsr4Kind::Lossy),
            "lossy/amd_fidelityfx_upscaler_dx12.dll"
        );
    }

    #[test]
    fn only_amds_own_411_build_may_be_replaced() {
        assert_eq!(base_mismatch(Some("4.1.1.2740")), None);
        assert!(base_mismatch(Some("4.1.0.0")).unwrap().contains("4.1.0.0"));
        assert!(base_mismatch(None).is_some());
    }
}
