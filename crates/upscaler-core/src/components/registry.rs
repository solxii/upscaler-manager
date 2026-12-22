// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Components/ComponentRegistry.cs.
//!
//! The single source of truth describing every component the Manager can install, modelled
//! as data. Mutual-exclusion rules and the "what will happen" preview are both derived from
//! these definitions - there is no per-screen conditional logic.
//!
//! The ini keys and target file names mirror exactly what the installer writes, so the
//! preview is an honest, hand-reproducible account of the install.

use super::definition::{ComponentDefinition, ComponentIds, INJECTION_PLACEHOLDER};
use super::fsr4::{Fsr4Backend, int8_build};
use super::fsr4_shader_overrides::{self, FasterFsr4Kind};
use super::omniloader;
use super::preview::{InstallPreview, PreviewComponent};
use super::spoof::SpoofMethod;
use super::upscaler_choice::{UpscalerApi, UpscalerSelection};
use crate::ini::IniKeyChange;

/// Default OptiScaler injection DLL (matches the installer default).
pub const DEFAULT_INJECTION_DLL: &str = "dxgi.dll";

/// An id that is not in the registry.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Unknown component id '{0}'.")]
pub struct UnknownComponent(pub String);

const DX12_UPSCALER_FOLLOWS_RELEASE: super::definition::IniKeySpec = (
    "Upscalers",
    "Dx12Upscaler",
    "ffx / fsr31 (to match this release)",
);

static DEFINITIONS: &[ComponentDefinition] = &[
    ComponentDefinition {
        id: ComponentIds::OPTISCALER,
        display_name: "OptiScaler (core)",
        description: "The OptiScaler upscaler shim itself: the injection DLL, OptiScaler.dll and the OptiScaler.ini config file.",
        // "{injection}" is substituted with the chosen injection DLL (default dxgi.dll).
        target_files: &[INJECTION_PLACEHOLDER, "OptiScaler.dll", "OptiScaler.ini"],
        ini_keys: &[],
        requires: &[],
        conflicts: &[],
        is_bring_your_own: false,
    },
    ComponentDefinition {
        id: ComponentIds::FSR4_SHADER_OVERRIDES,
        display_name: "Community FSR 4 (shader overrides)",
        description: "AMD's FSR 4 upscaler with its shaders rewritten into faster full and Lite builds, from github.com/zgauthier2000/fsr4-shader-performance-overrides (third-party). Replaces the copy OptiScaler installs; exact keeps AMD's picture, lossy trades some of it for speed, Lite is AMD's smaller network for slower GPUs.",
        target_files: &[fsr4_shader_overrides::DLL_NAME],
        ini_keys: &[],
        requires: &[ComponentIds::OPTISCALER],
        conflicts: &[],
        is_bring_your_own: false,
    },
    ComponentDefinition {
        id: ComponentIds::OMNILOADER,
        display_name: "Several FSR builds (omniloader)",
        description: "Experimental. Puts the omniloader in place of OptiScaler's FSR upscaler and loads every build you pick behind it, so all their versions are in OptiScaler's FFX Upscaler list and can be switched in-game.",
        target_files: &[omniloader::UPSCALER_DLL_NAME, omniloader::INI_NAME],
        ini_keys: &[],
        requires: &[ComponentIds::OPTISCALER],
        conflicts: &[],
        is_bring_your_own: false,
    },
    ComponentDefinition {
        id: ComponentIds::FSR4_EXTRAS,
        display_name: "FSR 4 INT8 community build",
        description: "A community FSR 4.x INT8 upscaler build (amd_fidelityfx_upscaler_dx12.dll) from github.com/Agustinm28/OptiScaler-Extras (third-party, not the official OptiScaler project), at a version you pick. No proprietary AMD binary is bundled.",
        // Either name: the build was renamed between releases, and exclusion with custom
        // DLLs is derived from these.
        target_files: &int8_build::KNOWN_DLL_NAMES,
        ini_keys: &[DX12_UPSCALER_FOLLOWS_RELEASE],
        requires: &[ComponentIds::OPTISCALER],
        conflicts: &[],
        is_bring_your_own: false,
    },
    ComponentDefinition {
        id: ComponentIds::CUSTOM_MERGED,
        display_name: "Custom DLLs",
        description: "Your imported custom DLLs overlaid on the OptiScaler install: names OptiScaler ships (e.g. amd_fidelityfx_upscaler_dx12.dll) are swapped in place, unknown names (e.g. amdxcffx64.dll) are added alongside. Your DLLs are never downloaded \u{2014} bring your own.",
        // These are the OptiScaler-shipped names the overlay MAY swap in place (drives the
        // derived conflict with the INT8 backend); the actual custom overlay is dynamic and
        // annotated into the preview by build_install_preview.
        target_files: &[
            "amd_fidelityfx_dx12.dll",
            "amd_fidelityfx_loader_dx12.dll",
            "amd_fidelityfx_upscaler_dx12.dll",
            "amd_fidelityfx_framegeneration_dx12.dll",
            "amd_fidelityfx_denoiser_dx12.dll",
        ],
        ini_keys: &[DX12_UPSCALER_FOLLOWS_RELEASE],
        requires: &[ComponentIds::OPTISCALER],
        is_bring_your_own: true,
        // Redundant with the shared-file rule, but stated explicitly for readers.
        conflicts: &[ComponentIds::FSR4_EXTRAS],
    },
    ComponentDefinition {
        id: ComponentIds::FAKENVAPI,
        display_name: "fakenvapi",
        description: "Optional NVAPI shim (nvapi64.dll) that translates Reflex calls to AMD Anti-Lag 2 / LatencyFlex, and is required for Nukem's frame-gen mod on AMD/Intel GPUs. Downloaded from the optiscaler/fakenvapi releases.",
        target_files: &["nvapi64.dll", "fakenvapi.ini"],
        ini_keys: &[],
        requires: &[ComponentIds::OPTISCALER],
        conflicts: &[],
        is_bring_your_own: false,
    },
    ComponentDefinition {
        id: ComponentIds::NUKEM_FG,
        display_name: "Nukem DLSSG-to-FSR3 (frame gen)",
        description: "Optional frame-generation mod for games with DLSS-G. Cannot be downloaded automatically \u{2014} you supply the DLL from a local file (Nexus Mods).",
        target_files: &["dlssg_to_fsr3_amd_is_better.dll"],
        // No keys here: which ones turn it on depends on the release, so the install
        // preview takes them from the installer's Nukem frame generation keys.
        ini_keys: &[],
        requires: &[ComponentIds::OPTISCALER],
        conflicts: &[],
        is_bring_your_own: true,
    },
    ComponentDefinition {
        id: ComponentIds::OPTI_PATCHER,
        display_name: "OptiPatcher",
        description: "ASI plugin that patches games' GPU vendor checks in memory \u{2014} the alternative Nvidia-override method to DXGI spoofing. Downloaded from the optiscaler/OptiPatcher releases.",
        target_files: &["plugins\\OptiPatcher.asi"],
        ini_keys: &[("Plugins", "LoadAsiPlugins", "true")],
        requires: &[ComponentIds::OPTISCALER],
        conflicts: &[],
        is_bring_your_own: false,
    },
];

