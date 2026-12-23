// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The OptiScaler.ini decisions of Services/GameInstallationService.cs: which upscaler
//! spelling a release understands (`DocumentedUpscalerCodes`, `ResolveUpscalerCodes`,
//! `DetectFsr4UpscalerCodes`), writing the choice (`SelectUpscaler`, `SelectFsr4Upscaler`,
//! `SelectLegacyFsr4Update`), and where OptiScaler looks for its files
//! (`OptiScalerPluginsDirectory`, `OptiScalerLibraryDirectory`, `OptiScalerUpscalerPath`,
//! `NukemFrameGenerationKeys`). The generic ini reading and editing lives in [`crate::ini`].
//!
//! why read the release's own ini: the codes were renamed once (`fsr31` to `ffx`), and a
//! value a release does not understand does not fail loudly - it falls back to that
//! release's default, which on DX12 is XeSS. A user who asked for FSR would silently get
//! XeSS.

use crate::components::upscaler_choice::{self, Choice, UpscalerCodes};
use crate::ini::{
    IniKeyChange, ini_documents_key, modify_optiscaler_ini_key, read_ini_value, split_lines,
};
use regex::Regex;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The `[Upscalers]` codes that select the FSR 3.1/4 upscaler for each API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fsr4UpscalerCodes {
    pub dx12: &'static str,
    pub dx11: &'static str,
    pub vulkan: &'static str,
}

/// Older OptiScaler releases.
const LEGACY_CODES: Fsr4UpscalerCodes = Fsr4UpscalerCodes {
    dx12: "fsr31",
    dx11: "fsr31_12",
    vulkan: "fsr31_12",
};
/// Newer ones renamed these to `ffx`/`ffx_12`.
const MODERN_CODES: Fsr4UpscalerCodes = Fsr4UpscalerCodes {
    dx12: "ffx",
    dx11: "ffx_12",
    vulkan: "ffx_12",
};

fn decode(bytes: &[u8]) -> String {
    let utf16 = |b: &[u8], le: bool| {
        let units: Vec<u16> = b
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| {
                if le {
                    u16::from_le_bytes([c[0], c[1]])
                } else {
                    u16::from_be_bytes([c[0], c[1]])
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, true),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, false),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// The `;` comment lines of `[Upscalers]`, which are what documents the codes. `None`
/// when there is no ini or it cannot be read.
pub(crate) fn upscalers_comments(game_dir: &Path, tag: &str) -> Option<Vec<String>> {
    let path = crate::ini::ini_path_in(game_dir);
    if !path.is_file() {
        return None;
    }
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            crate::log!("[{tag}] Could not read the upscaler codes from OptiScaler.ini: {e}");
            return None;
        }
    };
    let mut in_section = false;
    let mut out = Vec::new();
    for raw in split_lines(&decode(&bytes)) {
        let line = raw.trim();
        if line.starts_with('[') {
            // Only the [Upscalers] comments describe these codes; "ffx" appears
            // elsewhere in the file for unrelated settings.
            in_section = line.eq_ignore_ascii_case("[Upscalers]");
            continue;
        }
        if in_section && line.starts_with(';') {
            out.push(line.to_string());
        }
    }
    Some(out)
}

/// Every code the installed OptiScaler documents in its `[Upscalers]` comments, lower-cased.
pub fn documented_upscaler_codes(game_dir: &Path) -> BTreeSet<String> {
    static CODE: OnceLock<Regex> = OnceLock::new();
    let re = CODE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(auto|dlss|dlssd|xess(_12)?|fsr21(_12)?|fsr22(_12)?|fsr31(_12)?|ffx(_12)?)\b",
        )
        .expect("static pattern")
    });
    let mut codes = BTreeSet::new();
    for line in upscalers_comments(game_dir, "Upscaler").unwrap_or_default() {
        for m in re.find_iter(&line) {
            codes.insert(m.as_str().to_lowercase());
        }
    }
    codes
}

