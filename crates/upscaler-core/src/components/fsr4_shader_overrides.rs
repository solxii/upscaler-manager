// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces the pure parts of Services/Fsr4ShaderOverrides.cs: which build fits which GPU,
//! why one is refused, and what OptiScaler's overlay calls it. The download and zip
//! extraction (ComponentManagementService) belong to the network/installer modules.
//!
//! The community FSR 4 builds from zgauthier2000/fsr4-shader-performance-overrides: AMD's
//! own `amd_fidelityfx_upscaler_dx12.dll` 4.1.1.2740 with its shaders rewritten. Since
//! release dll-2026-11-22 they carry FSR 4.1.2 and FSR 4.1.2 Lite, one archive per GPU
//! family, each with four builds: exact, lossy, Lite exact and Lite lossy.
//!
//! why the generation matters: every build lifts AMD's GPU check, and RX 9000 runs a
//! different FSR 4 model - so on an RX 9000 a build would run the RDNA 3 model in place of
//! the one the card is meant to run.

use crate::gpu::RadeonGeneration;

/// Which of the community builds. "Exact" keeps AMD's picture byte for byte; "lossy" is
/// retrained for speed; Lite is AMD's smaller FSR 4.1.2 Lite network, for GPUs too slow
/// for full FSR 4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FasterFsr4Kind {
    /// AMD's picture byte for byte, faster than AMD's own file.
    #[default]
    Exact,
    /// Faster again; close to AMD's picture, not the same.
    Lossy,
    /// FSR 4.1.2 Lite, AMD's Lite picture byte for byte.
    LiteExact,
    /// FSR 4.1.2 Lite retrained: the most speed.
    LiteLossy,
}

impl FasterFsr4Kind {
    pub const ALL: [Self; 4] = [Self::Exact, Self::Lossy, Self::LiteExact, Self::LiteLossy];

    /// The name in build ids (`faster:<id>`) and in the cache.
    pub fn id(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Lossy => "lossy",
            Self::LiteExact => "lite-exact",
            Self::LiteLossy => "lite-lossy",
        }
    }

    /// The build an id names; anything unknown is the exact build.
    pub fn from_id(id: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|k| k.id() == id)
            .unwrap_or_default()
    }

    /// The folder holding this build in the release archive.
    pub fn folder(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Lossy => "lossy",
            Self::LiteExact => "4.1.2l-exact",
            Self::LiteLossy => "4.1.2l-lossy",
        }
    }

    pub fn is_lite(self) -> bool {
        matches!(self, Self::LiteExact | Self::LiteLossy)
    }

    pub fn is_lossy(self) -> bool {
        matches!(self, Self::Lossy | Self::LiteLossy)
    }

    /// "FSR 4 Lite, lossy" and the like.
    pub fn describe(self) -> &'static str {
        match self {
            Self::Exact => "FSR 4, exact",
            Self::Lossy => "FSR 4, lossy",
            Self::LiteExact => "FSR 4 Lite, exact",
            Self::LiteLossy => "FSR 4 Lite, lossy",
        }
    }
}

pub const REPO_OWNER: &str = "zgauthier2000";
pub const REPO_NAME: &str = "fsr4-shader-performance-overrides";
pub const DLL_NAME: &str = "amd_fidelityfx_upscaler_dx12.dll";

/// The version the community builds carry, which the Extras releases of that version
/// duplicate. Used to avoid listing the same files twice, never shown.
pub const COMMUNITY_VERSION: &str = "4.1.2";

/// The only AMD build the rewritten shaders are matched to. Any other version has different
/// shaders, and the replacement would not be the same upscaler. The 4.1.2 builds keep this
/// file version too.
pub const REQUIRED_BASE_VERSION: &str = "4.1.1.2740";

/// The start of the release archive's name for a GPU; a date and `.7z` follow
/// (`fsr4.1.2-cyboman-rx6000-2026-11-22.7z`). The same archive also comes as a zip ten
/// times the size; the 7z is the one taken.
pub fn asset_prefix(generation: RadeonGeneration) -> Option<&'static str> {
    match generation {
        RadeonGeneration::Rdna3 => Some("fsr4.1.2-cyboman-rx7000-"),
        RadeonGeneration::Rdna2 => Some("fsr4.1.2-cyboman-rx6000-"),
        RadeonGeneration::Rdna3Integrated => Some("fsr4.1.2-igpu-cyboman-rdna3-"),
        RadeonGeneration::Rdna2Integrated | RadeonGeneration::SteamDeck => {
            Some("fsr4.1.2-igpu-cyboman-rdna2-")
        }
        _ => None,
    }
}

