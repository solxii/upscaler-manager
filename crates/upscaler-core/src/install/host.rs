// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The backup store as the analyzer sees it.

use super::Installer;
use crate::analyze::AnalyzerHost;
use crate::models::InstallationManifest;
use std::path::Path;

impl AnalyzerHost for Installer {
    /// The manifest of a valid (committed) backup for this folder, else `None`.
    fn external_manifest(&self, game_dir: &Path) -> Option<InstallationManifest> {
        if self.store.has_valid_backup(game_dir) {
            self.store.load_manifest(game_dir)
        } else {
            None
        }
    }

    fn recover_incomplete_install(&self, game_dir: &Path) {
        self.recover_incomplete_install(game_dir);
    }
}
