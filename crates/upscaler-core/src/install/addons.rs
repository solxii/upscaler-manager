// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Everything laid over or beside an OptiScaler install: custom FSR SDK DLLs, the INT8
//! community build, the faster FSR 4.1.1 build, the omniloader with its builds, AMD driver
//! files, OptiPatcher, and the generic tracked file. Replaces `InstallCustomFsrSdk`,
//! `InstallUserDllSet`, `CopyFileIntoTrackedInstall` and `InstallTrackedFile` of
//! Services/GameInstallationService.cs and the placement half of Services/ManagerService.cs.

use super::custom_upscaler;
use super::engine::retire_custom_upscaler;
use super::engine::{Ctx, Fsr4Source, contains_ic, eq_ic, inside_game};
use super::ini_select::{
    library_default_from_folder, library_directory_in, plugins_directory_in, select_fsr4_upscaler,
    select_legacy_fsr4_update, upscaler_path_in,
};
use super::ownership::{Ownership, same_rel};
use super::paths::{join_safe, same_path};
use super::swapped::SwapHeld;
use super::txn::Txn;
use super::{InstallError, Installer};
use crate::components::amd_driver_files::{self, AmdDriverApi};
use crate::components::fsr4::AmdDriverFile;
use crate::components::fsr4_shader_overrides as faster;
use crate::components::omniloader::{self, OmniBuildKind};
use crate::models::{Game, InstallationManifest};
use std::fs;
use std::path::{Path, PathBuf};

/// The canonical FSR SDK DLL set (stand-in for `ComponentManagementService.FsrSdkDllNames`,
/// which the component module owns).
const FSR_SDK_DLL_NAMES: &[&str] = &[
    "amd_fidelityfx_upscaler_dx12.dll",
    "amd_fidelityfx_framegeneration_dx12.dll",
    "amd_fidelityfx_dx12.dll",
    "amd_fidelityfx_loader_dx12.dll",
    "amd_fidelityfx_denoiser_dx12.dll",
    "amd_fidelityfx_radiancecache_dx12.dll",
    "amd_fidelityfx_vk.dll",
];

const UPSCALER: &str = "amd_fidelityfx_upscaler_dx12.dll";

/// One build to put behind the omniloader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmniBuildInput {
    pub path: PathBuf,
    pub label: String,
}

/// An AMD driver file (`amdxcffx64.dll` / `amdvkffx64.dll`) to place next to OptiScaler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverFileInput {
    pub api: AmdDriverApi,
    pub version: String,
    pub path: PathBuf,
}

impl DriverFileInput {
    pub fn file_name(&self) -> &'static str {
        amd_driver_files::name_for(self.api)
    }
}

impl From<&AmdDriverFile> for DriverFileInput {
    fn from(f: &AmdDriverFile) -> Self {
        Self {
            api: f.api,
            version: f.version.clone(),
            path: f.path.clone(),
        }
    }
}

/// A build checked and classified before anything is written.
#[derive(Debug, Clone)]
pub(crate) struct PreparedOmni {
    pub(crate) path: PathBuf,
    pub(crate) label: String,
    pub(crate) kind: OmniBuildKind,
}

/// Checks every build before anything is written, so one that turns out not to be an
/// upscaler stops nothing but itself: the rest install and the skip is reported.
pub(crate) fn prepare_omni_builds(
    builds: &[OmniBuildInput],
) -> Result<(Vec<PreparedOmni>, Vec<String>), InstallError> {
    if builds.is_empty() {
        return Err(InstallError::msg(
            "Pick at least one FSR build for the omniloader to load.",
        ));
    }
    let mut prepared = Vec::new();
    let mut skipped = Vec::new();
    for b in builds {
        let problem = if !b.path.is_file() {
            Some("its file is missing")
        } else {
            let kind = omniloader::classify(&b.path);
            let name = b.path.file_name().map(|n| n.to_string_lossy().into_owned());
            if kind == OmniBuildKind::NotUpscaler {
                Some("it is not an FSR upscaler, so the omniloader cannot load it")
            } else if kind == OmniBuildKind::DriverStyle
                && name.as_deref().and_then(amd_driver_files::api_of) == Some(AmdDriverApi::Vulkan)
            {
                Some(
                    "it is the Vulkan driver file, and the omniloader stands in for the DirectX 12 upscaler only",
                )
            } else {
                prepared.push(PreparedOmni {
                    path: b.path.clone(),
                    label: b.label.clone(),
                    kind,
                });
                None
            }
        };
        if let Some(p) = problem {
            crate::log!("[Omniloader] Skipping {}: {p}", b.label);
            skipped.push(format!("Skipped {} ({p})", b.label));
        }
    }
    if prepared.is_empty() {
        return Err(InstallError::msg(format!(
            "No build was left to install. {}.",
            skipped.join(" ")
        )));
    }
    Ok((prepared, skipped))
}

