// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Components/UpscalerCatalog.cs.
//!
//! What each upscaling-related file next to a game actually is. Kept as data, like the
//! component registry: the analyzer scans for these names and the details view renders
//! whatever comes back, so adding a technology is one row here rather than changes in
//! three places.
//!
//! The wording is aimed at a player deciding what to turn on, not at a developer.

use crate::models::TechRole;

/// One catalogued file.
#[derive(Debug)]
pub struct TechDefinition {
    /// File to look for, matched case-insensitively.
    pub file_name: &'static str,
    /// Display name.
    pub technology: &'static str,
    /// What it does.
    pub role: TechRole,
    /// Who makes it.
    pub vendor: &'static str,
    /// One sentence a player can act on.
    pub explanation: &'static str,
}

pub static ALL: &[TechDefinition] = &[
    TechDefinition {
        file_name: "nvngx_dlss.dll",
        technology: "DLSS",
        role: TechRole::Upscaler,
        vendor: "Nvidia",
        explanation: "Nvidia's upscaler. Normally GeForce RTX only — OptiScaler is what lets a game's DLSS option drive FSR or XeSS instead.",
    },
    TechDefinition {
        file_name: "nvngx_dlssd.dll",
        technology: "DLSS Ray Reconstruction",
        role: TechRole::Upscaler,
        vendor: "Nvidia",
        explanation: "Nvidia's ray-tracing denoiser, used in place of the game's own.",
    },
    TechDefinition {
        file_name: "libxess.dll",
        technology: "XeSS",
        role: TechRole::Upscaler,
        vendor: "Intel",
        explanation: "Intel's upscaler. Runs on any modern GPU, and best on Intel Arc.",
    },
    TechDefinition {
        file_name: "libxess_dx11.dll",
        technology: "XeSS (DX11)",
        role: TechRole::Upscaler,
        vendor: "Intel",
        explanation: "The DX11 build of Intel's upscaler, shipped alongside libxess.dll by games that need it.",
    },
    TechDefinition {
        file_name: "amd_fidelityfx_upscaler_dx12.dll",
        technology: "FSR (FidelityFX upscaler)",
        role: TechRole::Upscaler,
        vendor: "AMD",
        explanation: "AMD's upscaling module, introduced when FidelityFX SDK 2.0.0 split the runtime into separate effects. This is the file FSR 4 lives in, so its version is the FSR version you actually get — AMD's SDK 2.3.0 build of it is FSR 4.1.1.",
    },
    TechDefinition {
        file_name: "ffx_fsr2_api_x64.dll",
        technology: "FSR 2 (older API)",
        role: TechRole::Upscaler,
        vendor: "AMD",
        explanation: "An older FSR 2 build linked directly into the game.",
    },
    TechDefinition {
        file_name: "ffx_fsr2_api_dx12_x64.dll",
        technology: "FSR 2 (older API, DX12)",
        role: TechRole::Upscaler,
        vendor: "AMD",
        explanation: "An older FSR 2 build linked directly into the game.",
    },
    TechDefinition {
        file_name: "ffx_fsr2_api_vk_x64.dll",
        technology: "FSR 2 (older API, Vulkan)",
        role: TechRole::Upscaler,
        vendor: "AMD",
        explanation: "An older FSR 2 build linked directly into the game.",
    },
    TechDefinition {
        file_name: "ffx_fsr3_api_x64.dll",
        technology: "FSR 3 (older API)",
        role: TechRole::Upscaler,
        vendor: "AMD",
        explanation: "An older FSR 3 build linked directly into the game.",
    },
    TechDefinition {
        file_name: "ffx_fsr3_api_dx12_x64.dll",
        technology: "FSR 3 (older API, DX12)",
        role: TechRole::Upscaler,
        vendor: "AMD",
        explanation: "An older FSR 3 build linked directly into the game.",
    },
    TechDefinition {
        file_name: "nvngx_dlssg.dll",
        technology: "DLSS Frame Generation",
        role: TechRole::FrameGeneration,
        vendor: "Nvidia",
        explanation: "Nvidia's frame generation. On AMD it only works through a mod such as Nukem's.",
    },
    TechDefinition {
        file_name: "amd_fidelityfx_framegeneration_dx12.dll",
        technology: "FSR Frame Generation",
        role: TechRole::FrameGeneration,
        vendor: "AMD",
        explanation: "AMD's frame generation module; its version is the FSR frame generation version.",
    },
    TechDefinition {
        file_name: "libxess_fg.dll",
        technology: "XeSS Frame Generation",
        role: TechRole::FrameGeneration,
        vendor: "Intel",
        explanation: "Intel's frame generation.",
    },
    TechDefinition {
        file_name: "dlssg_to_fsr3_amd_is_better.dll",
        technology: "Nukem DLSSG-to-FSR3",
        role: TechRole::FrameGeneration,
        vendor: "Nukem (mod)",
        explanation: "Turns a game's DLSS frame generation into FSR 3 frame generation, so it works on AMD.",
    },
    TechDefinition {
        file_name: "nvapi64.dll",
        technology: "fakenvapi",
        role: TechRole::LatencyReduction,
        vendor: "OptiScaler project",
        explanation: "Stands in for Nvidia's driver library so a game's Reflex setting drives AMD Anti-Lag 2 or LatencyFlex.",
    },
    TechDefinition {
        file_name: "libxell.dll",
        technology: "XeLL",
        role: TechRole::LatencyReduction,
        vendor: "Intel",
        explanation: "Intel's latency reduction.",
    },
    TechDefinition {
        file_name: "amdxcffx64.dll",
        technology: "AMD FSR 4 runtime (or a community INT8 build)",
        role: TechRole::Runtime,
        vendor: "AMD",
        explanation: "The slot AMD's FSR 4 library occupies. AMD's own binary is proprietary and never downloaded for you — you supply it. Newer community INT8 builds also ship under this exact name, so this file may be either; the two cannot be told apart by name alone. When it sits next to an OptiScaler upscaler library, which of the two actually runs is OptiScaler's choice, not something that can be read off the files.",
    },
    TechDefinition {
        file_name: "amd_fidelityfx_dx12.dll",
        technology: "FidelityFX runtime (DX12)",
        role: TechRole::Runtime,
        vendor: "AMD",
        explanation: "Either a FidelityFX SDK 1 library with every effect inside it, or — from SDK 2 onwards — the loader under its old, deliberately compatible name. In the second case it holds no effect code, and its version is the SDK version rather than an FSR version.",
    },
    TechDefinition {
        file_name: "amd_fidelityfx_loader_dx12.dll",
        technology: "FidelityFX loader (DX12)",
        role: TechRole::Runtime,
        vendor: "AMD",
        explanation: "The FidelityFX SDK 2 loader. Contains no effect code — it loads the effect modules beside it — and carries the SDK version.",
    },
    TechDefinition {
        file_name: "amd_fidelityfx_vk.dll",
        technology: "FidelityFX runtime (Vulkan)",
        role: TechRole::Runtime,
        vendor: "AMD",
        explanation: "The Vulkan build of AMD's FidelityFX library.",
    },
    TechDefinition {
        file_name: "amd_fidelityfx_denoiser_dx12.dll",
        technology: "FidelityFX denoiser (DX12)",
        role: TechRole::Runtime,
        vendor: "AMD",
        explanation: "AMD's ray-tracing denoiser, loaded through the FidelityFX runtime.",
    },
    TechDefinition {
        file_name: "amd_fidelityfx_radiancecache_dx12.dll",
        technology: "FidelityFX radiance cache (DX12)",
        role: TechRole::Runtime,
        vendor: "AMD",
        explanation: "AMD's radiance cache, loaded through the FidelityFX runtime.",
    },
    TechDefinition {
        file_name: "OptiPatcher.asi",
        technology: "OptiPatcher",
        role: TechRole::Runtime,
        vendor: "OptiScaler project",
        explanation: "Patches a game's \"is this an Nvidia card?\" checks in memory, so DLSS options stay visible.",
    },
];

