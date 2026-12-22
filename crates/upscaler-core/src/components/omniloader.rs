// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Components/Omniloader.cs.
//!
//! The omniloader: a stand-in for OptiScaler's FSR upscaler DLL that loads several builds
//! and offers all their versions in OptiScaler's FFX Upscaler list, so they can be switched
//! in-game. Its source is native/omniloader; the app carries the built DLL.

use crate::pe::exports;
use std::path::Path;

/// What a DLL offered to the omniloader turns out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OmniBuildKind {
    /// An FSR upscaler with the five FidelityFX functions: it goes in the omniloader's list.
    Module,
    /// AMD's driver file for DirectX 12 (amdxcffx64.dll), or a build made like it: it hands
    /// FSR 4 out through `UpdateFfxApiProvider` instead of the FidelityFX API. The
    /// omniloader hosts it like any build, under a name of its own ([`DRIVER_PREFIX`]). The
    /// Vulkan file (amdvkffx64.dll) cannot be: the omniloader stands in for the DX12 upscaler.
    DriverStyle,
    /// Anything else: frame generation, a loader, or not a FidelityFX DLL at all.
    NotUpscaler,
}

/// One build to put behind the omniloader: where it comes from, and its label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmniBuild {
    pub source_path: std::path::PathBuf,
    pub label: String,
}

/// The DLL it stands in for, and the name it is installed under.
pub const UPSCALER_DLL_NAME: &str = "amd_fidelityfx_upscaler_dx12.dll";

/// The list it reads, beside it: its own name with .omni.ini.
pub const INI_NAME: &str = "amd_fidelityfx_upscaler_dx12.omni.ini";

/// Where the builds go, relative to the omniloader's folder.
pub const BUILDS_FOLDER: &str = "omni/upscaler";

/// What every build's file name starts with. OptiScaler treats DLLs by name: on Linux it
/// answers FSR 4's GPU check for the card only when the asking DLL's name starts with
/// "amd", and with forced INT8 it spoofs the vendor only for names starting with this. A
/// build renamed to anything else decides the GPU cannot run FSR 4 and drops its FSR 4
/// versions. The name must not end like AMD's either, or OptiScaler's load hook takes it
/// for the upscaler itself.
pub const BUILD_PREFIX: &str = "amd_fidelityfx_upscaler_dx12_";

/// What a hosted driver file's name starts with. It keeps "amdxcffx64" at the front, which
/// is what OptiScaler checks the callers of its GPU answers by, and never is amdxcffx64.dll
/// itself: OptiScaler loads its own copy by that name, and a second module under it would
/// be taken for that one.
pub const DRIVER_PREFIX: &str = "amdxcffx64_";

const FFX_EXPORTS: [&str; 5] = [
    "ffxCreateContext",
    "ffxDestroyContext",
    "ffxConfigure",
    "ffxQuery",
    "ffxDispatch",
];

/// The built omniloader DLL this copy of the app carries, if any. Builds made without
/// MinGW-w64 do not, and then the option is not offered. The Rust build embeds nothing yet;
/// when the native DLL is wired in, this is the single place to point at it
/// (`Some(include_bytes!(...))`).
#[cfg(omniloader_embedded)]
const EMBEDDED: Option<&[u8]> = Some(include_bytes!(env!("OMNILOADER_DLL")));
#[cfg(not(omniloader_embedded))]
const EMBEDDED: Option<&[u8]> = None;

/// The omniloader's bytes, to recognise a copy of it in a game folder.
pub(crate) fn embedded() -> Option<&'static [u8]> {
    EMBEDDED
}

/// Whether this copy of the app carries the omniloader.
pub fn is_available() -> bool {
    EMBEDDED.is_some()
}

/// Writes the omniloader DLL to `path`.
pub fn extract_to(path: &Path) -> std::io::Result<()> {
    let bytes = EMBEDDED.ok_or_else(|| {
        std::io::Error::other("This build of the app does not include the omniloader.")
    })?;
    std::fs::write(path, bytes)
}

