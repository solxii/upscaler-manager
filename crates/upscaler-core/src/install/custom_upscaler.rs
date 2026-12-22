// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Making the FSR 4 build the player picked the one that runs.
//!
//! OptiScaler lists FidelityFX providers newest first and takes the first, so a community
//! build that replaces the release's upscaler can be outranked by a newer provider, and on
//! some GPUs "auto" does not run FSR at all. Releases that support custom upscalers load
//! `custom/<name>/ffx/` and list only what that one DLL offers, so the build goes there and
//! is selected by name. Older releases can only be pointed at FidelityFX, newest provider.
//!
//! Vulkan is left as the player chose it: a selection here would change how Vulkan games
//! render, and these builds are DirectX 12 files.

use super::ini_select::{resolve_upscaler_codes, upscalers_comments};
use super::ownership;
use crate::components::upscaler_choice::{self, UpscalerSelection};
use crate::ini::{
    INI_FILE_NAME, modify_optiscaler_ini_key, read_ini_value, remove_optiscaler_ini_key,
};
use std::io;
use std::path::Path;

/// The folder, inside OptiScaler's library folder, that holds custom upscalers.
pub(crate) const ROOT: &str = "custom";

/// Upscaler codes OptiScaler reads as its own, never as a custom name.
const RESERVED: &[&str] = &[
    "auto", "xess", "xess_12", "fsr21", "fsr21_12", "fsr22", "fsr22_12", "fsr31", "fsr31_12",
    "ffx", "ffx_12", "dlss", "dlss_12", "dlssd",
];

/// Sections of OptiScaler.ini a custom name must not share: its own settings live in a
/// section of that name.
const SECTIONS: &[&str] = &[
    "upscalers",
    "framegen",
    "fsr",
    "xess",
    "dlss",
    "libraries",
    "plugins",
    "menu",
    "spoofing",
    "log",
];

/// Whether the release whose ini is in `dir` loads custom upscalers, by what it documents.
pub(crate) fn supported(dir: &Path) -> bool {
    upscalers_comments(dir, "Upscaler")
        .unwrap_or_default()
        .iter()
        .any(|line| line.to_lowercase().contains("custom upscaler"))
}

/// An upstream build name made fit for a folder and an ini value.
pub(crate) fn name_for(label: &str) -> String {
    let safe: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._+-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    let safe = safe.trim_matches(['.', '-']).to_string();
    let lower = safe.to_lowercase();
    if safe.is_empty() || RESERVED.contains(&lower.as_str()) || SECTIONS.contains(&lower.as_str()) {
        format!("fsr4-{safe}").trim_end_matches('-').to_string()
    } else {
        safe
    }
}

/// `name`, or `name-2` and so on, so that a folder the player made is never written into.
/// `ours` is the folder the previous install made.
pub(crate) fn free_name(library: &Path, name: String, ours: Option<&str>) -> String {
    let root = library.join(ROOT);
    let taken = |n: &str| {
        !ours.is_some_and(|o| o.eq_ignore_ascii_case(n))
            && ownership::folders_named(&root, n)
                .iter()
                .any(|folder| holds_a_file(&root.join(folder)))
    };
    let mut candidate = name.clone();
    let mut n = 1;
    while taken(&candidate) {
        n += 1;
        candidate = format!("{name}-{n}");
    }
    candidate
}

/// An empty folder, such as one a failed install left, is nobody's.
fn holds_a_file(dir: &Path) -> bool {
    let mut found = false;
    crate::components::walk::for_each_file(dir, false, |_| {
        found = true;
        false
    });
    found
}

/// Whether the file at `rel` belongs to the custom upscaler `name` under `library`.
pub(crate) fn is_inside(rel: &str, library: &str, name: &str) -> bool {
    let prefix = if library.is_empty() {
        format!("{ROOT}/{name}/")
    } else {
        format!("{library}/{ROOT}/{name}/")
    };
    rel.replace('\\', "/")
        .to_lowercase()
        .starts_with(&prefix.to_lowercase())
}

/// Selects the FSR 4 build, after the Manager's other keys are written. A player who asked
/// for another upscaler keeps it; the build is then only placed.
pub(crate) fn select(
    game_dir: &Path,
    selection: &UpscalerSelection,
    custom: Option<&str>,
) -> io::Result<()> {
    if let Some(name) = custom {
        modify_optiscaler_ini_key(game_dir, name, "UpscalerIndex", "0")?;
    }
    if !(selection.is_auto() || selection.is_fidelity_fx()) {
        return Ok(());
    }
    let (dx12, dx11) = match custom {
        // The DX11 path runs it through the same DX12 layer as `ffx_12`.
        Some(name) => (name.to_string(), name.to_string()),
        None => {
            let Some(codes) = upscaler_choice::for_id(upscaler_choice::FIDELITYFX_ID)
                .and_then(|choice| resolve_upscaler_codes(game_dir, choice))
            else {
                return Ok(());
            };
            // A provider index saved from OptiScaler's menu survives a reinstall.
            modify_optiscaler_ini_key(game_dir, "FSR", "UpscalerIndex", "0")?;
            (
                codes.dx12.unwrap_or("auto").to_string(),
                codes.dx11.unwrap_or("auto").to_string(),
            )
        }
    };
    modify_optiscaler_ini_key(game_dir, "Upscalers", "Dx12Upscaler", &dx12)?;
    modify_optiscaler_ini_key(game_dir, "Upscalers", "Dx11Upscaler", &dx11)?;
    crate::log!("[Upscaler] The FSR 4 build runs as [Upscalers] Dx12Upscaler={dx12}.");
    Ok(())
}

/// Takes a retired custom upscaler out of the settings. A key that still names it goes to
/// `fallback`, or `auto`.
pub(crate) fn forget_in_ini(game_dir: &Path, name: &str, fallback: bool) -> io::Result<()> {
    if !game_dir.join(INI_FILE_NAME).is_file() {
        return Ok(());
    }
    let ffx = upscaler_choice::for_id(upscaler_choice::FIDELITYFX_ID)
        .and_then(|choice| resolve_upscaler_codes(game_dir, choice))
        .filter(|_| fallback);
    for (key, code) in [
        ("Dx12Upscaler", ffx.and_then(|c| c.dx12)),
        ("Dx11Upscaler", ffx.and_then(|c| c.dx11)),
        ("VulkanUpscaler", None),
    ] {
        if read_ini_value(game_dir, "Upscalers", key).is_some_and(|v| v.eq_ignore_ascii_case(name))
        {
            modify_optiscaler_ini_key(game_dir, "Upscalers", key, code.unwrap_or("auto"))?;
        }
    }
    remove_optiscaler_ini_key(game_dir, name, "UpscalerIndex")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_fit_for_a_folder_and_never_a_code_or_a_section() {
        assert_eq!(
            name_for("4.1.2l-lossy-r2-cyboman"),
            "4.1.2l-lossy-r2-cyboman"
        );
        assert_eq!(name_for("v4.1 [beta]/x"), "v4.1--beta--x");
        assert_eq!(name_for("../.."), "fsr4");
        for reserved in ["auto", "FFX", "ffx_12", "xess", "FSR", "Upscalers"] {
            assert_eq!(name_for(reserved), format!("fsr4-{reserved}"));
        }
    }
}
