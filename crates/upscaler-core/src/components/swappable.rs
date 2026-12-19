// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Components/SwappableDlls.cs.
//!
//! The DLLs that can be replaced with a newer build of themselves.
//!
//! A game loads whatever build is sitting in that file, so dropping a newer one in upgrades
//! the game with nothing hooked and nothing to configure. It works because the vendors keep
//! these ABIs stable across builds, which is why the list is short and specific rather than
//! "any DLL".
//!
//! why: names are matched case-insensitively, which is a deliberate difference from DLSS
//! Swapper. It compares exact case and gets away with it on NTFS; on ext4 a game shipping
//! NvNgx_Dlss.dll would never be seen.
//!
//! The two FidelityFX runtimes are here, guarded: one filename covers both SDK generations
//! and a swap across them is refused. FSR 4 is not reachable this way: it goes in as a set,
//! through the FSR 4 swap planner. See docs/fidelityfx.md for both.

/// One swappable (or formerly swappable) file.
#[derive(Debug)]
pub struct SwappableDll {
    /// The file as it sits in the game folder.
    pub file_name: &'static str,
    /// Which technology it implements, named as in the catalogue so a game's detected
    /// components line up with its rows without a second table.
    pub technology: &'static str,
    /// Short name for a row heading, e.g. "DLSS".
    pub label: &'static str,
    /// What a player gets from replacing it, or the caveat.
    pub note: &'static str,
}

pub static ALL: &[SwappableDll] = &[
    SwappableDll {
        file_name: "nvngx_dlss.dll",
        technology: "DLSS",
        label: "DLSS",
        note: "The upscaler itself. A newer build brings newer presets and, from 310.x, the transformer model — usually the single most worthwhile swap.",
    },
    SwappableDll {
        file_name: "nvngx_dlssd.dll",
        technology: "DLSS Ray Reconstruction",
        label: "DLSS Ray Reconstruction",
        note: "The ray-tracing denoiser. Swapping it changes how denoised reflections and lighting look.",
    },
    SwappableDll {
        file_name: "nvngx_dlssg.dll",
        technology: "DLSS Frame Generation",
        label: "DLSS Frame Generation",
        note: "Nvidia's frame generation. Newer builds are generally better behaved, but this one is the most likely to misbehave if the game expects an older build.",
    },
    SwappableDll {
        file_name: "libxess.dll",
        technology: "XeSS",
        label: "XeSS",
        note: "Intel's upscaler. Runs on any modern GPU, and newer builds have improved markedly, so this is worth swapping even on non-Intel hardware.",
    },
    SwappableDll {
        file_name: "libxess_dx11.dll",
        technology: "XeSS (DX11)",
        label: "XeSS (DX11)",
        note: "The DX11 build of Intel's upscaler.",
    },
    SwappableDll {
        file_name: "libxess_fg.dll",
        technology: "XeSS Frame Generation",
        label: "XeSS Frame Generation",
        note: "Intel's frame generation.",
    },
    SwappableDll {
        file_name: "libxell.dll",
        technology: "XeLL",
        label: "XeLL",
        note: "Intel's latency reduction. Not an upscaler, but it ships and swaps the same way.",
    },
    SwappableDll {
        file_name: "amd_fidelityfx_dx12.dll",
        technology: "FidelityFX runtime (DX12)",
        label: "FSR (DX12)",
        note: "AMD's runtime. A newer build of the same SDK generation raises the FSR version the game can run; a build of the other generation is refused.",
    },
    SwappableDll {
        file_name: "amd_fidelityfx_vk.dll",
        technology: "FidelityFX runtime (Vulkan)",
        label: "FSR (Vulkan)",
        note: "The Vulkan build of AMD's runtime, with the same generation rule as the DX12 one.",
    },
];

/// Files this app no longer offers to swap, recognised so an existing swap can still be
/// undone.
///
/// why: somebody may already have swapped one, and their game's original is in this app's
/// backup store with nothing else pointing at it. Dropping the name outright would leave
/// that game carrying a file the app installed, with no row to undo it.
pub static RETIRED: &[SwappableDll] = &[
    SwappableDll {
        file_name: "amd_fidelityfx_loader_dx12.dll",
        technology: "FidelityFX loader (DX12)",
        label: "FidelityFX loader",
        note: "No longer swapped by this app. Reverting puts back the build your game shipped.",
    },
    SwappableDll {
        file_name: "amd_fidelityfx_upscaler_dx12.dll",
        technology: "FSR (FidelityFX upscaler)",
        label: "FSR upscaler",
        note: "No longer swapped by this app — OptiScaler installs and manages this file instead. Reverting puts back the build your game shipped.",
    },
    SwappableDll {
        file_name: "amd_fidelityfx_framegeneration_dx12.dll",
        technology: "FSR Frame Generation",
        label: "FSR Frame Generation",
        note: "No longer swapped by this app. Reverting puts back the build your game shipped.",
    },
    SwappableDll {
        file_name: "amd_fidelityfx_denoiser_dx12.dll",
        technology: "FidelityFX denoiser (DX12)",
        label: "FidelityFX denoiser",
        note: "No longer swapped by this app. Reverting puts back the build your game shipped.",
    },
    SwappableDll {
        file_name: "amd_fidelityfx_radiancecache_dx12.dll",
        technology: "FidelityFX radiance cache (DX12)",
        label: "FidelityFX radiance cache",
        note: "No longer swapped by this app. Reverting puts back the build your game shipped.",
    },
    SwappableDll {
        file_name: "amdxcffx64.dll",
        technology: "AMD FSR 4 runtime (or a community INT8 build)",
        label: "FSR 4 runtime",
        note: "No longer swapped by this app — OptiScaler installs and manages this file instead. Reverting puts back the build your game shipped.",
    },
];

