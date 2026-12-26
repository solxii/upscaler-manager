// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Installing OptiScaler into a game, the preview that goes before it, removing it, and
//! repairing it. The composition `ManagerService.InstallAsync` did around the installer:
//! every check that can say no, every download, then one transactional install.
//!
//! Order, which is the safety story: the refusals that need no network (a driver file that
//! is gone, FSR 4 without OptiScaler already in the game, a faster build the GPU cannot
//! take, a backend that is not available, Nukem's DLL not imported); then the release lists
//! and every download, including the ones that can fail (the faster build, the INT8 build,
//! the add-ons); and only then does [`Installer::install`] write to the game, all or nothing.

use super::types::*;
use super::{CancelToken, Result, Session, SessionError};
use crate::components::fsr4::{self, Fsr4IniSchema};
use crate::components::fsr4_shader_overrides as faster;
use crate::components::registry::{self, DEFAULT_INJECTION_DLL, InstallPreviewRequest};
use crate::components::upscaler_choice::{self, UpscalerSelection};
use crate::components::{SpoofMethod, amd_driver_files};
use crate::ini;
use crate::install::custom_upscaler;
use crate::install::ini_select::nukem_frame_generation_keys;
use crate::install::{DriverFileInput, ForcedIni, Fsr4Source, InstallPlan};
use crate::manage::AmdDriverFile;
use crate::models::{Game, GamePlatform, OptiScalerProfile};
use crate::net::download::Transfer;
use std::path::{Path, PathBuf};

/// What to do when a game may be missing a file of its own, or hold one of OptiScaler's.
fn verify_advice(platform: GamePlatform) -> String {
    let with = if platform == GamePlatform::Steam {
        "Steam's \"Verify integrity of game files\""
    } else {
        "your launcher's option to verify or repair them"
    };
    format!("To be sure the game has all of its own files, use {with}.")
}

fn backend_name(kind: BackendKind) -> &'static str {
    match kind {
        BackendKind::Default => "OptiScaler's own",
        BackendKind::Int8 => "INT8 community build",
        BackendKind::Custom => "your imported DLLs",
        BackendKind::Faster => "community shader overrides",
        BackendKind::Omniloader => "omniloader",
    }
}

impl Session {
    // -- Inputs -----------------------------------------------------------------------

    fn selected_drivers(
        &self,
        request: &InstallRequest,
    ) -> std::result::Result<Vec<AmdDriverFile>, String> {
        let held = self.amd.list();
        request
            .driver_files
            .iter()
            .map(|r| {
                held.iter()
                    .find(|f| f.file_name().eq_ignore_ascii_case(&r.file) && f.version == r.version)
                    .filter(|f| f.path.is_file())
                    .cloned()
                    .ok_or_else(|| {
                        format!(
                            "The imported {} {} is gone. Import it again in Settings.",
                            r.file, r.version
                        )
                    })
            })
            .collect()
    }

