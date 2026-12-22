// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The Linux desktop entry and icons, and taking everything the app wrote back out.
//! Replaces src/UpscalerManager.App/Services/DesktopEntryService.cs.
//!
//! A Wayland compositor never receives an icon from the application: it takes the window's
//! app-id, looks up the matching `.desktop` file and uses the `Icon=` named there. Without
//! these files the app can only show a placeholder in the taskbar. The entry also makes the
//! app appear in the application menu, which is how it gets added to Steam as a non-Steam
//! game in the first place.
//!
//! * [`ensure_installed`] is best-effort and idempotent: it writes only what changed and never
//!   fails into startup (errors are logged). It points the entry at the binary that is running,
//!   so moving the app and starting it once fixes the launcher.
//! * [`uninstall_app_traces`] is the SOLXII promise, "remove it and nothing is left behind":
//!   the entry and icons always, and, when asked, caches, logs, settings and backups. The
//!   binary itself is the user's to delete (there is no installer).
//!
//! Nothing here runs on other platforms except [`app_data_traces`] / the data removal, which
//! are plain folder operations.

use crate::paths;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Must match the window app-id / WM_CLASS for the compositor to pair them.
pub const APP_ID: &str = "UpscalerManager";
/// Stable prefix of every icon name this app has installed.
pub const ICON_BASE: &str = "upscaler-manager";

/// What the app was called before. Its entry and icons are removed when the new ones are
/// written, otherwise a stale, broken launcher lingers in the menu.
const PREVIOUS_APP_ID: &str = "OptiscalerManager";
const PREVIOUS_ICON_NAME: &str = "optiscaler-manager";

/// Icon sizes shipped with the app (assets/icons).
pub const ICON_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];

static ICONS: [(u32, &[u8]); 7] = [
    (16, include_bytes!("../../../assets/icons/icon-16.png")),
    (24, include_bytes!("../../../assets/icons/icon-24.png")),
    (32, include_bytes!("../../../assets/icons/icon-32.png")),
    (48, include_bytes!("../../../assets/icons/icon-48.png")),
    (64, include_bytes!("../../../assets/icons/icon-64.png")),
    (128, include_bytes!("../../../assets/icons/icon-128.png")),
    (256, include_bytes!("../../../assets/icons/icon-256.png")),
];

/// The icon name written into the entry: the base plus the first 8 hex digits of a SHA-256 over
/// the embedded icons. Desktops cache icons by name (KDE keeps its own cache that no tool
/// here can refresh), so a changed picture must come with a changed name.
pub fn icon_name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| icon_name_for(&ICONS))
}

fn icon_name_for(icons: &[(u32, &[u8])]) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for (size, bytes) in icons {
        hash.update(size.to_le_bytes());
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    let digest = hash.finalize();
    let hex: String = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
    format!("{ICON_BASE}-{hex}")
}

