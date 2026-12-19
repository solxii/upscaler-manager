// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Components/FidelityFxLayout.cs.
//!
//! Which generation of AMD's FidelityFX runtime a file belongs to, and what it holds.
//!
//! why: one filename covers both SDK generations, because AMD documents the SDK 2 loader
//! as compatible with the SDK 1 name and games keep it across the migration. So the
//! generation is read out of the file, never taken from the name - and a swap across
//! that line is refused. See docs/fidelityfx.md.

use super::fidelityfx_version;

/// What a FidelityFX DLL actually is, which its filename alone cannot say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FidelityFxRole {
    /// Not part of AMD's FidelityFX runtime at all.
    NotFidelityFx,
    /// An SDK 1.x build with every effect inside it, including the upscaler. The FSR
    /// version is in its provider table, not its file version.
    Monolith,
    /// An SDK 2.x loader. Carries the SDK version and no effect code whatsoever - so it
    /// says nothing about which FSR version a game will run.
    Loader,
    /// The SDK 2.x upscaling module. This is where FSR 4 lives.
    Upscaler,
    /// The SDK 2.x frame generation module.
    FrameGeneration,
    /// The SDK 2.x denoiser module (Ray Regeneration).
    Denoiser,
    /// The SDK 2.x radiance cache module.
    RadianceCache,
}

/// The two names that are ambiguous, because the SDK 2 loader is documented as compatible
/// with them and games keep them across the migration.
const LEGACY_NAMES: [&str; 2] = ["amd_fidelityfx_dx12.dll", "amd_fidelityfx_vk.dll"];

/// Names that settle the role by themselves.
const BY_NAME: [(&str, FidelityFxRole); 5] = [
    ("amd_fidelityfx_loader_dx12.dll", FidelityFxRole::Loader),
    ("amd_fidelityfx_upscaler_dx12.dll", FidelityFxRole::Upscaler),
    (
        "amd_fidelityfx_framegeneration_dx12.dll",
        FidelityFxRole::FrameGeneration,
    ),
    ("amd_fidelityfx_denoiser_dx12.dll", FidelityFxRole::Denoiser),
    (
        "amd_fidelityfx_radiancecache_dx12.dll",
        FidelityFxRole::RadianceCache,
    ),
];

fn is_legacy_name(file_name: &str) -> bool {
    LEGACY_NAMES
        .iter()
        .any(|n| n.eq_ignore_ascii_case(file_name))
}

/// What this file is: settled by name where the name is unambiguous, and otherwise by
/// evidence - a provider table topping out at 4.x or above is an effect module, one in
/// the 3.x range is an SDK 1 monolith, and no table with a major of 2 or more is a loader.
///
/// why: the fallback is Monolith rather than Loader because that is the answer which gets
/// a cross-generation swap refused rather than allowed.
///
/// `file_version` is the version resource, e.g. "2.3.0.2740"; `effect_version` is the
/// highest provider version in the binary (see [`fidelityfx_version::from_binary`]),
/// `None` when there is no table, which is itself the evidence that identifies a loader.
pub fn identify(
    file_name: &str,
    file_version: Option<&str>,
    effect_version: Option<&str>,
) -> FidelityFxRole {
    if let Some((_, role)) = BY_NAME
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(file_name))
    {
        return *role;
    }
    if !is_legacy_name(file_name) {
        return FidelityFxRole::NotFidelityFx;
    }
    if let Some(major) = major(effect_version) {
        return if major >= 4 {
            FidelityFxRole::Upscaler
        } else {
            FidelityFxRole::Monolith
        };
    }
    if major(file_version).is_some_and(|m| m >= 2) {
        FidelityFxRole::Loader
    } else {
        FidelityFxRole::Monolith
    }
}

fn major(version: Option<&str>) -> Option<i32> {
    let version = version.filter(|v| !v.trim().is_empty())?;
    let head = match version.find('.') {
        Some(dot) if dot > 0 => &version[..dot],
        _ => version,
    };
    head.trim().parse().ok()
}

