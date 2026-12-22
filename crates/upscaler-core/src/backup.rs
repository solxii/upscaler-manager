// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The external backup store: where a game's original files go before they are
//! overwritten, and how they come back. Replaces Services/BackupStoreService.cs.
//!
//! Layout, identical to the C# app (users upgrade in place):
//!
//! ```text
//! {app data}/Backups/{slug}/manifest.json     InstallationManifest, indented JSON
//! {app data}/Backups/{slug}/files/{relative}  the originals, same relative paths
//! ```
//!
//! `slug` is `{last two path segments, non-word chars as '_'}_{first 8 hex of the SHA-256
//! of the lower-cased full game path}`, see [`compute_game_slug`].
//!
//! Safety rules beyond the C# code: [`BackupStore::backup_file`] never replaces an
//! existing backup (the first copy is the original; later ones would be the app's own
//! files); every write lands in a temp file first and is renamed into place, so a
//! failure midway leaves the old file (or nothing) rather than a torn one; relative
//! paths that would escape the game folder or the store are refused.

use crate::fsutil;
use crate::hash;
use crate::models::{InstallationManifest, json};
use crate::paths;
use regex::Regex;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

const MANIFEST_FILE_NAME: &str = "manifest.json";
const FILES_DIR_NAME: &str = "files";
/// The records of the swap features, which live in a game's store entry beside the install
/// manifest, and the folders under `files/` that hold their originals.
const SWAP_RECORDS: &[&str] = &["swaps.json", "fsr4swap.json"];
const SWAP_FOLDERS: &[&str] = &["swaps", "fsr4swap"];

/// Names that are unambiguously OptiScaler's; no game ships these.
const UNAMBIGUOUS_RESIDUE_NAMES: &[&str] = &[
    "OptiScaler.dll",
    "OptiScaler.ini",
    "OptiScaler.log",
    "fakenvapi.ini",
    "fakenvapi.log",
];

#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("Not a safe relative path: {0}")]
    UnsafePath(String),
    #[error("Size mismatch after copying '{0}'")]
    SizeMismatch(String),
    #[error(
        "'{0}' did not come back as it was stored. The stored copy is kept; try again, or verify the game files in your launcher."
    )]
    Mismatch(String),
    #[error("Could not write the manifest: {0}")]
    Json(#[from] serde_json::Error),
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> BackupError + '_ {
    move |source| BackupError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// What [`BackupStore::backup_file`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupOutcome {
    /// The file was copied into the store.
    BackedUp,
    /// A backup of this file was already there and was left untouched.
    AlreadyBackedUp,
    /// There was no file to back up.
    SourceMissing,
}

impl BackupOutcome {
    /// True when the store now holds a backup (the C# `true` return).
    pub fn is_stored(self) -> bool {
        !matches!(self, Self::SourceMissing)
    }
}

/// Result of [`BackupStore::migrate_from_legacy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationOutcome {
    /// The legacy manifest is missing, unreadable or names no game folder.
    NotMigrated,
    /// A valid external backup already existed; nothing was touched.
    AlreadyMigrated,
    /// Copied this many files and wrote the manifest.
    Migrated { files: usize },
}

impl MigrationOutcome {
    /// The C# boolean: false only for [`Self::NotMigrated`].
    pub fn succeeded(self) -> bool {
        !matches!(self, Self::NotMigrated)
    }
}

/// The per-game backup store under one root folder.
#[derive(Debug, Clone)]
pub struct BackupStore {
    root: PathBuf,
    /// Real install folder -> its record's folder, rebuilt when the store gains or loses a
    /// folder, so games without a record cost one lookup each, not a read of every record.
    by_real: std::sync::Arc<std::sync::Mutex<Option<RealIndex>>>,
}

type RealIndex = (Option<std::time::SystemTime>, Vec<(PathBuf, PathBuf)>);

impl BackupStore {
    /// The store under the app-data `Backups` folder (created if missing).
    pub fn new() -> Result<Self, BackupError> {
        Self::with_root(paths::backups())
    }

    /// A store under any folder (created if missing).
    pub fn with_root(root: PathBuf) -> Result<Self, BackupError> {
        fs::create_dir_all(&root).map_err(io_err(&root))?;
        Ok(Self {
            root,
            by_real: Default::default(),
        })
    }

    /// The store folder for a game folder. The folder named by the path as given wins; when it
    /// holds no record, a record written under another spelling of the same real folder
    /// (a symlinked Steam library, `~/.steam/steam` against `~/.local/share/Steam`) is used,
    /// so one install is never split in two.
    pub fn backup_root(&self, game_dir: &Path) -> PathBuf {
        let direct = self.root.join(compute_game_slug(game_dir));
        if direct.join(MANIFEST_FILE_NAME).is_file() {
            return direct;
        }
        if let Some(found) = self.root_by_real_path(game_dir) {
            return found;
        }
        if SWAP_RECORDS.iter().any(|r| direct.join(r).is_file()) {
            return direct;
        }
        self.swap_root_by_real_path(game_dir).unwrap_or(direct)
    }

    /// An entry holding only swap records, written under another spelling of this folder.
    /// Such a record names no install folder, so it is read off the folders it swapped in:
    /// the one whose slug is the entry's name.
    fn swap_root_by_real_path(&self, game_dir: &Path) -> Option<PathBuf> {
        let real = fs::canonicalize(game_dir).ok()?;
        for entry in fs::read_dir(&self.root).ok()?.flatten() {
            let dir = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let belongs = recorded_directories(&dir).iter().any(|d| {
                Path::new(d)
                    .ancestors()
                    .find(|a| compute_game_slug(a) == name)
                    .is_some_and(|a| fs::canonicalize(a).is_ok_and(|a| a == real))
            });
            if belongs {
                return Some(dir);
            }
        }
        None
    }

