// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Components/Fsr4Backend.cs, Fsr4Int8Build.cs and Fsr4Models.cs.

use super::amd_driver_files::AmdDriverApi;
use crate::gpu::{RadeonGeneration, describe};
use crate::ini::{IniKeyChange, ini_documents_key};
use std::path::{Path, PathBuf};

/// Which upscaler backend / DLL set to install alongside OptiScaler ("what files").
/// Decoupled from whether FSR 4 is *selected* - FSR 4 availability flags are always
/// forced; selecting it is a separate choice in the install flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fsr4Backend {
    /// Install OptiScaler's own provided files only - they already include the newest FSR
    /// upscaler each release can hook. The zero-decision, recommended path.
    #[default]
    Default,
    /// A community FSR 4 INT8 build from the OptiScaler-Extras repo, at a user-chosen
    /// version. Maps to the `fsr4-extras` component.
    Int8Community,
    /// The user's imported custom DLLs overlaid on the OptiScaler install: same-name DLLs
    /// overwrite OptiScaler's files in place, unknown names (e.g. amdxcffx64.dll) are added
    /// alongside. Maps to the `custom-merged` component.
    CustomMerged,
    /// AMD's FSR 4.1.1 upscaler with its slowest shaders rewritten, from
    /// zgauthier2000/fsr4-shader-performance-overrides, replacing the copy OptiScaler
    /// installed. Exact or lossy; never offered on RX 9000.
    FasterShaders,
    /// Several FSR upscaler builds behind the omniloader, all listed in OptiScaler's FFX
    /// Upscaler picker so they can be switched in-game. Experimental.
    Omniloader,
}

/// The file a community FSR 4 INT8 build ships as.
///
/// It was renamed between releases: older builds ship a patched
/// `amd_fidelityfx_upscaler_dx12.dll`, newer ones ship `amdxcffx64.dll`. Looking for only
/// the old name makes every recent release fail to install, so both are accepted and
/// whichever one the archive contains is installed under its own name - the name is what
/// OptiScaler loads, so it must not be rewritten.
///
/// Note that the newer name is the same filename as AMD's proprietary FSR 4 runtime. It is
/// not that file: it is a community build that happens to occupy the same slot. This app
/// still never downloads AMD's own binary.
pub mod int8_build {
    use std::path::{Path, PathBuf};

    /// What older INT8 releases ship.
    pub const LEGACY_DLL_NAME: &str = "amd_fidelityfx_upscaler_dx12.dll";
    /// What newer INT8 releases ship.
    pub const CURRENT_DLL_NAME: &str = "amdxcffx64.dll";
    /// Both names, newest first.
    pub const KNOWN_DLL_NAMES: [&str; 2] = [CURRENT_DLL_NAME, LEGACY_DLL_NAME];

    /// True when this filename is one an INT8 build ships as.
    pub fn is_known(file_name: &str) -> bool {
        KNOWN_DLL_NAMES
            .iter()
            .any(|n| n.eq_ignore_ascii_case(file_name))
    }

    /// The INT8 DLL inside a folder, or `None` when there is none. Prefers the current name
    /// if a folder somehow holds both.
    pub fn find_in(directory: &Path) -> Option<PathBuf> {
        KNOWN_DLL_NAMES
            .iter()
            .map(|n| directory.join(n))
            .find(|p| p.is_file())
    }
}

/// The FSR 4 models, as OptiScaler 10 names them. FSR 4.1.2 (AMD driver 26.10.1) carries
/// all four in one file and picks the one for the GPU; OptiScaler 10 can pick another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fsr4ModelChoice {
    /// The one the GPU is meant to run, chosen by the driver and OptiScaler.
    #[default]
    Auto,
    /// The full model, for RX 9000.
    Fp8,
    /// The INT8 model made for RX 7000.
    Int8,
    /// The INT8 model AMD optimised for RX 6000.
    Int8Rdna2,
    /// The small INT8 model for integrated graphics; it uses only standard shader
    /// features, so any GPU can run it.
    Int8Lite,
}

/// Which key a release takes to run FSR 4 on a GPU it does not list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fsr4ForceKey {
    /// `[FSR] Fsr4ForceEnableInt8=true`: OptiScaler 0.9.4 and older.
    LegacyEnableInt8,
    /// `[FSR] Fsr4ForceModel`, 0 to 2: OptiScaler 0.9.5.
    ForceModel,
    /// `[FSR] Fsr4GpuSupport`, 0 to 4: OptiScaler 10, which knows the RX 6000 and Lite models.
    GpuSupport,
}

