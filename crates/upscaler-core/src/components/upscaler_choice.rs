// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Components/UpscalerChoice.cs (the catalogue and the selection record; the
//! ini writing, `SelectUpscaler`, belongs to the installer).
//!
//! Which upscaler OptiScaler should actually run, for the install screen to offer. The
//! choice lives in `[Upscalers] Dx12Upscaler`, `Dx11Upscaler` and `VulkanUpscaler`, one
//! key per API.
//!
//! why: the lists below are OptiScaler's own, read from MenuCommon::AddDx12Backends,
//! AddDx11Backends and AddVulkanBackends - the same source that populates its overlay
//! picker - so this app cannot offer a combination OptiScaler would reject. That is also
//! why dlssd is absent: it is a denoiser path, and appears in none of the three.
//!
//! A code selects a family rather than a release: ffx covers FSR 2.3, 3.1 and 4.x alike,
//! and which one runs is decided by the FidelityFX provider index.

/// Which graphics API a game renders with, since the ini has a key per API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpscalerApi {
    Dx12,
    Dx11,
    Vulkan,
}

/// The `[Upscalers]` codes for one choice, one per API (`None` when unavailable there).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpscalerCodes {
    pub dx12: Option<&'static str>,
    pub dx11: Option<&'static str>,
    pub vulkan: Option<&'static str>,
}

impl UpscalerCodes {
    const fn all(dx12: &'static str, dx11: &'static str, vulkan: &'static str) -> Self {
        Self {
            dx12: Some(dx12),
            dx11: Some(dx11),
            vulkan: Some(vulkan),
        }
    }

    pub fn for_api(&self, api: UpscalerApi) -> Option<&'static str> {
        match api {
            UpscalerApi::Dx12 => self.dx12,
            UpscalerApi::Dx11 => self.dx11,
            UpscalerApi::Vulkan => self.vulkan,
        }
    }
}

/// One row of the catalogue.
#[derive(Debug)]
pub struct Choice {
    /// Stable identifier this app persists and writes to its manifest.
    pub id: &'static str,
    /// What the install screen calls it.
    pub label: &'static str,
    /// Whose upscaler it is, for the row's colour and wording.
    pub vendor: &'static str,
    /// One plain sentence on what choosing it means.
    pub note: &'static str,
    /// The modern `[Upscalers]` spellings.
    pub codes: UpscalerCodes,
    /// The pre-rename spellings, where a release used different ones. Only the FidelityFX
    /// family was renamed - `fsr31`/`fsr31_12` became `ffx`/`ffx_12` - and writing a code
    /// a given release does not understand silently falls back to its default.
    pub legacy_codes: Option<UpscalerCodes>,
    /// The GPU vendor this needs, or `None` for any. OptiScaler applies the same gate in
    /// its own picker: it hides DLSS unless the primary GPU is DLSS-capable.
    pub requires_gpu_vendor: Option<&'static str>,
}

impl Choice {
    /// True when this choice can be written for the given API at all.
    pub fn supports(&self, api: UpscalerApi) -> bool {
        self.codes.for_api(api).is_some_and(|c| !c.is_empty())
    }
}

/// Leave the choice to OptiScaler, which is its own default behaviour.
pub const AUTO_ID: &str = "auto";

/// The FidelityFX family - the one whose version needs choosing separately.
pub const FIDELITYFX_ID: &str = "ffx";