/// Every known component definition, in display order.
pub fn all() -> &'static [ComponentDefinition] {
    DEFINITIONS
}

/// Looks up a definition by id (case-insensitive).
pub fn get(id: &str) -> Result<&'static ComponentDefinition, UnknownComponent> {
    DEFINITIONS
        .iter()
        .find(|d| d.id.eq_ignore_ascii_case(id))
        .ok_or_else(|| UnknownComponent(id.to_string()))
}

/// True when the id maps to a known component.
pub fn exists(id: &str) -> bool {
    get(id).is_ok()
}

fn contains_ic(list: &[&str], name: &str) -> bool {
    list.iter().any(|n| n.eq_ignore_ascii_case(name))
}

/// Two components are mutually exclusive when they write any of the same files, or when
/// either explicitly lists the other in its `conflicts`. This is what encodes "FSR 4 INT8
/// (Extras) vs custom SDK" - both write `amd_fidelityfx_upscaler_dx12.dll` - with no
/// bespoke logic.
pub fn are_mutually_exclusive(a: &str, b: &str) -> Result<bool, UnknownComponent> {
    if a.eq_ignore_ascii_case(b) {
        return Ok(false);
    }
    let (da, db) = (get(a)?, get(b)?);
    Ok(contains_ic(da.conflicts, b)
        || contains_ic(db.conflicts, a)
        || da
            .target_files
            .iter()
            .any(|f| contains_ic(db.target_files, f)))
}

/// Every component id that is mutually exclusive with `id`.
pub fn conflicts_for(id: &str) -> Vec<&'static str> {
    DEFINITIONS
        .iter()
        .filter(|d| are_mutually_exclusive(id, d.id).unwrap_or(false))
        .map(|d| d.id)
        .collect()
}

/// Builds the transparent "what will happen" preview for installing the given components.
/// Files and ini keys are de-duplicated and returned in a stable order so the UI can list
/// them and a user can replicate the change by hand. `injection_dll` is substituted into
/// the core component's file list (default [`DEFAULT_INJECTION_DLL`]).
pub fn build_preview(
    component_ids: &[&str],
    injection_dll: Option<&str>,
) -> Result<InstallPreview, UnknownComponent> {
    let injection_dll = injection_dll.unwrap_or(DEFAULT_INJECTION_DLL);
    let mut ids: Vec<&str> = Vec::new();
    for id in component_ids {
        if !ids.iter().any(|seen| seen.eq_ignore_ascii_case(id)) {
            ids.push(id);
        }
    }

    let mut preview = InstallPreview::default();

    // Surface any mutually-exclusive pair the caller asked for so the UI can warn.
    for i in 0..ids.len() {
        for j in i + 1..ids.len() {
            if are_mutually_exclusive(ids[i], ids[j])? {
                preview.conflicts.push(format!(
                    "{} and {} both write the same file and cannot be installed together.",
                    get(ids[i])?.display_name,
                    get(ids[j])?.display_name
                ));
            }
        }
    }

    for id in ids {
        let def = get(id)?;
        let component_files: Vec<String> = def
            .target_files
            .iter()
            .map(|f| {
                if *f == INJECTION_PLACEHOLDER {
                    injection_dll.to_string()
                } else {
                    f.to_string()
                }
            })
            .collect();

        for f in &component_files {
            if !preview.files.iter().any(|e| e.eq_ignore_ascii_case(f)) {
                preview.files.push(f.clone());
            }
        }
        for k in def.ini_key_changes() {
            if !preview
                .ini_keys
                .iter()
                .any(|e| e.section == k.section && e.key == k.key)
            {
                preview.ini_keys.push(k);
            }
        }
        preview.components.push(PreviewComponent {
            component: def,
            files: component_files,
        });
    }
    Ok(preview)
}