/// What a release's OptiScaler.ini says it understands about FSR 4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fsr4IniSchema {
    /// Whether it takes `[FSR] Fsr4Model`, the model picker of OptiScaler 10.
    pub has_model_key: bool,
    /// The key it takes to run FSR 4 on a GPU it does not list.
    pub force_key: Fsr4ForceKey,
}

impl Fsr4IniSchema {
    /// Read from the release's own ini rather than its version number: the force key was
    /// renamed twice, and a key a release does not know is ignored without a word.
    pub fn of(release_dir: &Path) -> Self {
        Self {
            has_model_key: ini_documents_key(release_dir, "FSR", "Fsr4Model"),
            force_key: if ini_documents_key(release_dir, "FSR", "Fsr4GpuSupport") {
                Fsr4ForceKey::GpuSupport
            } else if ini_documents_key(release_dir, "FSR", "Fsr4ForceModel") {
                Fsr4ForceKey::ForceModel
            } else {
                Fsr4ForceKey::LegacyEnableInt8
            },
        }
    }
}

pub const ALL_MODELS: [Fsr4ModelChoice; 5] = [
    Fsr4ModelChoice::Auto,
    Fsr4ModelChoice::Fp8,
    Fsr4ModelChoice::Int8,
    Fsr4ModelChoice::Int8Rdna2,
    Fsr4ModelChoice::Int8Lite,
];

pub fn label(model: Fsr4ModelChoice) -> &'static str {
    match model {
        Fsr4ModelChoice::Fp8 => "FP8 \u{2014} RX 9000",
        Fsr4ModelChoice::Int8 => "INT8 \u{2014} RX 7000",
        Fsr4ModelChoice::Int8Rdna2 => "INT8 RDNA2 \u{2014} RX 6000",
        Fsr4ModelChoice::Int8Lite => "INT8 Lite \u{2014} integrated graphics, runs on any GPU",
        Fsr4ModelChoice::Auto => "The one for this GPU (recommended)",
    }
}

/// The model a GPU generation is meant to run, as OptiScaler 10 reads AMD's tables, or
/// `None` when FSR 4 does not cover it.
pub fn official_for(generation: RadeonGeneration) -> Option<Fsr4ModelChoice> {
    match generation {
        RadeonGeneration::Rdna4 => Some(Fsr4ModelChoice::Fp8),
        RadeonGeneration::Rdna3 => Some(Fsr4ModelChoice::Int8),
        RadeonGeneration::Rdna2 => Some(Fsr4ModelChoice::Int8Rdna2),
        // Strix Halo runs INT8; every other RDNA 3 and 3.5 chip, and the Steam Deck, Lite.
        RadeonGeneration::Rdna3Integrated | RadeonGeneration::SteamDeck => {
            Some(Fsr4ModelChoice::Int8Lite)
        }
        _ => None,
    }
}

/// What "the one for this GPU" comes out as, for the note under the picker.
pub fn describe_for(generation: RadeonGeneration) -> String {
    let gpu = describe(generation);
    match official_for(generation) {
        Some(Fsr4ModelChoice::Fp8) => format!("On {gpu} that is FP8, the full model."),
        Some(Fsr4ModelChoice::Int8) => format!("On {gpu} that is the INT8 model."),
        Some(Fsr4ModelChoice::Int8Rdna2) => {
            format!("On {gpu} that is AMD's RX 6000 model, in AMD driver 26.10.1 and newer.")
        }
        Some(Fsr4ModelChoice::Int8Lite) => format!(
            "On {gpu} that is INT8 Lite (INT8 on Strix Halo), in AMD driver 26.10.1 and newer."
        ),
        _ => format!(
            "FSR 4 does not cover {gpu}; INT8 Lite can still be forced, since it runs on any GPU."
        ),
    }
}

/// The `[FSR] Fsr4Model` value: 0 FP8, 1 INT8, 2 INT8 RDNA2, 3 INT8 Lite.
pub fn model_value(model: Fsr4ModelChoice) -> &'static str {
    match model {
        Fsr4ModelChoice::Fp8 => "0",
        Fsr4ModelChoice::Int8 => "1",
        Fsr4ModelChoice::Int8Rdna2 => "2",
        Fsr4ModelChoice::Int8Lite => "3",
        Fsr4ModelChoice::Auto => "auto",
    }
}

