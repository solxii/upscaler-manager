// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The FSR builds that can go into a game besides OptiScaler's own: the faster FSR 4.1.1
//! builds, community INT8 builds, imported DLLs and AMD driver files. Used by the
//! omniloader install and by FSR 4 without OptiScaler.

use super::types::*;
use crate::net::download::Transfer;
use super::{CancelToken, Result, Session, SessionError};
use crate::components::fsr4_shader_overrides as faster;
use crate::components::omniloader::{self, OmniBuildKind};
use crate::components::walk;
use crate::components::{FasterFsr4Kind, amd_driver_files, extras_builds};
use crate::gpu;
use crate::install::OmniBuildInput;
use crate::manage::AmdDriverFile;
use crate::pe;
use std::path::{Path, PathBuf};

/// `faster:exact` splits into ("faster", "exact").
pub(super) fn split_id(id: &str) -> (&str, &str) {
    id.split_once(':').unwrap_or((id, ""))
}

/// The upscaler a release ships, wherever its layout puts it.
pub(super) fn bundled_upscaler(release_cache: &Path) -> Option<PathBuf> {
    let mut found = None;
    walk::for_each_file(release_cache, false, |p| {
        if walk::name_is(p, omniloader::UPSCALER_DLL_NAME) {
            found = Some(p.to_path_buf());
            false
        } else {
            true
        }
    });
    found
}

impl Session {
    /// The FSR versions an imported driver file provides, newest first. Only FSR 4 numbers
    /// are believed: a driver DLL is large, and full of other strings that look like versions.
    pub fn amd_driver_fsr_versions(&self, file: &AmdDriverFile) -> Vec<String> {
        crate::components::fidelityfx_version::all_from_binary(&file.path)
            .into_iter()
            .filter(|v| v.starts_with("4."))
            .collect()
    }

    /// "AMD driver FSR 4.1.2 (2.4.0.4370)": the FSR version where the file says, and always
    /// the file's own.
    pub fn amd_driver_label(&self, file: &AmdDriverFile) -> String {
        match self.amd_driver_fsr_versions(file).first() {
            Some(fsr) => format!("AMD driver FSR {fsr} ({})", file.version),
            None => format!("AMD driver FSR 4 ({})", file.version),
        }
    }

    pub(super) fn omni_label(&self, id: &str) -> String {
        match split_id(id) {
            ("optiscaler", _) => "OptiScaler's own FSR".into(),
            ("faster", v) => format!("Community {}", FasterFsr4Kind::from_id(v).describe()),
            ("extras", v) => extras_builds::describe(v).label,
            ("custom", f) => format!("Your {f}"),
            ("driver", v) => self
                .amd
                .list()
                .iter()
                .find(|f| f.api == amd_driver_files::AmdDriverApi::Dx12 && f.version == v)
                .map(|f| self.amd_driver_label(f))
                .unwrap_or_else(|| format!("AMD driver {v}")),
            _ => id.to_string(),
        }
    }

    /// Every build the omniloader could load on this machine, from every source switched
    /// on: the release's own, the faster 4.1.1 builds this GPU gets, each OptiScaler Client
    /// extras release, and the imported upscalers and driver files.
    pub fn omni_build_options(&self) -> Vec<OmniBuildOption> {
        let settings = self.settings();
        let mut options = vec![OmniBuildOption {
            id: "optiscaler".into(),
            label: self.omni_label("optiscaler"),
            note: Some("The upscaler the OptiScaler release ships.".into()),
        }];
        let generation = self.gpu_generation();
        if settings.source_fsr4_shader_overrides && self.faster_fsr4_refusal().is_none() {
            for kind in FasterFsr4Kind::ALL {
                let id = format!("faster:{}", kind.id());
                let what = match kind {
                    FasterFsr4Kind::Exact => "AMD's picture, faster than AMD's own file.",
                    FasterFsr4Kind::Lossy => "Faster again; close to AMD's picture, not the same.",
                    FasterFsr4Kind::LiteExact => {
                        "AMD's smaller Lite model, for GPUs too slow for full FSR 4."
                    }
                    FasterFsr4Kind::LiteLossy => "Lite retrained: the most speed.",
                };
                options.push(OmniBuildOption {
                    label: self.omni_label(&id),
                    note: Some(format!(
                        "{what} Community build for {}, listed as {}.",
                        gpu::describe(generation),
                        faster::overlay_label(generation, kind)
                    )),
                    id,
                });
            }
        }
        if settings.source_opti_scaler_extras {
            // The community source carries the same 4.1.2 files, so they are listed once.
            let community =
                settings.source_fsr4_shader_overrides && self.faster_fsr4_refusal().is_none();
            let releases = self.int8_releases();
            let tags: Vec<String> = releases.iter().map(|(v, _)| v.clone()).collect();
            for version in extras_builds::offered(&tags, generation, community) {
                let pre = releases.iter().any(|(v, p)| *p && *v == version);
                let note = self
                    .components()
                    .extras_available_releases()
                    .iter()
                    .find(|r| r.version == version)
                    .and_then(|r| r.note.clone());
                let id = format!("extras:{version}");
                options.push(OmniBuildOption {
                    label: self.omni_label(&id),
                    id,
                    note: match (note, pre) {
                        (Some(n), true) => Some(format!("{n}. Pre-release.")),
                        (None, true) => Some("Pre-release.".to_string()),
                        (n, false) => n,
                    },
                });
            }
        }
        for custom in self.custom.list() {
            let path = self.custom.custom_dlls_path().join(&custom.name);
            if path.is_file()
                && amd_driver_files::api_of(&custom.name)
                    != Some(amd_driver_files::AmdDriverApi::Vulkan)
                && omniloader::classify(&path) != OmniBuildKind::NotUpscaler
            {
                let id = format!("custom:{}", custom.name);
                options.push(OmniBuildOption {
                    label: self.omni_label(&id),
                    id,
                    note: Some("Imported in Settings.".into()),
                });
            }
        }
        // Each imported DirectX 12 driver file is a build of its own: AMD's FSR 4.1.2 and
        // later carry every model and pick the one for the GPU.
        for driver in self
            .amd
            .list()
            .into_iter()
            .filter(|f| f.api == amd_driver_files::AmdDriverApi::Dx12)
        {
            options.push(OmniBuildOption {
                id: format!("driver:{}", driver.version),
                label: self.amd_driver_label(&driver),
                note: Some(
                    "Your imported amdxcffx64.dll. It picks the FSR 4 model for this GPU itself."
                        .into(),
                ),
            });
        }
        options
    }