/// Maps an [`Fsr4Backend`] to the registry component id(s) it installs.
pub fn component_ids_for(backend: Fsr4Backend) -> &'static [&'static str] {
    match backend {
        Fsr4Backend::Int8Community => &[ComponentIds::FSR4_EXTRAS],
        Fsr4Backend::CustomMerged => &[ComponentIds::CUSTOM_MERGED],
        Fsr4Backend::FasterShaders => &[ComponentIds::FSR4_SHADER_OVERRIDES],
        Fsr4Backend::Omniloader => &[ComponentIds::OMNILOADER],
        Fsr4Backend::Default => &[],
    }
}

/// What the preview shows for one `[Upscalers]` key. Both spellings are named where a
/// choice has two, because which one is written depends on the OptiScaler release being
/// installed and is only known once its ini is on disk.
fn describe_code(selection: &UpscalerSelection, api: UpscalerApi) -> String {
    if selection.is_auto() {
        return "auto".to_string();
    }
    let choice = selection.choice();
    let modern = choice.codes.for_api(api);
    let legacy = choice.legacy_codes.and_then(|c| c.for_api(api));
    match (modern, legacy) {
        (None | Some(""), _) => "auto".to_string(),
        (Some(m), Some(l)) if !l.is_empty() && !l.eq_ignore_ascii_case(m) => {
            format!("{m} / {l} (to match this release)")
        }
        (Some(m), _) => m.to_string(),
    }
}

/// Everything [`build_install_preview`] needs to know about the install being previewed.
/// `Default` is the plain "Install OptiScaler" flow: default backend, upscaler left to
/// OptiScaler, no add-ons, no Nvidia override.
#[derive(Debug, Clone, Default)]
pub struct InstallPreviewRequest<'a> {
    /// The backend/DLL set to install.
    pub backend: Fsr4Backend,
    /// Which upscaler the Manager will select, and which FidelityFX provider.
    pub selection: UpscalerSelection,
    /// Injection DLL name (defaults to dxgi.dll).
    pub injection_dll: Option<&'a str>,
    /// Configured overlay key (VK hex, e.g. "0x78"), or `None` to leave OptiScaler's default.
    pub menu_key_vk: Option<&'a str>,
    /// For the custom backend: the user's imported DLL names. Each is annotated in the
    /// file list - "swaps" when it collides with a base file, "added" otherwise.
    pub custom_dlls: &'a [String],
    /// Include the fakenvapi add-on (nvapi64.dll + fakenvapi.ini).
    pub add_fakenvapi: bool,
    /// Include Nukem's DLSSG-to-FSR3 mod.
    pub add_nukem_fg: bool,
    /// What to write for the Nvidia override: `Off`/`On` write false/true, `Auto` leaves
    /// `[Spoofing] Dxgi=auto`, `OptiPatcher` adds plugins/OptiPatcher.asi and forces
    /// `[Plugins] LoadAsiPlugins=true`.
    pub spoof_method: SpoofMethod,
    /// The FSR 4 model and force keys, from [`super::fsr4::ini_keys`].
    pub fsr4_keys: &'a [IniKeyChange],
    /// Force `[FSR] Fsr4EnableWatermark=true` (on-screen FSR4/FSR4-i8/FSR3 verification).
    pub fsr4_watermark: bool,
    /// True when the release being installed still documents `[FSR] Fsr4Update`. Current
    /// OptiScaler does not have the key at all, and the install only writes it where the
    /// release's own ini has it - previewing it unconditionally promised a line that would
    /// not be written.
    pub legacy_fsr4_update_key: bool,
    /// The keys that turn Nukem's on for the release being installed.
    pub nukem_keys: &'a [IniKeyChange],
    /// An FSR 4 build was picked (a source other than OptiScaler's own, or a DirectX 12
    /// driver file), so "auto" means that build.
    pub fsr_build: bool,
    /// The custom upscaler name the build is installed under, on releases that load them.
    pub custom_upscaler: Option<&'a str>,
    /// Which faster FSR 4 build (for the faster-shaders backend).
    pub faster_kind: FasterFsr4Kind,
    /// For the omniloader: the builds it hosts, already described by the caller.
    pub omni_files: &'a [String],
    /// Files outside any component, such as AMD driver files, said where they come from.
    pub extra_files: &'a [String],
}