/// True for `upscaler-manager.png` and `upscaler-manager-<8 hex>.png`, the names this app has
/// ever installed. Nothing else is ours to touch.
fn is_own_icon_file(file: &str) -> bool {
    let Some(stem) = file.strip_suffix(".png") else {
        return false;
    };
    if stem == ICON_BASE {
        return true;
    }
    stem.strip_prefix(ICON_BASE)
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|hex| {
            hex.len() == 8 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// Every icon file of this app under `data_home`, whatever version, current included.
fn own_icon_files(data_home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for size in ICON_SIZES {
        let dir = data_home.join(format!("icons/hicolor/{size}x{size}/apps"));
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut found: Vec<PathBuf> = rd
            .flatten()
            .filter(|e| {
                e.file_name().to_str().is_some_and(is_own_icon_file)
                    && e.file_type().is_ok_and(|t| t.is_file())
            })
            .map(|e| e.path())
            .collect();
        found.sort();
        out.extend(found);
    }
    out
}

/// `$XDG_DATA_HOME`, else `~/.local/share`; `None` when neither can be known.
pub fn data_home() -> Option<PathBuf> {
    let from_env = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    from_env("XDG_DATA_HOME").or_else(|| from_env("HOME").map(|h| h.join(".local/share")))
}

fn entry_path(data_home: &Path) -> PathBuf {
    data_home
        .join("applications")
        .join(format!("{APP_ID}.desktop"))
}

fn icon_path(data_home: &Path, size: u32, name: &str) -> PathBuf {
    data_home
        .join("icons/hicolor")
        .join(format!("{size}x{size}/apps/{name}.png"))
}

/// The text of the entry for a binary at `exe`.
pub fn entry_text(exe: &Path) -> String {
    // Exec fields quote with double quotes and escape backslashes (desktop spec); a literal
    // percent sign is doubled so it is not read as a field code.
    let exe = exe.to_string_lossy();
    let quoted = format!(
        "\"{}\"",
        exe.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
    );
    [
        "[Desktop Entry]",
        "Type=Application",
        "Name=Upscaler Manager",
        "GenericName=Upscaler manager",
        "Comment=Manage the upscalers in your games \u{2014} swap DLSS, FSR and XeSS DLLs, or install OptiScaler",
        &format!("Exec={quoted}"),
        &format!("Icon={}", icon_name()),
        "Terminal=false",
        "Categories=Utility;Game;",
        "Keywords=upscaler;DLSS;FSR;XeSS;OptiScaler;frame generation;",
        &format!("StartupWMClass={APP_ID}"),
        "",
    ]
    .join("\n")
}

/// What [`install_into`] changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct DesktopChange {
    pub entry_written: bool,
    pub icons_written: usize,
    pub previous_entry_removed: bool,
    /// Icons of an older version of the picture that were taken out.
    pub old_icons_removed: usize,
}

impl DesktopChange {
    pub fn changed(&self) -> bool {
        self.entry_written
            || self.icons_written > 0
            || self.previous_entry_removed
            || self.old_icons_removed > 0
    }
}

/// Writes the entry and icons under `data_home` for a binary at `exe`; only files whose
/// contents differ are touched, so the icon cache is not stirred on every launch.
pub fn install_into(data_home: &Path, exe: &Path) -> io::Result<DesktopChange> {
    let mut change = DesktopChange::default();

    for (size, bytes) in ICONS {
        let dest = icon_path(data_home, size, icon_name());
        if fs::read(&dest).is_ok_and(|have| have == bytes) {
            continue;
        }
        if let Some(dir) = dest.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&dest, bytes)?;
        change.icons_written += 1;
    }

    // Older names (the unversioned one and earlier hashes) would only keep a stale picture
    // around; the entry no longer points at them.
    let current: Vec<PathBuf> = ICON_SIZES
        .iter()
        .map(|&s| icon_path(data_home, s, icon_name()))
        .collect();
    for old in own_icon_files(data_home) {
        if !current.contains(&old) && fs::remove_file(&old).is_ok() {
            change.old_icons_removed += 1;
        }
    }

    let dest = entry_path(data_home);
    let text = entry_text(exe);
    if fs::read_to_string(&dest).ok().as_deref() != Some(text.as_str()) {
        if let Some(dir) = dest.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&dest, text)?;
        change.entry_written = true;
        crate::log!("[Desktop] Installed desktop entry: {}", dest.display());
    }

    change.previous_entry_removed = remove_previous(data_home);
    Ok(change)
}

/// Deletes the launcher and icons written under the app's previous name. Cosmetic tidy-up.
fn remove_previous(data_home: &Path) -> bool {
    let mut removed = false;
    let mut gone = |p: PathBuf| {
        if p.is_file() && fs::remove_file(&p).is_ok() {
            removed = true;
        }
    };
    gone(
        data_home
            .join("applications")
            .join(format!("{PREVIOUS_APP_ID}.desktop")),
    );
    for size in ICON_SIZES {
        gone(icon_path(data_home, size, PREVIOUS_ICON_NAME));
    }
    removed
}

/// Installs the entry for the running binary, on Linux. Best-effort: a missing taskbar icon
/// must never stop the app from starting, so failures are logged and returned as `None`.
pub fn ensure_installed() -> Option<DesktopChange> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let exe = std::env::current_exe().ok().filter(|p| p.is_file())?;
    let data_home = data_home()?;
    match install_into(&data_home, &exe) {
        Ok(change) => {
            if change.icons_written > 0 || change.old_icons_removed > 0 {
                refresh_icon_cache(&data_home);
            }
            Some(change)
        }
        Err(e) => {
            crate::log!("[Desktop] Could not install the desktop entry: {e}");
            None
        }
    }
}