    fn root_by_real_path(&self, game_dir: &Path) -> Option<PathBuf> {
        let real = fs::canonicalize(game_dir).ok()?;
        let by_real = self.root.join(compute_game_slug(&real));
        if by_real.join(MANIFEST_FILE_NAME).is_file() {
            return Some(by_real);
        }
        let stamp = fs::metadata(&self.root).and_then(|m| m.modified()).ok();
        let mut cache = self.by_real.lock().ok()?;
        if cache
            .as_ref()
            .is_none_or(|(s, _)| *s != stamp || stamp.is_none())
        {
            let index = fs::read_dir(&self.root)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| {
                    let dir = e.path();
                    let bytes = fs::read(dir.join(MANIFEST_FILE_NAME)).ok()?;
                    let m: InstallationManifest = json::from_slice(&bytes).ok()?;
                    let installed = m.installed_game_directory.filter(|d| !d.is_empty())?;
                    Some((fs::canonicalize(installed).ok()?, dir))
                })
                .collect();
            *cache = Some((stamp, index));
        }
        let (_, index) = cache.as_ref()?;
        index
            .iter()
            .find(|(r, d)| *r == real && d.join(MANIFEST_FILE_NAME).is_file())
            .map(|(_, d)| d.clone())
    }

    pub fn files_dir(&self, game_dir: &Path) -> PathBuf {
        self.backup_root(game_dir).join(FILES_DIR_NAME)
    }

    pub fn manifest_path(&self, game_dir: &Path) -> PathBuf {
        self.backup_root(game_dir).join(MANIFEST_FILE_NAME)
    }

    /// True when a manifest exists, parses, and its status is "committed".
    pub fn has_valid_backup(&self, game_dir: &Path) -> bool {
        let Ok(bytes) = fs::read(self.manifest_path(game_dir)) else {
            return false;
        };
        json::from_slice::<InstallationManifest>(&bytes)
            .map(|m| m.operation_status.eq_ignore_ascii_case("committed"))
            .unwrap_or(false)
    }

    /// The stored manifest, or `None` when missing or unreadable.
    pub fn load_manifest(&self, game_dir: &Path) -> Option<InstallationManifest> {
        let path = self.manifest_path(game_dir);
        let bytes = fs::read(&path).ok()?;
        match json::from_slice(&bytes) {
            Ok(m) => Some(m),
            Err(e) => {
                crate::log!(
                    "[BackupStore] Failed to load manifest for '{}': {e}",
                    game_dir.display()
                );
                None
            }
        }
    }

    /// Writes the manifest atomically (temp file, then rename over the old one).
    pub fn save_manifest(
        &self,
        game_dir: &Path,
        manifest: &InstallationManifest,
    ) -> Result<(), BackupError> {
        let path = self.manifest_path(game_dir);
        let text = json::to_string(manifest)?;
        atomic_write(&path, text.as_bytes())
    }

    /// Copies `{game_dir}/{relative_path}` into the store keyed by `store_key` (the game
    /// root, used for the slug). `backup_relative_path` is where it goes inside the store
    /// when that differs (the swap route keeps originals under `swaps/`).
    ///
    /// An existing backup at the target is never replaced: the first copy is the original
    /// game file, anything later may be OptiScaler's own. Use [`Self::backup_file_replacing`]
    /// to force it.
    pub fn backup_file(
        &self,
        store_key: &Path,
        game_dir: &Path,
        relative_path: &str,
        backup_relative_path: Option<&str>,
    ) -> Result<BackupOutcome, BackupError> {
        self.backup_inner(
            store_key,
            game_dir,
            relative_path,
            backup_relative_path,
            false,
        )
    }

    /// As [`Self::backup_file`] but replaces an existing backup. Only for a caller that
    /// knows the stored copy is stale; the C# app always did this.
    pub fn backup_file_replacing(
        &self,
        store_key: &Path,
        game_dir: &Path,
        relative_path: &str,
        backup_relative_path: Option<&str>,
    ) -> Result<BackupOutcome, BackupError> {
        self.backup_inner(
            store_key,
            game_dir,
            relative_path,
            backup_relative_path,
            true,
        )
    }

    fn backup_inner(
        &self,
        store_key: &Path,
        game_dir: &Path,
        relative_path: &str,
        backup_relative_path: Option<&str>,
        replace: bool,
    ) -> Result<BackupOutcome, BackupError> {
        let src = safe_join(game_dir, relative_path)?;
        let effective = effective_relative(relative_path, backup_relative_path);
        let dst = safe_join(&self.files_dir(store_key), effective)?;
        if !src.is_file() {
            return Ok(BackupOutcome::SourceMissing);
        }
        if !replace && dst.exists() {
            if !hash::same_contents(&src, &dst) {
                crate::log!(
                    "[BackupStore] Kept the existing backup of '{effective}'; the game file differs."
                );
            }
            return Ok(BackupOutcome::AlreadyBackedUp);
        }
        copy_atomic(&src, &dst)?;
        Ok(BackupOutcome::BackedUp)
    }

    /// Restores a backed-up file into `game_dir`. Returns false when the store has no
    /// such file. The game file is replaced only once the whole copy has landed.
    pub fn restore_file(
        &self,
        store_key: &Path,
        game_dir: &Path,
        relative_path: &str,
        backup_relative_path: Option<&str>,
    ) -> Result<bool, BackupError> {
        let effective = effective_relative(relative_path, backup_relative_path);
        let src = safe_join(&self.files_dir(store_key), effective)?;
        let dst = safe_join(game_dir, relative_path)?;
        if !src.is_file() {
            return Ok(false);
        }
        copy_atomic(&src, &dst)?;
        // The stored copy may be dropped on the strength of this.
        if !hash::same_contents(&src, &dst) {
            return Err(BackupError::Mismatch(relative_path.to_string()));
        }
        Ok(true)
    }

    /// Drops the record of an OptiScaler install and the originals it stored, once the game
    /// no longer needs them. Swap records and their originals share the store entry and are
    /// never touched: the entry goes only when nothing of theirs is left in it. Failure is
    /// logged, not fatal.
    pub fn delete_install_record(&self, game_dir: &Path) {
        let root = self.backup_root(game_dir);
        if !root.is_dir() {
            return;
        }
        let fail = |what: &Path, e: io::Error| {
            crate::log!("[BackupStore] Could not delete '{}': {e}", what.display());
        };
        // The manifest first: without it nothing claims the files below.
        let manifest = root.join(MANIFEST_FILE_NAME);
        if manifest.is_file()
            && let Err(e) = fsutil::remove_file(&manifest)
        {
            fail(&manifest, e);
            return;
        }
        let in_use = SWAP_RECORDS.iter().any(|r| has_entries(&root.join(r)))
            || SWAP_FOLDERS
                .iter()
                .any(|f| holds_a_file(&root.join(FILES_DIR_NAME).join(f)));
        if !in_use {
            if let Err(e) = fsutil::remove_dir_all(&root) {
                fail(&root, e);
            }
            return;
        }
        let files = root.join(FILES_DIR_NAME);
        for entry in fs::read_dir(&files).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if SWAP_FOLDERS.iter().any(|f| f.eq_ignore_ascii_case(&name)) {
                continue;
            }
            let path = entry.path();
            let removed = if path.is_dir() {
                fsutil::remove_dir_all(&path)
            } else {
                fsutil::remove_file(&path)
            };
            if let Err(e) = removed {
                fail(&path, e);
            }
        }
    }

    /// Deletes the whole store entry for the game, swap originals included. Only for a
    /// caller that knows nothing in it is needed. Failure is logged, not fatal.
    pub fn delete_backup(&self, game_dir: &Path) {
        let root = self.backup_root(game_dir);
        if root.is_dir()
            && let Err(e) = fsutil::remove_dir_all(&root)
        {
            crate::log!(
                "[BackupStore] Could not delete backup root '{}': {e}",
                root.display()
            );
        }
    }

    /// Relative paths in `game_dir` that are unambiguously OptiScaler residue from an
    /// earlier install: files with OptiScaler-only names, or whose SHA-256 matches a file
    /// in any of the cache folders.
    pub fn find_residues_in_game_dir(
        &self,
        game_dir: &Path,
        known_artifact_names: &[String],
        cache_dirs: &[PathBuf],
    ) -> Vec<String> {
        let cache_hashes = build_cache_hash_set(cache_dirs);
        let mut residues = Vec::new();
        for name in known_artifact_names {
            let Ok(full) = safe_join(game_dir, name) else {
                continue;
            };
            if !full.is_file() {
                continue;
            }
            let file_name = name.rsplit(['/', '\\']).next().unwrap_or(name);
            if UNAMBIGUOUS_RESIDUE_NAMES
                .iter()
                .any(|n| n.eq_ignore_ascii_case(file_name))
            {
                residues.push(name.clone());
            } else if let Some(h) = hash::sha256(&full)
                && cache_hashes.contains(&h.to_ascii_lowercase())
            {
                residues.push(name.clone());
            }
        }
        residues
    }

    /// Migrates a legacy in-folder backup (`{game}/OptiScalerBackup/manifest.json`) into
    /// the store. The legacy folder is left alone; it goes on the next uninstall.
    /// Idempotent: a valid external backup makes this a no-op.
    pub fn migrate_from_legacy(
        &self,
        legacy_manifest_path: &Path,
    ) -> Result<MigrationOutcome, BackupError> {
        if !legacy_manifest_path.is_file() {
            return Ok(MigrationOutcome::NotMigrated);
        }
        let mut manifest: InstallationManifest = match fs::read(legacy_manifest_path)
            .map_err(|e| e.to_string())
            .and_then(|b| json::from_slice(&b).map_err(|e| e.to_string()))
        {
            Ok(m) => m,
            Err(e) => {
                crate::log!(
                    "[BackupStore][Migration] Could not parse manifest '{}': {e}",
                    legacy_manifest_path.display()
                );
                return Ok(MigrationOutcome::NotMigrated);
            }
        };

        let legacy_dir = legacy_manifest_path.parent().unwrap_or(Path::new(""));
        let game_dir = match &manifest.installed_game_directory {
            Some(d) => PathBuf::from(d),
            None => legacy_dir
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default(),
        };
        if game_dir.as_os_str().is_empty() {
            return Ok(MigrationOutcome::NotMigrated);
        }

        if self.has_valid_backup(&game_dir) {
            crate::log!(
                "[BackupStore][Migration] External backup already exists for '{}', skipping.",
                game_dir.display()
            );
            return Ok(MigrationOutcome::AlreadyMigrated);
        }

        // Union of v1 (BackedUpFiles) and v2 (FilesOverwritten) tracking, case-insensitive.
        let mut seen = HashSet::new();
        let mut to_copy: Vec<String> = Vec::new();
        let candidates =
            manifest
                .backed_up_files
                .iter()
                .cloned()
                .chain(manifest.files_overwritten.iter().map(|f| {
                    f.backup_relative_path
                        .clone()
                        .unwrap_or_else(|| f.relative_path.clone())
                }));
        for rel in candidates {
            if seen.insert(rel.to_lowercase()) {
                to_copy.push(rel);
            }
        }

        let files_dir = self.files_dir(&game_dir);
        fs::create_dir_all(&files_dir).map_err(io_err(&files_dir))?;
        let mut copied = 0;
        for rel in &to_copy {
            let (Ok(src), Ok(dst)) = (safe_join(legacy_dir, rel), safe_join(&files_dir, rel))
            else {
                crate::log!("[BackupStore][Migration] Skipped unsafe path '{rel}'.");
                continue;
            };
            if !src.is_file() {
                continue;
            }
            copy_atomic(&src, &dst)?;
            let same_len = fs::metadata(&src).map(|m| m.len()).ok()
                == fs::metadata(&dst).map(|m| m.len()).ok();
            if !same_len {
                return Err(BackupError::SizeMismatch(rel.clone()));
            }
            copied += 1;
        }

        manifest.migration_source = Some("legacy_v1".to_string());
        self.save_manifest(&game_dir, &manifest)?;
        crate::log!(
            "[BackupStore][Migration] Migrated '{}': {copied} backup file(s) moved to external store. Legacy folder preserved until next uninstall.",
            game_dir.display()
        );
        Ok(MigrationOutcome::Migrated { files: copied })
    }
}