/// Where the installed release keeps its libraries, relative to the game folder. Manifests
/// from before this was recorded are read from the cached release they name, then from
/// what they placed, and only then from what is in the folder.
pub(crate) fn installed_library(m: &InstallationManifest, game_dir: &Path) -> String {
    if let Some(recorded) = &m.library_directory {
        return recorded.clone();
    }
    if let Some(release) = cached_release(m) {
        return super::engine::release_library(&release);
    }
    let subfolder = m.installed_files.iter().any(|f| {
        f.split(['/', '\\'])
            .next()
            .is_some_and(|first| same_rel(first, "OptiScaler") && !same_rel(f, first))
    });
    if subfolder {
        library_default_from_folder(game_dir).to_string()
    } else {
        String::new()
    }
}

/// The file list of the release `m` records, when it is still downloaded.
pub(crate) fn cached_release(m: &InstallationManifest) -> Option<Vec<String>> {
    let version = m.optiscaler_version.as_deref()?;
    if !super::paths::is_plain_file_name(version) {
        return None;
    }
    let dir = crate::paths::cache().join("OptiScaler").join(version);
    let mut files = Vec::new();
    crate::components::walk::for_each_file(&dir, false, |p| {
        files.extend(super::paths::relative_to(&dir, p));
        true
    });
    (!files.is_empty()).then_some(files)
}

/// The FSR 4 source of an install, placed. Returns the file name an INT8 build was
/// installed under, if any.
pub(crate) fn place_backend(
    ctx: &mut Ctx,
    game: &mut Game,
    source: &Fsr4Source,
    omni: &[PreparedOmni],
    custom: Option<&str>,
    progress: &mut dyn FnMut(&str),
    notes: &mut Vec<String>,
) -> Result<Option<String>, InstallError> {
    match source {
        Fsr4Source::OptiScalerOwn => Ok(None),
        Fsr4Source::CustomDlls { dir, inject_names } => {
            progress("Applying custom DLL(s) over the install…");
            place_custom_dlls(ctx, game, dir, inject_names, "custom")?;
            Ok(None)
        }
        Fsr4Source::Int8Community { dll, version } => {
            progress(&format!("Installing FSR 4 INT8 {version}…"));
            place_int8(ctx, game, dll, version, custom).map(Some)
        }
        Fsr4Source::FasterShaders { dll, .. } => {
            progress("Installing faster FSR 4.1.1…");
            place_faster(ctx, game, dll, custom)?;
            Ok(None)
        }
        Fsr4Source::Omniloader { .. } => {
            progress(&format!(
                "Installing {} FSR build(s), switchable in-game…",
                omni.len()
            ));
            if !omniloader::is_available() {
                return Err(InstallError::msg(
                    "This build of the app does not include the omniloader.",
                ));
            }
            let loader = ctx.txn.scratch("omniloader.dll")?;
            omniloader::extract_to(&loader).map_err(|e| InstallError::io(&loader, e))?;
            place_omniloader(ctx, game, omni, &loader)?;
            let _ = notes;
            Ok(None)
        }
    }
}

fn previously_ours(game: &Game) -> bool {
    game.fsr4_extra_version
        .as_deref()
        .is_some_and(|v| !v.is_empty())
}