/// Tells the desktop the icons on disk changed. GNOME and KDE read the theme through a cache,
/// so a changed icon would keep showing the old image until the next login. Every step is
/// best-effort and runs off the caller's thread; none of the tools is guaranteed to exist.
fn refresh_icon_cache(data_home: &Path) {
    let hicolor = data_home.join("icons/hicolor");
    // Some desktops only re-read when the theme directory's own timestamp moves.
    if let Ok(dir) = fs::File::open(&hicolor) {
        let _ = dir.set_modified(std::time::SystemTime::now());
    }
    std::thread::spawn(move || {
        // -t skips the index.theme check: a per-user hicolor directory rarely has one.
        let _ = std::process::Command::new("gtk-update-icon-cache")
            .args(["-t", "-f", "-q"])
            .arg(&hicolor)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        let _ = std::process::Command::new("xdg-desktop-menu")
            .arg("forceupdate")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        // KDE keeps its own menu and service cache; whichever rebuild tool exists is used.
        for tool in ["kbuildsycoca6", "kbuildsycoca5"] {
            let ran = std::process::Command::new(tool)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok();
            if ran {
                break;
            }
        }
    });
    crate::log!("[Desktop] Icons changed; asked the desktop to refresh its icon cache.");
}

/// True when the entry exists.
pub fn is_installed() -> bool {
    data_home().is_some_and(|d| entry_path(&d).is_file())
}

// ---------------------------------------------------------------------------------------
// Taking it all out
// ---------------------------------------------------------------------------------------

/// How much of the app's own data to remove besides the desktop entry and icons.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct RemoveOptions {
    /// `Cache/`: downloaded OptiScaler releases, covers, the DLL library, imported files.
    /// Downloads can be fetched again; imports (your own DLLs) cannot.
    pub caches: bool,
    /// `Logs/`.
    pub logs: bool,
    /// config.json, versions.json, the release lists and `Profiles/`.
    pub settings: bool,
    /// `Backups/`: the original files of games this app modified. Removing them while a game
    /// still has OptiScaler or a swapped DLL in it makes that game impossible to restore.
    pub backups: bool,
}

impl RemoveOptions {
    pub fn everything() -> Self {
        Self {
            caches: true,
            logs: true,
            settings: true,
            backups: true,
        }
    }
    pub fn any(&self) -> bool {
        self.caches || self.logs || self.settings || self.backups
    }
}

/// What a trace is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceKind {
    DesktopEntry,
    Icon,
    Caches,
    Logs,
    Settings,
    Backups,
}

/// One thing the app has written outside the game folders.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Trace {
    pub kind: TraceKind,
    pub path: PathBuf,
    pub bytes: u64,
}

/// What [`uninstall_app_traces`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct TraceReport {
    pub removed: Vec<Trace>,
    /// Plain-language reasons for what could not be removed.
    pub failed: Vec<String>,
}

fn size_of(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_dir() {
        fs::read_dir(path)
            .map(|rd| rd.flatten().map(|e| size_of(&e.path())).sum())
            .unwrap_or(0)
    } else {
        meta.len()
    }
}

/// The desktop entry and icons that exist under `data_home`, current and previous names.
pub fn desktop_traces_in(data_home: &Path) -> Vec<Trace> {
    let mut out = Vec::new();
    let mut add = |kind, path: PathBuf| {
        if path.is_file() {
            out.push(Trace {
                kind,
                bytes: size_of(&path),
                path,
            });
        }
    };
    add(TraceKind::DesktopEntry, entry_path(data_home));
    add(
        TraceKind::DesktopEntry,
        data_home
            .join("applications")
            .join(format!("{PREVIOUS_APP_ID}.desktop")),
    );
    for size in ICON_SIZES {
        add(
            TraceKind::Icon,
            icon_path(data_home, size, PREVIOUS_ICON_NAME),
        );
    }
    for path in own_icon_files(data_home) {
        add(TraceKind::Icon, path);
    }
    out
}