    /// The builds that can go straight into a game without OptiScaler: every omniloader
    /// source, less the driver-style builds, which need OptiScaler to load them.
    pub fn fsr4_build_options(&self) -> Vec<OmniBuildOption> {
        self.omni_build_options()
            .into_iter()
            .filter(|o| match self.omni_source_if_cached(&o.id) {
                Some(path) if path.is_file() => {
                    omniloader::classify(&path) == OmniBuildKind::Module
                }
                _ => true,
            })
            .collect()
    }

    /// Where a build already sits in the app's caches, or `None` when it has to be downloaded.
    pub(super) fn omni_source_if_cached(&self, id: &str) -> Option<PathBuf> {
        let (source, value) = split_id(id);
        match source {
            "extras" => crate::components::fsr4::int8_build::find_in(
                &self.components().extras_cache_path(value),
            ),
            "custom" => Some(self.custom.custom_dlls_path().join(value)),
            "driver" => self.imported_dx12_driver(value).map(|f| f.path),
            _ => None,
        }
    }

    fn imported_dx12_driver(&self, version: &str) -> Option<AmdDriverFile> {
        self.amd
            .list()
            .into_iter()
            .find(|f| f.api == amd_driver_files::AmdDriverApi::Dx12 && f.version == version)
    }

    /// The preview's lines for the builds picked, where each one will go.
    pub(super) fn omni_preview_lines(&self, ids: &[String]) -> Vec<String> {
        // Only a build already on disk can be read; the rest are assumed to be ordinary
        // upscalers until the install downloads and checks them.
        let builds: Vec<(String, OmniBuildKind)> = ids
            .iter()
            .map(|id| {
                let kind = match self.omni_source_if_cached(id) {
                    Some(p) if p.is_file() => omniloader::classify(&p),
                    _ => OmniBuildKind::Module,
                };
                (self.omni_label(id), kind)
            })
            .collect();
        let names = omniloader::file_names_for_builds(&builds);
        let mut lines: Vec<String> = builds
            .iter()
            .zip(&names)
            .enumerate()
            .map(|(i, ((label, kind), name))| {
                format!(
                    "{}/{name}  ({label}{}{})",
                    omniloader::BUILDS_FOLDER,
                    if *kind == OmniBuildKind::DriverStyle {
                        ", AMD driver file"
                    } else {
                        ""
                    },
                    if i == 0 { " \u{2014} runs first" } else { "" }
                )
            })
            .collect();
        if ids.is_empty() {
            lines.push("(no builds picked \u{2014} tick at least one)".into());
        }
        lines
    }