/// What `path` is, read from what it exports. The file name only tells an upscaler from
/// frame generation, which export the same five functions.
pub fn classify(path: &Path) -> OmniBuildKind {
    classify_exports(
        &exports::read(path),
        &path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default(),
    )
}

/// [`classify`] over export names already read, with the lowercase file name.
pub fn classify_exports(exported: &[String], lower_name: &str) -> OmniBuildKind {
    let has = |name: &str| exported.iter().any(|e| e == name);
    if FFX_EXPORTS.iter().all(|e| has(e)) {
        return if lower_name.contains("framegeneration")
            || lower_name.contains("denoiser")
            || lower_name.contains("fidelityfx_loader")
        {
            OmniBuildKind::NotUpscaler
        } else {
            OmniBuildKind::Module
        };
    }
    if has(super::amd_driver_files::PROVIDER_EXPORT) {
        OmniBuildKind::DriverStyle
    } else {
        OmniBuildKind::NotUpscaler
    }
}

/// The file name each build gets in [`BUILDS_FOLDER`], from its label: the builds mostly
/// share one name, so they cannot keep theirs.
pub fn file_names_for(labels: &[&str]) -> Vec<String> {
    let builds: Vec<(String, OmniBuildKind)> = labels
        .iter()
        .map(|l| (l.to_string(), OmniBuildKind::Module))
        .collect();
    file_names_for_builds(&builds)
}

/// As [`file_names_for`], with a driver file named by [`DRIVER_PREFIX`] instead of
/// [`BUILD_PREFIX`].
pub fn file_names_for_builds(builds: &[(String, OmniBuildKind)]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for (label, kind) in builds {
        let prefix = if *kind == OmniBuildKind::DriverStyle {
            DRIVER_PREFIX
        } else {
            BUILD_PREFIX
        };
        let slug: String = label
            .to_lowercase()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let mut stem = slug
            .split('-')
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        if let Some(without) = stem.strip_suffix(".dll") {
            stem = without.to_string();
        }
        if stem.is_empty() {
            stem = "build".to_string();
        }

        let mut name = format!("{prefix}{stem}.dll");
        let mut n = 2;
        while names.iter().any(|e| e.eq_ignore_ascii_case(&name)) {
            name = format!("{prefix}{stem}-{n}.dll");
            n += 1;
        }
        names.push(name);
    }
    names
}

