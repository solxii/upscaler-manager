// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The app's own update: offered, never forced. Nothing is downloaded until the person
//! chooses to update, and the host decides how the process is replaced.

use super::types::*;
use super::{CancelToken, Result, Session, SessionError};
use crate::net::app_update::{self, AppUpdateService, SelfUpdateHost};

impl Session {
    fn app_updater(&self) -> AppUpdateService {
        let settings = self.settings();
        AppUpdateService::new(settings.app, self.github.clone())
            .with_channel(settings.update_channel)
    }

    /// Asks this app's own repository whether a newer release exists. Best effort: any
    /// failure reads as "no update". The one connection is to GitHub, listed in
    /// docs/network.md.
    pub fn app_update_check(&self) -> AppUpdateInfo {
        let updater = self.app_updater();
        let check = updater.check();
        AppUpdateInfo {
            current_version: check.current_version,
            latest_version: check.latest_version,
            update_available: check.update_available,
            latest_is_testing: check.latest_is_testing,
            releases_url: updater.releases_page_url(),
            in_place_update: cfg!(unix),
        }
    }

    /// The check the startup does: `None` (and no connection) when it is switched off in
    /// Settings.
    pub fn app_update_check_if_enabled(&self) -> Option<AppUpdateInfo> {
        self.settings()
            .check_app_updates
            .then(|| self.app_update_check())
    }

    /// Downloads the latest release for this platform, swaps the files into the install
    /// folder and asks `host` to restart into it. On success `host.restart` does not return
    /// (on Unix the process is replaced and keeps its PID). On failure the app is untouched.
    ///
    /// On Windows the bundled updater script is started instead, and `Ok` means "quit now".
    pub fn app_update_apply(
        &self,
        host: &dyn SelfUpdateHost,
        progress: ProgressFn,
        cancel: &CancelToken,
    ) -> Result<()> {
        let updater = self.app_updater();
        if cfg!(unix) {
            let mut report = |m: &str| progress(&Progress::step(m));
            return updater
                .run_in_process_update(host, &mut report, cancel)
                .map_err(|e| {
                    if cancel.is_cancelled() {
                        SessionError::Cancelled
                    } else {
                        SessionError::msg(e)
                    }
                });
        }
        let dir = host
            .current_exe()
            .and_then(|e| e.parent().map(std::path::Path::to_path_buf))
            .ok_or_else(|| SessionError::msg("Could not determine the install directory."))?;
        match app_update::start_self_update(&dir) {
            None => Ok(()),
            Some(problem) => Err(SessionError::msg(problem)),
        }
    }
}
