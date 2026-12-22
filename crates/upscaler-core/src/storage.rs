// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/StorageInventoryService.cs: everything the app has stored on disk,
//! how big it is, and which of it may be removed.
//!
//! Nothing here prunes itself: every version ever fetched is kept, so this is what a
//! Storage screen (or a command line) reads to let the user reclaim space deliberately.
//!
//! Safety beyond the C# code: [`StorageInventory::delete`] only removes things inside the
//! app's own data folder, and re-checks a backup's standing at delete time, so a stale
//! listing cannot remove the original of a game that has been swapped since.

use crate::models::{AppConfiguration, Fsr4SwapManifest, InstallationManifest, SwapManifest, json};
use crate::paths;
use serde::Serialize;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// How safe an item is to delete. The tiers decide whether a delete button is offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageTier {
    /// Downloaded for you and downloadable again, usually.
    Downloaded,
    /// A file the user supplied. We hold the only copy.
    UserImport,
    /// A backup no game is relying on any more. Free to reclaim.
    SpentBackup,
    /// A backup that may still be a game's only copy of its files, but the app cannot
    /// tell: the game folder is not there, or the record is missing or unreadable. Never
    /// part of a bulk clean-up; deleted one at a time, after the user was told what is lost.
    KeptBackup,
    /// The original files of a game that still has OptiScaler (or a swap) in it. Deleting
    /// this strands the game in its modified state.
    LiveBackup,
}

/// One deletable thing in the app's storage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StorageItem {
    pub tier: StorageTier,
    pub group: String,
    pub label: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub note: Option<String>,
    pub game_directory: Option<String>,
    /// True for a live backup that is live only because of swapped DLLs.
    pub swaps_only: bool,
}

impl StorageItem {
    fn new(
        tier: StorageTier,
        group: &str,
        label: impl Into<String>,
        path: PathBuf,
        bytes: u64,
    ) -> Self {
        Self {
            tier,
            group: group.to_string(),
            label: label.into(),
            path,
            bytes,
            note: None,
            game_directory: None,
            swaps_only: false,
        }
    }

    fn with_note(mut self, note: &str) -> Self {
        self.note = Some(note.to_string());
        self
    }

    /// Everything except a live backup, which has to be reverted first. A kept backup
    /// ([`StorageTier::KeptBackup`]) needs the user's explicit agreement as well.
    pub fn can_delete(&self) -> bool {
        self.tier != StorageTier::LiveBackup
    }
}

/// Component folders that hold one subdirectory per downloaded version.
const VERSIONED_COMPONENTS: &[(&str, &str)] = &[
    ("OptiScaler", "OptiScaler"),
    ("Extras", "FSR 4 INT8 (Extras)"),
    ("OptiPatcher", "OptiPatcher"),
    ("Fakenvapi", "fakenvapi"),
    ("NukemFG", "Nukem frame generation"),
    ("AmdDriverFiles", "AMD driver FSR 4 files"),
];

/// Subdirectories of Cache/OptiScaler that are not versions.
const NOT_VERSION_FOLDERS: &[&str] = &["D3D12_Optiscaler", "DlssOverrides", "Licenses"];

/// Folder names that identify a build layout rather than a game. OptiScaler is often
/// installed into a nested engine folder, so a recorded directory frequently ends in
/// "Win64".
const BUILD_FOLDER_NAMES: &[&str] = &[
    "bin", "bin64", "binaries", "win64", "wingdk", "x64", "x86", "retail", "shipping", "game",
    "engine", "build", "release", "debug",
];

/// Takes stock of everything the app has written to disk.
pub struct StorageInventory {
    base_dir: PathBuf,
    cache_dir: PathBuf,
    custom_versions: Vec<String>,
}

impl StorageInventory {
    /// Over the app-data folder.
    pub fn new(config: &AppConfiguration) -> Self {
        Self::with_root(paths::root(), config.custom_opti_scaler_versions.clone())
    }

    /// Over any app-data root (`Cache/` and `Backups/` below it).
    pub fn with_root(root: PathBuf, custom_optiscaler_versions: Vec<String>) -> Self {
        Self {
            cache_dir: root.join("Cache"),
            base_dir: root,
            custom_versions: custom_optiscaler_versions,
        }
    }

    pub fn scan(&self) -> Vec<StorageItem> {
        let mut items = Vec::new();
        self.scan_downloaded_components(&mut items);
        self.scan_cover_art(&mut items);
        self.scan_swap_library(&mut items);
        self.scan_repository_index(&mut items);
        self.scan_user_imports(&mut items);
        self.scan_backups(&mut items);
        items
    }

