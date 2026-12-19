// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/FidelityFxFiles.cs.
//!
//! Finds AMD's FidelityFX DLLs in a folder and says what each one is, whatever it is called.
//!
//! why: a game can rename these files, and the name is all the rest of the app goes by. The
//! DLL still says what it was built as in its version resource, so a file with an
//! unfamiliar name is read for that before it is passed over.

use super::fidelityfx_layout::{self as layout, FidelityFxRole};
use super::fidelityfx_version;
use super::fsr4_swap::FidelityFxFile;
use super::walk;
use crate::pe::{self, PeFileInfo};
use std::path::Path;

const FFX_EXPORTS: [&str; 5] = [
    "ffxCreateContext",
    "ffxDestroyContext",
    "ffxConfigure",
    "ffxQuery",
    "ffxDispatch",
];

const LARGEST_WORTH_READING: u64 = 512 << 20;
const MOST_DLLS_TO_LOOK_AT: usize = 6000;

/// The version a PE reports: its file version, else its product version, with an
/// all-zero version treated as absent - a DLL with no version resource reports 0.0.0.0
/// rather than nothing, and "DLSS 0.0.0.0" is not a choice.
///
/// Stand-in for `DllLibraryService.VersionOf`, which the library module owns.
pub(crate) fn version_of(pe: &PeFileInfo) -> Option<String> {
    [&pe.file_version, &pe.product_version]
        .into_iter()
        .flatten()
        .map(|c| c.trim())
        .filter(|c| !c.is_empty())
        .find(|c| !c.split(['.', ',']).all(|p| matches!(p.trim(), "0" | "")))
        .map(|c| c.replace(',', "."))
}

/// What `path` is in AMD's DX12 runtime, or `None` when it is none of it. Vulkan builds are
/// not covered: the FSR 4 modules are DX12.
pub fn identify(path: &Path) -> Option<FidelityFxFile> {
    let name = path.file_name()?.to_string_lossy().into_owned();

    // The name the DLL goes by for the purpose of telling what it is: its own when that is
    // one of AMD's, otherwise the one its version resource says it was built as.
    let basis: String = if layout::is_fidelity_fx(&name) {
        name
    } else {
        let strings = pe::read_version_strings(path);
        match strings.original_filename {
            Some(original) if layout::is_fidelity_fx(&original) => original,
            _ => match from_description(strings.file_description.as_deref()) {
                Some(described) if exports_ffx(path) => described.to_string(),
                _ => return None,
            },
        }
    };

    if basis.to_lowercase().contains("_vk") {
        return None;
    }

    let info = pe::inspect(path).ok()?;
    if !info.is_valid_pe || !info.is_64_bit {
        return None;
    }

    let version = version_of(&info);
    // The ambiguous legacy name is settled by what is inside, as everywhere else.
    let effect = if layout::identify(&basis, None, None) == FidelityFxRole::Monolith {
        fidelityfx_version::from_binary(path)
    } else {
        None
    };

    let role = layout::identify(&basis, version.as_deref(), effect.as_deref());
    (role != FidelityFxRole::NotFidelityFx).then(|| FidelityFxFile {
        full_path: path.to_path_buf(),
        role,
        version,
        fsr_version: effect,
    })
}

fn exports_ffx(path: &Path) -> bool {
    let exports = pe::exports::read(path);
    FFX_EXPORTS.iter().all(|e| exports.iter().any(|x| x == e))
}

/// A name for a DLL that has none of AMD's, from what its description says - the ambiguous
/// legacy name when the description does not say which module it is.
fn from_description(description: Option<&str>) -> Option<&'static str> {
    let d = description?.to_lowercase();
    if !d.contains("fidelityfx") {
        return None;
    }
    Some(if d.contains("loader") {
        "amd_fidelityfx_loader_dx12.dll"
    } else if d.contains("upscal") {
        "amd_fidelityfx_upscaler_dx12.dll"
    } else if d.contains("frame") {
        "amd_fidelityfx_framegeneration_dx12.dll"
    } else if d.contains("denois") {
        "amd_fidelityfx_denoiser_dx12.dll"
    } else if d.contains("radiance") {
        "amd_fidelityfx_radiancecache_dx12.dll"
    } else {
        "amd_fidelityfx_dx12.dll"
    })
}