/// Every filename worth scanning for.
pub fn file_names() -> impl Iterator<Item = &'static str> {
    ALL.iter().map(|d| d.file_name)
}

/// What a file is, or `None` when it is not one we describe.
pub fn for_file(file_name: &str) -> Option<&'static TechDefinition> {
    ALL.iter()
        .find(|d| d.file_name.eq_ignore_ascii_case(file_name))
}

/// Section heading for a role, in the order the details view shows them.
pub fn role_heading(role: TechRole) -> &'static str {
    match role {
        TechRole::Upscaler => "Upscalers",
        TechRole::FrameGeneration => "Frame generation",
        TechRole::LatencyReduction => "Latency reduction",
        TechRole::Runtime => "Supporting libraries",
    }
}

/// Display order of the sections.
pub fn role_order(role: TechRole) -> i32 {
    match role {
        TechRole::Upscaler => 0,
        TechRole::FrameGeneration => 1,
        TechRole::LatencyReduction => 2,
        TechRole::Runtime => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_catalogued_file_is_described() {
        // A row with no explanation would render as a blank line in the details view.
        for def in ALL {
            assert!(!def.technology.trim().is_empty(), "{}", def.file_name);
            assert!(!def.vendor.trim().is_empty(), "{}", def.file_name);
            assert!(!def.explanation.trim().is_empty(), "{}", def.file_name);
        }
    }

    #[test]
    fn catalogue_has_no_duplicate_file_names() {
        let mut seen = std::collections::HashSet::new();
        for def in ALL {
            assert!(
                seen.insert(def.file_name.to_ascii_lowercase()),
                "{}",
                def.file_name
            );
        }
    }

    #[test]
    fn catalogue_covers_the_technologies_the_app_installs() {
        for f in [
            "amd_fidelityfx_upscaler_dx12.dll",
            "amdxcffx64.dll",
            "nvapi64.dll",
            "dlssg_to_fsr3_amd_is_better.dll",
            "OptiPatcher.asi",
        ] {
            assert!(for_file(f).is_some(), "{f}");
        }
        assert!(for_file("NVNGX_DLSS.DLL").is_some());
        assert!(for_file("unknown.dll").is_none());
    }

    #[test]
    fn roles_have_headings_in_order() {
        assert_eq!(role_heading(TechRole::Runtime), "Supporting libraries");
        assert!(role_order(TechRole::Upscaler) < role_order(TechRole::Runtime));
        assert_eq!(file_names().count(), ALL.len());
    }
}