/// The parts of the app-data folder `options` selects, that exist.
pub fn app_data_traces(root: &Path, options: &RemoveOptions) -> Vec<Trace> {
    let mut out = Vec::new();
    let mut add = |kind, path: PathBuf| {
        if fs::symlink_metadata(&path).is_ok() {
            out.push(Trace {
                kind,
                bytes: size_of(&path),
                path,
            });
        }
    };
    if options.caches {
        add(TraceKind::Caches, root.join("Cache"));
    }
    if options.logs {
        add(TraceKind::Logs, root.join("Logs"));
    }
    if options.backups {
        add(TraceKind::Backups, root.join("Backups"));
    }
    if options.settings {
        // Everything else the app keeps in its folder, by exclusion, so files a newer
        // version added are not left behind.
        let kept = ["Cache", "Logs", "Backups"];
        if let Ok(rd) = fs::read_dir(root) {
            let mut rest: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .is_some_and(|n| !kept.iter().any(|k| n.to_string_lossy() == *k))
                })
                .collect();
            rest.sort();
            for p in rest {
                add(TraceKind::Settings, p);
            }
        }
    }
    out
}

/// Everything [`uninstall_app_traces`] would remove, without removing it (for the
/// confirmation).
pub fn plan_app_traces(options: &RemoveOptions) -> Vec<Trace> {
    plan_app_traces_in(data_home().as_deref(), &paths::root(), options)
}

/// [`plan_app_traces`] over given folders.
pub fn plan_app_traces_in(
    data_home: Option<&Path>,
    root: &Path,
    options: &RemoveOptions,
) -> Vec<Trace> {
    let mut out = data_home.map(desktop_traces_in).unwrap_or_default();
    out.extend(app_data_traces(root, options));
    out
}

/// Removes the desktop entry and icons, and the parts of the app's data `options` selects.
/// Without options it is just the entry and icons. The app-data folder itself goes once it
/// is empty. The running binary is left alone.
pub fn uninstall_app_traces(options: &RemoveOptions) -> TraceReport {
    uninstall_app_traces_in(data_home().as_deref(), &paths::root(), options)
}

/// [`uninstall_app_traces`] over given folders.
pub fn uninstall_app_traces_in(
    data_home: Option<&Path>,
    root: &Path,
    options: &RemoveOptions,
) -> TraceReport {
    let mut report = TraceReport::default();
    let mut traces = plan_app_traces_in(data_home, root, options);
    if options.backups {
        let needed = games_needing_backups(root);
        if !needed.is_empty() {
            traces.retain(|t| t.kind != TraceKind::Backups);
            report.failed.push(backups_needed_message(&needed));
        }
    }
    for trace in traces {
        let result = if trace.path.is_dir() {
            fs::remove_dir_all(&trace.path)
        } else {
            fs::remove_file(&trace.path)
        };
        match result {
            Ok(()) => {
                crate::log!("[Desktop] Removed {}", trace.path.display());
                report.removed.push(trace);
            }
            Err(e) => report.failed.push(format!("{}: {e}", trace.path.display())),
        }
    }

    // Empty icon folders this app made are tidied too; folders other apps use are not empty.
    if let Some(home) = data_home {
        for size in ICON_SIZES {
            prune_empty(&home.join(format!("icons/hicolor/{size}x{size}/apps")));
            prune_empty(&home.join(format!("icons/hicolor/{size}x{size}")));
        }
        if report
            .removed
            .iter()
            .any(|t| matches!(t.kind, TraceKind::Icon))
        {
            refresh_icon_cache(home);
        }
    }
    // The data folder goes when nothing is left in it.
    if options.any() {
        prune_empty(root);
    }
    report
}

/// Why the backups are not deleted, naming the games.
pub fn backups_needed_message(games: &[String]) -> String {
    format!(
        "Backups are kept: they hold, or may hold, original files of {}. Run 'remove' or \
         'unswap' for those games first, or delete their backups in Settings > Storage.",
        games.join(", ")
    )
}

/// The games whose original files are, or may be, only in the app's backups.
pub fn games_needing_backups(root: &Path) -> Vec<String> {
    crate::storage::StorageInventory::with_root(root.to_path_buf(), Vec::new())
        .needed_backups()
        .into_iter()
        .map(|i| i.label)
        .collect()
}

fn prune_empty(dir: &Path) {
    if fs::read_dir(dir).is_ok_and(|mut rd| rd.next().is_none()) {
        let _ = fs::remove_dir(dir);
    }
}