/// The .omni.ini listing `builds` (file name, label) in order - the first is the one that
/// runs until another is picked in the overlay.
pub fn ini_for(builds: &[(&str, &str)]) -> String {
    let mut ini = String::new();
    ini.push_str("; Written by Upscaler Manager. The first build runs until another is picked\r\n");
    ini.push_str("; in OptiScaler's overlay, under FFX Upscaler.\r\n");
    ini.push_str("[Modules]\r\n");
    for (file, label) in builds {
        ini.push_str(&BUILDS_FOLDER.replace('/', "\\"));
        ini.push('\\');
        ini.push_str(file);
        ini.push_str(" = ");
        ini.push_str(&label.replace(['\r', '\n'], " "));
        ini.push_str("\r\n");
    }
    ini
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pe::test_data::{TEST_AMD64, build_pe, build_pe_exporting};

    const FFX: [&str; 5] = [
        "ffxConfigure",
        "ffxCreateContext",
        "ffxDestroyContext",
        "ffxDispatch",
        "ffxQuery",
    ];

    fn write(bytes: &[u8], name: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        (dir, path)
    }

    #[test]
    fn reads_every_exported_name() {
        let (_d, path) = write(
            &build_pe_exporting(&["ffxQuery", "UpdateFfxApiProvider"]),
            "a.dll",
        );
        assert_eq!(exports::read(&path), ["ffxQuery", "UpdateFfxApiProvider"]);
    }

    #[test]
    fn a_file_without_exports_or_not_a_dll_reads_as_none() {
        let (_d, plain) = write(&build_pe(TEST_AMD64, None, false), "plain.dll");
        assert!(exports::read(&plain).is_empty());
        let (_d2, text) = write(b"not a dll at all, just text", "text.dll");
        assert!(exports::read(&text).is_empty());
    }

    #[test]
    fn an_upscaler_with_the_five_functions_goes_behind_the_omniloader() {
        let (_d, path) = write(
            &build_pe_exporting(&FFX),
            "amd_fidelityfx_upscaler_dx12.dll",
        );
        assert_eq!(classify(&path), OmniBuildKind::Module);
    }

    #[test]
    fn an_upscaler_under_any_other_name_is_still_one() {
        for name in ["omniloader.dll", "fsr-4.1.1b.dll"] {
            let (_d, path) = write(&build_pe_exporting(&FFX), name);
            assert_eq!(classify(&path), OmniBuildKind::Module, "{name}");
        }
    }

    #[test]
    fn a_driver_style_build_is_told_apart() {
        let (_d, path) = write(
            &build_pe_exporting(&["UpdateFfxApiProvider"]),
            "amdxcffx64.dll",
        );
        assert_eq!(classify(&path), OmniBuildKind::DriverStyle);
    }

    #[test]
    fn frame_generation_and_the_loader_are_not_upscalers_though_they_export_the_same() {
        for name in [
            "amd_fidelityfx_framegeneration_dx12.dll",
            "amd_fidelityfx_loader_dx12.dll",
        ] {
            let (_d, path) = write(&build_pe_exporting(&FFX), name);
            assert_eq!(classify(&path), OmniBuildKind::NotUpscaler, "{name}");
        }
    }

    #[test]
    fn anything_else_is_not_an_upscaler() {
        let (_d, path) = write(
            &build_pe_exporting(&["DllMain", "SomethingElse"]),
            "nvapi64.dll",
        );
        assert_eq!(classify(&path), OmniBuildKind::NotUpscaler);
    }

    #[test]
    fn each_build_gets_its_own_file_name_from_its_label() {
        let names = file_names_for(&[
            "OptiScaler's own FSR",
            "Faster FSR 4.1.1, exact",
            "Your fsr-4.1.1b.dll",
            "!!",
            "",
        ]);
        let expected: Vec<String> = [
            "optiscaler-s-own-fsr.dll",
            "faster-fsr-4.1.1-exact.dll",
            "your-fsr-4.1.1b.dll",
            "build.dll",
            "build-2.dll",
        ]
        .iter()
        .map(|n| format!("{BUILD_PREFIX}{n}"))
        .collect();
        assert_eq!(names, expected);
    }

    #[test]
    fn a_driver_file_is_named_by_the_driver_prefix() {
        let names = file_names_for_builds(&[("Driver 26.10.1".into(), OmniBuildKind::DriverStyle)]);
        assert_eq!(names, ["amdxcffx64_driver-26.10.1.dll"]);
    }

    #[test]
    fn a_build_name_starts_like_amds_and_never_ends_like_it() {
        for label in [
            "OptiScaler's own FSR",
            "Your amd_fidelityfx_upscaler_dx12.dll",
            "",
        ] {
            let name = file_names_for(&[label]).remove(0);
            assert!(name.starts_with("amd"), "{name}");
            assert!(!name.to_lowercase().ends_with(UPSCALER_DLL_NAME), "{name}");
            let stem = name.trim_end_matches(".dll").to_lowercase();
            assert!(!stem.ends_with("amd_fidelityfx_upscaler_dx12"), "{name}");
        }
    }

    #[test]
    fn the_list_is_written_in_order_with_windows_paths() {
        let ini = ini_for(&[("a.dll", "First"), ("b.dll", "Second")]);
        assert!(ini.contains(
            "[Modules]\r\nomni\\upscaler\\a.dll = First\r\nomni\\upscaler\\b.dll = Second\r\n"
        ));
    }

    #[test]
    fn availability_follows_the_build() {
        // Release builds embed the DLL; a plain `cargo build` without it has none.
        assert_eq!(is_available(), cfg!(omniloader_embedded));
        assert!(extract_to(Path::new("/nonexistent/x.dll")).is_err());
    }
}
