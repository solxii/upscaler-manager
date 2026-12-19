// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/AppDataPaths.cs: where the app keeps everything it owns.
//!
//! The folder is `<config dir>/UpscalerManager`: `$XDG_CONFIG_HOME` (when set and
//! absolute) or `~/.config` on Linux, `%APPDATA%` on Windows - the same place .NET's
//! `SpecialFolder.ApplicationData` resolves to. `Backups/` holds the only copy of every
//! modded game's original files, so a folder renamed by an app rename is moved into
//! place (`migrate_if_needed`) before anything reads from it.

use crate::log;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// The current app-data folder name.
pub const FOLDER_NAME: &str = "UpscalerManager";

/// Folder names this app used previously, newest first.
pub const PREVIOUS_FOLDER_NAMES: &[&str] = &[
    "OptiscalerManager", // the app was called OptiScaler Manager until v0.19.0
];

static ROOT_OVERRIDE: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Redirects the app-data root (tests); `None` clears it. Returns the previous value.
/// Process-wide: tests that use it should hold a [`ScopedAppData`], which serializes
/// them.
pub fn set_root_override(root: Option<PathBuf>) -> Option<PathBuf> {
    let mut guard = ROOT_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner());
    std::mem::replace(&mut *guard, root)
}

fn root_override() -> Option<PathBuf> {
    let guard = ROOT_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner());
    guard.clone().filter(|p| !p.as_os_str().is_empty())
}

/// The app-data root. Performs the one-time migration if an older folder still holds
/// the data.
pub fn root() -> PathBuf {
    if let Some(overridden) = root_override() {
        return overridden;
    }
    let base = base_directory();
    let root = base.join(FOLDER_NAME);
    migrate_if_needed(&base, &root, PREVIOUS_FOLDER_NAMES);
    root
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

/// The per-user configuration directory, never relative: an empty base would turn
/// every path below into one relative to wherever the app was launched from.
fn base_directory() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(appdata) = env_path("APPDATA") {
            return appdata;
        }
    }
    base_directory_from(
        env_path("XDG_CONFIG_HOME"),
        env_path(if cfg!(windows) { "USERPROFILE" } else { "HOME" }),
    )
}

fn base_directory_from(xdg: Option<PathBuf>, home: Option<PathBuf>) -> PathBuf {
    if let Some(xdg) = xdg.filter(|p| p.is_absolute()) {
        return xdg;
    }
    match home {
        Some(home) => home.join(".config"),
        None => std::env::temp_dir().join(".config"),
    }
}

/// Downloaded components and imported files.
pub fn cache() -> PathBuf {
    root().join("Cache")
}

/// Per-game original files, keyed by a slug of the game directory.
pub fn backups() -> PathBuf {
    root().join("Backups")
}

/// Built-in and user-authored OptiScaler.ini profiles.
pub fn profiles() -> PathBuf {
    root().join("Profiles")
}

/// config.json inside the root.
pub fn config_file() -> PathBuf {
    root().join("config.json")
}

/// True when the directory exists and holds anything at all. Unreadable counts as
/// content: leave it alone rather than move onto it.
fn has_content(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    match std::fs::read_dir(path) {
        Ok(mut entries) => entries.next().is_some(),
        Err(_) => true,
    }
}

/// Moves the app-data folder over from a previous product name. Only runs when the
/// current folder is missing or empty, so it can neither merge two sets of state nor
/// overwrite anything. The newest previous name that exists wins; the others are left
/// untouched. Never fatal: a failed move is logged and the old folder stays put.
pub fn migrate_if_needed(app_data: &Path, root: &Path, previous_names: &[&str]) {
    // Not memoised on purpose, and an *empty* new folder does not count as migrated:
    // services create their directories on construction, so it can exist while
    // holding nothing, and the real data would be stranded under the old name.
    if previous_names.is_empty() || has_content(root) {
        return;
    }
    for previous in previous_names {
        let old = app_data.join(previous);
        if !old.is_dir() {
            continue;
        }
        let moved = (|| {
            // rename refuses a non-empty target on some platforms; clear the empty shell.
            if root.is_dir() {
                std::fs::remove_dir(root)?;
            }
            std::fs::rename(&old, root)
        })();
        match moved {
            Ok(()) => log!(
                "[AppData] Moved '{previous}' to '{FOLDER_NAME}' \u{2014} settings, caches and backups carried over."
            ),
            Err(e) => log!(
                "[AppData] Could not move '{previous}' to '{FOLDER_NAME}': {e}. The previous data is still at '{}'.",
                old.display()
            ),
        }
        return;
    }
}