/// True when this filename belongs to AMD's FidelityFX runtime.
pub fn is_fidelity_fx(file_name: &str) -> bool {
    BY_NAME
        .iter()
        .any(|(n, _)| n.eq_ignore_ascii_case(file_name))
        || is_legacy_name(file_name)
}

/// True when a build of one role can stand in for a file of the other: same-for-same
/// only, and anything outside the FidelityFX runtime passes. See docs/fidelityfx.md.
pub fn interchangeable(current: FidelityFxRole, candidate: FidelityFxRole) -> bool {
    current == FidelityFxRole::NotFidelityFx
        || candidate == FidelityFxRole::NotFidelityFx
        || current == candidate
}

/// Why a build cannot replace what is in the game, in one sentence - or `None` when it can.
pub fn explain_mismatch(current: FidelityFxRole, candidate: FidelityFxRole) -> Option<String> {
    if interchangeable(current, candidate) {
        return None;
    }
    Some(format!(
        "{}, and this game uses {} \u{2014} AMD split the runtime in SDK 2.0.0 and the two \
         generations cannot stand in for each other.",
        noun(candidate),
        noun(current)
    ))
}

/// The name AMD ships a role's file under, or `None` for a role without one.
pub fn canonical_name(role: FidelityFxRole) -> Option<&'static str> {
    match role {
        FidelityFxRole::Monolith => Some("amd_fidelityfx_dx12.dll"),
        FidelityFxRole::Loader => Some("amd_fidelityfx_loader_dx12.dll"),
        FidelityFxRole::Upscaler => Some("amd_fidelityfx_upscaler_dx12.dll"),
        FidelityFxRole::FrameGeneration => Some("amd_fidelityfx_framegeneration_dx12.dll"),
        FidelityFxRole::Denoiser => Some("amd_fidelityfx_denoiser_dx12.dll"),
        FidelityFxRole::RadianceCache => Some("amd_fidelityfx_radiancecache_dx12.dll"),
        FidelityFxRole::NotFidelityFx => None,
    }
}

/// Which SDK generation a role belongs to, for a row that only has room to tag it.
pub fn generation(role: FidelityFxRole) -> &'static str {
    match role {
        FidelityFxRole::Monolith => "SDK 1",
        FidelityFxRole::NotFidelityFx => "",
        _ => "SDK 2",
    }
}

/// What a file of this role is, for a sentence that has to name both.
pub fn noun(role: FidelityFxRole) -> &'static str {
    match role {
        FidelityFxRole::Monolith => "an SDK 1 runtime with the effects inside it",
        FidelityFxRole::Loader => "an SDK 2 loader",
        FidelityFxRole::Upscaler => "an SDK 2 upscaler module",
        FidelityFxRole::FrameGeneration => "an SDK 2 frame generation module",
        FidelityFxRole::Denoiser => "an SDK 2 denoiser module",
        FidelityFxRole::RadianceCache => "an SDK 2 radiance cache module",
        FidelityFxRole::NotFidelityFx => "not a FidelityFX runtime",
    }
}

/// How a FidelityFX file's version should be written for a player: the label that is true
/// of its role.
///
/// why: the loader's 2.3.0 is an SDK version, and left bare it reads as an FSR version two
/// generations behind the 4.1.1 module sitting next to it.
pub fn describe(
    file_name: &str,
    file_version: Option<&str>,
    effect_version: Option<&str>,
) -> String {
    describe_role(
        identify(file_name, file_version, effect_version),
        file_version,
        effect_version,
    )
}

/// The same label for a file whose role is already known, as a renamed one's is.
pub fn describe_role(
    role: FidelityFxRole,
    file_version: Option<&str>,
    effect_version: Option<&str>,
) -> String {
    fn has(v: Option<&str>) -> Option<&str> {
        v.filter(|s| !s.is_empty())
    }
    match role {
        // The FSR version is inside the file, and the build number is not it.
        FidelityFxRole::Monolith => fidelityfx_version::describe(effect_version, file_version),
        FidelityFxRole::Loader => match has(file_version) {
            Some(sdk) => format!("FidelityFX SDK {}  (loader only)", trim(sdk)),
            None => "FidelityFX SDK loader".to_string(),
        },
        FidelityFxRole::Upscaler => effect("FSR Upscaling", file_version, effect_version),
        FidelityFxRole::FrameGeneration => {
            effect("FSR Frame Generation", file_version, effect_version)
        }
        FidelityFxRole::Denoiser => effect("FidelityFX denoiser", file_version, effect_version),
        FidelityFxRole::RadianceCache => {
            effect("FidelityFX radiance cache", file_version, effect_version)
        }
        FidelityFxRole::NotFidelityFx => fidelityfx_version::describe(None, file_version),
    }
}