/// The folders a swap record in the store entry `dir` wrote in.
fn recorded_directories(dir: &Path) -> Vec<String> {
    let read = |name: &str| {
        let bytes = fs::read(dir.join(name)).ok()?;
        json::from_slice::<serde_json::Value>(&bytes).ok()
    };
    let mut found = Vec::new();
    for record in SWAP_RECORDS.iter().filter_map(|r| read(r)) {
        for file in record["Files"].as_array().into_iter().flatten() {
            let copies = file["Copies"].as_array().into_iter().flatten();
            for place in copies.chain([file]) {
                for key in ["Directory", "InstalledInDirectory"] {
                    found.extend(place[key].as_str().map(str::to_string));
                }
            }
        }
    }
    found
}

/// Whether a swap record still names files. One that cannot be read counts as yes.
fn has_entries(record: &Path) -> bool {
    let Ok(bytes) = fs::read(record) else {
        return record.exists();
    };
    json::from_slice::<serde_json::Value>(&bytes)
        .map(|v| v["Files"].as_array().is_none_or(|f| !f.is_empty()))
        .unwrap_or(true)
}

fn holds_a_file(dir: &Path) -> bool {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| !e.path().is_dir() || holds_a_file(&e.path()))
}

fn effective_relative<'a>(relative: &'a str, backup_relative: Option<&'a str>) -> &'a str {
    match backup_relative {
        Some(b) if !b.trim().is_empty() => b,
        _ => relative,
    }
}