/// Points the app-data root at a scratch folder for its lifetime and removes it after.
/// Holds a process-wide lock so tests using it run one after another (the override is
/// global). Intended for tests, in this crate and others.
pub struct ScopedAppData {
    root: PathBuf,
    scratch: PathBuf,
    previous: Option<PathBuf>,
    _guard: MutexGuard<'static, ()>,
}

static SCOPE_LOCK: Mutex<()> = Mutex::new(());

impl ScopedAppData {
    pub fn new() -> Self {
        let guard = SCOPE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let scratch =
            std::env::temp_dir().join(format!("um_appdata_{}_{unique}", std::process::id()));
        let root = scratch.join(FOLDER_NAME);
        let _ = std::fs::create_dir_all(&scratch);
        let previous = set_root_override(Some(root.clone()));
        Self {
            root,
            scratch,
            previous,
            _guard: guard,
        }
    }

    /// The redirected app-data root (not created until something writes there).
    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl Default for ScopedAppData {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ScopedAppData {
    fn drop(&mut self) {
        set_root_override(self.previous.take());
        let _ = std::fs::remove_dir_all(&self.scratch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Fixture(tempfile::TempDir);

    impl Fixture {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }
        fn app_data(&self) -> &Path {
            self.0.path()
        }
        fn old(&self, name: &str) -> PathBuf {
            self.app_data().join(name)
        }
        fn new_root(&self) -> PathBuf {
            self.app_data().join("NewName")
        }
        fn seed_old_install(&self, folder: &str, marker: &str) {
            let backup = self.old(folder).join("Backups/some_game_1a2b3c4d/files");
            fs::create_dir_all(&backup).unwrap();
            fs::write(backup.join("nvngx_dlss.dll"), marker).unwrap();
            fs::create_dir_all(self.old(folder).join("Cache")).unwrap();
            fs::write(self.old(folder).join("config.json"), "{}").unwrap();
        }
    }

    const DLL: &str = "Backups/some_game_1a2b3c4d/files/nvngx_dlss.dll";

    #[test]
    fn the_migration_is_armed_with_the_name_the_app_used_before() {
        let f = Fixture::new();
        f.seed_old_install("OptiscalerManager", "original bytes");
        let root = f.app_data().join(FOLDER_NAME);

        migrate_if_needed(f.app_data(), &root, PREVIOUS_FOLDER_NAMES);

        assert!(root.join("Backups").is_dir());
        assert!(!f.old("OptiscalerManager").exists());
    }

    #[test]
    fn the_app_data_root_can_be_redirected_on_any_platform() {
        let scope = ScopedAppData::new();
        let scratch = scope.root().join("redirected");
        set_root_override(Some(scratch.clone()));
        assert_eq!(root(), scratch);
        assert_eq!(cache(), scratch.join("Cache"));
        assert_eq!(backups(), scratch.join("Backups"));
        assert_eq!(profiles(), scratch.join("Profiles"));
        assert_eq!(config_file(), scratch.join("config.json"));
    }

    #[test]
    fn with_no_override_the_root_sits_under_the_users_config_directory() {
        let _scope = ScopedAppData::new();
        set_root_override(None);
        let r = root();
        assert!(r.ends_with(FOLDER_NAME));
        assert!(r.is_absolute());
    }

    #[test]
    fn base_directory_follows_xdg_then_home() {
        let xdg = PathBuf::from(if cfg!(windows) { "C:\\cfg" } else { "/cfg" });
        let home = PathBuf::from(if cfg!(windows) { "C:\\home" } else { "/home/u" });
        assert_eq!(
            base_directory_from(Some(xdg.clone()), Some(home.clone())),
            xdg
        );
        // A relative XDG_CONFIG_HOME is ignored, as the XDG spec says.
        assert_eq!(
            base_directory_from(Some("relative".into()), Some(home.clone())),
            home.join(".config")
        );
        assert_eq!(
            base_directory_from(None, Some(home.clone())),
            home.join(".config")
        );
        let fallback = base_directory_from(None, None);
        assert!(fallback.is_absolute());
        assert!(fallback.ends_with(".config"));
    }

    #[test]
    fn the_app_is_no_longer_named_after_optiscaler() {
        assert_eq!(FOLDER_NAME, "UpscalerManager");
    }

    #[test]
    fn the_old_folder_is_moved_across_with_its_backups() {
        let f = Fixture::new();
        f.seed_old_install("OldName", "original bytes");

        migrate_if_needed(f.app_data(), &f.new_root(), &["OldName"]);

        assert!(!f.old("OldName").exists());
        assert_eq!(
            fs::read_to_string(f.new_root().join(DLL)).unwrap(),
            "original bytes"
        );
        assert!(f.new_root().join("config.json").is_file());
    }

    #[test]
    fn an_existing_new_folder_is_never_overwritten() {
        let f = Fixture::new();
        f.seed_old_install("OldName", "the old one");
        fs::create_dir_all(f.new_root()).unwrap();
        fs::write(f.new_root().join("config.json"), "the new one").unwrap();

        migrate_if_needed(f.app_data(), &f.new_root(), &["OldName"]);

        assert_eq!(
            fs::read_to_string(f.new_root().join("config.json")).unwrap(),
            "the new one"
        );
        assert!(f.old("OldName").is_dir());
    }

    #[test]
    fn an_empty_new_folder_does_not_block_the_migration() {
        let f = Fixture::new();
        f.seed_old_install("OldName", "data");
        fs::create_dir_all(f.new_root()).unwrap();

        migrate_if_needed(f.app_data(), &f.new_root(), &["OldName"]);

        assert_eq!(fs::read_to_string(f.new_root().join(DLL)).unwrap(), "data");
    }

    #[test]
    fn the_newest_previous_name_wins() {
        let f = Fixture::new();
        f.seed_old_install("Newer", "newer");
        f.seed_old_install("Older", "older");

        migrate_if_needed(f.app_data(), &f.new_root(), &["Newer", "Older"]);

        assert_eq!(fs::read_to_string(f.new_root().join(DLL)).unwrap(), "newer");
        assert!(f.old("Older").is_dir()); // untouched, not deleted
    }

    #[test]
    fn nothing_happens_when_there_is_no_previous_install() {
        let f = Fixture::new();
        migrate_if_needed(f.app_data(), &f.new_root(), &["OldName"]);
        assert!(!f.new_root().exists());
    }

    #[test]
    fn with_no_previous_names_configured_it_is_a_no_op() {
        let f = Fixture::new();
        f.seed_old_install("OldName", "data");
        migrate_if_needed(f.app_data(), &f.new_root(), &[]);
        assert!(f.old("OldName").is_dir());
        assert!(!f.new_root().exists());
    }

    /// The point of the whole exercise: a backup taken under the old product name must
    /// still be found at the same relative place after the folder is renamed.
    #[test]
    fn a_backup_made_before_the_rename_is_still_there_after_it() {
        let f = Fixture::new();
        let current = f.app_data().join(FOLDER_NAME);
        let backup = current.join("Backups/game_1/files");
        fs::create_dir_all(&backup).unwrap();
        fs::write(backup.join("nvngx_dlss.dll"), "the game's own dll").unwrap();

        let under_old_name = f.old("PreviousProductName");
        fs::rename(&current, &under_old_name).unwrap();
        assert!(!current.exists());

        migrate_if_needed(f.app_data(), &current, &["PreviousProductName"]);

        assert_eq!(
            fs::read_to_string(current.join("Backups/game_1/files/nvngx_dlss.dll")).unwrap(),
            "the game's own dll"
        );
    }
}