/// Which spelling of a choice's codes this release understands, or `None` when it
/// documents neither - in which case nothing is written, because leaving OptiScaler's own
/// default alone beats installing a value that downgrades the upscaler without saying so.
pub fn resolve_upscaler_codes(game_dir: &Path, choice: &Choice) -> Option<UpscalerCodes> {
    let documented = documented_upscaler_codes(game_dir);
    if documented.is_empty() {
        return None;
    }
    let known = |codes: &UpscalerCodes| {
        [codes.dx12, codes.dx11, codes.vulkan]
            .into_iter()
            .flatten()
            .filter(|c| !c.is_empty())
            .any(|c| documented.contains(c))
    };
    if known(&choice.codes) {
        return Some(choice.codes);
    }
    choice.legacy_codes.filter(known)
}

/// Writes the chosen upscaler into `[Upscalers]`, and the chosen FidelityFX provider into
/// `[FSR] UpscalerIndex`.
///
/// `ffx_provider_index` only means something for the FidelityFX family, where one backend
/// code covers FSR 2.3, 3.1 and 4.x. Index 0 is always the newest provider the module
/// offers (AMD sorts the list it reports newest-first), so 0 is exact. Any other index is
/// a preference: AMD filters the list by what the GPU supports and DX12 adds a
/// driver-supplied provider, so a specific version's position can shift on the user's
/// machine. `None` leaves the key alone.
pub fn select_upscaler(
    game_dir: &Path,
    choice: &Choice,
    ffx_provider_index: Option<i32>,
) -> io::Result<()> {
    if choice.id.eq_ignore_ascii_case(upscaler_choice::AUTO_ID) {
        // Hand the choice back to OptiScaler rather than leaving a stale value behind
        // from an earlier install.
        for key in ["Dx12Upscaler", "Dx11Upscaler", "VulkanUpscaler"] {
            modify_optiscaler_ini_key(game_dir, "Upscalers", key, "auto")?;
        }
        crate::log!("[Upscaler] Left the upscaler choice to OptiScaler ([Upscalers] = auto).");
        return Ok(());
    }

    let Some(codes) = resolve_upscaler_codes(game_dir, choice) else {
        crate::log!(
            "[Upscaler] This OptiScaler release does not document a code for {}, so [Upscalers] was left alone rather than written with a value it may not understand.",
            choice.label
        );
        return Ok(());
    };

    // A code that is None for an API means this choice does not exist there; "auto" keeps
    // that API on OptiScaler's own default instead of a wrong value.
    modify_optiscaler_ini_key(
        game_dir,
        "Upscalers",
        "Dx12Upscaler",
        codes.dx12.unwrap_or("auto"),
    )?;
    modify_optiscaler_ini_key(
        game_dir,
        "Upscalers",
        "Dx11Upscaler",
        codes.dx11.unwrap_or("auto"),
    )?;
    modify_optiscaler_ini_key(
        game_dir,
        "Upscalers",
        "VulkanUpscaler",
        codes.vulkan.unwrap_or("auto"),
    )?;
    crate::log!(
        "[Upscaler] Selected {} ([Upscalers] Dx12Upscaler={}).",
        choice.label,
        codes.dx12.unwrap_or("auto")
    );

    if choice
        .id
        .eq_ignore_ascii_case(upscaler_choice::FIDELITYFX_ID)
        && let Some(index) = ffx_provider_index.filter(|i| *i >= 0)
    {
        modify_optiscaler_ini_key(game_dir, "FSR", "UpscalerIndex", &index.to_string())?;
        crate::log!(
            "[Upscaler] Requested FidelityFX provider index {index}{}",
            if index == 0 {
                " (the newest the module offers)."
            } else {
                "."
            }
        );
    }
    Ok(())
}

