// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Installing OptiScaler into a game folder, and taking it out again. Replaces
//! Services/GameInstallationService.cs (and the "place a file and record it" parts of
//! Services/ManagerService.cs that every add-on shares).
//!
//! # What an orchestration layer calls
//!
//! * [`Installer::install`] with an [`InstallPlan`]: OptiScaler, its add-ons (fakenvapi,
//!   Nukem's DLSSG-to-FSR3, OptiPatcher), one FSR 4 source ([`Fsr4Source`]), AMD driver
//!   files and the ini keys the Manager owns ([`ForcedIni`]), all under one manifest and
//!   one rollback: a failure anywhere puts the game folder back as it was.
//! * [`Installer::uninstall`]: revert from the manifest, restoring the originals.
//! * [`Installer::recover_incomplete_install`] / [`Installer::repair`]: finish or undo an
//!   install that never committed, heal a half-reverted one.
//! * For add-ons applied to a game that is already installed: [`Installer::install_tracked_file`],
//!   [`Installer::install_custom_fsr_sdk`], [`Installer::install_int8_community`],
//!   [`Installer::install_faster_fsr4`], [`Installer::install_omniloader`],
//!   [`Installer::install_driver_files`], [`Installer::install_optipatcher`].
//! * `Installer` implements [`AnalyzerHost`](crate::analyze::AnalyzerHost), so
//!   `GameAnalyzerService::new(Box::new(installer.clone()))` reads the backup store.
//! * Pure helpers for previews and the ini: [`ini_select`], [`layout`].
//!
//! Downloading is not here: every input is a plain path to something already on disk.
//!
//! # Safety rules
//!
//! * Every overwrite of a file that was there before is backed up first, through
//!   [`BackupStore`]. An [`AlreadyBackedUp`](crate::backup::BackupOutcome::AlreadyBackedUp)
//!   outcome means the store keeps the first copy (the original) and the game file about to
//!   be replaced is treated as that original's stand-in; the stored copy is never replaced.
//! * Every write goes through an undo journal (`txn`): temp file, then rename, and the
//!   previous contents are kept until the install commits.
//! * Nothing outside the game directory is written. Paths read from a manifest or a package
//!   are validated (no absolute paths, no `..`, no links out of the folder), and the game
//!   directory a manifest names must lie inside the game's own folders.
//!
//! * A file that is certainly OptiScaler's (see `ownership`) is never stored as a game
//!   original. Files removal cannot account for are moved to the app's `Leftovers` folder.
//!
//! # Differences from the C# app
//!
//! * A failed update rolls back to the previous install, not to a bare game folder, and the
//!   original backups survive it (C# deleted the whole store entry).
//! * An update keeps the previous manifest's records (files created, originals backed up,
//!   add-on flags); C# rebuilt the manifest and lost the add-ons' records.
//! * The player's `OptiScaler.ini` settings are captured *before* the release's ini is
//!   copied over it (C# captured them afterwards, which preserved nothing).
//! * Uninstall removes OptiScaler's own `D3D12_Optiscaler` and `Licenses` folders outright
//!   but `plugins` only when it is empty, as games ship a `plugins` folder of their own.
//! * Without a manifest, [`Installer::install_tracked_file`] refuses to overwrite a file it
//!   cannot record; the pre-manifest uninstall only deletes names that are unambiguously
//!   OptiScaler's.

mod addons;
pub(crate) mod custom_upscaler;
mod engine;
mod host;
pub mod ini_select;
pub mod layout;
#[cfg(test)]
mod layout_tests;
mod ownership;
mod paths;
mod remove;
#[cfg(test)]
mod safety_tests;
pub(crate) mod swapped;
#[cfg(test)]
mod tests;
mod txn;

pub use addons::{DriverFileInput, OmniBuildInput};
pub use engine::{ForcedIni, Fsr4Source, InstallOutcome, InstallPlan, InstallStep};
pub use remove::{RepairReport, UninstallReport, VerifyIssue};
pub use txn::RollbackCounts;

use crate::backup::{BackupError, BackupStore};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    /// A message meant for the user as it stands.
    #[error("{0}")]
    Message(String),
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("Not a safe path: {0}")]
    UnsafePath(String),
    #[error(transparent)]
    Backup(#[from] BackupError),
    /// OptiScaler is not installed (no committed manifest) for this game.
    #[error("OptiScaler must be installed for this game before adding this.")]
    NotInstalled,
}

impl InstallError {
    pub(crate) fn io(path: &Path, source: io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }

    pub(crate) fn msg(text: impl Into<String>) -> Self {
        Self::Message(text.into())
    }
}

/// The installer: a [`BackupStore`] and the rules above. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Installer {
    store: BackupStore,
}

impl Installer {
    /// An installer using the app-data backup store.
    pub fn new() -> Result<Self, InstallError> {
        Ok(Self {
            store: BackupStore::new()?,
        })
    }

    pub fn with_store(store: BackupStore) -> Self {
        Self { store }
    }

    pub fn store(&self) -> &BackupStore {
        &self.store
    }

    /// True when a committed install is recorded for this game (C# `HasInstall`).
    pub fn has_install(&self, game: &crate::models::Game) -> bool {
        let exe = Path::new(&game.executable_path);
        if !game.executable_path.is_empty()
            && exe.is_file()
            && let Some(dir) = exe.parent()
            && self.store.has_valid_backup(dir)
        {
            return true;
        }
        !game.install_path.is_empty() && self.store.has_valid_backup(Path::new(&game.install_path))
    }
}
