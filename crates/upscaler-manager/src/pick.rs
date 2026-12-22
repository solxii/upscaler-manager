// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Choosing a file to import.
//!
//! Settings always has a field where a path can be typed or pasted. Where the desktop has a
//! file chooser the app can start (`zenity` on GNOME and most handhelds, `kdialog` on KDE),
//! a Browse button uses it. This is deliberately not a library: a portal client would pull
//! in a D-Bus stack and an async runtime for one rarely used button, against the "small"
//! principle, and Steam's Gaming Mode has no portal anyway.

use std::path::PathBuf;
use std::process::{Command, Stdio};

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

/// Whether Browse can do anything on this machine.
pub fn available() -> bool {
    cfg!(unix) && (on_path("zenity") || on_path("kdialog"))
}

/// Asks the desktop for a file. `None` when cancelled or when no chooser could be started.
pub fn pick_file() -> Option<PathBuf> {
    pick(
        &["--file-selection", "--title=Choose a file to import"],
        &[
            "--getopenfilename",
            ".",
            "--title",
            "Choose a file to import",
        ],
    )
}

/// The same for a folder.
pub fn pick_folder() -> Option<PathBuf> {
    pick(
        &[
            "--file-selection",
            "--directory",
            "--title=Choose a folder of games",
        ],
        &[
            "--getexistingdirectory",
            ".",
            "--title",
            "Choose a folder of games",
        ],
    )
}

fn pick(zenity: &[&str], kdialog: &[&str]) -> Option<PathBuf> {
    let output = if on_path("zenity") {
        Command::new("zenity")
            .args(zenity)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
    } else if on_path("kdialog") {
        Command::new("kdialog")
            .args(kdialog)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
    } else {
        return None;
    }
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| PathBuf::from(line))
}