/// Joins a manifest-style relative path (either slash) onto `base`, refusing anything
/// absolute or containing `..`.
fn safe_join(base: &Path, relative: &str) -> Result<PathBuf, BackupError> {
    let mut out = base.to_path_buf();
    let mut any = false;
    for part in relative.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || (part.contains(':') && cfg!(windows)) {
            return Err(BackupError::UnsafePath(relative.to_string()));
        }
        out = fsutil::join_case(&out, part);
        any = true;
    }
    if !any || relative.starts_with(['/', '\\']) {
        return Err(BackupError::UnsafePath(relative.to_string()));
    }
    Ok(out)
}

/// Copies to a temp file beside `dst`, then renames over it, making `dst`'s folder first.
fn copy_atomic(src: &Path, dst: &Path) -> Result<(), BackupError> {
    if let Some(dir) = dst.parent() {
        fsutil::create_dir_all(dir).map_err(io_err(dir))?;
    }
    fsutil::copy_atomic(src, dst).map_err(io_err(dst))
}

/// Writes bytes to a temp file beside `path` and renames it into place.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), BackupError> {
    if let Some(dir) = path.parent() {
        fsutil::create_dir_all(dir).map_err(io_err(dir))?;
    }
    fsutil::write_atomic(path, bytes).map_err(io_err(path))
}

fn build_cache_hash_set(cache_dirs: &[PathBuf]) -> HashSet<String> {
    fn walk(dir: &Path, out: &mut HashSet<String>) {
        let entries = match fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) => {
                crate::log!(
                    "[BackupStore] Could not hash files in cache dir '{}': {e}",
                    dir.display()
                );
                return;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if let Some(h) = hash::sha256(&path) {
                out.insert(h.to_ascii_lowercase());
            }
        }
    }
    let mut hashes = HashSet::new();
    for dir in cache_dirs.iter().filter(|d| d.is_dir()) {
        walk(dir, &mut hashes);
    }
    hashes
}