/// Works out which `[Upscalers]` codes this OptiScaler release understands, from the
/// comments of the ini that shipped with it rather than from version numbers. `None` when
/// that cannot be determined, so callers can leave the keys alone.
pub fn detect_fsr4_upscaler_codes(game_dir: &Path) -> Option<Fsr4UpscalerCodes> {
    static MODERN: OnceLock<Regex> = OnceLock::new();
    static LEGACY: OnceLock<Regex> = OnceLock::new();
    let modern = MODERN.get_or_init(|| Regex::new(r"(?i)\bffx(_12)?\b").expect("static pattern"));
    let legacy = LEGACY.get_or_init(|| Regex::new(r"(?i)\bfsr31(_12)?\b").expect("static pattern"));
    let text = upscalers_comments(game_dir, "FSR4")?.join("\n");
    if modern.is_match(&text) {
        Some(MODERN_CODES)
    } else if legacy.is_match(&text) {
        Some(LEGACY_CODES)
    } else {
        None
    }
}

/// Selects (or stops forcing) the FSR 3.1/4 upscaler in `[Upscalers]`: the FidelityFX
/// family with the newest provider, or back to auto.
///
/// This is the key that decides which upscaler runs. Without it the DX12 default is XeSS,
/// and every FSR setting configures an upscaler that is not running.
pub fn select_fsr4_upscaler(game_dir: &Path, select: bool) -> io::Result<()> {
    if select {
        let choice = upscaler_choice::for_id(upscaler_choice::FIDELITYFX_ID)
            .unwrap_or_else(upscaler_choice::auto);
        select_upscaler(game_dir, choice, Some(0))
    } else {
        select_upscaler(game_dir, upscaler_choice::auto(), None)
    }
}

/// Writes the legacy `[FSR] Fsr4Update` key, but only where the installed release still
/// documents it. It is gone from current OptiScaler (replaced by `[FSR] UpscalerIndex`).
pub fn select_legacy_fsr4_update(game_dir: &Path) -> io::Result<()> {
    if !ini_documents_key(game_dir, "FSR", "Fsr4Update") {
        crate::log!(
            "[Upscaler] This OptiScaler release has no [FSR] Fsr4Update key - the FidelityFX provider is chosen with [FSR] UpscalerIndex instead."
        );
        return Ok(());
    }
    modify_optiscaler_ini_key(game_dir, "FSR", "Fsr4Update", "true")?;
    crate::log!("[Upscaler] Set the legacy [FSR] Fsr4Update=true for this older release.");
    Ok(())
}

/// A path from the ini, made absolute against the game folder as OptiScaler does.
pub fn resolve_against(game_dir: &Path, value: &str) -> PathBuf {
    let p = Path::new(value);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        game_dir.join(value.replace('\\', "/"))
    }
}

/// The folder OptiScaler loads `*.asi` plugins from, resolved the way OptiScaler resolves
/// it: `[Plugins] Path` if set and existing, else its library folder + `plugins`.
///
/// why: the default moved. Up to 0.9.4 it was the game folder; from the release that ships
/// an OptiScaler subfolder the old place is never read, and a plugin in the wrong folder
/// fails silently.
///
/// `default` is where the release in question keeps its libraries, relative to the game
/// folder. why it is passed in: an `OptiScaler` folder left behind by another release says
/// nothing about the one being installed.
pub fn plugins_directory_in(game_dir: &Path, default: &str) -> PathBuf {
    if let Some(configured) = read_ini_value(game_dir, "Plugins", "Path") {
        let path = resolve_against(game_dir, &configured);
        if path.is_dir() {
            return path;
        }
    }
    crate::fsutil::join_case(&library_directory_in(game_dir, default), "plugins")
}

/// The folder OptiScaler loads its own libraries from first (its bundled FSR and XeSS
/// DLLs, Nukem's frame generation): `[Libraries] OptiDllPath` if set and existing, else
/// the release's own place for them, `default`.
pub fn library_directory_in(game_dir: &Path, default: &str) -> PathBuf {
    if let Some(configured) = read_ini_value(game_dir, "Libraries", "OptiDllPath") {
        let dir = resolve_against(game_dir, &configured);
        if dir.is_dir() {
            return dir;
        }
    }
    if default.is_empty() {
        game_dir.to_path_buf()
    } else {
        crate::fsutil::join_case(game_dir, default)
    }
}