/// The transparent "what will happen" preview for the Manager's **Install OptiScaler**
/// flow, under the decoupled model:
/// - Files come from the chosen backend component(s).
/// - The Manager writes ONLY the keys it is responsible for - `[Upscalers]` for each API,
///   `[FSR] UpscalerIndex` when the FidelityFX family is chosen, `[Menu] ShortcutKey` when
///   a menu key is configured, and the add-on keys each selected add-on needs. Every other
///   key comes from the chosen OptiScaler.ini (default or custom) and is left untouched.
pub fn build_install_preview(req: &InstallPreviewRequest<'_>) -> InstallPreview {
    let mut ids: Vec<&str> = vec![ComponentIds::OPTISCALER];
    ids.extend_from_slice(component_ids_for(req.backend));
    if req.add_fakenvapi {
        ids.push(ComponentIds::FAKENVAPI);
    }
    if req.add_nukem_fg {
        ids.push(ComponentIds::NUKEM_FG);
    }
    if req.spoof_method == SpoofMethod::OptiPatcher {
        ids.push(ComponentIds::OPTI_PATCHER);
    }

    // Every id above is a registry constant, so this cannot fail; an empty preview is the
    // safe answer if it ever did.
    let mut preview = build_preview(&ids, req.injection_dll).unwrap_or_default();

    // OptiScaler.dll is installed under the injection name only, never beside it.
    if !req
        .injection_dll
        .is_some_and(|n| n.eq_ignore_ascii_case("OptiScaler.dll"))
    {
        preview
            .files
            .retain(|f| !f.eq_ignore_ascii_case("OptiScaler.dll"));
    }

    // The custom backend writes ONLY the user's DLLs, overlaid on OptiScaler's installed
    // files: known names swap the bundled file in place, unknown names are added. Replace
    // the component's potential-swap list with the actual overlay, honestly annotated.
    if req.backend == Fsr4Backend::CustomMerged
        && let Ok(def) = get(ComponentIds::CUSTOM_MERGED)
    {
        let swappable = def.target_files;
        preview.files.retain(|f| !contains_ic(swappable, f));
        for dll in req.custom_dlls {
            preview.files.push(if contains_ic(swappable, dll) {
                format!("{dll}  (your DLL \u{2014} swaps OptiScaler's in place)")
            } else {
                format!("{dll}  (your DLL \u{2014} added)")
            });
        }
    }

    // Say which build replaces OptiScaler's upscaler, not just the file name both share.
    if req.backend == Fsr4Backend::FasterShaders {
        preview
            .files
            .retain(|f| !f.eq_ignore_ascii_case(fsr4_shader_overrides::DLL_NAME));
        let which = req.faster_kind.describe();
        preview.files.push(format!(
            "{}  (community {which} \u{2014} replaces OptiScaler's)",
            fsr4_shader_overrides::DLL_NAME
        ));
    }

    // A build under its own name sits beside OptiScaler's upscaler, not over it.
    if let Some(name) = req.custom_upscaler {
        let dll = fsr4_shader_overrides::DLL_NAME;
        preview.files.retain(|f| !f.starts_with(dll));
        preview.files.push(dll.to_string());
        preview.files.push(format!(
            "custom/{name}/ffx/{dll}  (the FSR 4 build you chose)"
        ));
    }

    // The omniloader takes the upscaler's name; the builds it loads are listed by the
    // caller, which is the one that knows where each comes from.
    if req.backend == Fsr4Backend::Omniloader
        && let Ok(def) = get(ComponentIds::OMNILOADER)
    {
        preview.files.retain(|f| !contains_ic(def.target_files, f));
        preview.files.push(format!(
            "{}  (the omniloader \u{2014} replaces OptiScaler's, loads the builds below)",
            omniloader::UPSCALER_DLL_NAME
        ));
        preview.files.push(format!(
            "{}  (the list of builds, in order)",
            omniloader::INI_NAME
        ));
        preview.files.extend(req.omni_files.iter().cloned());
    }

    preview.files.extend(req.extra_files.iter().cloned());

    // The forced keys are the ONLY ini keys the Manager writes, and this list has to match
    // what the install really does - the screen's whole claim is that nothing happens until
    // you confirm and that this is what will happen.
    let mut keys: Vec<IniKeyChange> = Vec::new();
    if req.legacy_fsr4_update_key {
        keys.push(IniKeyChange::new("FSR", "Fsr4Update", "true"));
    }

    // The exact code depends on the OptiScaler release (newer ones renamed "fsr31" to
    // "ffx"), so it is read from the ini that ships with it.
    for (key, api) in [
        ("Dx12Upscaler", UpscalerApi::Dx12),
        ("Dx11Upscaler", UpscalerApi::Dx11),
        ("VulkanUpscaler", UpscalerApi::Vulkan),
    ] {
        keys.push(IniKeyChange::new(
            "Upscalers",
            key,
            &describe_code(&req.selection, api),
        ));
    }

    // Only the FidelityFX family has providers to index, and that is the only case the
    // install writes it in.
    if req.selection.is_fidelity_fx()
        && let Some(index) = req.selection.ffx_provider_index.filter(|i| *i >= 0)
    {
        keys.push(IniKeyChange::new(
            "FSR",
            "UpscalerIndex",
            &if index == 0 {
                "0  (the newest the module offers)".to_string()
            } else {
                index.to_string()
            },
        ));
    }

    // The build runs: see `install::custom_upscaler::select`.
    if req.fsr_build {
        let runs = req.selection.is_auto() || req.selection.is_fidelity_fx();
        if let Some(name) = req.custom_upscaler {
            if runs {
                for key in keys
                    .iter_mut()
                    .filter(|k| k.key == "Dx12Upscaler" || k.key == "Dx11Upscaler")
                {
                    key.value = name.to_string();
                }
            }
            keys.push(IniKeyChange::new(name, "UpscalerIndex", "0"));
        } else if runs {
            let fsr = UpscalerSelection::newest_fsr();
            for (key, api) in [
                ("Dx12Upscaler", UpscalerApi::Dx12),
                ("Dx11Upscaler", UpscalerApi::Dx11),
            ] {
                if let Some(entry) = keys.iter_mut().find(|k| k.key == key) {
                    entry.value = describe_code(&fsr, api);
                }
            }
            keys.retain(|k| k.key != "UpscalerIndex");
            keys.push(IniKeyChange::new("FSR", "UpscalerIndex", "0"));
        }
    }

    keys.extend(req.fsr4_keys.iter().cloned());
    if req.fsr4_watermark {
        keys.push(IniKeyChange::new("FSR", "Fsr4EnableWatermark", "true"));
    }
    if req.add_nukem_fg {
        keys.extend(req.nukem_keys.iter().cloned());
    }
    // Always written, so a reinstall can undo a force the last one applied. "auto" is not a
    // no-op line: it is what hands the decision back to OptiScaler.
    keys.push(IniKeyChange::new(
        "Spoofing",
        "Dxgi",
        match req.spoof_method {
            SpoofMethod::On => "true",
            SpoofMethod::Off => "false",
            _ => "auto  (OptiScaler decides: on for AMD and Intel)",
        },
    ));
    if req.spoof_method == SpoofMethod::OptiPatcher {
        keys.push(IniKeyChange::new("Plugins", "LoadAsiPlugins", "true"));
    }
    if let Some(menu) = req.menu_key_vk.filter(|k| !k.trim().is_empty()) {
        keys.push(IniKeyChange::new("Menu", "ShortcutKey", menu));
    }

    preview.ini_keys = keys;
    preview
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::fsr4::{self, Fsr4ForceKey, Fsr4IniSchema, Fsr4ModelChoice};
    use crate::gpu::RadeonGeneration;

    fn req(backend: Fsr4Backend) -> InstallPreviewRequest<'static> {
        InstallPreviewRequest {
            backend,
            selection: UpscalerSelection::newest_fsr(),
            ..Default::default()
        }
    }

    fn has_key(p: &InstallPreview, section: &str, key: &str) -> bool {
        p.ini_keys
            .iter()
            .any(|k| k.section == section && k.key == key)
    }

    fn has_kv(p: &InstallPreview, section: &str, key: &str, value: &str) -> bool {
        p.ini_keys
            .iter()
            .any(|k| k.section == section && k.key == key && k.value == value)
    }

    fn value_of<'a>(p: &'a InstallPreview, section: &str, key: &str) -> &'a str {
        let mut it = p
            .ini_keys
            .iter()
            .filter(|k| k.section == section && k.key == key);
        let one = it.next().unwrap();
        assert!(it.next().is_none(), "{section}.{key} appears twice");
        &one.value
    }

    #[test]
    fn custom_merged_and_extras_share_the_upscaler_file_and_are_mutually_exclusive() {
        assert!(
            are_mutually_exclusive(ComponentIds::CUSTOM_MERGED, ComponentIds::FSR4_EXTRAS).unwrap()
        );
        assert!(conflicts_for(ComponentIds::CUSTOM_MERGED).contains(&ComponentIds::FSR4_EXTRAS));
        assert!(are_mutually_exclusive("nope", ComponentIds::FSR4_EXTRAS).is_err());
        assert!(!are_mutually_exclusive("Fakenvapi", "FAKENVAPI").unwrap());
    }

    #[test]
    fn preview_resolves_the_injection_dll_and_lists_ini_keys() {
        let p = build_preview(
            &[ComponentIds::OPTISCALER, ComponentIds::FSR4_EXTRAS],
            Some("winmm.dll"),
        )
        .unwrap();
        for f in [
            "winmm.dll",
            "OptiScaler.ini",
            "amd_fidelityfx_upscaler_dx12.dll",
        ] {
            assert!(p.files.iter().any(|x| x == f), "{f}");
        }
        assert!(!p.files.iter().any(|f| f == "{injection}"));
        assert!(has_key(&p, "Upscalers", "Dx12Upscaler"));
        assert!(p.conflicts.is_empty());
    }

    #[test]
    fn preview_default_injection_dll_is_dxgi() {
        let p = build_preview(&[ComponentIds::OPTISCALER], None).unwrap();
        assert!(p.files.iter().any(|f| f == "dxgi.dll"));
    }

    #[test]
    fn preview_with_a_conflicting_pair_reports_the_conflict() {
        let p = build_preview(
            &[ComponentIds::CUSTOM_MERGED, ComponentIds::FSR4_EXTRAS],
            None,
        )
        .unwrap();
        assert!(!p.conflicts.is_empty());
    }

    #[test]
    fn preview_deduplicates_shared_ini_keys() {
        let p = build_preview(
            &[ComponentIds::CUSTOM_MERGED, ComponentIds::OPTISCALER],
            None,
        )
        .unwrap();
        assert_eq!(
            p.ini_keys
                .iter()
                .filter(|k| k.section == "Upscalers" && k.key == "Dx12Upscaler")
                .count(),
            1
        );
    }

    #[test]
    fn every_component_except_core_requires_optiscaler() {
        for def in all().iter().filter(|d| d.id != ComponentIds::OPTISCALER) {
            assert!(
                def.requires.contains(&ComponentIds::OPTISCALER),
                "{}",
                def.id
            );
        }
        assert!(exists("OptiScaler"));
        assert!(!exists("nope"));
    }

    #[test]
    fn component_ids_map_from_backends() {
        assert!(component_ids_for(Fsr4Backend::Default).is_empty());
        assert_eq!(
            component_ids_for(Fsr4Backend::Int8Community),
            [ComponentIds::FSR4_EXTRAS]
        );
        assert_eq!(
            component_ids_for(Fsr4Backend::CustomMerged),
            [ComponentIds::CUSTOM_MERGED]
        );
    }

    #[test]
    fn install_preview_default_is_core_only_but_still_selects_the_upscaler() {
        let p = build_install_preview(&req(Fsr4Backend::Default));
        assert!(p.files.iter().any(|f| f == "dxgi.dll"));
        assert!(
            !p.files
                .iter()
                .any(|f| f == "amd_fidelityfx_upscaler_dx12.dll")
        );
        assert!(!p.files.iter().any(|f| f == "amdxcffx64.dll"));
        // Without it the DX12 default is XeSS and none of the FSR keys are read.
        assert!(has_key(&p, "Upscalers", "Dx12Upscaler"));
    }

    #[test]
    fn install_preview_custom_overlay_lists_only_your_dlls_annotated() {
        let dlls = vec![
            "amd_fidelityfx_upscaler_dx12.dll".to_string(),
            "amdxcffx64.dll".to_string(),
        ];
        let p = build_install_preview(&InstallPreviewRequest {
            custom_dlls: &dlls,
            ..req(Fsr4Backend::CustomMerged)
        });
        assert!(
            p.files
                .iter()
                .any(|f| f.starts_with("amd_fidelityfx_upscaler_dx12.dll") && f.contains("swaps"))
        );
        assert!(
            p.files
                .iter()
                .any(|f| f.starts_with("amdxcffx64.dll") && f.contains("added"))
        );
        assert!(!p.files.iter().any(|f| f == "amd_fidelityfx_dx12.dll"));
        assert!(
            !p.files
                .iter()
                .any(|f| f == "amd_fidelityfx_denoiser_dx12.dll")
        );
    }

    #[test]
    fn install_preview_only_promises_the_legacy_key_where_the_release_has_it() {
        for b in [
            Fsr4Backend::Default,
            Fsr4Backend::Int8Community,
            Fsr4Backend::CustomMerged,
        ] {
            let current = build_install_preview(&InstallPreviewRequest {
                selection: UpscalerSelection::auto(),
                ..req(b)
            });
            assert!(!current.ini_keys.iter().any(|k| k.key == "Fsr4Update"));
            let older = build_install_preview(&InstallPreviewRequest {
                selection: UpscalerSelection::auto(),
                legacy_fsr4_update_key: true,
                ..req(b)
            });
            assert!(has_kv(&older, "FSR", "Fsr4Update", "true"));
        }
    }

    #[test]
    fn install_preview_upscaler_choice_drives_the_upscaler_key() {
        let selected = build_install_preview(&req(Fsr4Backend::Int8Community));
        assert!(!value_of(&selected, "Upscalers", "Dx12Upscaler").contains("auto"));
        assert!(value_of(&selected, "FSR", "UpscalerIndex").starts_with('0'));

        let auto = build_install_preview(&InstallPreviewRequest {
            selection: UpscalerSelection::auto(),
            ..req(Fsr4Backend::Int8Community)
        });
        assert_eq!(value_of(&auto, "Upscalers", "Dx12Upscaler"), "auto");
        assert!(!auto.ini_keys.iter().any(|k| k.key == "UpscalerIndex"));
    }

    #[test]
    fn install_preview_names_both_spellings_for_the_fidelityfx_family() {
        let p = build_install_preview(&req(Fsr4Backend::Default));
        assert_eq!(
            value_of(&p, "Upscalers", "Dx12Upscaler"),
            "ffx / fsr31 (to match this release)"
        );
        let dlss = build_install_preview(&InstallPreviewRequest {
            selection: UpscalerSelection::new("dlss", None),
            ..req(Fsr4Backend::Default)
        });
        assert_eq!(value_of(&dlss, "Upscalers", "VulkanUpscaler"), "dlss");
    }

    #[test]
    fn install_preview_menu_key_adds_the_shortcut_when_set() {
        let without = build_install_preview(&req(Fsr4Backend::Int8Community));
        assert!(!without.ini_keys.iter().any(|k| k.section == "Menu"));
        let with = build_install_preview(&InstallPreviewRequest {
            menu_key_vk: Some("0x78"),
            ..req(Fsr4Backend::Int8Community)
        });
        assert!(has_kv(&with, "Menu", "ShortcutKey", "0x78"));
    }

    #[test]
    fn install_preview_addons_list_files_and_the_frame_gen_input_key() {
        let keys = [IniKeyChange::new("FrameGen", "FGInput", "nukems")];
        let p = build_install_preview(&InstallPreviewRequest {
            add_fakenvapi: true,
            add_nukem_fg: true,
            nukem_keys: &keys,
            ..req(Fsr4Backend::Default)
        });
        for f in [
            "nvapi64.dll",
            "fakenvapi.ini",
            "dlssg_to_fsr3_amd_is_better.dll",
        ] {
            assert!(p.files.iter().any(|x| x == f), "{f}");
        }
        assert!(has_kv(&p, "FrameGen", "FGInput", "nukems"));
    }

    #[test]
    fn install_preview_without_addons_omits_addon_files_and_keys() {
        let p = build_install_preview(&req(Fsr4Backend::Default));
        assert!(!p.files.iter().any(|f| f == "nvapi64.dll"));
        assert!(
            !p.files
                .iter()
                .any(|f| f == "dlssg_to_fsr3_amd_is_better.dll")
        );
        assert!(
            !p.ini_keys
                .iter()
                .any(|k| k.section == "FrameGen" || k.section == "Plugins")
        );
    }

    #[test]
    fn install_preview_spoofs_nothing_unless_asked() {
        let p = build_install_preview(&req(Fsr4Backend::Default));
        assert_eq!(value_of(&p, "Spoofing", "Dxgi"), "false");
        assert!(!p.ini_keys.iter().any(|k| k.section == "Plugins"));
    }

    #[test]
    fn install_preview_spoof_on_forces_the_dxgi_key_with_no_plugin_bits() {
        let p = build_install_preview(&InstallPreviewRequest {
            spoof_method: SpoofMethod::On,
            ..req(Fsr4Backend::Default)
        });
        assert!(has_kv(&p, "Spoofing", "Dxgi", "true"));
        assert!(!p.ini_keys.iter().any(|k| k.section == "Plugins"));
        assert!(!p.files.iter().any(|f| f.contains("OptiPatcher")));
    }

    #[test]
    fn install_preview_spoof_auto_hands_the_decision_back() {
        let p = build_install_preview(&InstallPreviewRequest {
            spoof_method: SpoofMethod::Auto,
            ..req(Fsr4Backend::Default)
        });
        assert!(value_of(&p, "Spoofing", "Dxgi").starts_with("auto"));
    }

    #[test]
    fn install_preview_spoof_optipatcher_adds_the_plugin_and_key() {
        let p = build_install_preview(&InstallPreviewRequest {
            spoof_method: SpoofMethod::OptiPatcher,
            ..req(Fsr4Backend::Default)
        });
        assert!(p.files.iter().any(|f| f.contains("OptiPatcher.asi")));
        assert!(has_kv(&p, "Plugins", "LoadAsiPlugins", "true"));
        // Left at auto on purpose: OptiScaler switches spoofing off itself once the patch
        // lands, and keeps it if the patch fails.
        assert!(value_of(&p, "Spoofing", "Dxgi").starts_with("auto"));
    }

    #[test]
    fn install_preview_fsr4_toggles_force_the_ini_keys() {
        let keys = fsr4::ini_keys(
            &Fsr4IniSchema {
                has_model_key: false,
                force_key: Fsr4ForceKey::LegacyEnableInt8,
            },
            Fsr4ModelChoice::Auto,
            true,
            RadeonGeneration::Rdna2,
        );
        let p = build_install_preview(&InstallPreviewRequest {
            fsr4_keys: &keys,
            fsr4_watermark: true,
            ..req(Fsr4Backend::Default)
        });
        assert!(has_kv(&p, "FSR", "Fsr4ForceEnableInt8", "true"));
        assert!(has_kv(&p, "FSR", "Fsr4EnableWatermark", "true"));
    }

    #[test]
    fn addons_are_independent_of_backends_so_nothing_conflicts() {
        for backend in [Fsr4Backend::Int8Community, Fsr4Backend::CustomMerged] {
            let p = build_install_preview(&InstallPreviewRequest {
                add_fakenvapi: true,
                add_nukem_fg: true,
                ..req(backend)
            });
            assert!(p.conflicts.is_empty());
        }
    }

    #[test]
    fn the_int8_backend_conflicts_with_custom_dlls_under_either_name() {
        let def = all()
            .iter()
            .find(|d| d.id == ComponentIds::FSR4_EXTRAS)
            .unwrap();
        assert!(
            def.target_files
                .contains(&fsr4::int8_build::CURRENT_DLL_NAME)
        );
        assert!(
            def.target_files
                .contains(&fsr4::int8_build::LEGACY_DLL_NAME)
        );
        assert!(
            are_mutually_exclusive(ComponentIds::CUSTOM_MERGED, ComponentIds::FSR4_EXTRAS).unwrap()
        );
    }

    #[test]
    fn frame_gen_is_not_touched_when_nukem_is_not_selected() {
        let p = build_install_preview(&req(Fsr4Backend::Default));
        assert!(!p.ini_keys.iter().any(|k| k.section == "FrameGen"));
    }

    #[test]
    fn the_preview_says_which_faster_build_replaces_optiscalers() {
        let exact = build_install_preview(&req(Fsr4Backend::FasterShaders));
        let lossy = build_install_preview(&InstallPreviewRequest {
            faster_kind: FasterFsr4Kind::Lossy,
            ..req(Fsr4Backend::FasterShaders)
        });
        assert!(
            exact
                .files
                .iter()
                .any(|f| f.contains("exact") && f.contains("replaces OptiScaler's"))
        );
        assert!(lossy.files.iter().any(|f| f.contains("lossy")));
        assert_eq!(
            exact
                .files
                .iter()
                .filter(|f| f.starts_with("amd_fidelityfx_upscaler_dx12.dll"))
                .count(),
            1
        );
        assert!(exact.conflicts.is_empty());
    }

    #[test]
    fn the_preview_shows_the_omniloader_the_list_and_every_build() {
        let omni = vec!["omni/upscaler/a.dll  (First)".to_string()];
        let p = build_install_preview(&InstallPreviewRequest {
            omni_files: &omni,
            ..req(Fsr4Backend::Omniloader)
        });
        assert!(p.files.iter().any(|f| f.starts_with(&format!(
            "{}  (the omniloader",
            omniloader::UPSCALER_DLL_NAME
        ))));
        assert!(p.files.iter().any(|f| f.starts_with(omniloader::INI_NAME)));
        assert!(p.files.contains(&omni[0]));
        assert_eq!(
            p.files
                .iter()
                .filter(|f| f.starts_with(omniloader::UPSCALER_DLL_NAME))
                .count(),
            1
        );
    }

    #[test]
    fn extra_files_are_listed_as_given() {
        let extra = vec!["amdxcffx64.dll  (from your AMD driver)".to_string()];
        let p = build_install_preview(&InstallPreviewRequest {
            extra_files: &extra,
            ..req(Fsr4Backend::Default)
        });
        assert!(p.files.contains(&extra[0]));
    }

    #[test]
    fn the_main_dll_is_previewed_once_under_the_name_it_is_installed_as() {
        let of = |injection_dll| {
            build_install_preview(&InstallPreviewRequest {
                injection_dll: Some(injection_dll),
                ..req(Fsr4Backend::Default)
            })
            .files
        };
        let files = of("dxgi.dll");
        assert!(files.iter().any(|f| f == "dxgi.dll"));
        assert!(!files.iter().any(|f| f == "OptiScaler.dll"));
        let files = of("OptiScaler.dll");
        assert_eq!(files.iter().filter(|f| *f == "OptiScaler.dll").count(), 1);
    }

    #[test]
    fn a_picked_build_is_previewed_as_the_install_writes_it() {
        let of = |selection, custom| {
            build_install_preview(&InstallPreviewRequest {
                selection,
                fsr_build: true,
                custom_upscaler: custom,
                ..req(Fsr4Backend::FasterShaders)
            })
        };
        let nightly = of(UpscalerSelection::auto(), Some("build"));
        assert_eq!(value_of(&nightly, "Upscalers", "Dx12Upscaler"), "build");
        assert_eq!(value_of(&nightly, "Upscalers", "Dx11Upscaler"), "build");
        assert_eq!(value_of(&nightly, "Upscalers", "VulkanUpscaler"), "auto");
        assert_eq!(value_of(&nightly, "build", "UpscalerIndex"), "0");
        assert!(
            nightly
                .files
                .iter()
                .any(|f| f.starts_with("custom/build/ffx/"))
        );

        let older = of(UpscalerSelection::auto(), None);
        assert_ne!(value_of(&older, "Upscalers", "Dx12Upscaler"), "auto");
        assert_eq!(value_of(&older, "Upscalers", "VulkanUpscaler"), "auto");
        assert_eq!(value_of(&older, "FSR", "UpscalerIndex"), "0");

        let xess = of(UpscalerSelection::new("xess", None), Some("build"));
        assert!(value_of(&xess, "Upscalers", "Dx12Upscaler").starts_with("xess"));
    }
}