    fn selected_profile(
        &self,
        name: Option<&str>,
    ) -> std::result::Result<Option<OptiScalerProfile>, String> {
        let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) else {
            return Ok(None);
        };
        let found = self
            .profiles
            .all_profiles()
            .into_iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("No OptiScaler.ini profile is called '{name}'."))?;
        // The built-in one is OptiScaler's own default config: nothing to apply.
        Ok((!found.is_built_in && !found.ini_settings.is_empty()).then_some(found))
    }

    fn backend_available(&self, kind: BackendKind) -> bool {
        let s = self.settings();
        match kind {
            BackendKind::Default => true,
            BackendKind::Custom => !self.custom.list().is_empty(),
            BackendKind::Int8 => s.source_opti_scaler_extras,
            BackendKind::Faster => {
                s.source_fsr4_shader_overrides && self.faster_fsr4_refusal().is_none()
            }
            BackendKind::Omniloader => crate::components::omniloader::is_available(),
        }
    }

    /// Whether a build of this backend could be installed now, without the network.
    pub fn is_backend_available(&self, kind: BackendKind) -> bool {
        self.backend_available(kind)
    }

    /// Every reason this install would be refused before anything is downloaded or written.
    fn problems(&self, game: &Game, request: &InstallRequest) -> Vec<String> {
        let mut problems = Vec::new();
        if let Err(e) = self.selected_drivers(request) {
            problems.push(e);
        }
        // OptiScaler brings its own FidelityFX files, and the FSR 4 set would be written over.
        if self.fsr4.is_active(game) {
            problems.push(format!(
                "FSR 4 without OptiScaler is set up in {}. Undo it on the game's page first.",
                game.name
            ));
        }
        if request.backend == BackendKind::Faster
            && let Some(refused) = self.faster_fsr4_refusal()
        {
            problems.push(refused);
        }
        if !self.backend_available(request.backend) {
            let name = backend_name(request.backend);
            let s = self.settings();
            // A community source that is off is not something to import.
            let off = match request.backend {
                BackendKind::Int8 => !s.source_opti_scaler_extras,
                BackendKind::Faster => !s.source_fsr4_shader_overrides,
                _ => false,
            };
            problems.push(if off {
                format!(
                    "The selected FSR 4 backend ({name}) is from a source that is switched off. Switch it on in Settings, Network first."
                )
            } else {
                format!(
                    "The selected FSR 4 backend ({name}) is not available. Import it in Settings first."
                )
            });
        }
        if request.add_nukem_fg && !self.nukem_fg_cached() {
            problems.push(
                "Nukem's DLSSG-to-FSR3 DLL has not been imported. Add it in Settings first."
                    .to_string(),
            );
        }
        if upscaler_choice::for_id(&request.upscaler).is_none() {
            problems.push(format!(
                "Unknown upscaler '{}'. Use auto, ffx, dlss, xess, fsr22 or fsr21.",
                request.upscaler
            ));
        }
        if request.backend == BackendKind::Omniloader && request.omni_builds.is_empty() {
            problems.push("Pick at least one FSR build for the omniloader to load.".to_string());
        }
        if let Err(e) = self.selected_profile(request.profile.as_deref()) {
            problems.push(e);
        }
        problems
    }

    fn selection(request: &InstallRequest) -> UpscalerSelection {
        UpscalerSelection::new(&request.upscaler, request.ffx_provider_index)
    }

    /// The downloaded release a preview should read: the version asked for, or whatever
    /// would be installed if none was.
    fn release_cache(&self, version: Option<&str>) -> PathBuf {
        let c = self.components();
        let version = version
            .map(str::to_string)
            .or_else(|| c.latest_stable_version().map(str::to_string))
            .or_else(|| c.optiscaler_version().map(str::to_string))
            .unwrap_or_else(|| "latest".to_string());
        c.optiscaler_cache_path(&version)
    }

    fn fsr4_ini_keys(
        &self,
        request: &InstallRequest,
        release_dir: &Path,
    ) -> Vec<ini::IniKeyChange> {
        fsr4::ini_keys(
            &Fsr4IniSchema::of(release_dir),
            request.fsr4_model.into(),
            request.fsr4_force,
            self.gpu_generation(),
        )
    }

    // -- Preview ----------------------------------------------------------------------

    /// Exactly what an install would write, and whether it would be refused. What the
    /// preview shows is precisely what gets installed. Reads the caches only: no network.
    /// The ini keys are those of the release as far as it is downloaded; a release that is
    /// not yet downloaded is previewed against the keys of every release before it.
    pub fn install_preview(&self, request: &InstallRequest) -> Result<InstallPreviewReport> {
        // Read again: a game update may have added anti-cheat or changed files.
        let mut game = self.game(&request.game)?;
        self.read_again(&mut game);
        let settings = self.settings();
        let release_cache = self.release_cache(request.version.as_deref());
        let drivers = self.selected_drivers(request).unwrap_or_default();
        let driver_lines: Vec<String> = drivers
            .iter()
            .map(|f| {
                format!(
                    "{}  (AMD driver {}, FSR 4 for {} \u{2014} next to OptiScaler)",
                    f.file_name(),
                    f.version,
                    amd_driver_files::describe(f.api)
                )
            })
            .collect();
        let custom_names: Vec<String> = if request.backend == BackendKind::Custom {
            self.custom.list().into_iter().map(|d| d.name).collect()
        } else {
            Vec::new()
        };
        let omni_lines = if request.backend == BackendKind::Omniloader {
            self.omni_preview_lines(&request.omni_builds)
        } else {
            Vec::new()
        };
        let fsr4_keys = self.fsr4_ini_keys(request, &release_cache);
        let nukem_keys = nukem_frame_generation_keys(&release_cache);
        let spoof: SpoofMethod = request.spoof.into();
        let custom = self.preview_custom_upscaler(request, &release_cache);
        let fsr_build = request.backend != BackendKind::Default
            || drivers
                .iter()
                .any(|f| f.api == amd_driver_files::AmdDriverApi::Dx12);
        let preview = registry::build_install_preview(&InstallPreviewRequest {
            backend: request.backend.into(),
            selection: Self::selection(request),
            injection_dll: Some(DEFAULT_INJECTION_DLL),
            menu_key_vk: settings.menu_shortcut_key.as_deref(),
            custom_dlls: &custom_names,
            add_fakenvapi: request.add_fakenvapi,
            add_nukem_fg: request.add_nukem_fg,
            spoof_method: spoof,
            fsr4_keys: &fsr4_keys,
            fsr4_watermark: request.fsr4_watermark,
            legacy_fsr4_update_key: ini::ini_documents_key(&release_cache, "FSR", "Fsr4Update"),
            nukem_keys: &nukem_keys,
            faster_kind: request.faster_kind.into(),
            omni_files: &omni_lines,
            fsr_build,
            custom_upscaler: custom.as_deref(),
            extra_files: &driver_lines,
        });

        let mut notes = Vec::new();
        let overwritten = self.dll_swaps.swaps_optiscaler_would_overwrite(&game);
        if !overwritten.is_empty() {
            notes.push(format!(
                "OptiScaler will replace files you swapped: {}.",
                overwritten.join(", ")
            ));
        }
        if let Some(anti_cheat) = &game.anti_cheat {
            notes.push(format!(
                "{} ships {anti_cheat}. Injecting a DLL can get you banned in online play.",
                game.name
            ));
        }
        Ok(InstallPreviewReport {
            game: game_id(&game),
            version: request.version.clone().or_else(|| {
                self.components()
                    .latest_stable_version()
                    .map(str::to_string)
            }),
            files: preview.files,
            ini_keys: preview.ini_keys.iter().map(IniKey::from).collect(),
            conflicts: preview.conflicts,
            problems: self.problems(&game, request),
            notes,
            anti_cheat: game.anti_cheat.clone(),
        })
    }

    // -- Install ----------------------------------------------------------------------

    /// Downloads what the install needs and installs OptiScaler with it, as one all-or-nothing
    /// change to the game folder. See the [module docs](self) for the order of the checks.
    ///
    /// Cancelling stops the downloads; once the files start going into the game the install
    /// finishes or rolls back by itself.
    pub fn install(
        &self,
        request: &InstallRequest,
        progress: ProgressFn,
        cancel: &CancelToken,
    ) -> Result<InstallReport> {
        let mut game = self.game(&request.game)?;
        let _op = self.begin(&game)?;
        self.reanalyze(&mut game);
        Self::check_anti_cheat(&game, request.allow_anti_cheat)?;
        if let Some(first) = self.problems(&game, request).into_iter().next() {
            return Err(SessionError::msg(first));
        }
        let drivers = self.selected_drivers(request).map_err(SessionError::msg)?;
        let profile = self
            .selected_profile(request.profile.as_deref())
            .map_err(SessionError::msg)?;
        Self::check_cancel(cancel)?;

        progress(&Progress::step(
            "Checking for the latest OptiScaler release...",
        ));
        match self.components().check_for_updates(false, cancel) {
            Err(e) if e.is_cancelled() => return Err(SessionError::Cancelled),
            // Offline or rate limited: fall back to the cache.
            _ => {}
        }

        // A specific version wins; otherwise the latest stable, then anything cached.
        let version = {
            let c = self.components();
            request
                .version
                .clone()
                .or_else(|| c.latest_stable_version().map(str::to_string))
                .or_else(|| c.downloaded_optiscaler_versions().first().cloned())
        }
        .ok_or_else(|| {
            SessionError::msg(
                "No OptiScaler release is available and none is cached. Connect to the internet and try again.",
            )
        })?;

        // A cache that is missing or incomplete (an interrupted download) is fetched again.
        let release_dir = {
            let message = format!("Downloading OptiScaler {version}...");
            progress(&Progress::step(message.clone()));
            let mut report = |t: Transfer| progress(&Progress::transfer(message.clone(), t));
            self.components()
                .ensure_optiscaler(&version, Some(&mut report), cancel)?
        };
        Self::check_cancel(cancel)?;

        // Everything that can refuse or fail to download does it before a single file is
        // written, not after OptiScaler is half in place.
        let mut notes = Vec::new();
        let fsr4_source =
            self.prepare_fsr4_source(request, &release_dir, &mut notes, progress, cancel)?;
        let fakenvapi_dir = if request.add_fakenvapi {
            Some(self.ensure_fakenvapi(progress, cancel)?)
        } else {
            None
        };
        let nukem_dir = request
            .add_nukem_fg
            .then(|| self.components().nukem_fg_cache_path());
        let spoof: SpoofMethod = request.spoof.into();
        let optipatcher_asi = if spoof == SpoofMethod::OptiPatcher {
            Some(self.ensure_optipatcher(progress, cancel)?)
        } else {
            None
        };
        Self::check_cancel(cancel)?;

        let mut plan = InstallPlan::new(&release_dir);
        plan.optiscaler_version = Some(version.clone());
        plan.profile = profile;
        plan.fakenvapi_dir = fakenvapi_dir;
        plan.nukem_dir = nukem_dir;
        plan.fsr4 = fsr4_source;
        plan.spoof = spoof;
        plan.optipatcher_asi = optipatcher_asi;
        plan.driver_files = drivers.iter().map(DriverFileInput::from).collect();
        plan.residue_cache_dirs = {
            let c = self.components();
            c.downloaded_optiscaler_versions()
                .iter()
                .map(|v| c.optiscaler_cache_path(v))
                .filter(|p| *p != release_dir)
                .collect()
        };
        plan.ini = ForcedIni {
            selection: Self::selection(request),
            fsr4_keys: self.fsr4_ini_keys(request, &release_dir),
            fsr4_watermark: request.fsr4_watermark,
            menu_shortcut_key: self.settings().menu_shortcut_key,
        };

        progress(&Progress::step(format!(
            "Installing OptiScaler {version}..."
        )));
        let outcome = self.installer.install(&mut game, &plan, &mut |s| {
            progress(&Progress::numbered(s.text.clone(), s.n as u32, s.of as u32))
        })?;
        self.store_game(&game);
        // What was recorded is out of date now; the window records the new choices.
        self.forget_last_install(&game_id(&game));
        notes.extend(outcome.notes.iter().cloned());
        progress(&Progress::step("Done."));
        Ok(InstallReport {
            game: game_id(&game),
            game_dir: outcome.game_dir,
            optiscaler_version: outcome.optiscaler_version,
            files_installed: outcome.files_installed,
            files_backed_up: outcome.files_backed_up,
            notes,
        })
    }

    /// The custom upscaler name an install of `request` would give its FSR 4 build, or
    /// `None` when the build goes over OptiScaler's upscaler or there is no build.
    fn preview_custom_upscaler(
        &self,
        request: &InstallRequest,
        release_dir: &Path,
    ) -> Option<String> {
        if !custom_upscaler::supported(release_dir) {
            return None;
        }
        let label = match request.backend {
            BackendKind::Faster => {
                faster::overlay_label(self.gpu_generation(), request.faster_kind.into())
            }
            BackendKind::Int8 => {
                let version = self.int8_version(request)?;
                let driver_named = self
                    .omni_source_if_cached(&format!("extras:{version}"))
                    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .is_some_and(|n| amd_driver_files::api_of(&n).is_some());
                if driver_named {
                    return None;
                }
                version
            }
            _ => return None,
        };
        Some(custom_upscaler::name_for(&label))
    }

    /// The INT8 build `request` means: the one it names, else the newest known.
    fn int8_version(&self, request: &InstallRequest) -> Option<String> {
        request
            .int8_version
            .clone()
            .or_else(|| {
                self.components()
                    .latest_extras_version()
                    .map(str::to_string)
            })
            .or_else(|| self.int8_releases().first().map(|(v, _)| v.clone()))
    }

    /// Where the FSR 4 files come from, fetched and checked.
    fn prepare_fsr4_source(
        &self,
        request: &InstallRequest,
        release_dir: &Path,
        notes: &mut Vec<String>,
        progress: ProgressFn,
        cancel: &CancelToken,
    ) -> Result<Fsr4Source> {
        Ok(match request.backend {
            BackendKind::Default => Fsr4Source::OptiScalerOwn,
            BackendKind::Custom => {
                let dir = self.custom.custom_dlls_path();
                let names: Vec<String> = self
                    .custom
                    .list()
                    .into_iter()
                    .map(|d| d.name)
                    .filter(|n| dir.join(n).is_file())
                    .collect();
                if names.is_empty() {
                    return Err(SessionError::msg(
                        "No custom DLLs imported. Add them in Settings first.",
                    ));
                }
                progress(&Progress::step(format!(
                    "Applying {} custom DLL(s) over the install...",
                    names.len()
                )));
                Fsr4Source::CustomDlls {
                    dir,
                    inject_names: names,
                }
            }
            BackendKind::Int8 => {
                let version = self.int8_version(request).ok_or_else(|| {
                    SessionError::msg(
                        "Could not determine an INT8 community build version from source.",
                    )
                })?;
                let dll = self.download_extras(&version, progress, cancel)?;
                if !dll.is_file() {
                    return Err(SessionError::msg(
                        "The downloaded INT8 build is incomplete.",
                    ));
                }
                Fsr4Source::Int8Community { dll, version }
            }
            BackendKind::Faster => Fsr4Source::FasterShaders {
                name: faster::overlay_label(self.gpu_generation(), request.faster_kind.into()),
                dll: self.prepare_faster(
                    release_dir,
                    request.faster_kind.into(),
                    true,
                    progress,
                    cancel,
                )?,
            },
            BackendKind::Omniloader => {
                let (builds, skipped) =
                    self.prepare_omni_builds(release_dir, &request.omni_builds, progress, cancel)?;
                notes.extend(skipped);
                Fsr4Source::Omniloader { builds }
            }
        })
    }

    /// Downloads the latest fakenvapi (reusing an existing download), falling back to the
    /// newest cached version when offline. Returns the folder to install from.
    fn ensure_fakenvapi(&self, progress: ProgressFn, cancel: &CancelToken) -> Result<PathBuf> {
        let latest = self
            .components()
            .latest_fakenvapi_version()
            .map(str::to_string);
        if let Some(version) = latest {
            let cached = self.components().is_fakenvapi_cached(&version);
            let message = format!("Downloading fakenvapi {version}...");
            if !cached {
                progress(&Progress::step(message.clone()));
            }
            let mut report = |t: Transfer| progress(&Progress::transfer(message.clone(), t));
            match self
                .components()
                .ensure_fakenvapi(&version, Some(&mut report), cancel)
            {
                Ok(dir) => return Ok(dir),
                Err(e) if e.is_cancelled() => return Err(SessionError::Cancelled),
                Err(e) => {
                    crate::log!("[Fakenvapi] Download of {version} failed, checking cache: {e}")
                }
            }
        }
        let c = self.components();
        let cached = c.downloaded_fakenvapi_versions().into_iter().next().ok_or_else(|| {
            SessionError::msg(
                "fakenvapi could not be downloaded and no version is cached. Connect to the internet and try again.",
            )
        })?;
        progress(&Progress::step(format!(
            "Using cached fakenvapi {cached} (offline)."
        )));
        Ok(c.fakenvapi_cache_path(&cached))
    }

    /// Downloads the latest OptiPatcher.asi (the cached one offline) and returns its path.
    fn ensure_optipatcher(&self, progress: ProgressFn, cancel: &CancelToken) -> Result<PathBuf> {
        let latest = self
            .components()
            .latest_optipatcher_version()
            .map(str::to_string);
        if let Some(version) = latest {
            let message = format!("Downloading OptiPatcher {version}...");
            progress(&Progress::step(message.clone()));
            let mut report = |t: Transfer| progress(&Progress::transfer(message.clone(), t));
            match self
                .components()
                .ensure_optipatcher(&version, Some(&mut report), cancel)
            {
                Ok(asi) => return Ok(asi),
                Err(e) if e.is_cancelled() => return Err(SessionError::Cancelled),
                Err(e) => {
                    crate::log!("[OptiPatcher] Download of {version} failed, checking cache: {e}")
                }
            }
        }
        let c = self.components();
        let cached = c.downloaded_optipatcher_versions().into_iter().next().ok_or_else(|| {
            SessionError::msg(
                "OptiPatcher could not be downloaded and no version is cached. Connect to the internet and try again.",
            )
        })?;
        progress(&Progress::step(format!(
            "Using cached OptiPatcher {cached} (offline)."
        )));
        Ok(c.optipatcher_cache_path(&cached).join("OptiPatcher.asi"))
    }

    /// Drops the record of what was last installed in a game.
    fn forget_last_install(&self, game_id: &str) {
        if self.settings().last_installs.contains_key(game_id) {
            self.update_settings(|c| c.last_installs.remove(game_id));
        }
    }

    // -- Remove, repair ---------------------------------------------------------------

    /// Reverts the install: deletes what it created, puts the originals back, removes the
    /// folders it made.
    pub fn uninstall(&self, query: &str) -> Result<RemoveReport> {
        let mut game = self.game(query)?;
        let _op = self.begin(&game)?;
        let report = self.installer.uninstall(&mut game)?;
        self.store_game(&game);
        self.forget_last_install(&game_id(&game));
        Ok(RemoveReport {
            game: game_id(&game),
            deleted: report.deleted,
            restored: report.restored,
            missing_backups: report.missing_backups,
            failed: report.failed,
            advice: report.check_files.then(|| verify_advice(game.platform)),
            deleted_files: report.deleted_files,
            restored_files: report.restored_files,
            moved_aside: report.moved_aside,
            moved_to: report.moved_to,
            uncertain: report.uncertain,
            kept_newer: report.kept_newer,
        })
    }

    /// Repairs what can be repaired without downloading: rolls back an install that never
    /// committed, and reports recorded files that are gone or changed.
    pub fn repair(&self, query: &str) -> Result<RepairSummary> {
        let mut game = self.game(query)?;
        let _op = self.begin(&game)?;
        let report = self.installer.repair(&mut game)?;
        self.store_game(&game);
        Ok(RepairSummary {
            game: game_id(&game),
            recovered_incomplete_install: report.recovered_incomplete_install,
            issues: report
                .issues
                .into_iter()
                .map(|i| RepairIssue {
                    path: i.relative_path,
                    missing: i.missing,
                })
                .collect(),
        })
    }
}