    fn scan_downloaded_components(&self, items: &mut Vec<StorageItem>) {
        for (folder, group) in VERSIONED_COMPONENTS {
            for dir in subdirectories(&self.cache_dir.join(folder)) {
                let name = file_name_of(&dir);
                if *folder == "OptiScaler"
                    && NOT_VERSION_FOLDERS
                        .iter()
                        .any(|n| n.eq_ignore_ascii_case(&name))
                {
                    continue;
                }
                // A version imported by hand lives in the same folder but cannot be
                // downloaded again, so it belongs with the user's other imports.
                let imported = *folder == "OptiScaler"
                    && self
                        .custom_versions
                        .iter()
                        .any(|v| v.eq_ignore_ascii_case(&name));
                let bytes = directory_size(&dir);
                items.push(if imported {
                    StorageItem::new(
                        StorageTier::UserImport,
                        "Imported OptiScaler builds",
                        name,
                        dir,
                        bytes,
                    )
                } else {
                    StorageItem::new(StorageTier::Downloaded, group, name, dir, bytes)
                });
            }
        }
    }

    /// Cover images: downloaded, so re-obtainable, but disk the user did not ask for.
    fn scan_cover_art(&self, items: &mut Vec<StorageItem>) {
        let dir = self.cache_dir.join("Covers");
        let files = files_in(&dir);
        if files.is_empty() {
            return;
        }
        // One row for the lot: individual covers are meaningless to pick between.
        let bytes: u64 = files.iter().map(|f| file_size(f)).sum();
        let label = if files.len() == 1 {
            "1 cover".to_string()
        } else {
            format!("{} covers", files.len())
        };
        items.push(
            StorageItem::new(StorageTier::Downloaded, "Cover images", label, dir, bytes)
                .with_note("Re-downloaded automatically when a game is next scanned."),
        );
    }

    /// The cached index of the DLSS Swapper archive: re-fetched when a picker is opened.
    fn scan_repository_index(&self, items: &mut Vec<StorageItem>) {
        let dir = self.cache_dir.join("DllRepository");
        let files = files_in(&dir);
        if files.is_empty() {
            return;
        }
        let bytes: u64 = files.iter().map(|f| file_size(f)).sum();
        items.push(
            StorageItem::new(
                StorageTier::Downloaded,
                "DLL archive index",
                "DLSS Swapper build list",
                dir,
                bytes,
            )
            .with_note("Re-fetched the next time a swap picker is opened."),
        );
    }

    /// The swap library: builds harvested out of the user's games, or imported by hand.
    /// Grouped with imports because nothing can fetch these back.
    fn scan_swap_library(&self, items: &mut Vec<StorageItem>) {
        let root = self.cache_dir.join("SwapLibrary");
        let mut dll_dirs = subdirectories(&root);
        dll_dirs.sort_by_key(|d| d.to_string_lossy().to_lowercase());
        for dll_dir in dll_dirs {
            let dll_name = file_name_of(&dll_dir);
            for version_dir in subdirectories(&dll_dir) {
                let bytes = directory_size(&version_dir);
                items.push(
                    StorageItem::new(
                        StorageTier::UserImport,
                        "Swappable DLL builds",
                        format!("{dll_name}  {}", file_name_of(&version_dir)),
                        version_dir,
                        bytes,
                    )
                    .with_note("Harvested from one of your games, or imported. Nothing can download it back."),
                );
            }
        }
    }

    fn scan_user_imports(&self, items: &mut Vec<StorageItem>) {
        let dll_dir = self.cache_dir.join("CustomDlls");
        for file in files_in(&dll_dir) {
            if file
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
            {
                let bytes = file_size(&file);
                items.push(StorageItem::new(
                    StorageTier::UserImport,
                    "Custom DLLs",
                    file_name_of(&file),
                    file,
                    bytes,
                ));
            }
        }
        for (folder, group) in [
            ("CustomFsr4", "Imported FSR 4 DLLs"),
            ("CustomFsrSdk", "Imported FSR SDK packages"),
        ] {
            for dir in subdirectories(&self.cache_dir.join(folder)) {
                let bytes = directory_size(&dir);
                items.push(StorageItem::new(
                    StorageTier::UserImport,
                    group,
                    file_name_of(&dir),
                    dir,
                    bytes,
                ));
            }
        }
    }

    /// Backups, split by whether anything still depends on them.
    fn scan_backups(&self, items: &mut Vec<StorageItem>) {
        for dir in subdirectories(&self.base_dir.join("Backups")) {
            items.push(Self::backup_item(dir));
        }
    }