/// The FSR 4 keys an install writes, for the preview and the install alike.
///
/// Written on every install, "auto" included, where the release takes the key: the ini is
/// kept across a reinstall, so leaving a key alone would keep a pick the player has since
/// undone. The legacy force key is the exception, as before: it is only written to turn it
/// on.
pub fn ini_keys(
    schema: &Fsr4IniSchema,
    model: Fsr4ModelChoice,
    force: bool,
    generation: RadeonGeneration,
) -> Vec<IniKeyChange> {
    let mut keys = Vec::new();
    if schema.has_model_key {
        keys.push(IniKeyChange::new("FSR", "Fsr4Model", model_value(model)));
    }
    match schema.force_key {
        Fsr4ForceKey::GpuSupport => keys.push(IniKeyChange::new(
            "FSR",
            "Fsr4GpuSupport",
            if force {
                gpu_support_value(model, generation)
            } else {
                "auto"
            },
        )),
        // This release knows FP8 and INT8 only.
        Fsr4ForceKey::ForceModel => keys.push(IniKeyChange::new(
            "FSR",
            "Fsr4ForceModel",
            if !force {
                "auto"
            } else if model == Fsr4ModelChoice::Fp8 {
                "1"
            } else {
                "2"
            },
        )),
        Fsr4ForceKey::LegacyEnableInt8 if force => {
            keys.push(IniKeyChange::new("FSR", "Fsr4ForceEnableInt8", "true"));
        }
        Fsr4ForceKey::LegacyEnableInt8 => {}
    }
    keys
}

/// `[FSR] Fsr4GpuSupport`: 1 FP8, 2 INT8, 3 INT8 RDNA2, 4 INT8 Lite. With no model picked
/// it is the GPU's own model, or Lite where FSR 4 has none, as Lite runs anywhere.
fn gpu_support_value(model: Fsr4ModelChoice, generation: RadeonGeneration) -> &'static str {
    let effective = if model == Fsr4ModelChoice::Auto {
        official_for(generation).unwrap_or(Fsr4ModelChoice::Int8Lite)
    } else {
        model
    };
    match effective {
        Fsr4ModelChoice::Fp8 => "1",
        Fsr4ModelChoice::Int8 => "2",
        Fsr4ModelChoice::Int8Rdna2 => "3",
        _ => "4",
    }
}

/// An AMD driver file to place next to OptiScaler.
///
/// Stand-in: the real record belongs to the AMD driver library (Services/AmdDriverLibrary.cs),
/// which another module owns. Same four fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AmdDriverFile {
    pub api: AmdDriverApi,
    pub version: String,
    pub path: PathBuf,
    pub signed: bool,
}