/// Lexically absolute form of a path (like `Path.GetFullPath`: no symlink resolution).
fn full_path(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// A deterministic, filesystem-safe identifier for a game folder:
/// `{readable_suffix}_{8-char-hash}`, e.g. `bin_x64_3f7a2c1d`.
pub fn compute_game_slug(game_dir: &Path) -> String {
    #[cfg(windows)]
    const SEPS: &[char] = &['\\', '/'];
    #[cfg(not(windows))]
    const SEPS: &[char] = &['/'];

    let full = full_path(game_dir).to_string_lossy().into_owned();
    let normalized = full.trim_end_matches(SEPS).to_lowercase();

    let digest = Sha256::digest(normalized.as_bytes());
    let hash = &hex::encode(digest)[..8];

    static NON_WORD: OnceLock<Regex> = OnceLock::new();
    let re = NON_WORD.get_or_init(|| Regex::new(r"[^\w\-]").expect("static regex"));
    let parts: Vec<&str> = normalized.split(SEPS).filter(|p| !p.is_empty()).collect();
    let tail = &parts[parts.len().saturating_sub(2)..];
    let readable = tail
        .iter()
        .map(|p| re.replace_all(p, "_").into_owned())
        .collect::<Vec<_>>()
        .join("_");
    format!("{readable}_{hash}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ManifestFileRecord;
    use crate::paths::ScopedAppData;
    use tempfile::TempDir;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn setup() -> (TempDir, BackupStore, PathBuf) {
        let tmp = TempDir::new().unwrap();
        let store = BackupStore::with_root(tmp.path().join("Backups")).unwrap();
        let game = tmp.path().join("Games").join("Some Game").join("bin");
        fs::create_dir_all(&game).unwrap();
        (tmp, store, game)
    }

    /// True when file permissions are not enforced (running as root).
    fn permissions_ignored(tmp: &Path) -> bool {
        let dir = tmp.join("ro_probe");
        fs::create_dir_all(&dir).unwrap();
        set_readonly(&dir, true);
        let ok = fs::write(dir.join("x"), "x").is_ok();
        set_readonly(&dir, false);
        ok
    }

    fn set_readonly(path: &Path, ro: bool) {
        let mut p = fs::metadata(path).unwrap().permissions();
        p.set_readonly(ro);
        fs::set_permissions(path, p).unwrap();
    }

    #[test]
    #[cfg(unix)] // Unix-style paths; a Windows path has a drive letter and hashes differently
    fn slug_matches_the_csharp_format() {
        // sha256("/games/some game/bin") first 8 hex, computed independently.
        let slug = compute_game_slug(Path::new("/Games/Some Game/bin/"));
        let digest = hex::encode(Sha256::digest(b"/games/some game/bin"));
        assert_eq!(slug, format!("some_game_bin_{}", &digest[..8]));
        assert_eq!(slug.len(), "some_game_bin_".len() + 8);
    }

    #[test]
    fn slug_ignores_case_and_trailing_separator() {
        assert_eq!(
            compute_game_slug(Path::new("/A/B/")),
            compute_game_slug(Path::new("/a/b"))
        );
        assert_ne!(
            compute_game_slug(Path::new("/a/b")),
            compute_game_slug(Path::new("/a/c"))
        );
    }

    #[test]
    #[cfg(unix)]
    fn slug_of_root_is_just_the_hash() {
        assert!(compute_game_slug(Path::new("/")).starts_with('_'));
    }

    #[test]
    fn backup_then_restore_round_trips() {
        let (_t, store, game) = setup();
        write(&game.join("nvngx_dlss.dll"), "the game's own dll");
        let r = store
            .backup_file(&game, &game, "nvngx_dlss.dll", None)
            .unwrap();
        assert_eq!(r, BackupOutcome::BackedUp);
        write(&game.join("nvngx_dlss.dll"), "swapped in");
        assert!(
            store
                .restore_file(&game, &game, "nvngx_dlss.dll", None)
                .unwrap()
        );
        assert_eq!(
            fs::read_to_string(game.join("nvngx_dlss.dll")).unwrap(),
            "the game's own dll"
        );
    }

    #[test]
    fn missing_source_is_not_a_backup() {
        let (_t, store, game) = setup();
        let r = store.backup_file(&game, &game, "nope.dll", None).unwrap();
        assert_eq!(r, BackupOutcome::SourceMissing);
        assert!(!r.is_stored());
        assert!(!store.restore_file(&game, &game, "nope.dll", None).unwrap());
    }

    #[test]
    fn an_existing_backup_of_an_original_is_never_replaced() {
        let (_t, store, game) = setup();
        write(&game.join("dxgi.dll"), "original");
        store.backup_file(&game, &game, "dxgi.dll", None).unwrap();
        // OptiScaler now sits there; a second install must not back that up.
        write(&game.join("dxgi.dll"), "optiscaler");
        let r = store.backup_file(&game, &game, "dxgi.dll", None).unwrap();
        assert_eq!(r, BackupOutcome::AlreadyBackedUp);
        let stored = store.files_dir(&game).join("dxgi.dll");
        assert_eq!(fs::read_to_string(stored).unwrap(), "original");
        // Explicit replacement is still possible.
        store
            .backup_file_replacing(&game, &game, "dxgi.dll", None)
            .unwrap();
        let stored = store.files_dir(&game).join("dxgi.dll");
        assert_eq!(fs::read_to_string(stored).unwrap(), "optiscaler");
    }

    #[test]
    fn backup_relative_path_keeps_swap_originals_apart() {
        let (_t, store, game) = setup();
        write(&game.join("nvngx_dlss.dll"), "swap original");
        store
            .backup_file(&game, &game, "nvngx_dlss.dll", Some("swaps/nvngx_dlss.dll"))
            .unwrap();
        let stored = store.files_dir(&game).join("swaps").join("nvngx_dlss.dll");
        assert_eq!(fs::read_to_string(&stored).unwrap(), "swap original");
        assert!(!store.files_dir(&game).join("nvngx_dlss.dll").exists());
        write(&game.join("nvngx_dlss.dll"), "new");
        assert!(
            store
                .restore_file(&game, &game, "nvngx_dlss.dll", Some("swaps/nvngx_dlss.dll"))
                .unwrap()
        );
        assert_eq!(
            fs::read_to_string(game.join("nvngx_dlss.dll")).unwrap(),
            "swap original"
        );
        // Blank backup path falls back to the relative path.
        write(&game.join("a.dll"), "a");
        store
            .backup_file(&game, &game, "a.dll", Some("  "))
            .unwrap();
        assert!(store.files_dir(&game).join("a.dll").is_file());
    }

    #[test]
    fn sub_paths_and_backslashes_are_handled() {
        let (_t, store, game) = setup();
        write(&game.join("plugins").join("OptiPatcher.asi"), "asi");
        store
            .backup_file(&game, &game, "plugins\\OptiPatcher.asi", None)
            .unwrap();
        assert!(
            store
                .files_dir(&game)
                .join("plugins")
                .join("OptiPatcher.asi")
                .is_file()
        );
        fs::remove_dir_all(game.join("plugins")).unwrap();
        assert!(
            store
                .restore_file(&game, &game, "plugins/OptiPatcher.asi", None)
                .unwrap()
        );
        assert!(game.join("plugins").join("OptiPatcher.asi").is_file());
    }

    #[test]
    fn unsafe_relative_paths_are_refused() {
        let (_t, store, game) = setup();
        for bad in ["../evil.dll", "a/../../evil.dll", "/etc/passwd", "", "."] {
            assert!(
                matches!(
                    store.backup_file(&game, &game, bad, None),
                    Err(BackupError::UnsafePath(_))
                ),
                "{bad}"
            );
            assert!(store.restore_file(&game, &game, bad, None).is_err());
        }
        write(&game.join("ok.dll"), "x");
        assert!(
            store
                .backup_file(&game, &game, "ok.dll", Some("../x.dll"))
                .is_err()
        );
    }

    #[test]
    fn manifest_round_trip_and_validity() {
        let (_t, store, game) = setup();
        assert!(!store.has_valid_backup(&game));
        assert!(store.load_manifest(&game).is_none());
        let m = InstallationManifest {
            installed_game_directory: Some(game.to_string_lossy().into_owned()),
            installed_files: vec!["dxgi.dll".into()],
            ..Default::default()
        };
        store.save_manifest(&game, &m).unwrap();
        assert!(store.has_valid_backup(&game));
        assert_eq!(store.load_manifest(&game).unwrap(), m);
        assert!(
            !store
                .manifest_path(&game)
                .with_extension("json.um-tmp")
                .exists()
        );

        let pending = InstallationManifest {
            operation_status: "pending".into(),
            ..Default::default()
        };
        store.save_manifest(&game, &pending).unwrap();
        assert!(!store.has_valid_backup(&game));
        let ci = InstallationManifest {
            operation_status: "COMMITTED".into(),
            ..Default::default()
        };
        store.save_manifest(&game, &ci).unwrap();
        assert!(store.has_valid_backup(&game));
    }

    #[test]
    fn a_corrupt_manifest_is_not_a_backup() {
        let (_t, store, game) = setup();
        write(&store.manifest_path(&game), "{ not json");
        assert!(!store.has_valid_backup(&game));
        assert!(store.load_manifest(&game).is_none());
    }

    #[test]
    fn delete_backup_removes_the_entry() {
        let (_t, store, game) = setup();
        write(&game.join("a.dll"), "a");
        store.backup_file(&game, &game, "a.dll", None).unwrap();
        store
            .save_manifest(&game, &InstallationManifest::default())
            .unwrap();
        store.delete_backup(&game);
        assert!(!store.backup_root(&game).exists());
        store.delete_backup(&game); // missing is fine
    }

    #[test]
    fn residues_by_name_and_by_cached_hash() {
        let (t, store, game) = setup();
        write(&game.join("OptiScaler.ini"), "x");
        write(&game.join("optiscaler.DLL"), "x");
        write(&game.join("plugins").join("OptiPatcher.asi"), "patcher");
        write(&game.join("dxgi.dll"), "games own");
        write(&game.join("libxess.dll"), "cached xess");
        let cache = t.path().join("cache");
        write(&cache.join("v1").join("libxess.dll"), "cached xess");
        write(&cache.join("v1").join("dxgi.dll"), "other bytes");
        let names: Vec<String> = [
            "OptiScaler.ini",
            "optiscaler.DLL",
            "plugins/OptiPatcher.asi",
            "dxgi.dll",
            "libxess.dll",
            "missing.dll",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let found = store.find_residues_in_game_dir(&game, &names, &[cache, t.path().join("nope")]);
        assert_eq!(
            found,
            vec!["OptiScaler.ini", "optiscaler.DLL", "libxess.dll"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_record_written_under_another_spelling_of_the_folder_is_found() {
        let (tmp, store, game) = setup();
        // The library is reached by a symlink, as ~/.steam/steam is.
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(tmp.path().join("Games"), &link).unwrap();
        let via_link = link.join("Some Game").join("bin");
        let m = InstallationManifest {
            operation_status: "committed".into(),
            installed_game_directory: Some(game.to_string_lossy().into_owned()),
            ..Default::default()
        };
        store.save_manifest(&game, &m).unwrap();
        assert_ne!(compute_game_slug(&game), compute_game_slug(&via_link));
        assert!(store.load_manifest(&via_link).is_some());
        assert_eq!(store.backup_root(&via_link), store.backup_root(&game));
        // A folder with no record anywhere still gets its own.
        let other = tmp.path().join("Games").join("Other");
        fs::create_dir_all(&other).unwrap();
        assert!(store.load_manifest(&other).is_none());
        assert_eq!(
            store.backup_root(&other),
            tmp.path().join("Backups").join(compute_game_slug(&other))
        );
    }

    /// Lays out a legacy `{game}/OptiScalerBackup` folder as the C# app wrote it.
    fn legacy_layout(game: &Path, installed_dir: Option<&Path>) -> PathBuf {
        let legacy = game.join("OptiScalerBackup");
        write(&legacy.join("dxgi.dll"), "orig dxgi");
        write(&legacy.join("sub").join("Extra.dll"), "orig extra");
        let installed = installed_dir
            .map(|d| {
                format!(
                    ",\n  \"InstalledGameDirectory\": {}",
                    serde_json::to_string(&d.to_string_lossy()).unwrap()
                )
            })
            .unwrap_or_default();
        write(
            &legacy.join("manifest.json"),
            &format!(
                "{{\n  \"ManifestVersion\": 1,\n  \"OperationStatus\": \"committed\",\n  \"BackedUpFiles\": [\"dxgi.dll\"],\n  \"FilesOverwritten\": [\n    {{ \"RelativePath\": \"sub\\\\Extra.dll\", \"ExistedBefore\": true }},\n    {{ \"RelativePath\": \"DXGI.dll\", \"ExistedBefore\": true }}\n  ]{installed}\n}}"
            ),
        );
        legacy.join("manifest.json")
    }

    #[test]
    fn legacy_migration_copies_files_and_stamps_the_manifest() {
        let (_t, store, game) = setup();
        let manifest_path = legacy_layout(&game, Some(&game));
        let out = store.migrate_from_legacy(&manifest_path).unwrap();
        assert_eq!(out, MigrationOutcome::Migrated { files: 2 });
        assert!(out.succeeded());
        let files = store.files_dir(&game);
        assert_eq!(
            fs::read_to_string(files.join("dxgi.dll")).unwrap(),
            "orig dxgi"
        );
        assert_eq!(
            fs::read_to_string(files.join("sub").join("Extra.dll")).unwrap(),
            "orig extra"
        );
        let m = store.load_manifest(&game).unwrap();
        assert_eq!(m.migration_source.as_deref(), Some("legacy_v1"));
        assert!(store.has_valid_backup(&game));
        assert!(manifest_path.exists(), "legacy folder is kept");
        // Idempotent.
        assert_eq!(
            store.migrate_from_legacy(&manifest_path).unwrap(),
            MigrationOutcome::AlreadyMigrated
        );
    }

    #[test]
    fn legacy_migration_derives_the_game_dir_from_the_folder() {
        let (_t, store, game) = setup();
        let manifest_path = legacy_layout(&game, None);
        assert!(
            store
                .migrate_from_legacy(&manifest_path)
                .unwrap()
                .succeeded()
        );
        assert!(store.has_valid_backup(&game));
    }

    #[test]
    fn legacy_migration_rejects_missing_or_bad_manifests() {
        let (t, store, _game) = setup();
        assert_eq!(
            store
                .migrate_from_legacy(&t.path().join("none.json"))
                .unwrap(),
            MigrationOutcome::NotMigrated
        );
        let bad = t.path().join("bad.json");
        write(&bad, "nope");
        assert!(!store.migrate_from_legacy(&bad).unwrap().succeeded());
    }

    /// A backup tree exactly as the C# app writes it (slug folder, indented PascalCase
    /// manifest with a BOM-free UTF-8 body, originals under files/), restored by Rust.
    #[test]
    fn restores_a_backup_tree_laid_out_by_the_csharp_app() {
        let _scope = ScopedAppData::new();
        let tmp = TempDir::new().unwrap();
        let game = tmp
            .path()
            .join("Games")
            .join("Cyberpunk 2077")
            .join("bin")
            .join("x64");
        fs::create_dir_all(&game).unwrap();

        // C# slug: lower-cased path, last 2 segments, [^\w-] -> '_', then 8 hex of sha256.
        let norm = game.to_string_lossy().to_lowercase();
        let hash8 = &hex::encode(Sha256::digest(norm.as_bytes()))[..8];
        let slug = format!("bin_x64_{hash8}");
        let root = paths::backups().join(&slug);
        write(&root.join("files").join("nvngx_dlss.dll"), "original dlss");
        write(
            &root.join("files").join("swaps").join("libxess.dll"),
            "original xess",
        );
        write(
            &root.join("files").join("plugins").join("a.asi"),
            "original asi",
        );
        let gd = serde_json::to_string(&game.to_string_lossy()).unwrap();
        write(
            &root.join("manifest.json"),
            &format!(
                r#"{{
  "ManifestVersion": 2,
  "OperationId": "0b1c",
  "OperationStatus": "committed",
  "StartedAtUtc": "2026-01-02T03:04:05.0000000Z",
  "FinishedAtUtc": "2026-01-02T03:04:09.0000000Z",
  "OptiScalerVersion": "0.9.0",
  "InjectionMethod": "dxgi.dll",
  "InstallDate": "2026-01-02T03:04:09.0000000Z",
  "InstalledGameDirectory": {gd},
  "IncludesOptiScaler": true,
  "IncludesFakenvapi": false,
  "IncludesNukemFG": false,
  "IncludesExtras": false,
  "IncludesOptiPatcher": false,
  "IncludesCustomFsr4Dll": false,
  "IncludesCustomFsrSdk": false,
  "ExpectedFinalMarkers": [],
  "InstalledFiles": ["OptiScaler.dll", "dxgi.dll"],
  "BackedUpFiles": ["nvngx_dlss.dll", "plugins\\a.asi"],
  "InstalledDirectories": [],
  "FilesCreated": [{{ "RelativePath": "OptiScaler.dll", "ExistedBefore": false }}],
  "FilesOverwritten": [
    {{
      "RelativePath": "nvngx_dlss.dll",
      "ExistedBefore": true,
      "PreInstallSha256": "AB",
      "PostInstallSha256": "CD"
    }}
  ],
  "PreInstallKeyFiles": []
}}"#
            ),
        );
        write(&game.join("nvngx_dlss.dll"), "optiscaler era");
        write(&game.join("libxess.dll"), "swapped");

        let store = BackupStore::new().unwrap();
        assert_eq!(store.backup_root(&game), root);
        assert!(store.has_valid_backup(&game));
        let m = store.load_manifest(&game).unwrap();
        assert_eq!(m.backed_up_files, vec!["nvngx_dlss.dll", "plugins\\a.asi"]);
        assert_eq!(
            m.files_overwritten[0],
            ManifestFileRecord {
                relative_path: "nvngx_dlss.dll".into(),
                backup_relative_path: None,
                existed_before: true,
                pre_install_sha256: Some("AB".into()),
                post_install_sha256: Some("CD".into()),
                ..Default::default()
            }
        );
        for f in &m.backed_up_files {
            assert!(store.restore_file(&game, &game, f, None).unwrap());
        }
        assert!(
            store
                .restore_file(&game, &game, "libxess.dll", Some("swaps\\libxess.dll"))
                .unwrap()
        );
        assert_eq!(
            fs::read_to_string(game.join("nvngx_dlss.dll")).unwrap(),
            "original dlss"
        );
        assert_eq!(
            fs::read_to_string(game.join("libxess.dll")).unwrap(),
            "original xess"
        );
        assert_eq!(
            fs::read_to_string(game.join("plugins").join("a.asi")).unwrap(),
            "original asi"
        );
    }

    #[test]
    fn restore_survives_the_app_data_folder_being_moved() {
        // Port of AppDataMigrationTests.AGameBackedUpBeforeTheRenameIsStillRevertibleAfterIt
        let _scope = ScopedAppData::new();
        let tmp = TempDir::new().unwrap();
        let game = tmp.path().join("game");
        fs::create_dir_all(&game).unwrap();
        write(&game.join("nvngx_dlss.dll"), "the game's own dll");
        let store = BackupStore::new().unwrap();
        store
            .backup_file(&game, &game, "nvngx_dlss.dll", None)
            .unwrap();
        store
            .save_manifest(
                &game,
                &InstallationManifest {
                    installed_game_directory: Some(game.to_string_lossy().into_owned()),
                    installed_files: vec!["nvngx_dlss.dll".into()],
                    ..Default::default()
                },
            )
            .unwrap();
        write(&game.join("nvngx_dlss.dll"), "swapped in");
        let after = BackupStore::new().unwrap();
        assert!(after.has_valid_backup(&game));
        assert!(
            after
                .restore_file(&game, &game, "nvngx_dlss.dll", None)
                .unwrap()
        );
        assert_eq!(
            fs::read_to_string(game.join("nvngx_dlss.dll")).unwrap(),
            "the game's own dll"
        );
    }

    #[test]
    fn a_failed_backup_leaves_no_partial_file() {
        let (_t, store, game) = setup();
        write(&game.join("a.dll"), "original");
        // A plain file sits where the backup folder must go.
        let files = store.files_dir(&game);
        write(&files.parent().unwrap().join("files"), "in the way");
        let err = store.backup_file(&game, &game, "a.dll", None).unwrap_err();
        assert!(matches!(err, BackupError::Io { .. }));
        assert_eq!(fs::read_to_string(game.join("a.dll")).unwrap(), "original");
    }

    #[test]
    fn a_failed_restore_keeps_the_game_file_and_the_backup() {
        let (t, store, game) = setup();
        write(&game.join("a.dll"), "original");
        store.backup_file(&game, &game, "a.dll", None).unwrap();
        // The target is a folder, so the final rename cannot succeed.
        fs::remove_file(game.join("a.dll")).unwrap();
        fs::create_dir_all(game.join("a.dll").join("keep")).unwrap();
        assert!(store.restore_file(&game, &game, "a.dll", None).is_err());
        assert!(game.join("a.dll").join("keep").is_dir());
        assert!(!game.join("a.dll.um-tmp").exists());
        assert_eq!(
            fs::read_to_string(store.files_dir(&game).join("a.dll")).unwrap(),
            "original"
        );

        // A read-only game folder (where permissions are enforced).
        fs::remove_dir_all(game.join("a.dll")).unwrap();
        write(&game.join("b.dll"), "original b");
        store.backup_file(&game, &game, "b.dll", None).unwrap();
        write(&game.join("b.dll"), "current b");
        if !permissions_ignored(t.path()) {
            set_readonly(&game, true);
            let r = store.restore_file(&game, &game, "b.dll", None);
            set_readonly(&game, false);
            assert!(r.is_err());
            assert_eq!(fs::read_to_string(game.join("b.dll")).unwrap(), "current b");
            assert!(!game.join("b.dll.um-tmp").exists());
        }
    }

    #[test]
    fn a_failed_manifest_save_keeps_the_old_manifest() {
        let (t, store, game) = setup();
        let first = InstallationManifest {
            installed_files: vec!["one".into()],
            ..Default::default()
        };
        store.save_manifest(&game, &first).unwrap();
        if permissions_ignored(t.path()) {
            return;
        }
        let root = store.backup_root(&game);
        set_readonly(&root, true);
        let r = store.save_manifest(&game, &InstallationManifest::default());
        set_readonly(&root, false);
        assert!(r.is_err());
        assert_eq!(store.load_manifest(&game).unwrap(), first);
    }
}