pub static ALL: &[Choice] = &[
    Choice {
        id: AUTO_ID,
        label: "Whatever OptiScaler picks",
        vendor: "",
        note: "OptiScaler chooses for each game and graphics API. A good default if you have no preference.",
        codes: UpscalerCodes::all("auto", "auto", "auto"),
        legacy_codes: None,
        requires_gpu_vendor: None,
    },
    Choice {
        id: FIDELITYFX_ID,
        label: "FSR (FidelityFX)",
        vendor: "AMD",
        note: "AMD's current upscaler. FSR 2.3, 3.1 and 4.x are all under this option; pick the version below.",
        codes: UpscalerCodes::all("ffx", "ffx_12", "ffx"),
        legacy_codes: Some(UpscalerCodes::all("fsr31", "fsr31_12", "fsr31_12")),
        requires_gpu_vendor: None,
    },
    Choice {
        id: "dlss",
        label: "DLSS",
        vendor: "Nvidia",
        note: "Nvidia's own upscaler. Needs a GeForce RTX card, so it's hidden on other GPUs.",
        codes: UpscalerCodes::all("dlss", "dlss", "dlss"),
        legacy_codes: None,
        requires_gpu_vendor: Some("Nvidia"),
    },
    Choice {
        id: "xess",
        label: "XeSS",
        vendor: "Intel",
        note: "Intel's upscaler. Runs on most modern GPUs, not just Intel Arc. In DirectX 11 games it runs through OptiScaler's DirectX 12 layer.",
        codes: UpscalerCodes::all("xess", "xess_12", "xess"),
        legacy_codes: None,
        requires_gpu_vendor: None,
    },
    Choice {
        id: "fsr22",
        label: "FSR 2.2",
        vendor: "AMD",
        note: "The older FSR 2.2. Try it if a game has problems with the current FSR.",
        codes: UpscalerCodes::all("fsr22", "fsr22_12", "fsr22"),
        legacy_codes: None,
        requires_gpu_vendor: None,
    },
    Choice {
        id: "fsr21",
        label: "FSR 2.1",
        vendor: "AMD",
        note: "The oldest FSR in OptiScaler. A fallback for games that won't work otherwise.",
        codes: UpscalerCodes::all("fsr21", "fsr21_12", "fsr21"),
        legacy_codes: None,
        requires_gpu_vendor: None,
    },
];

/// The choice with this id (case-insensitive), or `None` when the id is unknown.
pub fn for_id(id: &str) -> Option<&'static Choice> {
    ALL.iter().find(|c| c.id.eq_ignore_ascii_case(id))
}

/// The default: hand the decision to OptiScaler.
pub fn auto() -> &'static Choice {
    &ALL[0]
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

/// The choices worth offering for a given GPU, in display order.
///
/// `gpu_vendor` is matched loosely because it comes from a detected device string. When it
/// is unknown, everything is offered rather than nothing: guessing a user out of the
/// option they came for is worse than letting OptiScaler refuse it in the overlay.
pub fn available_for(gpu_vendor: Option<&str>) -> Vec<&'static Choice> {
    ALL.iter()
        .filter(|c| match (c.requires_gpu_vendor, gpu_vendor) {
            (None, _) | (_, None | Some("")) => true,
            (Some(needed), Some(v)) => contains_ignore_case(v, needed),
        })
        .collect()
}

/// True when this choice is barred on the given GPU - so a row can be shown with the
/// reason rather than quietly vanishing.
pub fn is_blocked_on(choice: &Choice, gpu_vendor: Option<&str>) -> bool {
    match (choice.requires_gpu_vendor, gpu_vendor) {
        (Some(needed), Some(v)) if !v.is_empty() => !contains_ignore_case(v, needed),
        _ => false,
    }
}

/// What the user asked OptiScaler to upscale with, as the install screen captured it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpscalerSelection {
    /// An id from the catalogue, or "auto" to leave it to OptiScaler.
    pub choice_id: String,
    /// For the FidelityFX family only: which provider to ask for, as an index into the
    /// newest-first list AMD reports. 0 is the newest and is exact; `None` leaves
    /// `[FSR] UpscalerIndex` alone.
    pub ffx_provider_index: Option<i32>,
}

impl UpscalerSelection {
    pub fn new(choice_id: &str, ffx_provider_index: Option<i32>) -> Self {
        Self {
            choice_id: choice_id.to_string(),
            ffx_provider_index,
        }
    }

    /// Leave it to OptiScaler.
    pub fn auto() -> Self {
        Self::new(AUTO_ID, None)
    }

    /// What "pre-enable FSR 4" used to mean: the FidelityFX family, newest provider.
    pub fn newest_fsr() -> Self {
        Self::new(FIDELITYFX_ID, Some(0))
    }