/// The FSR 4 choices of one install.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Fsr4Options {
    /// The model OptiScaler 10 is asked to run.
    pub model: Fsr4ModelChoice,
    /// Run FSR 4 even on a GPU OptiScaler does not list.
    pub force: bool,
    /// AMD driver files to place next to OptiScaler.
    pub driver_files: Vec<AmdDriverFile>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use RadeonGeneration::*;

    fn release(fsr_section: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("OptiScaler.ini"),
            format!("[FSR]\n{fsr_section}\n[FrameGen]\nEnabled=auto\n"),
        )
        .unwrap();
        dir
    }

    fn pairs(keys: &[IniKeyChange]) -> Vec<String> {
        keys.iter()
            .map(|k| format!("{}={}", k.key, k.value))
            .collect()
    }

    #[test]
    fn each_release_gets_the_keys_its_ini_documents() {
        for (fsr, has_model, force) in [
            (
                "; 0 = No override | 1 = FP8 | 2 = INT8 | 3 = INT8-2 | 4 = INT8 Lite\nFsr4GpuSupport=auto\nFsr4Model=auto",
                true,
                Fsr4ForceKey::GpuSupport,
            ),
            (
                "; 0 = No override | 1 = FP8 | 2 = INT8\nFsr4ForceModel=auto",
                false,
                Fsr4ForceKey::ForceModel,
            ),
            ("Fsr4Update=auto", false, Fsr4ForceKey::LegacyEnableInt8),
        ] {
            let dir = release(fsr);
            assert_eq!(
                Fsr4IniSchema::of(dir.path()),
                Fsr4IniSchema {
                    has_model_key: has_model,
                    force_key: force
                }
            );
        }
    }

    #[test]
    fn optiscaler_10_gets_the_model_and_an_undone_force_written_back() {
        let schema = Fsr4IniSchema {
            has_model_key: true,
            force_key: Fsr4ForceKey::GpuSupport,
        };
        let keys = ini_keys(&schema, Fsr4ModelChoice::Int8Rdna2, false, Rdna2);
        assert_eq!(pairs(&keys), ["Fsr4Model=2", "Fsr4GpuSupport=auto"]);
    }

    #[test]
    fn forcing_picks_the_gpus_own_model_or_lite() {
        let schema = Fsr4IniSchema {
            has_model_key: true,
            force_key: Fsr4ForceKey::GpuSupport,
        };
        for (generation, value) in [
            (Rdna2, "3"),
            (Rdna3, "2"),
            (SteamDeck, "4"),
            (NotRadeon, "4"),
            (Rdna2Integrated, "4"),
        ] {
            let keys = ini_keys(&schema, Fsr4ModelChoice::Auto, true, generation);
            assert!(
                keys.iter()
                    .any(|k| k.key == "Fsr4GpuSupport" && k.value == value)
            );
            assert!(
                keys.iter()
                    .any(|k| k.key == "Fsr4Model" && k.value == "auto")
            );
        }
    }

    #[test]
    fn a_picked_model_is_the_one_forced() {
        let schema = Fsr4IniSchema {
            has_model_key: true,
            force_key: Fsr4ForceKey::GpuSupport,
        };
        let keys = ini_keys(&schema, Fsr4ModelChoice::Int8Lite, true, Rdna4);
        assert!(
            keys.iter()
                .any(|k| k.key == "Fsr4GpuSupport" && k.value == "4")
        );
    }

    #[test]
    fn optiscaler_0_9_5_gets_fp8_or_int8() {
        let schema = Fsr4IniSchema {
            has_model_key: false,
            force_key: Fsr4ForceKey::ForceModel,
        };
        let one = |model, force, generation| {
            let keys = ini_keys(&schema, model, force, generation);
            assert_eq!(keys.len(), 1);
            keys[0].value.clone()
        };
        assert_eq!(one(Fsr4ModelChoice::Int8Rdna2, true, Rdna2), "2");
        assert_eq!(one(Fsr4ModelChoice::Fp8, true, Rdna3), "1");
        assert_eq!(one(Fsr4ModelChoice::Auto, false, Rdna3), "auto");
    }

    #[test]
    fn older_releases_get_the_old_switch_only_to_turn_it_on() {
        let schema = Fsr4IniSchema {
            has_model_key: false,
            force_key: Fsr4ForceKey::LegacyEnableInt8,
        };
        assert!(ini_keys(&schema, Fsr4ModelChoice::Auto, false, Rdna2).is_empty());
        let keys = ini_keys(&schema, Fsr4ModelChoice::Auto, true, Rdna2);
        assert_eq!(pairs(&keys), ["Fsr4ForceEnableInt8=true"]);
    }

    #[test]
    fn each_generation_has_its_model() {
        assert_eq!(official_for(Rdna4), Some(Fsr4ModelChoice::Fp8));
        assert_eq!(official_for(Rdna2), Some(Fsr4ModelChoice::Int8Rdna2));
        assert_eq!(
            official_for(Rdna3Integrated),
            Some(Fsr4ModelChoice::Int8Lite)
        );
        assert_eq!(official_for(NotRadeon), None);
        assert!(describe_for(NotRadeon).contains("can still be forced"));
        assert!(describe_for(Rdna4).contains("FP8"));
        assert_eq!(
            label(Fsr4ModelChoice::Auto),
            "The one for this GPU (recommended)"
        );
        assert_eq!(ALL_MODELS.len(), 5);
    }

    #[test]
    fn the_int8_build_is_recognised_under_either_name() {
        assert!(int8_build::is_known("amd_fidelityfx_upscaler_dx12.dll"));
        assert!(int8_build::is_known("AMDXCFFX64.DLL"));
        assert!(!int8_build::is_known("nvngx_dlss.dll"));
    }

    #[test]
    fn the_int8_build_is_found_preferring_the_current_name() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(int8_build::find_in(dir.path()), None);
        std::fs::write(dir.path().join(int8_build::LEGACY_DLL_NAME), "x").unwrap();
        assert!(
            int8_build::find_in(dir.path())
                .unwrap()
                .ends_with(int8_build::LEGACY_DLL_NAME)
        );
        std::fs::write(dir.path().join(int8_build::CURRENT_DLL_NAME), "x").unwrap();
        assert!(
            int8_build::find_in(dir.path())
                .unwrap()
                .ends_with(int8_build::CURRENT_DLL_NAME)
        );
    }
}
