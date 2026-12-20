// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The app's half of "Update now" (replaces Services/SelfUpdateLauncher.cs).
//!
//! The core downloads the release, checks it and swaps the files in; this host does the one
//! thing only the running process can do. On Unix it replaces itself with the new binary
//! through `exec`, which keeps the process id, so Steam's Gaming Mode never sees the app
//! exit. On Windows the core starts the bundled updater script instead and the app quits
//! afterwards (a running .exe is locked), see `App::update_finished`.

use std::path::{Path, PathBuf};

use upscaler_core::session::SelfUpdateHost;

pub struct Host;

impl SelfUpdateHost for Host {
    fn current_exe(&self) -> Option<PathBuf> {
        std::env::current_exe().ok()
    }

    fn launch_args(&self) -> Vec<String> {
        std::env::args().skip(1).collect()
    }

    #[cfg(unix)]
    fn restart(&self, exe: &Path, args: &[String]) -> Result<(), String> {
        use std::os::unix::process::CommandExt;
        // exec only comes back when it failed.
        let error = std::process::Command::new(exe).args(args).exec();
        Err(error.to_string())
    }

    #[cfg(not(unix))]
    fn restart(&self, exe: &Path, args: &[String]) -> Result<(), String> {
        // The Windows route never gets here (the core starts update.ps1). If it ever does,
        // start the new process and let the caller quit.
        std::process::Command::new(exe)
            .args(args)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}