/// An effect module's version, which its file version already is - AMD stamps the upscaler
/// providing FSR 4.1.1 as 4.1.1.2740. The provider table is the fallback for a module
/// whose resource is missing.
fn effect(label: &str, file_version: Option<&str>, effect_version: Option<&str>) -> String {
    let version = match file_version.filter(|v| !v.is_empty()) {
        Some(v) => Some(trim(v)),
        None => effect_version.filter(|v| !v.is_empty()).map(String::from),
    };
    match version {
        Some(v) => format!("{label} {v}"),
        None => label.to_string(),
    }
}

/// Drops the shared SDK build number from the tail: every module in SDK 2.3.0 ends in
/// .2740, which makes four versions on one page look alike.
fn trim(version: &str) -> String {
    let parts: Vec<&str> = version.split('.').collect();
    if parts.len() == 4 {
        parts[..3].join(".")
    } else {
        version.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use FidelityFxRole::*;

    #[test]
    fn the_sdk2_modules_are_identified_by_name() {
        assert_eq!(
            identify("amd_fidelityfx_loader_dx12.dll", Some("2.3.0.2740"), None),
            Loader
        );
        assert_eq!(
            identify(
                "amd_fidelityfx_upscaler_dx12.dll",
                Some("4.1.1.2740"),
                Some("4.1.1")
            ),
            Upscaler
        );
        assert_eq!(
            identify(
                "amd_fidelityfx_framegeneration_dx12.dll",
                Some("4.0.1.2740"),
                Some("4.0.1")
            ),
            FrameGeneration
        );
        assert_eq!(
            identify("amd_fidelityfx_denoiser_dx12.dll", Some("1.2.0.2740"), None),
            Denoiser
        );
        assert_eq!(
            identify(
                "amd_fidelityfx_radiancecache_dx12.dll",
                Some("0.9.0.2740"),
                None
            ),
            RadianceCache
        );
    }

    #[test]
    fn an_sdk1_monolith_is_told_apart_from_an_sdk2_loader_under_the_same_name() {
        assert_eq!(
            identify(
                "amd_fidelityfx_dx12.dll",
                Some("1.0.1.38338"),
                Some("3.1.2")
            ),
            Monolith
        );
        assert_eq!(
            identify("amd_fidelityfx_dx12.dll", Some("2.3.0.2740"), None),
            Loader
        );
    }

    #[test]
    fn an_effect_module_under_the_legacy_name_is_still_an_effect_module() {
        assert_eq!(
            identify(
                "amd_fidelityfx_dx12.dll",
                Some("4.0.2.45326"),
                Some("4.0.2")
            ),
            Upscaler
        );
    }

    #[test]
    fn an_unknown_version_falls_back_to_the_older_layout() {
        assert_eq!(identify("amd_fidelityfx_dx12.dll", None, None), Monolith);
        assert_eq!(
            identify("amd_fidelityfx_dx12.dll", Some("not a version"), None),
            Monolith
        );
    }

    #[test]
    fn files_outside_the_family_are_left_alone() {
        for name in ["nvngx_dlss.dll", "libxess.dll", "amdxcffx64.dll", ""] {
            assert_eq!(
                identify(name, Some("1.0.0.0"), None),
                NotFidelityFx,
                "{name}"
            );
        }
    }

    #[test]
    fn names_are_matched_case_insensitively() {
        assert_eq!(
            identify("AMD_FidelityFX_Upscaler_DX12.DLL", Some("4.1.1.2740"), None),
            Upscaler
        );
    }

    #[test]
    fn the_loader_is_not_presented_as_an_fsr_version() {
        let text = describe("amd_fidelityfx_loader_dx12.dll", Some("2.3.0.2740"), None);
        assert_eq!(text, "FidelityFX SDK 2.3.0  (loader only)");
        assert!(!text.contains("FSR"));
        assert_eq!(
            describe("amd_fidelityfx_dx12.dll", Some("2.3.0.2740"), None),
            "FidelityFX SDK 2.3.0  (loader only)"
        );
        assert_eq!(describe_role(Loader, None, None), "FidelityFX SDK loader");
    }

    #[test]
    fn a_monolith_shows_its_fsr_version_and_its_build_number() {
        assert_eq!(
            describe(
                "amd_fidelityfx_dx12.dll",
                Some("1.0.1.38338"),
                Some("3.1.2")
            ),
            "FSR 3.1.2  (1.0.1.38338)"
        );
    }

    #[test]
    fn an_effect_modules_file_version_is_its_effect_version() {
        assert_eq!(
            describe(
                "amd_fidelityfx_upscaler_dx12.dll",
                Some("4.1.1.2740"),
                Some("4.1.1")
            ),
            "FSR Upscaling 4.1.1"
        );
        assert_eq!(
            describe(
                "amd_fidelityfx_framegeneration_dx12.dll",
                Some("4.0.1.2740"),
                Some("4.0.1")
            ),
            "FSR Frame Generation 4.0.1"
        );
        assert_eq!(
            describe("amd_fidelityfx_denoiser_dx12.dll", Some("1.2.0.2740"), None),
            "FidelityFX denoiser 1.2.0"
        );
        assert_eq!(
            describe(
                "amd_fidelityfx_radiancecache_dx12.dll",
                Some("0.9.0.2740"),
                None
            ),
            "FidelityFX radiance cache 0.9.0"
        );
        assert!(
            !describe("amd_fidelityfx_upscaler_dx12.dll", Some("4.1.1.2740"), None)
                .contains("2740")
        );
        assert_eq!(
            describe("amd_fidelityfx_upscaler_dx12.dll", None, Some("4.1.1")),
            "FSR Upscaling 4.1.1"
        );
    }

    #[test]
    fn other_files_are_described_by_their_plain_version() {
        assert_eq!(
            describe("nvngx_dlss.dll", Some("310.9.1.0"), None),
            "310.9.1.0"
        );
        assert_eq!(describe("libxess.dll", None, None), "unknown version");
    }

    #[test]
    fn a_generation_can_only_be_replaced_by_itself() {
        assert!(interchangeable(Monolith, Monolith));
        assert!(interchangeable(Loader, Loader));
        assert!(!interchangeable(Monolith, Loader));
        assert!(!interchangeable(Loader, Monolith));
        assert!(!interchangeable(Monolith, Upscaler));
        assert!(interchangeable(NotFidelityFx, NotFidelityFx));
        assert!(interchangeable(NotFidelityFx, Monolith));
    }

    #[test]
    fn a_mismatch_is_explained_in_one_sentence_naming_both_sides() {
        assert!(explain_mismatch(Monolith, Monolith).is_none());
        let why = explain_mismatch(Loader, Monolith).unwrap();
        assert!(why.contains("SDK 1") && why.contains("SDK 2 loader") && why.contains("2.0.0"));
    }

    #[test]
    fn only_the_runtime_names_count_as_fidelityfx() {
        assert!(is_fidelity_fx("amd_fidelityfx_dx12.dll"));
        assert!(is_fidelity_fx("AMD_FidelityFX_VK.dll"));
        assert!(is_fidelity_fx("amd_fidelityfx_upscaler_dx12.dll"));
        assert!(!is_fidelity_fx("nvngx_dlss.dll"));
        assert!(!is_fidelity_fx("amdxcffx64.dll"));
    }

    #[test]
    fn canonical_names_and_generations() {
        assert_eq!(
            canonical_name(Upscaler),
            Some("amd_fidelityfx_upscaler_dx12.dll")
        );
        assert_eq!(canonical_name(NotFidelityFx), None);
        assert_eq!(generation(Monolith), "SDK 1");
        assert_eq!(generation(Loader), "SDK 2");
        assert_eq!(generation(NotFidelityFx), "");
    }
}