/// The `amd_fidelityfx_upscaler_dx12.dll` OptiScaler loads: the file or folder
/// `[Libraries] FfxDx12SRPath` names if it exists, else the copy in its library folder.
pub fn upscaler_path_in(game_dir: &Path, default: &str) -> PathBuf {
    const NAME: &str = "amd_fidelityfx_upscaler_dx12.dll";
    if let Some(configured) = read_ini_value(game_dir, "Libraries", "FfxDx12SRPath") {
        let path = resolve_against(game_dir, &configured);
        if path.is_dir() {
            return path.join(NAME);
        }
        if path.is_file() {
            return path;
        }
    }
    crate::fsutil::join_case(&library_directory_in(game_dir, default), NAME)
}

/// The default library folder of a game nothing else is known about: the `OptiScaler`
/// subfolder when there is one, else the game folder.
pub fn library_default_from_folder(game_dir: &Path) -> &'static str {
    if crate::fsutil::join_case(game_dir, "OptiScaler").is_dir() {
        "OptiScaler"
    } else {
        ""
    }
}

/// [`plugins_directory_in`] for a game known only by its folder.
pub fn optiscaler_plugins_directory(game_dir: &Path) -> PathBuf {
    plugins_directory_in(game_dir, library_default_from_folder(game_dir))
}

/// [`library_directory_in`] for a game known only by its folder.
pub fn optiscaler_library_directory(game_dir: &Path) -> PathBuf {
    library_directory_in(game_dir, library_default_from_folder(game_dir))
}

/// [`upscaler_path_in`] for a game known only by its folder.
pub fn optiscaler_upscaler_path(game_dir: &Path) -> PathBuf {
    upscaler_path_in(game_dir, library_default_from_folder(game_dir))
}