    /// The backups a game depends on, or may: live ones and those the app cannot tell
    /// about. Deleting the app's data while there are any would lose game files.
    pub fn needed_backups(&self) -> Vec<StorageItem> {
        let mut items = Vec::new();
        self.scan_backups(&mut items);
        items.retain(|i| matches!(i.tier, StorageTier::LiveBackup | StorageTier::KeptBackup));
        items
    }

    fn backup_item(dir: PathBuf) -> StorageItem {
        let manifest = load_manifest(&dir);
        // Swaps and the FSR 4 set keep their own records, and write no install manifest.
        let swaps: SwapRecord = read_record(&dir.join("swaps.json"), |m: SwapManifest| {
            let dir = m.files.iter().find_map(|f| {
                Some(f.installed_in_directory.clone())
                    .filter(|d| !d.is_empty())
                    .or_else(|| f.copies.first().map(|c| c.directory.clone()))
            });
            (m.game_name, dir, m.files.is_empty())
        });
        let fsr4: SwapRecord = read_record(&dir.join("fsr4swap.json"), |m: Fsr4SwapManifest| {
            let dir = m.files.first().map(|f| f.directory.clone());
            (m.game_name, dir, m.files.is_empty())
        });
        let records = [swaps, fsr4];
        let swapped = records.iter().any(SwapRecord::in_use);

        let game_dir = manifest
            .as_ref()
            .and_then(|m| m.installed_game_directory.clone())
            .or_else(|| records.iter().find_map(|r| r.directory.clone()))
            .filter(|d| !d.is_empty());
        let label = records
            .iter()
            .filter(|r| r.in_use())
            .find_map(|r| r.game_name.clone())
            .or_else(|| game_dir.as_deref().map(describe_game))
            .unwrap_or_else(|| file_name_of(&dir));
        let size = directory_size(&dir);
        let item = |tier, note: &str| {
            let mut item =
                StorageItem::new(tier, "Backups", label.clone(), dir.clone(), size).with_note(note);
            item.game_directory = game_dir.clone();
            item
        };

        let folder = game_dir.as_deref().map(Path::new);
        let committed = manifest
            .as_ref()
            .is_some_and(|m| m.operation_status.eq_ignore_ascii_case("committed"));
        // Still installed? Then Remove needs these files. The committed manifest just
        // read is the authority; re-deriving its location from the game path could
        // disagree with the folder being looked at.
        let installed = committed
            && manifest
                .as_ref()
                .and_then(|m| m.installed_game_directory.as_deref())
                .is_some_and(game_still_has_optiscaler);

        if swapped {
            let note = if records.iter().any(|r| r.unreadable) {
                "The record of swapped DLLs here can't be read, so these files are kept. \
                 They may be a game's only originals."
            } else if installed {
                "This game still has OptiScaler installed, and swapped DLLs."
            } else {
                "This game has DLLs swapped by this app. These are its original files."
            };
            let mut live = item(StorageTier::LiveBackup, note);
            live.swaps_only = !installed;
            return live;
        }
        if installed {
            return item(
                StorageTier::LiveBackup,
                "This game still has OptiScaler installed.",
            );
        }

        if manifest.is_none() {
            if dir.join("manifest.json").exists() {
                return item(
                    StorageTier::KeptBackup,
                    "Kept: the app can't read this backup's record. It may hold a game's \
                     only original files.",
                );
            }
            if !holds_files(&dir) {
                return item(
                    StorageTier::SpentBackup,
                    "Nothing in it is needed any more.",
                );
            }
        }
        match folder {
            None => item(
                StorageTier::KeptBackup,
                "Kept: the app doesn't know which game these files belong to.",
            ),
            Some(f) if !f.is_dir() => item(
                StorageTier::KeptBackup,
                "Kept: the game folder isn't there now. If it is on a drive or SD card, \
                 connect it and open Storage again.",
            ),
            Some(_) if manifest.is_some() && !committed => item(
                StorageTier::KeptBackup,
                "Kept: an install here did not finish. Open the game and use Repair or Remove.",
            ),
            Some(_) => item(
                StorageTier::SpentBackup,
                "This game has already been reverted.",
            ),
        }
    }