/// Whether a release asset is this GPU's archive.
pub fn asset_matches(name: &str, generation: RadeonGeneration) -> bool {
    let name = name.to_ascii_lowercase();
    asset_prefix(generation).is_some_and(|p| name.starts_with(p) && name.ends_with(".7z"))
}

/// The FSR 4.1.1 zips of releases dll-2026-10-09 to the 4.1.2 one: exact and lossy only,
/// one for cards and one for built-in graphics. Taken when no 4.1.2 archive is listed.
pub fn legacy_asset_for(generation: RadeonGeneration) -> Option<&'static str> {
    match generation {
        RadeonGeneration::Rdna3 | RadeonGeneration::Rdna2 => Some("fsr4.1.1-cyboman.zip"),
        RadeonGeneration::Rdna3Integrated
        | RadeonGeneration::Rdna2Integrated
        | RadeonGeneration::SteamDeck => Some("fsr4.1.1-igpu-cyboman.zip"),
        _ => None,
    }
}

/// The path of the chosen build inside the archive.
pub fn entry_for(kind: FasterFsr4Kind) -> String {
    format!("{}/{DLL_NAME}", kind.folder())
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

/// What OptiScaler's overlay names the upscaler when the build is the one loaded:
/// `4.1.2-exact-r3-cyboman`, `4.1.2l-lossy-igpu-r2-cyboman`.
pub fn overlay_label(generation: RadeonGeneration, kind: FasterFsr4Kind) -> String {
    let family = match generation {
        RadeonGeneration::Rdna3 => "r3",
        RadeonGeneration::Rdna2 => "r2",
        RadeonGeneration::Rdna3Integrated => "igpu-r3",
        _ => "igpu-r2",
    };
    let (version, pass) = match kind {
        FasterFsr4Kind::Exact => ("4.1.2", "exact"),
        FasterFsr4Kind::Lossy => ("4.1.2", "lossy"),
        FasterFsr4Kind::LiteExact => ("4.1.2l", "exact"),
        FasterFsr4Kind::LiteLossy => ("4.1.2l", "lossy"),
    };
    format!("{version}-{pass}-{family}-cyboman")
}

/// The FSR version in a release archive's name: `4.1.2` from
/// `fsr4.1.2-cyboman-rx7000-2026-11-22.7z`, `4.1.1` from `fsr4.1.1-cyboman.zip`.
pub fn asset_version(asset_name: &str) -> Option<String> {
    let rest = asset_name
        .get(..3)
        .filter(|p| p.eq_ignore_ascii_case("fsr"))?;
    let rest = &asset_name[rest.len()..];
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    let v = rest[..end].trim_matches('.');
    (v.contains('.')).then(|| v.to_string())
}

/// The build's name as the project names it: the folder it sits in inside the release
/// archive (`4.1.2l-lossy`), with the archive's FSR version in front where the folder does
/// not carry one (`exact` in `fsr4.1.2-cyboman-rx7000-2026-11-22.7z` is `4.1.2-exact`).
/// Without the archive's name, the folder alone.
pub fn build_name(kind: FasterFsr4Kind, asset_name: Option<&str>) -> String {
    let folder = kind.folder();
    if folder.starts_with(|c: char| c.is_ascii_digit()) {
        return folder.to_string();
    }
    match asset_name.and_then(asset_version) {
        Some(v) => format!("{v}-{folder}"),
        None => folder.to_string(),
    }
}

/// Why the upscaler OptiScaler installed cannot be replaced, or `None` when it can: the
/// rewritten shaders are matched to [`REQUIRED_BASE_VERSION`] only.
pub fn base_mismatch(installed_file_version: Option<&str>) -> Option<String> {
    match installed_file_version {
        Some(v) if v == REQUIRED_BASE_VERSION => None,
        None => Some(format!(
            "This OptiScaler release ships no {DLL_NAME}, and the community FSR 4 builds replace that file."
        )),
        Some(v) => Some(format!(
            "This OptiScaler release ships FSR {v}; the community FSR 4 builds are made from {REQUIRED_BASE_VERSION} only."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use RadeonGeneration::*;

    #[test]
    fn build_names_come_from_the_archive_and_its_folders() {
        let a = "fsr4.1.2-cyboman-rx7000-2026-11-22.7z";
        assert_eq!(asset_version(a).as_deref(), Some("4.1.2"));
        assert_eq!(
            asset_version("fsr4.1.1-igpu-cyboman.zip").as_deref(),
            Some("4.1.1")
        );
        assert_eq!(asset_version("readme.txt"), None);
        let names: Vec<String> = FasterFsr4Kind::ALL
            .iter()
            .map(|k| build_name(*k, Some(a)))
            .collect();
        assert_eq!(
            names,
            ["4.1.2-exact", "4.1.2-lossy", "4.1.2l-exact", "4.1.2l-lossy"]
        );
        // The older archive says 4.1.1, and its names follow.
        assert_eq!(
            build_name(FasterFsr4Kind::Lossy, Some("fsr4.1.1-cyboman.zip")),
            "4.1.1-lossy"
        );
        // No listing yet: the folder alone, never a guess.
        assert_eq!(build_name(FasterFsr4Kind::Exact, None), "exact");
    }

    #[test]
    fn each_gpu_family_gets_its_own_archive() {
        for (generation, asset) in [
            (Rdna3, "fsr4.1.2-cyboman-rx7000-2026-11-22.7z"),
            (Rdna2, "fsr4.1.2-cyboman-rx6000-2026-11-22.7z"),
            (Rdna3Integrated, "fsr4.1.2-igpu-cyboman-rdna3-2026-11-22.7z"),
            (SteamDeck, "fsr4.1.2-igpu-cyboman-rdna2-2026-11-22.7z"),
            (Rdna2Integrated, "fsr4.1.2-igpu-cyboman-rdna2-2026-11-22.7z"),
        ] {
            assert!(asset_matches(asset, generation), "{asset}");
            assert!(!asset_matches(&asset.replace(".7z", ".zip"), generation));
            assert_eq!(refusal_for(generation), None);
        }
        assert!(!asset_matches(
            "fsr4.1.2-cyboman-rx6000-2026-11-22.7z",
            Rdna3
        ));
        assert!(!asset_matches(
            "fsr4.1.2-igpu-cyboman-rdna2-2026-11-22.7z",
            Rdna3Integrated
        ));
        assert_eq!(legacy_asset_for(Rdna2), Some("fsr4.1.1-cyboman.zip"));
        assert_eq!(
            legacy_asset_for(SteamDeck),
            Some("fsr4.1.1-igpu-cyboman.zip")
        );
    }

    #[test]
    fn everything_else_is_refused_with_a_reason() {
        for generation in [Rdna4, NotRadeon, Unknown] {
            assert!(refusal_for(generation).is_some());
            assert_eq!(asset_prefix(generation), None);
            assert_eq!(legacy_asset_for(generation), None);
        }
        assert!(refusal_for(Rdna4).unwrap().contains("RX 9000"));
    }

    #[test]
    fn the_overlay_label_is_the_one_the_author_publishes() {
        for (generation, kind, label) in [
            (Rdna3, FasterFsr4Kind::Exact, "4.1.2-exact-r3-cyboman"),
            (Rdna2, FasterFsr4Kind::Lossy, "4.1.2-lossy-r2-cyboman"),
            (Rdna3, FasterFsr4Kind::LiteLossy, "4.1.2l-lossy-r3-cyboman"),
            (
                SteamDeck,
                FasterFsr4Kind::LiteExact,
                "4.1.2l-exact-igpu-r2-cyboman",
            ),
            (
                Rdna3Integrated,
                FasterFsr4Kind::Exact,
                "4.1.2-exact-igpu-r3-cyboman",
            ),
        ] {
            assert_eq!(overlay_label(generation, kind), label);
        }
    }

    #[test]
    fn the_folder_in_the_archive_picks_the_build() {
        for (kind, entry) in [
            (
                FasterFsr4Kind::Exact,
                "exact/amd_fidelityfx_upscaler_dx12.dll",
            ),
            (
                FasterFsr4Kind::Lossy,
                "lossy/amd_fidelityfx_upscaler_dx12.dll",
            ),
            (
                FasterFsr4Kind::LiteExact,
                "4.1.2l-exact/amd_fidelityfx_upscaler_dx12.dll",
            ),
            (
                FasterFsr4Kind::LiteLossy,
                "4.1.2l-lossy/amd_fidelityfx_upscaler_dx12.dll",
            ),
        ] {
            assert_eq!(entry_for(kind), entry);
            assert_eq!(FasterFsr4Kind::from_id(kind.id()), kind);
        }
        assert_eq!(FasterFsr4Kind::from_id("anything"), FasterFsr4Kind::Exact);
    }

    #[test]
    fn only_amds_own_411_build_may_be_replaced() {
        assert_eq!(base_mismatch(Some("4.1.1.2740")), None);
        assert!(base_mismatch(Some("4.1.0.0")).unwrap().contains("4.1.0.0"));
        assert!(base_mismatch(None).is_some());
    }
}