fn find<'a>(table: &'a [SwappableDll], file_name: &str) -> Option<&'a SwappableDll> {
    table
        .iter()
        .find(|d| d.file_name.eq_ignore_ascii_case(file_name))
}

/// Every swappable filename, for scanning.
pub fn file_names() -> impl Iterator<Item = &'static str> {
    ALL.iter().map(|d| d.file_name)
}

/// What this file is, retired files included - so an existing swap can still be described
/// and undone. Use [`is_swappable`] to decide whether to offer a swap.
pub fn for_file(file_name: &str) -> Option<&'static SwappableDll> {
    find(ALL, file_name).or_else(|| find(RETIRED, file_name))
}

/// True when a new swap of this file can be offered. Case-insensitive, deliberately.
pub fn is_swappable(file_name: &str) -> bool {
    find(ALL, file_name).is_some()
}

/// True when this app once swapped this file but no longer does. Such a file is shown only
/// where a swap record exists, and only to revert it.
pub fn is_retired(file_name: &str) -> bool {
    !is_swappable(file_name) && find(RETIRED, file_name).is_some()
}

/// Display order of the offered files: how a game's page lists them, matching the catalogue
/// - upscalers, then frame generation, then latency. Retired files sort last.
const DISPLAY_ORDER: [&str; 9] = [
    // Upscalers first - the swaps that change how a game looks.
    "nvngx_dlss.dll",
    "amd_fidelityfx_dx12.dll",
    "amd_fidelityfx_vk.dll",
    "libxess.dll",
    "libxess_dx11.dll",
    "nvngx_dlssd.dll",
    // Then frame generation.
    "nvngx_dlssg.dll",
    "libxess_fg.dll",
    // Then everything that ships the same way without being an upscaler.
    "libxell.dll",
];

pub fn display_order(file_name: &str) -> usize {
    DISPLAY_ORDER
        .iter()
        .position(|n| n.eq_ignore_ascii_case(file_name))
        .unwrap_or(DISPLAY_ORDER.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::{catalog, fidelityfx_layout::*, fidelityfx_version};

    const ALL_FFX: [&str; 7] = [
        "amd_fidelityfx_dx12.dll",
        "amd_fidelityfx_vk.dll",
        "amd_fidelityfx_loader_dx12.dll",
        "amd_fidelityfx_upscaler_dx12.dll",
        "amd_fidelityfx_framegeneration_dx12.dll",
        "amd_fidelityfx_denoiser_dx12.dll",
        "amd_fidelityfx_radiancecache_dx12.dll",
    ];

    #[test]
    fn every_fidelityfx_role_maps_to_a_file_we_still_describe() {
        for name in ALL_FFX {
            assert!(catalog::for_file(name).is_some(), "{name}");
            assert!(for_file(name).is_some(), "{name}");
            assert_ne!(
                identify(name, Some("2.3.0.2740"), None),
                FidelityFxRole::NotFidelityFx
            );
        }
    }

    #[test]
    fn the_two_runtimes_are_swappable_and_the_sdk2_modules_are_not() {
        for name in ["amd_fidelityfx_dx12.dll", "amd_fidelityfx_vk.dll"] {
            assert!(is_swappable(name), "{name}");
            assert!(!is_retired(name));
        }
        for name in [
            "amd_fidelityfx_loader_dx12.dll",
            "amd_fidelityfx_upscaler_dx12.dll",
            "amd_fidelityfx_framegeneration_dx12.dll",
            "amd_fidelityfx_denoiser_dx12.dll",
            "amd_fidelityfx_radiancecache_dx12.dll",
            "amdxcffx64.dll",
        ] {
            assert!(!is_swappable(name), "{name} is still offered");
            assert!(is_retired(name), "{name} is not retired");
            assert!(for_file(name).is_some());
            assert!(catalog::for_file(name).is_some());
        }
    }

    #[test]
    fn what_is_offered_is_dlss_xess_and_the_two_fidelityfx_runtimes() {
        let mut names: Vec<&str> = ALL.iter().map(|d| d.file_name).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "amd_fidelityfx_dx12.dll",
                "amd_fidelityfx_vk.dll",
                "libxell.dll",
                "libxess.dll",
                "libxess_dx11.dll",
                "libxess_fg.dll",
                "nvngx_dlss.dll",
                "nvngx_dlssd.dll",
                "nvngx_dlssg.dll",
            ]
        );
    }

    #[test]
    fn an_offered_file_is_never_also_retired() {
        for offered in ALL {
            assert!(!is_retired(offered.file_name));
        }
        for retired in RETIRED {
            assert!(!is_swappable(retired.file_name));
        }
    }

    #[test]
    fn every_offered_file_still_has_its_own_place_in_the_ordering() {
        let orders: Vec<usize> = ALL.iter().map(|d| display_order(d.file_name)).collect();
        let unique: std::collections::HashSet<_> = orders.iter().collect();
        assert_eq!(orders.len(), unique.len());
        assert_eq!(display_order("amdxcffx64.dll"), 9);
        assert_eq!(file_names().count(), ALL.len());
    }

    #[test]
    fn every_translated_file_is_one_we_both_describe_and_swap() {
        for name in ["amd_fidelityfx_dx12.dll", "amd_fidelityfx_vk.dll"] {
            assert!(fidelityfx_version::translates(name));
            assert!(catalog::for_file(name).is_some());
            assert!(is_swappable(name));
        }
    }
}