/// Opens a folder or a web page with whatever the system uses for it (`xdg-open`,
/// `explorer`, `open`). Only ever called from a button the user pressed. Does not wait.
pub fn open_with_system(target: &str) -> io::Result<()> {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program)
        .arg(target)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exe(dir: &Path) -> PathBuf {
        let p = dir.join("bin dir").join("upscaler-manager");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, "x").unwrap();
        p
    }

    #[test]
    fn the_entry_points_at_the_running_binary_and_quotes_it() {
        let text = entry_text(Path::new("/opt/my apps/\"um\"/upscaler-manager"));
        assert!(text.contains("Exec=\"/opt/my apps/\\\"um\\\"/upscaler-manager\"\n"));
        assert!(text.contains(&format!("Icon={}\n", icon_name())));
        assert!(text.contains("StartupWMClass=UpscalerManager\n"));
        assert!(text.ends_with('\n'));
    }

    #[test]
    #[cfg(unix)] // desktop entries are a Linux thing
    fn a_first_install_writes_the_entry_and_every_icon_and_a_second_changes_nothing() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("share");
        let exe = exe(d.path());
        let first = install_into(&home, &exe).unwrap();
        assert!(first.entry_written);
        assert_eq!(first.icons_written, 7);
        for size in ICON_SIZES {
            let png = fs::read(icon_path(&home, size, icon_name())).unwrap();
            assert_eq!(&png[..4], b"\x89PNG");
        }
        assert!(
            fs::read_to_string(entry_path(&home))
                .unwrap()
                .contains(exe.to_str().unwrap())
        );
        assert!(!install_into(&home, &exe).unwrap().changed());
    }

    #[test]
    fn the_icon_name_follows_the_icon_bytes() {
        let name = icon_name();
        let hex = name.strip_prefix("upscaler-manager-").unwrap();
        assert_eq!(hex.len(), 8);
        assert!(
            hex.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        assert_eq!(name, icon_name_for(&ICONS));
        let mut other = ICONS;
        other[0].1 = b"different";
        assert_ne!(name, icon_name_for(&other));
    }

    #[test]
    fn older_versions_of_the_icon_are_replaced_and_other_files_left_alone() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("share");
        let old = icon_path(&home, 48, ICON_BASE);
        let hashed = icon_path(&home, 48, "upscaler-manager-deadbeef");
        let extra = icon_path(&home, 48, "upscaler-manager-extra");
        let other = icon_path(&home, 48, "other");
        for p in [&old, &hashed, &extra, &other] {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "old").unwrap();
        }
        let change = install_into(&home, &exe(d.path())).unwrap();
        assert_eq!(change.old_icons_removed, 2);
        assert!(!old.exists() && !hashed.exists());
        assert!(extra.is_file() && other.is_file());
        assert!(icon_path(&home, 48, icon_name()).is_file());
        assert!(!install_into(&home, &exe(d.path())).unwrap().changed());
    }

    #[test]
    fn the_traces_list_current_and_older_icons_but_not_lookalikes() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("share");
        install_into(&home, &exe(d.path())).unwrap();
        let old = icon_path(&home, 32, ICON_BASE);
        let hashed = icon_path(&home, 32, "upscaler-manager-deadbeef");
        let extra = icon_path(&home, 32, "upscaler-manager-extra");
        for p in [&old, &hashed, &extra] {
            fs::write(p, "x").unwrap();
        }
        let icons: Vec<PathBuf> = desktop_traces_in(&home)
            .into_iter()
            .filter(|t| t.kind == TraceKind::Icon)
            .map(|t| t.path)
            .collect();
        assert_eq!(icons.len(), 9);
        assert!(icons.contains(&old) && icons.contains(&hashed));
        assert!(icons.contains(&icon_path(&home, 32, icon_name())));
        assert!(!icons.contains(&extra));
    }

    #[test]
    fn moving_the_binary_rewrites_only_the_entry() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("share");
        install_into(&home, &exe(d.path())).unwrap();
        let moved = d.path().join("elsewhere");
        let change = install_into(&home, &moved).unwrap();
        assert!(change.entry_written && change.icons_written == 0);
    }

    #[test]
    fn the_previous_names_entry_and_icons_are_removed() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("share");
        let old_entry = home.join("applications/OptiscalerManager.desktop");
        let old_icon = icon_path(&home, 48, PREVIOUS_ICON_NAME);
        for p in [&old_entry, &old_icon] {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "old").unwrap();
        }
        let change = install_into(&home, &exe(d.path())).unwrap();
        assert!(change.previous_entry_removed);
        assert!(!old_entry.exists() && !old_icon.exists());
    }

    #[test]
    fn removing_the_app_takes_the_entry_and_icons_and_leaves_other_apps_alone() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("share");
        let root = d.path().join("config/UpscalerManager");
        fs::create_dir_all(root.join("Cache")).unwrap();
        fs::write(root.join("Cache/a"), "1234").unwrap();
        fs::write(root.join("config.json"), "{}").unwrap();
        install_into(&home, &exe(d.path())).unwrap();
        let other = icon_path(&home, 48, "someone-else");
        fs::write(&other, "other").unwrap();
        let other_entry = home.join("applications/other.desktop");
        fs::write(&other_entry, "other").unwrap();

        let report = uninstall_app_traces_in(Some(&home), &root, &RemoveOptions::default());
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(report.removed.len(), 8); // entry + 7 icons
        assert!(!entry_path(&home).exists());
        assert!(!icon_path(&home, 16, icon_name()).exists());
        assert!(other.is_file() && other_entry.is_file());
        // Data untouched without being asked.
        assert!(root.join("config.json").is_file() && root.join("Cache/a").is_file());
        // A size folder another app uses stays; ones only this app used are pruned.
        assert!(!home.join("icons/hicolor/16x16").exists());
        assert!(home.join("icons/hicolor/48x48/apps").is_dir());
    }

    #[test]
    fn data_is_removed_only_in_the_parts_asked_for() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("UpscalerManager");
        for (p, c) in [
            ("Cache/x/y", "12345"),
            ("Logs/upscaler-manager.log", "log"),
            ("Backups/g/swaps.json", r#"{ "Files": [] }"#),
            ("config.json", "{}"),
            ("Profiles/custom/a.json", "{}"),
        ] {
            let p = root.join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, c).unwrap();
        }
        let plan = plan_app_traces_in(
            None,
            &root,
            &RemoveOptions {
                caches: true,
                logs: true,
                ..Default::default()
            },
        );
        assert_eq!(
            plan.iter().map(|t| t.kind).collect::<Vec<_>>(),
            [TraceKind::Caches, TraceKind::Logs]
        );
        assert_eq!(plan[0].bytes, 5);

        let r = uninstall_app_traces_in(
            None,
            &root,
            &RemoveOptions {
                caches: true,
                logs: true,
                ..Default::default()
            },
        );
        assert_eq!(r.removed.len(), 2);
        assert!(root.join("Backups/g/swaps.json").is_file() && root.join("config.json").is_file());
        assert!(!root.join("Cache").exists());

        // Settings leave the backups; the folder stays while they are in it.
        uninstall_app_traces_in(
            None,
            &root,
            &RemoveOptions {
                settings: true,
                ..Default::default()
            },
        );
        assert!(!root.join("config.json").exists() && !root.join("Profiles").exists());
        assert!(root.join("Backups/g/swaps.json").is_file());

        // Everything: the data folder itself is gone.
        uninstall_app_traces_in(None, &root, &RemoveOptions::everything());
        assert!(!root.exists());
    }

    #[test]
    fn backups_a_game_depends_on_are_not_removed() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("UpscalerManager");
        let record = root.join("Backups/g/swaps.json");
        fs::create_dir_all(record.parent().unwrap()).unwrap();
        fs::write(
            &record,
            r#"{ "GameName": "Elden Ring", "Files": [ { "FileName": "nvngx_dlss.dll" } ] }"#,
        )
        .unwrap();
        fs::create_dir_all(root.join("Cache")).unwrap();

        assert_eq!(games_needing_backups(&root), ["Elden Ring"]);
        let report = uninstall_app_traces_in(None, &root, &RemoveOptions::everything());
        assert!(record.is_file(), "the backup stays");
        assert!(!root.join("Cache").exists());
        assert!(
            report.failed[0].contains("Elden Ring"),
            "{:?}",
            report.failed
        );
    }

    #[test]
    fn nothing_to_remove_is_not_an_error() {
        let d = tempfile::tempdir().unwrap();
        let r = uninstall_app_traces_in(
            Some(&d.path().join("share")),
            &d.path().join("nope"),
            &RemoveOptions::everything(),
        );
        assert!(r.removed.is_empty() && r.failed.is_empty());
    }
}