    /// Everything about the faster FSR 4.1.1 build that can say no, before the install
    /// writes anything: the GPU, the FSR version the release being installed ships, the
    /// listing, the download and its checks. Returns the checked DLL.
    ///
    /// `replaces_bundled` is true when the build is to replace the release's own upscaler,
    /// which only works if that is the 4.1.1 the build is made from. Behind the omniloader
    /// it sits beside the others instead, so the release's version does not matter.
    pub(super) fn prepare_faster(
        &self,
        release_cache: &Path,
        kind: FasterFsr4Kind,
        replaces_bundled: bool,
        progress: ProgressFn,
        cancel: &CancelToken,
    ) -> Result<PathBuf> {
        let generation = self.gpu_generation();
        if let Some(refused) = faster::refusal_for(generation) {
            return Err(SessionError::msg(refused));
        }
        if replaces_bundled {
            let version = bundled_upscaler(release_cache)
                .and_then(|p| pe::inspect(&p).ok())
                .and_then(|i| i.file_version);
            if let Some(mismatch) = faster::base_mismatch(version.as_deref()) {
                return Err(SessionError::msg(mismatch));
            }
        }
        progress(&Progress::step("Looking up the faster FSR 4 builds..."));
        let components = self.components();
        let releases = components.fsr4_overrides_releases(false, cancel);
        Self::check_cancel(cancel)?;
        if releases.is_empty() {
            return Err(SessionError::msg(
                "The faster FSR 4 builds could not be listed. Check the connection and try again.",
            ));
        }
        let (release, asset) = crate::manage::ComponentManager::pick_fsr4_override(
            &releases, generation, kind,
        )
        .ok_or_else(|| {
            SessionError::msg(
                "The shader overrides project no longer publishes a build for this GPU under a \
                 name this app knows. It has probably renamed its downloads, and this app needs \
                 an update to find them.",
            )
        })?;
        let asset_name = asset.name.clone();
        if release.tag != releases[0].tag {
            crate::log!(
                "[FasterFsr4] Newest release {} has no build for this GPU; using {}",
                releases[0].tag,
                release.tag
            );
        }
        let message = format!(
            "Downloading community {} ({})...",
            kind.describe(),
            release.tag
        );
        progress(&Progress::step(message.clone()));
        let mut report = |t: Transfer| progress(&Progress::transfer(message.clone(), t));
        let dll = components.ensure_fsr4_override(
            &release.tag,
            asset,
            kind,
            Some(&mut report),
            cancel,
        )?;
        crate::log!(
            "[FasterFsr4] {asset_name} ({kind:?}) from {} ready; OptiScaler's overlay should name it {}",
            release.tag,
            faster::overlay_label(generation, kind)
        );
        Ok(dll)
    }

    /// One build's file, fetched and checked.
    fn prepare_omni_build(
        &self,
        release_cache: &Path,
        id: &str,
        progress: ProgressFn,
        cancel: &CancelToken,
    ) -> Result<OmniBuildInput> {
        let (source, value) = split_id(id);
        let path = match source {
            "optiscaler" => bundled_upscaler(release_cache).ok_or_else(|| {
                SessionError::msg("This OptiScaler release ships no FSR upscaler of its own.")
            })?,
            "faster" => self.prepare_faster(
                release_cache,
                FasterFsr4Kind::from_id(value),
                false,
                progress,
                cancel,
            )?,
            "extras" => self.download_extras(value, progress, cancel)?,
            "custom" => self.custom.custom_dlls_path().join(value),
            "driver" => self
                .imported_dx12_driver(value)
                .map(|f| f.path)
                .ok_or_else(|| SessionError::msg("it is no longer imported"))?,
            _ => return Err(SessionError::msg(format!("Unknown build: {id}"))),
        };
        if !path.is_file() {
            return Err(SessionError::msg(format!(
                "its file is missing ({})",
                path.display()
            )));
        }
        Ok(OmniBuildInput {
            path,
            label: self.omni_label(id),
        })
    }

    pub(super) fn download_extras(
        &self,
        version: &str,
        progress: ProgressFn,
        cancel: &CancelToken,
    ) -> Result<PathBuf> {
        let message = format!("Downloading FSR 4 INT8 community build {version}...");
        progress(&Progress::step(message.clone()));
        let mut report = |t: Transfer| progress(&Progress::transfer(message.clone(), t));
        Ok(self
            .components()
            .ensure_extras_dll(version, Some(&mut report), cancel)?)
    }

    /// Fetches and checks every picked build before anything is written, so one that cannot
    /// be had stops nothing but itself. The skipped ones come back as notes; none left is
    /// an error.
    pub(super) fn prepare_omni_builds(
        &self,
        release_cache: &Path,
        ids: &[String],
        progress: ProgressFn,
        cancel: &CancelToken,
    ) -> Result<(Vec<OmniBuildInput>, Vec<String>)> {
        if !omniloader::is_available() {
            return Err(SessionError::msg(
                "This build of the app does not include the omniloader.",
            ));
        }
        if ids.is_empty() {
            return Err(SessionError::msg(
                "Pick at least one FSR build for the omniloader to load.",
            ));
        }
        let mut prepared = Vec::new();
        let mut notes = Vec::new();
        for id in ids {
            Self::check_cancel(cancel)?;
            match self.prepare_omni_build(release_cache, id, progress, cancel) {
                Ok(build) => prepared.push(build),
                Err(e) if e.is_cancelled() => return Err(e),
                Err(e) => {
                    let label = self.omni_label(id);
                    crate::log!("[Omniloader] Skipping {label}: {e}");
                    progress(&Progress::step(format!("Skipping {label}: {e}")));
                    notes.push(format!("Skipped {label} ({e})"));
                }
            }
        }
        if prepared.is_empty() {
            return Err(SessionError::msg(format!(
                "No build was left to install. {}.",
                notes.join(" ")
            )));
        }
        Ok((prepared, notes))
    }
}