    /// The catalogue entry, falling back to Auto for an unknown id.
    pub fn choice(&self) -> &'static Choice {
        for_id(&self.choice_id).unwrap_or_else(auto)
    }

    /// True when this selects the FidelityFX family, where the version matters.
    pub fn is_fidelity_fx(&self) -> bool {
        self.choice_id.eq_ignore_ascii_case(FIDELITYFX_ID)
    }

    /// True when OptiScaler is left to decide.
    pub fn is_auto(&self) -> bool {
        self.choice_id.eq_ignore_ascii_case(AUTO_ID)
    }
}

impl Default for UpscalerSelection {
    fn default() -> Self {
        Self::auto()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KNOWN: [&str; 13] = [
        "auto", "xess", "xess_12", "fsr21", "fsr21_12", "fsr22", "fsr22_12", "fsr31", "fsr31_12",
        "ffx", "ffx_12", "dlss", "dlssd",
    ];

    #[test]
    fn every_choice_uses_a_code_optiscaler_defines() {
        for choice in ALL {
            for codes in [Some(choice.codes), choice.legacy_codes]
                .into_iter()
                .flatten()
            {
                for code in [codes.dx12, codes.dx11, codes.vulkan].into_iter().flatten() {
                    assert!(KNOWN.contains(&code), "{code}");
                }
            }
        }
    }

    #[test]
    fn the_dx12_codes_are_ones_the_overlay_also_offers() {
        let dx12 = ["auto", "xess", "fsr21", "fsr22", "ffx", "dlss"];
        for choice in ALL {
            assert!(dx12.contains(&choice.codes.dx12.unwrap()));
        }
    }

    #[test]
    fn dx11_uses_the_compatibility_layer_rather_than_native_xess() {
        assert_eq!(for_id("xess").unwrap().codes.dx11, Some("xess_12"));
    }

    #[test]
    fn only_the_fidelityfx_family_has_a_renamed_spelling() {
        for choice in ALL.iter().filter(|c| c.id != FIDELITYFX_ID) {
            assert!(choice.legacy_codes.is_none());
        }
        let legacy = for_id(FIDELITYFX_ID).unwrap().legacy_codes.unwrap();
        assert_eq!(legacy.dx12, Some("fsr31"));
    }

    #[test]
    fn dlss_is_offered_on_nvidia_and_withheld_elsewhere() {
        let has_dlss = |v| available_for(v).iter().any(|c| c.id == "dlss");
        assert!(has_dlss(Some("Nvidia")));
        assert!(!has_dlss(Some("AMD")));
        assert!(!has_dlss(Some("Intel")));
        assert!(has_dlss(None));
        assert!(has_dlss(Some("")));
        assert!(is_blocked_on(for_id("dlss").unwrap(), Some("AMD")));
        assert!(!is_blocked_on(for_id("dlss").unwrap(), None));
    }

    #[test]
    fn every_other_choice_is_offered_on_every_gpu() {
        for vendor in ["Nvidia", "AMD", "Intel"] {
            let offered = available_for(Some(vendor));
            for choice in ALL.iter().filter(|c| c.requires_gpu_vendor.is_none()) {
                assert!(offered.iter().any(|c| c.id == choice.id));
            }
        }
    }

    #[test]
    fn an_unknown_choice_id_falls_back_to_auto() {
        assert_eq!(
            UpscalerSelection::new("no-such-upscaler", Some(3))
                .choice()
                .id,
            AUTO_ID
        );
    }

    #[test]
    fn the_selection_knows_when_the_version_matters() {
        assert!(UpscalerSelection::newest_fsr().is_fidelity_fx());
        assert!(!UpscalerSelection::newest_fsr().is_auto());
        assert!(UpscalerSelection::auto().is_auto());
        assert!(!UpscalerSelection::auto().is_fidelity_fx());
        assert!(!UpscalerSelection::new("dlss", None).is_fidelity_fx());
        assert_eq!(UpscalerSelection::newest_fsr().ffx_provider_index, Some(0));
        assert!(ALL.iter().all(|c| c.supports(UpscalerApi::Dx12)));
    }
}
