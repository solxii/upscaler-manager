// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The user's home and XDG folders, passed to the launcher scanners so tests can point
//! them at fixture directories. No C# counterpart (the C# code calls
//! `Environment.GetFolderPath` inline).

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct UserDirs {
    pub home: PathBuf,
    /// `$XDG_CONFIG_HOME` when set and absolute.
    pub xdg_config: Option<PathBuf>,
    /// `$XDG_DATA_HOME` when set and absolute.
    pub xdg_data: Option<PathBuf>,
}

impl UserDirs {
    pub fn from_env() -> Self {
        let abs = |name: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let home = abs(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_default();
        Self {
            home,
            xdg_config: abs("XDG_CONFIG_HOME"),
            xdg_data: abs("XDG_DATA_HOME"),
        }
    }

    pub fn with_home(home: impl Into<PathBuf>) -> Self {
        Self {
            home: home.into(),
            ..Self::default()
        }
    }

    pub fn is_known(&self) -> bool {
        !self.home.as_os_str().is_empty()
    }

    /// `$XDG_CONFIG_HOME` or `~/.config`.
    pub fn config(&self) -> PathBuf {
        self.xdg_config
            .clone()
            .unwrap_or_else(|| self.home.join(".config"))
    }

    /// `$XDG_DATA_HOME` or `~/.local/share`.
    pub fn data(&self) -> PathBuf {
        self.xdg_data
            .clone()
            .unwrap_or_else(|| self.home.join(".local").join("share"))
    }

    /// `~/.var/app/<id>`, the Flatpak sandbox of an app.
    pub fn flatpak(&self, app_id: &str) -> PathBuf {
        self.home.join(".var").join("app").join(app_id)
    }
}

/// One spelling per folder: links resolved, no trailing separator, which
/// libraryfolders.vdf can carry and which made one library read as two.
pub fn canonical_path(path: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf());
    // Rebuilding from components drops a trailing separator.
    resolved.components().collect()
}
