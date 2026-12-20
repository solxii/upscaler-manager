// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Bring-your-own files: swappable DLLs, AMD driver files, custom DLLs, Nukem's
//! DLSSG-to-FSR3 DLL and OptiScaler.ini profiles. Everything is copied into the app's own
//! folders; the sources are never changed.

use super::types::*;
use super::{Result, Session, SessionError};
use crate::manage::amd_driver_library::AmdDriverFile;
use crate::manage::service::NUKEM_FG_DLL;
use crate::pe;
use crate::profiles;
use std::path::{Path, PathBuf};

fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

impl Session {
    // -- Swappable DLLs ---------------------------------------------------------------

    /// Imports every file picked (DLLs and zips), reporting each separately so one bad file
    /// does not lose the rest.
    pub fn import_swappable(&self, paths: &[PathBuf]) -> ImportReport {
        let mut report = ImportReport::default();
        for path in paths {
            match self.library.import_any(path) {
                Ok(added) => report.added.extend(
                    added
                        .iter()
                        .map(|d| format!("{} {}", d.file_name, d.version)),
                ),
                Err(e) => report.failed.push(format!("{}: {e}", file_label(path))),
            }
        }
        report
    }

    // -- AMD driver files -------------------------------------------------------------

    /// The imported AMD driver files, newest first.
    pub fn amd_driver_files(&self) -> Vec<AmdDriverInfo> {
        self.amd
            .list()
            .iter()
            .map(|f| AmdDriverInfo {
                file: f.file_name().to_string(),
                version: f.version.clone(),
                fsr_versions: self.amd_driver_fsr_versions(f),
                signed: f.signed,
                label: self.amd_driver_label(f),
            })
            .collect()
    }

    /// Imports AMD driver files from files, folders, archives (.zip, .7z, .rar) or AMD's
    /// installer. They are never downloaded: AMD does not allow redistributing them.
    pub fn import_amd_driver_files(
        &self,
        sources: &[PathBuf],
        progress: ProgressFn,
    ) -> ImportReport {
        let result = self
            .amd
            .import(sources, Some(&mut |m: &str| progress(&Progress::step(m))));
        ImportReport {
            added: result
                .added
                .iter()
                .map(|f| format!("{} {}", f.file_name(), f.version))
                .collect(),
            failed: Vec::new(),
            notes: result.notes,
        }
    }

    pub fn delete_amd_driver_file(&self, file: &str, version: &str) -> Result<()> {
        let held: Option<AmdDriverFile> = self
            .amd
            .list()
            .into_iter()
            .find(|f| f.file_name().eq_ignore_ascii_case(file) && f.version == version);
        let held = held
            .ok_or_else(|| SessionError::msg(format!("No imported {file} {version} was found.")))?;
        Ok(self.amd.delete(&held)?)
    }

    // -- Custom DLLs ------------------------------------------------------------------

    pub fn custom_dlls(&self) -> Vec<CustomDllInfo> {
        self.custom
            .list()
            .into_iter()
            .map(|d| CustomDllInfo {
                name: d.name,
                file_version: d.file_version,
                signed: d.has_authenticode_signature,
            })
            .collect()
    }

    /// Imports custom DLLs from files, folders or archives (64-bit DLLs only).
    pub fn import_custom_dlls(&self, sources: &[PathBuf]) -> ImportReport {
        match self.custom.import(sources) {
            Ok(names) => ImportReport {
                added: names,
                ..Default::default()
            },
            Err(e) => ImportReport {
                failed: vec![e.to_string()],
                ..Default::default()
            },
        }
    }

    pub fn delete_custom_dll(&self, name: &str) {
        self.custom.delete(name);
    }

    // -- Nukem's DLSSG-to-FSR3 --------------------------------------------------------

    /// Takes Nukem's `dlssg_to_fsr3_amd_is_better.dll` (a file, or a folder holding it)
    /// into the cache. It cannot be downloaded: the author does not publish a build.
    pub fn import_nukem_fg(&self, source: &Path) -> Result<()> {
        let dll = if source.is_dir() {
            let mut found = None;
            crate::components::walk::for_each_file(source, false, |p| {
                if crate::components::walk::name_is(p, NUKEM_FG_DLL) {
                    found = Some(p.to_path_buf());
                    false
                } else {
                    true
                }
            });
            found
        } else {
            Some(source.to_path_buf())
        }
        .filter(|p| p.is_file())
        .ok_or_else(|| {
            SessionError::msg(format!("{} holds no {NUKEM_FG_DLL}.", file_label(source)))
        })?;
        if !file_label(&dll).eq_ignore_ascii_case(NUKEM_FG_DLL) {
            return Err(SessionError::msg(format!(
                "Pick {NUKEM_FG_DLL}. {} is a different file.",
                file_label(&dll)
            )));
        }
        let valid = pe::inspect(&dll)
            .map(|i| i.is_valid_pe && i.is_64_bit)
            .unwrap_or(false);
        if !valid {
            return Err(SessionError::msg(format!(
                "{} is not a 64-bit Windows DLL.",
                file_label(&dll)
            )));
        }
        *self.nukem_pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(dll);
        let mut components = self.components();
        let is_update = components.is_nukem_fg_installed();
        if components.provide_nukem_fg_manually(is_update) {
            Ok(())
        } else {
            Err(SessionError::msg(format!(
                "Could not copy {NUKEM_FG_DLL} into the app's folder."
            )))
        }
    }

    // -- OptiScaler.ini profiles ------------------------------------------------------

    /// The built-in default and the profiles imported, by name.
    pub fn ini_profiles(&self) -> Vec<ProfileInfo> {
        self.profiles
            .all_profiles()
            .into_iter()
            .map(|p| ProfileInfo {
                keys: p.ini_settings.values().map(|s| s.len()).sum(),
                name: p.name,
                description: p.description,
                built_in: p.is_built_in,
            })
            .collect()
    }

    /// Reads an OptiScaler.ini from disk into a saved profile of the given name.
    pub fn import_ini_profile(
        &self,
        ini: &Path,
        name: &str,
        description: &str,
    ) -> Result<ProfileInfo> {
        let name = name.trim();
        if name.is_empty() {
            return Err(SessionError::msg("Give the profile a name."));
        }
        let profile = profiles::create_profile_from_ini(ini, name, description)?;
        self.profiles.save_profile(&profile, false)?;
        Ok(ProfileInfo {
            keys: profile.ini_settings.values().map(|s| s.len()).sum(),
            name: profile.name,
            description: profile.description,
            built_in: false,
        })
    }

    pub fn delete_ini_profile(&self, name: &str) -> Result<()> {
        let profile = self
            .profiles
            .all_profiles()
            .into_iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| SessionError::msg(format!("No profile is called '{name}'.")))?;
        Ok(self.profiles.delete_profile(&profile)?)
    }
}