/// The custom FSR SDK / bring-your-own DLL overlay: the imported files replace the copies
/// the installed OptiScaler release shipped, with the originals backed up so a revert puts
/// them back. Names OptiScaler did not lay down are only added when they are in
/// `inject_names`, the user's deliberate additions (e.g. `amdxcffx64.dll`).
pub(crate) fn place_custom_dlls(
    ctx: &mut Ctx,
    game: &mut Game,
    package_dir: &Path,
    inject_names: &[String],
    label: &str,
) -> Result<(), InstallError> {
    if !package_dir.is_dir() {
        return Err(InstallError::msg(format!(
            "The imported FSR SDK package was not found in the local cache: {}",
            package_dir.display()
        )));
    }
    let eligible = |name: &str| {
        FSR_SDK_DLL_NAMES.iter().any(|n| eq_ic(n, name)) || contains_ic(inject_names, name)
    };
    let mut package: Vec<(String, PathBuf)> = Vec::new();
    for e in fs::read_dir(package_dir)
        .map_err(|e| InstallError::io(package_dir, e))?
        .flatten()
    {
        let name = e.file_name().to_string_lossy().into_owned();
        if e.path().is_file() && name.to_lowercase().ends_with(".dll") && eligible(&name) {
            package.push((name, e.path()));
        }
    }
    package.sort_by_key(|(n, _)| n.to_lowercase());
    if !package.iter().any(|(n, _)| eq_ic(n, UPSCALER)) {
        return Err(InstallError::msg(
            "The imported FSR SDK package is missing amd_fidelityfx_upscaler_dx12.dll.",
        ));
    }

    // OptiScaler's release ships a coherent FSR DLL set in its library folder. A custom
    // set only SWAPS those files in place with same-name equivalents, so it can never
    // change which loader OptiScaler picks; names the user chose are the exception.
    let lib = library_directory_in(ctx.game_dir, &ctx.library);
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for (name, path) in &package {
        if lib.join(name).is_file() {
            files.push((name.clone(), path.clone()));
        } else if contains_ic(inject_names, name) {
            crate::log!(
                "[CustomFsrSdk] Adding {name}: your custom DLL (not part of the base install)."
            );
            files.push((name.clone(), path.clone()));
        } else {
            crate::log!(
                "[CustomFsrSdk] Skipping {name}: not part of the existing OptiScaler install (in-place swap only)."
            );
        }
    }

    // OptiScaler's release ships the SDK's amd_fidelityfx_loader_dx12.dll RENAMED to
    // amd_fidelityfx_dx12.dll: the two names are one component. When the package carries
    // one name and the game folder the other, swap the existing file so loader and
    // upscaler stay a matched pair.
    const DX12: &str = "amd_fidelityfx_dx12.dll";
    const LOADER: &str = "amd_fidelityfx_loader_dx12.dll";
    let pkg = |n: &str| {
        package
            .iter()
            .find(|(x, _)| eq_ic(x, n))
            .map(|(_, p)| p.clone())
    };
    let (pkg_dx12, pkg_loader) = (pkg(DX12), pkg(LOADER));
    let mut map_equivalent = |target: &str, source: Option<PathBuf>, source_name: &str| {
        let Some(source) = source else { return };
        if !lib.join(target).is_file() || files.iter().any(|(n, _)| eq_ic(n, target)) {
            return;
        }
        crate::log!(
            "[CustomFsrSdk] Swapping {target} with the package's {source_name} (same component, renamed by OptiScaler's packaging)."
        );
        files.push((target.to_string(), source));
    };
    if pkg_dx12.is_none() {
        map_equivalent(DX12, pkg_loader.clone(), LOADER);
    }
    if pkg_loader.is_none() {
        map_equivalent(LOADER, pkg_dx12.clone(), DX12);
    }
    if !files.iter().any(|(n, _)| eq_ic(n, UPSCALER)) {
        return Err(InstallError::msg(
            "No amd_fidelityfx_upscaler_dx12.dll where OptiScaler keeps its libraries, so there is nothing to swap. Install OptiScaler first - the custom SDK only replaces OptiScaler's own FSR files in place.",
        ));
    }

    crate::log!(
        "[CustomFsrSdk] Installing v{label} ({} file(s)) into {}",
        files.len(),
        ctx.game_dir.display()
    );
    // An installed Extras version also means the upscaler file is not a game original
    // (Extras installs the same file).
    let ours = game
        .custom_fsr_sdk_version
        .as_deref()
        .is_some_and(|v| !v.is_empty())
        || previously_ours(game);
    let mut placed = Vec::new();
    for (name, path) in &files {
        let rel = ctx.rel(&lib.join(name))?;
        ctx.place(&rel, path, ours, "CustomFsrSdk")?;
        placed.push(rel);
    }

    // [Upscalers] selects the FSR upscaler in the first place; Fsr4Update only where the
    // release still has it.
    ctx.touch_ini()?;
    let ini = ctx.game_dir.join(crate::ini::INI_FILE_NAME);
    select_legacy_fsr4_update(ctx.game_dir).map_err(|e| InstallError::io(&ini, e))?;
    select_fsr4_upscaler(ctx.game_dir, true).map_err(|e| InstallError::io(&ini, e))?;

    ctx.manifest.includes_custom_fsr_sdk = true;
    ctx.manifest.custom_fsr_sdk_version = Some(label.to_string());
    for rel in &placed {
        ctx.mark(rel);
    }
    game.custom_fsr_sdk_version = Some(label.to_string());
    // The custom SDK replaces whatever the Extras component installed.
    game.fsr4_extra_version = None;
    Ok(())
}