/// Every FidelityFX DX12 DLL under a folder. Files that are not DLLs, or are far too large
/// to be one of these, are never opened.
pub fn scan(folder: &Path) -> Vec<FidelityFxFile> {
    let mut found = Vec::new();
    if folder.as_os_str().is_empty() || !folder.is_dir() {
        return found;
    }
    let mut looked = 0usize;
    walk::for_each_file(folder, true, |path| {
        let is_dll = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("dll"));
        if !is_dll {
            return true;
        }
        looked += 1;
        if looked > MOST_DLLS_TO_LOOK_AT {
            crate::log!(
                "[Fsr4] Stopped looking for FidelityFX files in {} after {MOST_DLLS_TO_LOOK_AT} DLLs.",
                folder.display()
            );
            return false;
        }
        match std::fs::metadata(path) {
            Ok(m) if m.len() <= LARGEST_WORTH_READING => {}
            _ => return true,
        }
        if let Some(file) = identify(path) {
            found.push(file);
        }
        true
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pe::test_data::{TEST_AMD64, TEST_I386, build_pe, build_versioned_pe_exporting};
    use std::fs;
    use std::path::PathBuf;

    const FFX: [&str; 5] = [
        "ffxConfigure",
        "ffxCreateContext",
        "ffxDestroyContext",
        "ffxDispatch",
        "ffxQuery",
    ];

    fn put(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    fn module(version: &str, original: Option<&str>, description: Option<&str>) -> Vec<u8> {
        build_versioned_pe_exporting(version, &FFX, original, description)
    }

    #[test]
    fn a_renamed_upscaler_is_found_by_what_it_was_built_as() {
        let d = tempfile::tempdir().unwrap();
        let p = put(
            d.path(),
            "fsr_upscale.dll",
            &module("4.0.2.1", Some("amd_fidelityfx_upscaler_dx12.dll"), None),
        );
        let file = identify(&p).unwrap();
        assert_eq!(file.role, FidelityFxRole::Upscaler);
        assert_eq!(file.file_name(), "fsr_upscale.dll");
    }

    #[test]
    fn a_renamed_sdk1_runtime_is_found_too() {
        let d = tempfile::tempdir().unwrap();
        let p = put(
            d.path(),
            "gfx_amd.dll",
            &module("1.0.1.41314", Some("amd_fidelityfx_dx12.dll"), None),
        );
        assert_eq!(identify(&p).unwrap().role, FidelityFxRole::Monolith);
    }

    #[test]
    fn a_renamed_loader_is_told_from_an_sdk1_runtime_by_its_version() {
        let d = tempfile::tempdir().unwrap();
        let p = put(
            d.path(),
            "gfx_amd.dll",
            &module("2.3.0.2740", Some("amd_fidelityfx_dx12.dll"), None),
        );
        assert_eq!(identify(&p).unwrap().role, FidelityFxRole::Loader);
    }

    #[test]
    fn a_description_alone_names_the_module_when_the_dll_exports_the_api() {
        let d = tempfile::tempdir().unwrap();
        let p = put(
            d.path(),
            "x.dll",
            &module("4.1.1.2740", None, Some("AMD FidelityFX Frame Generation")),
        );
        assert_eq!(identify(&p).unwrap().role, FidelityFxRole::FrameGeneration);
    }

    #[test]
    fn a_description_without_the_api_is_not_enough() {
        let d = tempfile::tempdir().unwrap();
        let p = put(
            d.path(),
            "x.dll",
            &build_versioned_pe_exporting(
                "1.0.0.0",
                &["DllMain"],
                None,
                Some("AMD FidelityFX Helper"),
            ),
        );
        assert!(identify(&p).is_none());
    }

    #[test]
    fn a_dll_that_is_no_part_of_fidelityfx_is_left_alone() {
        let d = tempfile::tempdir().unwrap();
        assert!(
            identify(&put(
                d.path(),
                "nvngx_dlss.dll",
                &build_pe(TEST_AMD64, Some("310.1.0.0"), false)
            ))
            .is_none()
        );
        assert!(
            identify(&put(
                d.path(),
                "other.dll",
                &module("1.0.0.0", Some("other.dll"), Some("Something else"))
            ))
            .is_none()
        );
    }

    #[test]
    fn the_vulkan_build_is_not_covered() {
        let d = tempfile::tempdir().unwrap();
        assert!(
            identify(&put(
                d.path(),
                "amd_fidelityfx_vk.dll",
                &build_pe(TEST_AMD64, Some("1.0.1.1"), false)
            ))
            .is_none()
        );
    }

    #[test]
    fn a_32_bit_decoy_is_not_a_target() {
        let d = tempfile::tempdir().unwrap();
        let p = put(
            d.path(),
            "amd_fidelityfx_upscaler_dx12.dll",
            &build_pe(TEST_I386, Some("4.1.1.0"), false),
        );
        assert!(identify(&p).is_none());
    }

    #[test]
    fn scan_finds_every_copy_under_the_game() {
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("bin").join("x64");
        put(
            &exe,
            "amd_fidelityfx_dx12.dll",
            &build_pe(TEST_AMD64, Some("1.0.1.41314"), false),
        );
        put(
            &d.path().join("Engine/ThirdParty"),
            "amd_fidelityfx_dx12.dll",
            &build_pe(TEST_AMD64, Some("1.0.1.41314"), false),
        );
        put(
            &exe,
            "renamed.dll",
            &module("4.1.1.2740", Some("amd_fidelityfx_upscaler_dx12.dll"), None),
        );
        put(
            &exe,
            "OptiScaler.dll",
            &build_pe(TEST_AMD64, Some("0.9.5.0"), false),
        );

        let found = scan(d.path());
        assert_eq!(found.len(), 3);
        assert_eq!(
            found
                .iter()
                .filter(|f| f.role == FidelityFxRole::Monolith)
                .count(),
            2
        );
    }

    #[test]
    fn version_of_treats_all_zero_as_absent() {
        let pe = |f: Option<&str>, p: Option<&str>| PeFileInfo {
            file_version: f.map(Into::into),
            product_version: p.map(Into::into),
            ..Default::default()
        };
        assert_eq!(
            version_of(&pe(Some("0.0.0.0"), Some("1,2,3,4"))).as_deref(),
            Some("1.2.3.4")
        );
        assert_eq!(version_of(&pe(None, None)), None);
        assert_eq!(version_of(&pe(Some(" "), Some("0.0"))), None);
    }
}