    /// Deletes one item. Live backups are refused (the game must be reverted first), as is
    /// anything outside the app's own data folder. A backup is re-checked as it is
    /// deleted, so a listing that has gone stale cannot remove a backup that is live now.
    pub fn delete(&self, item: &StorageItem) -> bool {
        if !item.can_delete() {
            crate::log!(
                "[Storage] Refused to delete a backup still in use: {}",
                item.label
            );
            return false;
        }
        if !self.is_ours(&item.path) {
            crate::log!(
                "[Storage] Refused to delete '{}': it is outside the app's data folder.",
                item.path.display()
            );
            return false;
        }
        if item.group == "Backups" && Self::backup_item(item.path.clone()).tier != item.tier {
            crate::log!(
                "[Storage] Refused to delete a backup that has changed since it was listed: {}",
                item.label
            );
            return false;
        }

        let result = if item.path.is_dir() {
            fs::remove_dir_all(&item.path)
        } else if item.path.is_file() {
            fs::remove_file(&item.path)
        } else {
            return false;
        };
        match result {
            Ok(()) => {
                crate::log!(
                    "[Storage] Deleted {} / {} ({}).",
                    item.group,
                    item.label,
                    format_size(item.bytes)
                );
                true
            }
            Err(e) => {
                crate::log!("[Storage] Could not delete '{}': {e}", item.path.display());
                false
            }
        }
    }

    /// True when the path is strictly inside the data folder's Cache or Backups.
    fn is_ours(&self, path: &Path) -> bool {
        if path.components().any(|c| c == Component::ParentDir) {
            return false;
        }
        let real = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let target = real(path);
        [self.cache_dir.clone(), self.base_dir.join("Backups")]
            .iter()
            .any(|root| {
                let root = real(root);
                target != root && target.starts_with(&root)
            })
    }
}

/// OptiScaler's own DLL being present is what makes a backup live. Checking the file
/// rather than trusting the manifest matters: a player can remove a mod by hand.
fn game_still_has_optiscaler(game_dir: &str) -> bool {
    let dir = Path::new(game_dir);
    dir.join("OptiScaler.dll").is_file() || dir.join("OptiScaler.ini").is_file()
}

/// What one of the swap records in a backup folder says.
#[derive(Default)]
struct SwapRecord {
    unreadable: bool,
    has_files: bool,
    game_name: Option<String>,
    directory: Option<String>,
}

impl SwapRecord {
    /// An unreadable record counts: it may still point at the only copy of a file.
    fn in_use(&self) -> bool {
        self.unreadable || self.has_files
    }
}

fn read_record<T: serde::de::DeserializeOwned>(
    path: &Path,
    read: impl FnOnce(T) -> (String, Option<String>, bool),
) -> SwapRecord {
    let parsed = match fs::read(path) {
        Ok(bytes) => json::from_slice::<T>(&bytes).ok(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return SwapRecord::default(),
        Err(_) => None,
    };
    let Some(parsed) = parsed else {
        return SwapRecord {
            unreadable: true,
            ..SwapRecord::default()
        };
    };
    let (game_name, directory, empty) = read(parsed);
    SwapRecord {
        unreadable: false,
        has_files: !empty,
        game_name: Some(game_name).filter(|n| !n.is_empty()),
        directory: directory.filter(|d| !d.is_empty()),
    }
}

/// True when the folder holds anything but the swap records.
fn holds_files(dir: &Path) -> bool {
    fn any(dir: &Path, top: bool) -> bool {
        let Ok(entries) = fs::read_dir(dir) else {
            return true;
        };
        entries.flatten().any(|e| {
            let name = e.file_name();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                any(&e.path(), false)
            } else {
                !(top && (name == "swaps.json" || name == "fsr4swap.json"))
            }
        })
    }
    any(dir, true)
}

fn load_manifest(backup_dir: &Path) -> Option<InstallationManifest> {
    let bytes = fs::read(backup_dir.join("manifest.json")).ok()?;
    json::from_slice(&bytes).ok()
}

/// The innermost folder that names the game rather than the build layout.
fn describe_game(game_dir: &str) -> String {
    let parts: Vec<&str> = game_dir
        .split(['/', '\\'])
        .filter(|p| !p.is_empty())
        .collect();
    let Some(last) = parts.last() else {
        return game_dir.to_string();
    };
    parts
        .iter()
        .rev()
        .find(|p| !BUILD_FOLDER_NAMES.iter().any(|b| b.eq_ignore_ascii_case(p)))
        .unwrap_or(last)
        .to_string()
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn subdirectories(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

fn file_size(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Total size of every file below a directory. Symlinks are not followed.
fn directory_size(path: &Path) -> u64 {
    let mut total = 0;
    for entry in fs::read_dir(path).into_iter().flatten().flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            total += directory_size(&entry.path());
        } else if kind.is_file() {
            total += entry.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    total
}

/// Sizes for humans: "412 MB", "1.3 GB".
pub fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    loop {
        value /= 1024.0;
        if value < 1024.0 || unit == UNITS.len() - 1 {
            break;
        }
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        let text = format!("{value:.1}");
        format!(
            "{} {}",
            text.strip_suffix(".0").unwrap_or(&text),
            UNITS[unit]
        )
    }
}

#[cfg(test)]
#[path = "storage_tests.rs"]
mod tests;