/// A community FSR 4 INT8 build, under the name its release ships, where OptiScaler loads
/// that name: the upscaler where it loads its upscaler, a build named like AMD's driver
/// file next to OptiScaler. Returns the file name.
pub(crate) fn place_int8(
    ctx: &mut Ctx,
    game: &mut Game,
    dll: &Path,
    version: &str,
    custom: Option<&str>,
) -> Result<String, InstallError> {
    if !dll.is_file() {
        return Err(InstallError::msg(
            "The downloaded INT8 build is incomplete.",
        ));
    }
    let name = dll
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let target = if amd_driver_files::api_of(&name).is_some() {
        library_directory_in(ctx.game_dir, &ctx.library).join(&name)
    } else if let Some(custom) = custom {
        custom_path(ctx, custom)
    } else {
        upscaler_path_in(ctx.game_dir, &ctx.library)
    };
    let rel = ctx.rel(&target)?;
    ctx.place(&rel, dll, previously_ours(game), "Fsr4Int8")?;
    ctx.mark(&rel);
    ctx.manifest.includes_extras = true;
    ctx.manifest.extras_version = Some(version.to_string());
    game.fsr4_extra_version = Some(version.to_string());
    Ok(name)
}

/// Where the upscaler of the custom upscaler `name` goes.
fn custom_path(ctx: &Ctx, name: &str) -> PathBuf {
    library_directory_in(ctx.game_dir, &ctx.library)
        .join(custom_upscaler::ROOT)
        .join(name)
        .join("ffx")
        .join(UPSCALER)
}

/// The faster FSR 4.1.1 build over the upscaler OptiScaler loads, tracked.
pub(crate) fn place_faster(
    ctx: &mut Ctx,
    game: &Game,
    dll: &Path,
    custom: Option<&str>,
) -> Result<(), InstallError> {
    if let Some(custom) = custom {
        let target = custom_path(ctx, custom);
        let rel = ctx.rel(&target)?;
        ctx.place(&rel, dll, false, "FasterFsr4")?;
        ctx.mark(&rel);
        crate::log!("[FasterFsr4] Installed at {}", target.display());
        return Ok(());
    }
    let target = upscaler_path_in(ctx.game_dir, &ctx.library);
    // why not the release's fault: the release was checked before anything was written.
    // What is missing here is the file at the place OptiScaler is set to load it from.
    if !target.is_file() {
        return Err(InstallError::msg(format!(
            "There is no {UPSCALER} at {}, where OptiScaler would load it, so the faster FSR 4 build has nothing to replace. Install OptiScaler again for this game.",
            target.display()
        )));
    }
    // Checked on the file actually being replaced: a profile can point OptiScaler at a
    // different copy than the one the release shipped.
    let installed = crate::pe::inspect(&target)
        .ok()
        .and_then(|i| i.file_version);
    if let Some(mismatch) = faster::base_mismatch(installed.as_deref()) {
        return Err(InstallError::msg(mismatch));
    }
    let rel = ctx.rel(&target)?;
    ctx.place(&rel, dll, previously_ours(game), "FasterFsr4")?;
    ctx.mark(&rel);
    crate::log!("[FasterFsr4] Installed at {}", target.display());
    Ok(())
}