/// The ini keys that turn on Nukem's frame generation for the release in `dir` (a game
/// folder or a release's cache).
///
/// why: the release after 0.9.4 renamed the input ("nukems" became "nvngxfg", and which
/// mod serves it moved to `[FrameGen] FGNvngxReplacement`). OptiScaler maps a value it does
/// not know to "no frame generation", so the old word turned it off without an error. The
/// form is read from the release's own ini, not from its version number.
pub fn nukem_frame_generation_keys(dir: &Path) -> Vec<IniKeyChange> {
    if ini_documents_key(dir, "FrameGen", "FGNvngxReplacement") {
        vec![
            IniKeyChange::new("FrameGen", "Enabled", "true"),
            IniKeyChange::new("FrameGen", "FGInput", "nvngxfg"),
            IniKeyChange::new("FrameGen", "FGNvngxReplacement", "Nukems"),
        ]
    } else {
        vec![
            IniKeyChange::new("FrameGen", "Enabled", "true"),
            IniKeyChange::new("FrameGen", "FGInput", "nukems"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::upscaler_choice::UpscalerSelection;

    const LEGACY_SECTION: &str = "[Upscalers]
; Select Upscaler for Dx11 games
; fsr22 (native DX11), fsr31 (native DX11), xess (native DX11, Arc only), xess_12 (dx11on12), fsr21_12 (dx11on12), fsr22_12 (dx11on12), fsr31_12 (dx11on12, FSR4), dlss - Default (auto) is fsr22
Dx11Upscaler=auto

; Select Upscaler for Dx12 games
; xess, fsr21, fsr22, fsr31 (also for FSR4), dlss - Default (auto) is xess
Dx12Upscaler=auto

; Select Upscaler for Vulkan games
; fsr21 (native VK), fsr22 (native VK), fsr31 (native VK), xess (native VK), fsr21_12 (VKon12), fsr31_12 (VKon12, FSR4), dlss - Default (auto) is fsr22
VulkanUpscaler=auto

[FSR]
Fsr4Update=auto
";

    const MODERN_SECTION: &str = "[Upscalers]
; Select Upscaler for Dx11 games
; fsr22 (native DX11), fsr31 (native DX11), xess (native DX11, Arc only), xess_12 (dx11on12), fsr21_12 (dx11on12), fsr22_12 (dx11on12), ffx_12 (FSR 2.3; 3.1; 4.x), dlss - Default (auto) is fsr22
Dx11Upscaler=auto

; Select Upscaler for Dx12 games
; xess, fsr21, fsr22, ffx (FSR 2.3; 3.1; 4.x), dlss
; Default (auto) is DLSS when capable gpu, FSR4 when capable gpu, XeSS otherwise
Dx12Upscaler=auto

; Select Upscaler for Vulkan games
; fsr21 (native VK), fsr22 (native VK), ffx (native FSR 2.3; 3.1), xess (native VK), fsr21_12 (VKon12), ffx_12 (FSR 2.3; 3.1; 4.x), dlss - Default (auto) is fsr22
VulkanUpscaler=auto

[FSR]
Fsr4Update=auto
";

    const MODERN_INI: &str = "[Upscalers]
; Select upscaler for DirectX 11
; fsr22 | xess | fsr31 | fsr21_12 | fsr22_12 | xess_12 | ffx_12 | dlss
Dx11Upscaler=auto
; Select upscaler for DirectX 12
; xess | fsr21 | fsr22 | ffx | dlss
Dx12Upscaler=auto
; Select upscaler for Vulkan
; xess | fsr21 | fsr22 | ffx | dlss
VulkanUpscaler=auto

[FSR]
; Index of the upscaler reported by the FFX SDK
UpscalerIndex=auto
";

    const LEGACY_INI: &str = "[Upscalers]
; xess | fsr21 | fsr22 | fsr31 | dlss
Dx12Upscaler=auto
; xess_12 | fsr21_12 | fsr22_12 | fsr31_12 | dlss
Dx11Upscaler=auto
; xess | fsr21 | fsr22 | fsr31 | dlss
VulkanUpscaler=auto

[FSR]
; Upgrade FSR 3.x to FSR 4
Fsr4Update=auto
";

    fn dir_with(ini: &str) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("OptiScaler.ini"), ini).unwrap();
        d
    }

    fn val(d: &Path, section: &str, key: &str) -> Option<String> {
        let text = fs::read_to_string(d.join("OptiScaler.ini")).ok()?;
        let mut inside = false;
        for line in text.lines() {
            let t = line.trim();
            if t.starts_with('[') {
                inside = t.eq_ignore_ascii_case(&format!("[{section}]"));
            } else if inside
                && let Some((k, v)) = t.split_once('=')
                && k.trim().eq_ignore_ascii_case(key)
            {
                return Some(v.trim().to_string());
            }
        }
        None
    }

    fn choice(id: &str) -> &'static Choice {
        upscaler_choice::for_id(id).unwrap()
    }

    #[test]
    fn detects_legacy_and_modern_codes() {
        let d = dir_with(LEGACY_SECTION);
        assert_eq!(detect_fsr4_upscaler_codes(d.path()), Some(LEGACY_CODES));
        let d = dir_with(MODERN_SECTION);
        assert_eq!(detect_fsr4_upscaler_codes(d.path()), Some(MODERN_CODES));
        assert_eq!(MODERN_CODES.dx11, "ffx_12");
    }

    #[test]
    fn selecting_fsr4_writes_the_upscaler_that_actually_runs() {
        let d = dir_with(LEGACY_SECTION);
        select_fsr4_upscaler(d.path(), true).unwrap();
        assert_eq!(val(d.path(), "Upscalers", "Dx12Upscaler").unwrap(), "fsr31");
    }

    #[test]
    fn selecting_fsr4_never_writes_a_legacy_code_to_a_modern_release() {
        let d = dir_with(MODERN_SECTION);
        select_fsr4_upscaler(d.path(), true).unwrap();
        assert_eq!(val(d.path(), "Upscalers", "Dx12Upscaler").unwrap(), "ffx");
    }

    #[test]
    fn an_undocumented_ini_leaves_the_upscaler_alone() {
        let d = dir_with("[Upscalers]\nDx12Upscaler=auto\n");
        select_fsr4_upscaler(d.path(), true).unwrap();
        assert_eq!(val(d.path(), "Upscalers", "Dx12Upscaler").unwrap(), "auto");
    }

    #[test]
    fn not_selecting_fsr4_hands_the_choice_back() {
        let d = dir_with(LEGACY_SECTION);
        select_fsr4_upscaler(d.path(), true).unwrap();
        assert_eq!(val(d.path(), "Upscalers", "Dx12Upscaler").unwrap(), "fsr31");
        select_fsr4_upscaler(d.path(), false).unwrap();
        for key in ["Dx12Upscaler", "Dx11Upscaler", "VulkanUpscaler"] {
            assert_eq!(val(d.path(), "Upscalers", key).unwrap(), "auto");
        }
    }

    #[test]
    fn only_the_upscalers_section_decides_the_codes() {
        let d = dir_with(&format!(
            "{LEGACY_SECTION}\n[Inputs]\n; OptiScaler will hook FidelityFX (amd_fidelityfx_dx12.dll) API Inputs\nEnableFfxInputs=auto\n; ffx ffx_12\nUseFfxInputs=auto\n"
        ));
        assert_eq!(detect_fsr4_upscaler_codes(d.path()).unwrap().dx12, "fsr31");
    }

    #[test]
    fn choosing_dlss_writes_dlss_for_every_api() {
        let d = dir_with(MODERN_INI);
        select_upscaler(d.path(), choice("dlss"), None).unwrap();
        for key in ["Dx12Upscaler", "Dx11Upscaler", "VulkanUpscaler"] {
            assert_eq!(val(d.path(), "Upscalers", key).unwrap(), "dlss");
        }
    }

    #[test]
    fn choosing_xess_uses_the_per_api_codes() {
        let d = dir_with(MODERN_INI);
        select_upscaler(d.path(), choice("xess"), None).unwrap();
        assert_eq!(val(d.path(), "Upscalers", "Dx12Upscaler").unwrap(), "xess");
        assert_eq!(
            val(d.path(), "Upscalers", "Dx11Upscaler").unwrap(),
            "xess_12"
        );
        assert_eq!(
            val(d.path(), "Upscalers", "VulkanUpscaler").unwrap(),
            "xess"
        );
    }

    #[test]
    fn a_renamed_release_gets_the_spelling_it_understands() {
        let d = dir_with(LEGACY_INI);
        select_upscaler(d.path(), choice("ffx"), Some(0)).unwrap();
        assert_eq!(val(d.path(), "Upscalers", "Dx12Upscaler").unwrap(), "fsr31");
        assert_eq!(
            val(d.path(), "Upscalers", "Dx11Upscaler").unwrap(),
            "fsr31_12"
        );
        let d = dir_with(MODERN_INI);
        select_upscaler(d.path(), choice("ffx"), Some(0)).unwrap();
        assert_eq!(val(d.path(), "Upscalers", "Dx12Upscaler").unwrap(), "ffx");
        assert_eq!(
            val(d.path(), "Upscalers", "Dx11Upscaler").unwrap(),
            "ffx_12"
        );
    }

    #[test]
    fn nothing_is_written_when_the_release_documents_neither_spelling() {
        let d = dir_with("[General]\nSomething=1\n");
        select_upscaler(d.path(), choice("dlss"), None).unwrap();
        assert_eq!(val(d.path(), "Upscalers", "Dx12Upscaler"), None);
    }

    #[test]
    fn auto_hands_the_choice_back() {
        let d = dir_with(MODERN_INI);
        select_upscaler(d.path(), choice("dlss"), None).unwrap();
        select_upscaler(d.path(), upscaler_choice::auto(), None).unwrap();
        for key in ["Dx12Upscaler", "Dx11Upscaler", "VulkanUpscaler"] {
            assert_eq!(val(d.path(), "Upscalers", key).unwrap(), "auto");
        }
    }

    #[test]
    fn the_provider_index_is_only_written_for_the_fidelityfx_family() {
        let d = dir_with(MODERN_INI);
        select_upscaler(d.path(), choice("dlss"), Some(2)).unwrap();
        assert_eq!(val(d.path(), "FSR", "UpscalerIndex").unwrap(), "auto");
        select_upscaler(d.path(), choice("ffx"), Some(2)).unwrap();
        assert_eq!(val(d.path(), "FSR", "UpscalerIndex").unwrap(), "2");
    }

    #[test]
    fn no_index_leaves_the_key_alone() {
        let d = dir_with(MODERN_INI);
        select_upscaler(d.path(), choice("ffx"), None).unwrap();
        assert_eq!(val(d.path(), "FSR", "UpscalerIndex").unwrap(), "auto");
    }

    #[test]
    fn selecting_fsr4_means_the_newest_provider() {
        let d = dir_with(MODERN_INI);
        select_fsr4_upscaler(d.path(), true).unwrap();
        assert_eq!(val(d.path(), "Upscalers", "Dx12Upscaler").unwrap(), "ffx");
        assert_eq!(val(d.path(), "FSR", "UpscalerIndex").unwrap(), "0");
        assert_eq!(UpscalerSelection::newest_fsr().ffx_provider_index, Some(0));
    }

    #[test]
    fn the_legacy_fsr4_update_key_is_only_written_where_the_release_has_it() {
        let d = dir_with(LEGACY_INI);
        select_legacy_fsr4_update(d.path()).unwrap();
        assert_eq!(val(d.path(), "FSR", "Fsr4Update").unwrap(), "true");
        let d = dir_with(MODERN_INI);
        select_legacy_fsr4_update(d.path()).unwrap();
        assert_eq!(val(d.path(), "FSR", "Fsr4Update"), None);
    }

    #[test]
    fn a_key_is_detected_from_the_releases_own_config() {
        let d = dir_with(MODERN_INI);
        assert!(ini_documents_key(d.path(), "FSR", "UpscalerIndex"));
        assert!(!ini_documents_key(d.path(), "FSR", "Fsr4Update"));
        assert!(!ini_documents_key(d.path(), "Upscalers", "UpscalerIndex"));
    }

    #[test]
    fn no_ini_means_nothing_is_claimed_either_way() {
        let d = tempfile::tempdir().unwrap();
        assert!(documented_upscaler_codes(d.path()).is_empty());
        assert!(!ini_documents_key(d.path(), "FSR", "UpscalerIndex"));
    }

    // OptiPatcherLayoutTests

    fn write_ini(d: &Path, body: &str) {
        fs::write(d.join("OptiScaler.ini"), body).unwrap();
    }

    #[test]
    fn plugins_on_a_flat_install_are_in_the_game_folder() {
        let d = tempfile::tempdir().unwrap();
        write_ini(
            d.path(),
            "[Libraries]\nOptiDllPath=auto\n\n[Plugins]\nPath=auto\n",
        );
        assert_eq!(
            optiscaler_plugins_directory(d.path()),
            d.path().join("plugins")
        );
    }

    #[test]
    fn plugins_move_with_the_optiscaler_subfolder() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join("OptiScaler")).unwrap();
        write_ini(d.path(), "[Libraries]\nOptiDllPath=auto\n");
        assert_eq!(
            optiscaler_plugins_directory(d.path()),
            d.path().join("OptiScaler").join("plugins")
        );
    }

    #[test]
    fn a_configured_dll_path_wins_over_both() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join("OptiScaler")).unwrap();
        fs::create_dir(d.path().join("Mods")).unwrap();
        write_ini(d.path(), "[Libraries]\nOptiDllPath=Mods\n");
        assert_eq!(
            optiscaler_plugins_directory(d.path()),
            d.path().join("Mods").join("plugins")
        );
    }

    #[test]
    fn a_configured_plugin_path_wins_over_everything() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join("OptiScaler")).unwrap();
        fs::create_dir(d.path().join("asi")).unwrap();
        write_ini(
            d.path(),
            "[Libraries]\nOptiDllPath=auto\n\n[Plugins]\nPath=asi\n",
        );
        assert_eq!(optiscaler_plugins_directory(d.path()), d.path().join("asi"));
    }

    #[test]
    fn a_configured_path_that_is_not_there_is_ignored() {
        let d = tempfile::tempdir().unwrap();
        write_ini(d.path(), "[Plugins]\nPath=nowhere\n");
        assert_eq!(
            optiscaler_plugins_directory(d.path()),
            d.path().join("plugins")
        );
    }

    #[test]
    fn with_no_ini_at_all_it_still_answers() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            optiscaler_plugins_directory(d.path()),
            d.path().join("plugins")
        );
    }

    #[test]
    fn auto_means_unset_rather_than_a_path() {
        for (written, expected) in [("auto", None), ("", None), ("Mods", Some("Mods"))] {
            let d = tempfile::tempdir().unwrap();
            write_ini(d.path(), &format!("[Libraries]\nOptiDllPath={written}\n"));
            assert_eq!(
                read_ini_value(d.path(), "Libraries", "OptiDllPath").as_deref(),
                expected
            );
        }
    }

    #[test]
    fn a_commented_key_is_not_a_value() {
        let d = tempfile::tempdir().unwrap();
        write_ini(d.path(), "[Libraries]\n; OptiDllPath=Mods\n");
        assert_eq!(read_ini_value(d.path(), "Libraries", "OptiDllPath"), None);
    }

    #[test]
    fn the_library_folder_follows_the_same_move() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(optiscaler_library_directory(d.path()), d.path());
        fs::create_dir(d.path().join("OptiScaler")).unwrap();
        assert_eq!(
            optiscaler_library_directory(d.path()),
            d.path().join("OptiScaler")
        );
    }

    #[test]
    fn the_upscaler_replaced_is_the_one_optiscaler_loads() {
        let d = tempfile::tempdir().unwrap();
        let name = "amd_fidelityfx_upscaler_dx12.dll";
        assert_eq!(optiscaler_upscaler_path(d.path()), d.path().join(name));
        fs::create_dir(d.path().join("OptiScaler")).unwrap();
        assert_eq!(
            optiscaler_upscaler_path(d.path()),
            d.path().join("OptiScaler").join(name)
        );
        fs::create_dir(d.path().join("ffx")).unwrap();
        write_ini(d.path(), "[Libraries]\nFfxDx12SRPath=ffx\n");
        assert_eq!(
            optiscaler_upscaler_path(d.path()),
            d.path().join("ffx").join(name)
        );
        // A file the key names is the upscaler itself.
        fs::write(d.path().join("mine.dll"), b"x").unwrap();
        write_ini(d.path(), "[Libraries]\nFfxDx12SRPath=mine.dll\n");
        assert_eq!(
            optiscaler_upscaler_path(d.path()),
            d.path().join("mine.dll")
        );
    }

    #[test]
    fn nukem_keys_follow_what_the_release_documents() {
        let d = dir_with("[FrameGen]\n; FGNvngxReplacement = Nukems\nFGInput=auto\n");
        let keys = nukem_frame_generation_keys(d.path());
        assert!(keys.contains(&IniKeyChange::new("FrameGen", "FGInput", "nvngxfg")));
        assert!(keys.contains(&IniKeyChange::new(
            "FrameGen",
            "FGNvngxReplacement",
            "Nukems"
        )));
        let d = dir_with("[FrameGen]\nFGInput=auto\n");
        let keys = nukem_frame_generation_keys(d.path());
        assert_eq!(keys.len(), 2);
        assert!(keys.contains(&IniKeyChange::new("FrameGen", "FGInput", "nukems")));
    }
}