/// The omniloader where OptiScaler loads its FSR upscaler, the builds in a folder beside
/// it, and the list it reads - all tracked. AMD driver files go in the same folder under
/// names of their own.
pub(crate) fn place_omniloader(
    ctx: &mut Ctx,
    game: &Game,
    builds: &[PreparedOmni],
    loader_dll: &Path,
) -> Result<(), InstallError> {
    let target = upscaler_path_in(ctx.game_dir, &ctx.library);
    let lib_dir = target
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| ctx.game_dir.to_path_buf());
    let builds_dir: PathBuf =
        lib_dir.join(omniloader::BUILDS_FOLDER.split('/').collect::<PathBuf>());
    let named: Vec<(String, OmniBuildKind)> =
        builds.iter().map(|b| (b.label.clone(), b.kind)).collect();
    let names = omniloader::file_names_for_builds(&named);

    ctx.make_directory(&builds_dir)?;
    // Recorded even where the folders already existed, as the C# app did.
    ctx.mark_directory(&builds_dir);
    if let Some(parent) = builds_dir.parent() {
        ctx.mark_directory(parent);
    }

    let ours = previously_ours(game);
    for (b, name) in builds.iter().zip(&names) {
        let rel = ctx.rel(&builds_dir.join(name))?;
        ctx.place(&rel, &b.path, ours, "Omniloader")?;
    }

    // It reads the list named after its own file, and OptiScaler can be pointed at an
    // upscaler under another name.
    let ini_pairs: Vec<(&str, &str)> = names
        .iter()
        .zip(builds)
        .map(|(n, b)| (n.as_str(), b.label.as_str()))
        .collect();
    let ini = ctx.txn.scratch("omni.ini")?;
    fs::write(&ini, omniloader::ini_for(&ini_pairs)).map_err(|e| InstallError::io(&ini, e))?;
    let stem = target
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ini_rel = ctx.rel(&lib_dir.join(format!("{stem}.omni.ini")))?;
    ctx.place(&ini_rel, &ini, ours, "Omniloader")?;

    let loader_rel = ctx.rel(&target)?;
    ctx.place(&loader_rel, loader_dll, ours, "Omniloader")?;
    ctx.mark(&loader_rel);
    crate::log!(
        "[Omniloader] Installed at {} with {}",
        target.display(),
        builds
            .iter()
            .map(|b| b.label.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(())
}

/// The AMD driver files next to OptiScaler, where it loads them before the driver's own.
pub(crate) fn place_driver_files(
    ctx: &mut Ctx,
    files: &[DriverFileInput],
    notes: &mut Vec<String>,
    progress: &mut dyn FnMut(&str),
) -> Result<(), InstallError> {
    place_driver_files_over(ctx, files, None, notes, progress)
}

pub(crate) fn place_driver_files_over(
    ctx: &mut Ctx,
    files: &[DriverFileInput],
    placed_by_backend: Option<&str>,
    notes: &mut Vec<String>,
    progress: &mut dyn FnMut(&str),
) -> Result<(), InstallError> {
    let lib = library_directory_in(ctx.game_dir, &ctx.library);
    for f in files {
        let name = f.file_name();
        // The driver file goes last and wins: it is the one picked for this purpose.
        if placed_by_backend.is_some_and(|p| eq_ic(p, name)) {
            notes.push(format!(
                "Your AMD driver {name} {} replaced the INT8 build of the same name.",
                f.version
            ));
        }
        progress(&format!("Installing AMD driver {name} {}…", f.version));
        let rel = ctx.rel(&lib.join(name))?;
        ctx.place(&rel, &f.path, false, "AmdDriver")?;
        ctx.mark(&rel);
        crate::log!(
            "[AmdDriver] Installed {name} {} at {}",
            f.version,
            lib.display()
        );
    }
    Ok(())
}

/// OptiPatcher.asi where this OptiScaler install actually looks for plugins (a plugin in
/// the wrong folder is not reported by anything), tracked.
pub(crate) fn place_optipatcher(ctx: &mut Ctx, asi: &Path) -> Result<(), InstallError> {
    let dir = plugins_directory_in(ctx.game_dir, &ctx.library);
    let rel = ctx.rel(&dir.join("OptiPatcher.asi"))?;
    ctx.place(&rel, asi, false, "OptiPatcher")?;
    ctx.manifest.includes_opti_patcher = true;
    crate::log!("[OptiPatcher] Installed into {}", dir.display());

    // An earlier version of this app always wrote <game>/plugins. Left behind it is a
    // second, older copy in a folder the current release may still read.
    let stale = ctx.game_dir.join("plugins").join("OptiPatcher.asi");
    if let Some(parent) = stale.parent()
        && !same_path(parent, &dir)
        && stale.is_file()
    {
        match ctx.txn.remove(&stale) {
            Ok(()) => crate::log!(
                "[OptiPatcher] Removed the copy an older install left in the game folder."
            ),
            Err(e) => crate::log!("[OptiPatcher] Could not remove the old copy: {e}"),
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Add-ons applied to a game that is already installed
// ---------------------------------------------------------------------------------------

impl Installer {
    /// Opens the committed install of `game`, runs `f` against it under a fresh journal
    /// and saves the manifest. A failure puts every file back and saves nothing.
    pub(crate) fn with_tracked<T>(
        &self,
        game: &Game,
        game_dir: Option<&Path>,
        f: impl FnOnce(&mut Ctx) -> Result<T, InstallError>,
    ) -> Result<T, InstallError> {
        let store_key = PathBuf::from(&game.install_path);
        let mut manifest = self
            .store
            .load_manifest(&store_key)
            .filter(|m| m.operation_status.eq_ignore_ascii_case("committed"))
            .ok_or(InstallError::NotInstalled)?;
        let game_dir = match game_dir {
            Some(d) => d.to_path_buf(),
            None => match manifest.installed_game_directory.as_deref() {
                Some(d) if Path::new(d).is_dir() && inside_game(game, Path::new(d)) => d.into(),
                _ => super::layout::determine_install_directory(game).ok_or_else(|| {
                    InstallError::msg(
                        "Could not determine the game directory for the custom DLL install.",
                    )
                })?,
            },
        };
        if !game_dir.is_dir() || !inside_game(game, &game_dir) {
            return Err(InstallError::msg(
                "Could not determine the game directory for the custom DLL install.",
            ));
        }
        let stash = self
            .store
            .backup_root(&store_key)
            .join(format!(".txn-{}", super::engine::new_operation_id()));
        let mut txn = Txn::new(&game_dir, stash);
        let own = Ownership::new(&[]);
        let library = installed_library(&manifest, &game_dir);
        // Saved along the way, before each write: put back if this does not finish.
        let previous = manifest.clone();
        let result = f(&mut Ctx {
            installer: self,
            store_key: &store_key,
            game_dir: &game_dir,
            txn: &mut txn,
            manifest: &mut manifest,
            own: &own,
            // A library the game shipped is backed up, however much it looks like ours.
            witnessed: false,
            library,
            placed: Vec::new(),
            kept: Vec::new(),
            swapped: SwapHeld::load(&self.store, &store_key),
        });
        let result = result.and_then(|value| {
            super::engine::settle(&mut manifest);
            self.store.save_manifest(&store_key, &manifest)?;
            Ok(value)
        });
        match result {
            Ok(v) => {
                txn.commit();
                Ok(v)
            }
            Err(e) => {
                let counts = txn.rollback();
                // With files left as they were written, the newer record is the true one.
                if counts.failed == 0
                    && let Err(e) = self.store.save_manifest(&store_key, &previous)
                {
                    crate::log!("[Install] Could not save the manifest back: {e}");
                }
                crate::log!(
                    "[Install] Add-on failed, rolled back. Restored={}, Deleted={}: {e}",
                    counts.restored,
                    counts.deleted
                );
                Err(e)
            }
        }
    }

    /// Copies one file into a game that already has a tracked OptiScaler install, and
    /// records it in the manifest so revert can undo it. `mark` records which component
    /// the file belongs to. `file_name` is relative to `game_dir`.
    ///
    /// With no committed install to record it in, the file is placed only where nothing
    /// is overwritten (nothing could restore it otherwise).
    pub fn install_tracked_file(
        &self,
        game: &Game,
        source: &Path,
        file_name: &str,
        game_dir: &Path,
        mark: Option<&dyn Fn(&mut InstallationManifest)>,
        tag: &str,
    ) -> Result<(), InstallError> {
        if !source.is_file() {
            return Err(InstallError::msg(format!(
                "The file to install was not found: {file_name}"
            )));
        }
        let tracked = self
            .store
            .load_manifest(Path::new(&game.install_path))
            .is_some_and(|m| m.operation_status.eq_ignore_ascii_case("committed"));
        if !tracked {
            let dest = join_safe(game_dir, file_name)?;
            if !inside_game(game, game_dir) || dest.exists() {
                return Err(InstallError::NotInstalled);
            }
            let mut txn = Txn::new(game_dir, game_dir.join(".um-unused"));
            txn.copy_in(source, &dest)?;
            crate::log!("[{tag}] Installed {file_name} without a manifest to record it in.");
            return Ok(());
        }
        self.with_tracked(game, Some(game_dir), |ctx| {
            ctx.place(file_name, source, previously_ours(game), tag)?;
            if let Some(mark) = mark {
                mark(ctx.manifest);
            }
            ctx.mark(file_name);
            Ok(())
        })
    }

    /// Installs a custom FSR SDK package (`amd_fidelityfx_upscaler_dx12.dll` plus
    /// companions, and any `inject_names` the user chose) over the installed OptiScaler.
    pub fn install_custom_fsr_sdk(
        &self,
        game: &mut Game,
        package_dir: &Path,
        version_label: &str,
        override_game_dir: Option<&Path>,
        inject_names: &[String],
    ) -> Result<(), InstallError> {
        let mut updated = game.clone();
        self.with_tracked(game, override_game_dir, |ctx| {
            retire_custom_upscaler(ctx)?;
            place_custom_dlls(ctx, &mut updated, package_dir, inject_names, version_label)
        })?;
        *game = updated;
        Ok(())
    }

    /// Installs a community INT8 build into an installed game; returns the name it went in as.
    pub fn install_int8_community(
        &self,
        game: &mut Game,
        dll: &Path,
        version: &str,
    ) -> Result<String, InstallError> {
        let mut updated = game.clone();
        let name = self.with_tracked(game, None, |ctx| {
            retire_custom_upscaler(ctx)?;
            place_int8(ctx, &mut updated, dll, version, None)
        })?;
        *game = updated;
        Ok(name)
    }

    /// Replaces OptiScaler's upscaler with the faster FSR 4.1.1 build (GPU check is the caller's).
    pub fn install_faster_fsr4(&self, game: &Game, dll: &Path) -> Result<(), InstallError> {
        self.with_tracked(game, None, |ctx| {
            retire_custom_upscaler(ctx)?;
            place_faster(ctx, game, dll, None)
        })
    }

    /// Puts the omniloader and `builds` in an installed game. Returns notes about builds
    /// that were left out.
    pub fn install_omniloader(
        &self,
        game: &Game,
        builds: &[OmniBuildInput],
    ) -> Result<Vec<String>, InstallError> {
        if !omniloader::is_available() {
            return Err(InstallError::msg(
                "This build of the app does not include the omniloader.",
            ));
        }
        let (prepared, notes) = prepare_omni_builds(builds)?;
        self.with_tracked(game, None, |ctx| {
            let loader = ctx.txn.scratch("omniloader.dll")?;
            omniloader::extract_to(&loader).map_err(|e| InstallError::io(&loader, e))?;
            place_omniloader(ctx, game, &prepared, &loader)
        })?;
        Ok(notes)
    }

    /// Places AMD driver files next to OptiScaler. Returns notes.
    pub fn install_driver_files(
        &self,
        game: &Game,
        files: &[DriverFileInput],
    ) -> Result<Vec<String>, InstallError> {
        let mut notes = Vec::new();
        self.with_tracked(game, None, |ctx| {
            place_driver_files(ctx, files, &mut notes, &mut |_| {})
        })?;
        Ok(notes)
    }

    /// Places OptiPatcher.asi where this install loads plugins from and forces
    /// `[Plugins] LoadAsiPlugins=true`.
    pub fn install_optipatcher(&self, game: &Game, asi: &Path) -> Result<(), InstallError> {
        self.with_tracked(game, None, |ctx| {
            place_optipatcher(ctx, asi)?;
            ctx.touch_ini()?;
            crate::ini::modify_optiscaler_ini_key(ctx.game_dir, "Plugins", "LoadAsiPlugins", "true")
                .map_err(|e| InstallError::io(&ctx.game_dir.join(crate::ini::INI_FILE_NAME), e))
        })
    }
}
