// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/DllSwapService.cs: swapping a game's DLSS/FSR/XeSS DLL for another
//! build of the same DLL, and putting the game's own back.
//!
//! Every copy of the file in the game is written, never only the first. The original of
//! each goes to the external per-game backup store (`swaps/...`) before anything is
//! overwritten; a failure while writing rolls the game back to how it was.
//!
//! Safety beyond the C# code: every directory a swap or revert touches must lie inside
//! the game folder (a record read from disk is not trusted), files are written through a
//! temp file and renamed, and the record is saved before the first overwrite so a crash
//! leaves something Undo can finish from.
//!
//! The build to install arrives as a plain [`SwapBuild`], so this module does not depend
//! on how the DLL library stores it.

use crate::analyze;
use crate::backup::{self, BackupError, BackupOutcome, BackupStore};
use crate::components::fidelityfx_files::version_of;
use crate::components::fidelityfx_layout::{self as layout, FidelityFxRole};
use crate::components::{fidelityfx_version, swappable};
use crate::fsutil::{self, copy_atomic as install_file};
use crate::hash;
use crate::install::swapped;
use crate::models::{
    DetectedComponent, Game, InstallationManifest, IsoDateTime, SwapManifest, SwappedCopy,
    SwappedFile, json,
};
use crate::pe;
use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use super::fsr4;

const SWAP_MANIFEST_FILE_NAME: &str = "swaps.json";

/// Subdirectory inside the per-game backup store that holds pre-swap originals, clear of
/// OptiScaler's own backups of the same filenames.
pub(crate) const BACKUP_PREFIX: &str = "swaps";

/// Files OptiScaler may place in a game that could also be the game's own. Stand-in for
/// `GameInstallationService.SensitiveArtifacts`, which the install module owns.
const SENSITIVE_ARTIFACTS: &[&str] = &[
    "amd_fidelityfx_dx12.dll",
    "amd_fidelityfx_framegeneration_dx12.dll",
    "amd_fidelityfx_vk.dll",
    "dxgi.dll",
    "libxell.dll",
    "libxess.dll",
    "libxess_dx11.dll",
    "libxess_fg.dll",
];

/// Why a swap, undo or plan did not go ahead.
#[derive(Debug, thiserror::Error)]
pub enum SwapError {
    /// Refused up front, with nothing changed (the C# `InvalidOperationException`).
    #[error("{0}")]
    Refused(String),
    /// Something failed on disk (the C# `IOException`).
    #[error("{0}")]
    Failed(String),
    /// A file that was needed is not there.
    #[error("{0}")]
    MissingFile(String),
    #[error(transparent)]
    Backup(#[from] BackupError),
}

fn refused<T>(message: impl Into<String>) -> Result<T, SwapError> {
    Err(SwapError::Refused(message.into()))
}

fn failed<T>(message: impl Into<String>) -> Result<T, SwapError> {
    Err(SwapError::Failed(message.into()))
}

/// Why a swap cannot be offered, in terms a player can act on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SwapVerdict {
    pub allowed: bool,
    /// Empty when allowed; otherwise what stands in the way.
    pub reason: String,
}

impl SwapVerdict {
    pub fn ok() -> Self {
        Self {
            allowed: true,
            reason: String::new(),
        }
    }

    pub fn no(reason: impl Into<String>) -> Self {
        Self {
            allowed: false,
            reason: reason.into(),
        }
    }
}

/// One place a swappable DLL sits in a game, and the version there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SwapCopy {
    pub directory: String,
    pub version: Option<String>,
    /// The FSR version, for the FidelityFX runtimes whose file version is an SDK build.
    pub fsr_version: Option<String>,
    pub file_name: String,
}

impl SwapCopy {
    /// The version as it should be shown to a player.
    pub fn version_text(&self) -> String {
        layout::describe(
            &self.file_name,
            self.version.as_deref(),
            self.fsr_version.as_deref(),
        )
    }
}

/// One swappable DLL as it currently stands in a game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SwapSlot {
    pub file_name: String,
    /// Every directory it was found in, shallowest first. A swap writes all of them.
    pub copies: Vec<SwapCopy>,
    /// The record of this app's swap, when there is one.
    pub swapped: Option<SwappedFile>,
    pub verdict: SwapVerdict,
}

impl SwapSlot {
    /// True when this app put the current build there and can put it back.
    pub fn is_ours(&self) -> bool {
        self.swapped.is_some()
    }

    pub fn directory(&self) -> &str {
        self.copies
            .first()
            .map(|c| c.directory.as_str())
            .unwrap_or("")
    }

    pub fn version(&self) -> Option<&str> {
        self.copies.first().and_then(|c| c.version.as_deref())
    }

    pub fn version_text(&self) -> String {
        self.copies
            .first()
            .map(SwapCopy::version_text)
            .unwrap_or_else(|| "unknown version".to_string())
    }

    /// True when this app has stopped swapping this file and the row is revert-only.
    pub fn is_retired(&self) -> bool {
        swappable::is_retired(&self.file_name)
    }

    pub fn copy_count(&self) -> usize {
        self.copies.len()
    }

    /// True when the copies are not all the same build.
    pub fn versions_differ(&self) -> bool {
        let distinct: HashSet<String> = self
            .copies
            .iter()
            .map(|c| c.version.clone().unwrap_or_default().to_lowercase())
            .collect();
        distinct.len() > 1
    }
}

/// A build to install: where it is on disk and what to call it. Plain data, so the DLL
/// library (or a command line) can hand one over without this module knowing about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwapBuild {
    /// The DLL's name. It must equal the slot's: the name is what the game loads.
    pub file_name: String,
    pub version: String,
    pub path: PathBuf,
    /// Where it came from, e.g. "from Cyberpunk 2077".
    pub source_label: String,
}

/// Whether the build this app installed is still the one in the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SwapStanding {
    /// This app did not put the current file there.
    NotOurs,
    /// Every copy is still the build this app installed.
    Intact,
    /// Some copies are still ours; something else has replaced the rest.
    PartlyReplaced,
    /// Nothing of ours is left: the game has replaced every copy.
    Replaced,
}

// ── Helpers shared with the FSR 4 route ─────────────────────────────────────

fn path_of(directory: &str, file_name: &str) -> PathBuf {
    fsutil::join_case(Path::new(directory), file_name)
}

/// A file name with no directory part, which is all a swap may write.
pub(crate) fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':'])
        && !name.contains('\0')
}

/// Canonical form of a path that may not exist yet: the longest existing ancestor is
/// resolved (so symlinks cannot hide an escape) and the rest appended.
fn resolve_deep(path: &Path) -> PathBuf {
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = path.to_path_buf();
    loop {
        if let Ok(real) = fs::canonicalize(&cur) {
            let mut out = real;
            for part in tail.iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (cur.file_name().map(|n| n.to_os_string()), cur.parent()) {
            (Some(name), Some(parent)) => {
                tail.push(name);
                cur = parent.to_path_buf();
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// True when `dir` is the game folder or lies inside it. Nothing with a `..` passes.
pub(crate) fn is_inside(root: &Path, dir: &Path) -> bool {
    if root.as_os_str().is_empty() || dir.as_os_str().is_empty() {
        return false;
    }
    if dir.components().any(|c| c == Component::ParentDir) {
        return false;
    }
    resolve_deep(dir).starts_with(resolve_deep(root))
}

/// Refuses a directory outside the game folder: nothing this app writes may land there.
pub(crate) fn ensure_inside(game: &Game, directory: &str) -> Result<(), SwapError> {
    if is_inside(Path::new(&game.install_path), Path::new(directory)) {
        Ok(())
    } else {
        refused(format!(
            "{directory} is outside {}'s folder, so nothing was changed there.",
            game.name
        ))
    }
}

/// Where one copy's original is stored, relative to the backup store's files directory.
/// Derived from the copy's place in the game so two directories holding the same filename
/// cannot back up over each other.
pub(crate) fn backup_relative_for(
    install_path: &str,
    directory: &str,
    file_name: &str,
    prefix: &str,
) -> String {
    let relative = match Path::new(directory).strip_prefix(install_path) {
        Ok(r) => r.to_string_lossy().into_owned(),
        Err(_) => directory.to_string(),
    };
    let relative = if relative.is_empty() || relative == "." {
        "_root".to_string()
    } else {
        relative
    };
    let mapped: String = relative
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut slug = mapped.trim_matches(['_', '.']).to_string();
    if slug.is_empty() {
        slug = "_root".to_string();
    }
    if slug.chars().count() > 80 {
        slug = slug.chars().take(80).collect();
    }
    Path::new(prefix)
        .join(slug)
        .join(file_name)
        .to_string_lossy()
        .into_owned()
}

/// Deletes a stored original and its folder when that leaves it empty. Failure is only
/// logged: the original stays, which is the safe side.
pub(crate) fn try_delete_stored_backup(
    store: &BackupStore,
    install_path: &Path,
    backup_relative: &str,
) {
    let stored = store.files_dir(install_path).join(backup_relative);
    if backup_relative.split(['/', '\\']).any(|p| p == "..") {
        return;
    }
    let result = (|| -> io::Result<()> {
        if stored.is_file() {
            fsutil::remove_file(&stored)?;
        }
        // Empty folders left behind go too, up to (not including) the files folder.
        let top = store.files_dir(install_path);
        let mut dir = stored.parent();
        while let Some(d) = dir {
            if d == top || !d.starts_with(&top) || !d.is_dir() || fs::read_dir(d)?.next().is_some()
            {
                break;
            }
            fsutil::remove_dir(d)?;
            dir = d.parent();
        }
        Ok(())
    })();
    if let Err(e) = result {
        crate::log!("[Swap] Left the stored original in place: {e}");
    }
}

/// The name of a process running out of this game's directory, or `None`.
///
/// Reads `/proc` directly and treats every failure as "nothing found": this only ever
/// improves an error message or prevents a pointless write. Linux only; on Windows the
/// sharing violation from the write says the same thing.
pub fn running_process_in(install_path: &Path) -> Option<String> {
    if install_path.as_os_str().is_empty() || !Path::new("/proc").is_dir() {
        return None;
    }
    let root = std::path::absolute(install_path).ok()?;
    for entry in fs::read_dir("/proc").ok()?.flatten() {
        let name = entry.file_name();
        if !name
            .to_string_lossy()
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit())
        {
            continue;
        }
        // Unreadable /proc/<pid>/exe is normal: another user's process, or one that
        // exited between the listing and the read.
        let Ok(exe) = fs::read_link(entry.path().join("exe")) else {
            continue;
        };
        if exe != root && exe.starts_with(&root) {
            return exe.file_name().map(|n| n.to_string_lossy().into_owned());
        }
    }
    None
}

pub(crate) fn refuse_while_running(game: &Game) -> Result<(), SwapError> {
    match running_process_in(Path::new(&game.install_path)) {
        Some(running) => refused(format!(
            "{} looks like it is running ({running}). Close it first \u{2014} a DLL \
             the game already has open cannot be replaced.",
            game.name
        )),
        None => Ok(()),
    }
}

/// Why a write into a game folder failed, in terms a player can act on.
pub(crate) fn describe_write_failure(
    error: &str,
    kind: Option<io::ErrorKind>,
    game: &Game,
) -> String {
    if kind == Some(io::ErrorKind::PermissionDenied) {
        return "no permission to write there \u{2014} the game folder may belong to another \
                user, or be on a read-only filesystem"
            .to_string();
    }
    if kind.is_some()
        && let Some(running) = running_process_in(Path::new(&game.install_path))
    {
        return format!(
            "the file is in use; {} appears to be running ({running})",
            game.name
        );
    }
    error.to_string()
}

/// Removes what an interrupted write left beside `target`.
pub(crate) fn discard_partial_copy(target: &Path) {
    let partial = fsutil::temp_path_for(target);
    if partial.is_file() {
        let _ = fsutil::remove_file(partial);
    }
}

pub(crate) fn utc_now_text() -> String {
    IsoDateTime::utc_now().as_str().to_string()
}

fn stored_hash(store: &BackupStore, install: &Path, relative: &str) -> Option<String> {
    hash::sha256(store.files_dir(install).join(relative))
}

// ── The service ─────────────────────────────────────────────────────────────

/// Swaps a game's upscaler DLLs and keeps the record that lets them be put back.
pub struct DllSwapService {
    store: BackupStore,
}

impl DllSwapService {
    /// Over the app-data backup store.
    pub fn new() -> Result<Self, SwapError> {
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

    // ── Where the record lives ──────────────────────────────────────────────

    fn manifest_path(&self, game: &Game) -> PathBuf {
        self.store
            .backup_root(Path::new(&game.install_path))
            .join(SWAP_MANIFEST_FILE_NAME)
    }

    /// The record of this game's swaps. A record that exists but cannot be read is an
    /// error, never "nothing swapped": that would let the app overwrite a game's original
    /// a second time and lose the backup's claim on it.
    pub fn load_manifest(&self, game: &Game) -> Result<SwapManifest, SwapError> {
        let path = self.manifest_path(game);
        let empty = || SwapManifest {
            game_name: game.name.clone(),
            ..SwapManifest::default()
        };
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(empty()),
            Err(e) => return Err(unreadable(game, &path, &e.to_string())),
        };
        match json::from_slice::<SwapManifest>(&bytes) {
            Ok(mut manifest) => {
                // Records written before swaps could span directories carry their single
                // location in the flat fields; migrating on read keeps one code path.
                for file in &mut manifest.files {
                    file.normalize();
                }
                Ok(manifest)
            }
            Err(e) => Err(unreadable(game, &path, &e.to_string())),
        }
    }

    fn save_manifest(&self, game: &Game, manifest: &mut SwapManifest) -> Result<(), SwapError> {
        manifest.game_name = game.name.clone();
        let text = json::to_string(manifest).map_err(BackupError::from)?;
        backup::atomic_write(&self.manifest_path(game), text.as_bytes())?;
        Ok(())
    }

    /// The record for describing state: empty when it cannot be read, so a game's page
    /// still renders. The paths that write go through [`Self::load_manifest`].
    fn safe_manifest(&self, game: &Game) -> SwapManifest {
        self.load_manifest(game).unwrap_or_else(|e| {
            crate::log!("[Swap] Could not read swap records for {}: {e}", game.name);
            SwapManifest {
                game_name: game.name.clone(),
                ..SwapManifest::default()
            }
        })
    }

    /// True when this game has anything swapped, so its backup is still needed. An
    /// unreadable record counts as yes.
    pub fn has_swaps(&self, game: &Game) -> bool {
        match self.load_manifest(game) {
            Ok(m) => {
                !m.files.is_empty()
                    || fsr4::has_record_for_directory(&self.store, Path::new(&game.install_path))
            }
            Err(_) => true,
        }
    }

    /// As [`Self::has_swaps`] for a folder with no scanned game, for the Storage page,
    /// which must not offer to delete a backup a swap depends on.
    pub fn has_swaps_for_directory(&self, game_dir: &Path) -> bool {
        if fsr4::has_record_for_directory(&self.store, game_dir) {
            return true;
        }
        let path = self
            .store
            .backup_root(game_dir)
            .join(SWAP_MANIFEST_FILE_NAME);
        let Ok(bytes) = fs::read(&path) else {
            return false;
        };
        match json::from_slice::<SwapManifest>(&bytes) {
            Ok(m) => !m.files.is_empty(),
            // Unreadable means "there may be swaps": keeps the backup out of the
            // deletable pile.
            Err(_) => true,
        }
    }

    // ── What can be swapped in this game ────────────────────────────────────

    /// One row per swappable DLL actually present in the game, in display order. Only
    /// files that are there: this route replaces a library the game already ships.
    pub fn slots(&self, game: &Game) -> Vec<SwapSlot> {
        let manifest = self.safe_manifest(game);
        let install = Path::new(&game.install_path);
        let optiscaler = self.store.load_manifest(install);
        let fsr4_files = fsr4::written_names(&self.store, install);

        let mut by_name: Vec<(String, Vec<SwapCopy>)> = Vec::new();
        for component in &game.detected_components {
            let Some(definition) = swappable::for_file(&component.file_name) else {
                continue;
            };
            // A retired file still needs a row where it already swapped one, so the game
            // can be put back; nowhere else.
            if swappable::is_retired(definition.file_name)
                && !manifest
                    .files
                    .iter()
                    .any(|f| f.file_name.eq_ignore_ascii_case(definition.file_name))
            {
                continue;
            }
            let Some(path) = resolve_component_path(game, component) else {
                continue;
            };
            let Some(dir) = path.parent().map(|d| d.to_string_lossy().into_owned()) else {
                continue;
            };
            if dir.is_empty() {
                continue;
            }

            let index = match by_name
                .iter()
                .position(|(n, _)| n.eq_ignore_ascii_case(definition.file_name))
            {
                Some(i) => i,
                None => {
                    by_name.push((definition.file_name.to_string(), Vec::new()));
                    by_name.len() - 1
                }
            };
            let copies = &mut by_name[index].1;
            // The same directory can appear twice if the scan reached it by two routes.
            if copies
                .iter()
                .any(|c| c.directory.eq_ignore_ascii_case(&dir))
            {
                continue;
            }
            copies.push(SwapCopy {
                directory: dir,
                version: component.version.clone(),
                fsr_version: component.fsr_version.clone(),
                file_name: definition.file_name.to_string(),
            });
        }

        let mut slots: Vec<SwapSlot> = by_name
            .into_iter()
            .map(|(file_name, mut copies)| {
                let swapped = manifest
                    .files
                    .iter()
                    .find(|f| f.file_name.eq_ignore_ascii_case(&file_name))
                    .cloned();
                // Shallowest first, so the row shows the copy a player would recognise
                // as "the game's" rather than one buried in an engine subfolder.
                copies.sort_by(|a, b| {
                    a.directory
                        .len()
                        .cmp(&b.directory.len())
                        .then_with(|| a.directory.to_lowercase().cmp(&b.directory.to_lowercase()))
                });
                let verdict = judge(
                    &file_name,
                    swapped.as_ref(),
                    optiscaler.as_ref(),
                    &fsr4_files,
                );
                SwapSlot {
                    file_name,
                    copies,
                    swapped,
                    verdict,
                }
            })
            .collect();
        slots.sort_by_key(|s| swappable::display_order(&s.file_name));
        slots
    }

    /// The swaps an OptiScaler install would overwrite, so the install screen can warn
    /// (not refuse: OptiScaler is the more capable route).
    pub fn swaps_optiscaler_would_overwrite(&self, game: &Game) -> Vec<String> {
        let mut names: Vec<String> = self
            .safe_manifest(game)
            .files
            .into_iter()
            .map(|f| f.file_name)
            .filter(|n| {
                SENSITIVE_ARTIFACTS
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(n))
            })
            .collect();
        names.sort_by_key(|n| swappable::display_order(n));
        names
    }

    // ── Doing it ────────────────────────────────────────────────────────────

    /// Puts a library build into the game, backing up whatever is there first, in every
    /// directory the DLL was found in.
    ///
    /// Back up every copy and verify every backup, record it, and only then overwrite
    /// anything. A failure in the backup phase leaves the game untouched. A failure while
    /// writing puts back what was written (for a first swap) so the game is as it was.
    pub fn swap(
        &self,
        game: &Game,
        slot: &SwapSlot,
        build: &SwapBuild,
    ) -> Result<SwappedFile, SwapError> {
        if !slot.verdict.allowed {
            return refused(slot.verdict.reason.clone());
        }
        if !build.file_name.eq_ignore_ascii_case(&slot.file_name) {
            return refused(format!(
                "Cannot install {} as {}: a DLL has to keep its own name, because the name is \
                 what the game loads.",
                build.file_name, slot.file_name
            ));
        }
        if !is_plain_file_name(&slot.file_name) {
            return refused(format!("{} is not a plain file name.", slot.file_name));
        }
        if !build.path.is_file() {
            return Err(SwapError::MissingFile(format!(
                "The library's copy of {} {} is gone. Re-add it from a game that has it, or \
                 import it again.",
                build.file_name, build.version
            )));
        }
        if slot.copies.is_empty() {
            return refused(format!(
                "{} is no longer in {}. Re-scan the game and try again.",
                slot.file_name, game.name
            ));
        }
        for copy in &slot.copies {
            ensure_inside(game, &copy.directory)?;
        }
        // The generation guard: the last place a cross-generation build can be stopped.
        if let Some(mismatch) = cross_generation_reason_for_path(slot, &build.path) {
            return refused(mismatch);
        }
        // A running game has its DLLs mapped; refuse and say why.
        refuse_while_running(game)?;

        let install = Path::new(&game.install_path);
        let mut manifest = self.load_manifest(game)?;
        let existing_index = manifest
            .files
            .iter()
            .position(|f| f.file_name.eq_ignore_ascii_case(&slot.file_name));
        let mut existing = match existing_index {
            Some(i) => {
                let mut f = manifest.files[i].clone();
                f.normalize();
                f
            }
            None => SwappedFile {
                file_name: slot.file_name.clone(),
                ..SwappedFile::default()
            },
        };
        let is_first_swap = existing_index.is_none();
        let had_copies = existing.copies.len();
        // A file OptiScaler's install put there is its own to replace and restore.
        let held_by_optiscaler = |directory: &str| {
            swapped::installed_by_optiscaler(
                &self.store,
                install,
                &path_of(directory, &slot.file_name),
            )
        };
        if slot.copies.iter().all(|c| held_by_optiscaler(&c.directory)) {
            return refused(format!(
                "OptiScaler's install put {} there, so swapping it would fight the install. \
                 Remove OptiScaler first, or change the upscaler from its overlay instead.",
                slot.file_name
            ));
        }

        // ── Phase 1: back up every copy we have not already backed up ───────
        let mut created: Vec<String> = Vec::new();
        for copy in &slot.copies {
            if let Some(known) = existing
                .copies
                .iter_mut()
                .find(|c| c.directory.eq_ignore_ascii_case(&copy.directory))
            {
                // Its original is stored already, unless the game has written this file
                // since: then that is what Undo must bring back.
                if !held_by_optiscaler(&copy.directory)
                    && let Err(e) = self.refresh_original(game, known, copy, &slot.file_name)
                {
                    self.drop_created(install, &created);
                    return Err(e);
                }
                continue;
            }
            if held_by_optiscaler(&copy.directory) {
                continue;
            }
            let target = path_of(&copy.directory, &slot.file_name);
            let mut record = SwappedCopy {
                directory: copy.directory.clone(),
                original_version: copy.version.clone(),
                existed_before: target.is_file(),
                // The very first copy of a first swap keeps the pre-multi-copy path, so
                // a record this version writes can still be reverted by an older build.
                backup_relative: if is_first_swap && existing.copies.is_empty() {
                    existing.legacy_backup_relative()
                } else {
                    backup_relative_for(
                        &game.install_path,
                        &copy.directory,
                        &slot.file_name,
                        BACKUP_PREFIX,
                    )
                },
                ..SwappedCopy::default()
            };

            if record.existed_before {
                record.original_sha256 = hash::sha256(&target);
                let outcome = match self.store.backup_file(
                    install,
                    Path::new(&copy.directory),
                    &slot.file_name,
                    Some(&record.backup_relative),
                ) {
                    Ok(o) => o,
                    Err(e) => {
                        self.drop_created(install, &created);
                        return failed(format!(
                            "Could not back up the game's own {} in {}: {e}. Nothing was changed.",
                            slot.file_name, copy.directory
                        ));
                    }
                };
                if outcome == BackupOutcome::SourceMissing {
                    self.drop_created(install, &created);
                    return failed(format!(
                        "Could not back up the game's own {} in {}; nothing was changed.",
                        slot.file_name, copy.directory
                    ));
                }
                if outcome == BackupOutcome::BackedUp {
                    created.push(record.backup_relative.clone());
                }
                let stored = stored_hash(&self.store, install, &record.backup_relative);
                if record.original_sha256.is_some() && stored != record.original_sha256 {
                    self.drop_created(install, &created);
                    return failed(format!(
                        "The stored original of {} for {} does not match the file there now, so \
                         it is not safe to overwrite it. If an earlier swap was forgotten, remove \
                         its backup on the Storage page and try again. Nothing was changed.",
                        slot.file_name, copy.directory
                    ));
                }
                crate::log!(
                    "[Swap] Backed up the game's own {} from {}.",
                    slot.file_name,
                    copy.directory
                );
            }
            existing.copies.push(record);
        }

        // The record goes down before the first overwrite, so a crash halfway leaves
        // something Undo can finish from. Hashes are unknown until the write is done.
        let source_hash = hash::sha256(&build.path);
        for copy in &mut existing.copies {
            if !held_by_optiscaler(&copy.directory) {
                for left in copy
                    .installed_sha256
                    .take()
                    .into_iter()
                    .chain(source_hash.clone())
                {
                    if !copy.pending_sha256.contains(&left) {
                        copy.pending_sha256.push(left);
                    }
                }
            }
        }
        existing.installed_version = build.version.clone();
        existing.source_label = build.source_label.clone();
        existing.swapped_at_utc = utc_now_text();
        existing.mirror_first_copy();
        put_record(&mut manifest, existing.clone());
        if let Err(e) = self.save_manifest(game, &mut manifest) {
            self.drop_created(install, &created);
            return Err(e);
        }

        // ── Phase 2: write every copy ───────────────────────────────────────
        let mut failures: Vec<String> = Vec::new();
        for record in &mut existing.copies {
            let target = path_of(&record.directory, &slot.file_name);
            if held_by_optiscaler(&record.directory) {
                continue;
            }
            let outcome = install_file(&build.path, &target)
                .map_err(|e| (e.to_string(), Some(e.kind())))
                .and_then(|_| {
                    let written = hash::sha256(&target);
                    if written.is_some() && written == source_hash {
                        Ok(written)
                    } else {
                        Err((format!("{} did not copy correctly", slot.file_name), None))
                    }
                });
            match outcome {
                Ok(h) => {
                    record.installed_sha256 = h;
                    record.pending_sha256.clear();
                }
                Err((message, kind)) => {
                    crate::log!(
                        "[Swap] Could not write {} to {}: {message}",
                        slot.file_name,
                        record.directory
                    );
                    failures.push(format!(
                        "{} ({})",
                        record.directory,
                        describe_write_failure(&message, kind, game)
                    ));
                }
            }
        }

        if !failures.is_empty() {
            let total = existing.copies.len();
            // A first swap is rolled back whole: the game is left exactly as it was.
            if had_copies == 0 {
                let leftovers = self.restore_copies(game, &slot.file_name, &existing.copies);
                if leftovers.is_empty() {
                    manifest
                        .files
                        .retain(|f| !f.file_name.eq_ignore_ascii_case(&slot.file_name));
                    let saved = self.save_manifest(game, &mut manifest);
                    // A record that could not be taken back still needs its originals.
                    if saved.is_ok() {
                        for copy in existing.copies.iter().filter(|c| c.existed_before) {
                            try_delete_stored_backup(&self.store, install, &copy.backup_relative);
                        }
                    }
                    analyze::invalidate_cache_for_path(install);
                    saved?;
                    return failed(format!(
                        "{} could not be replaced: {}. Everything that was written has been put \
                         back.",
                        slot.file_name,
                        failures.join("; ")
                    ));
                }
                analyze::invalidate_cache_for_path(install);
                return failed(format!(
                    "{} could not be replaced: {}. Some files could not be put back ({}); Undo on \
                     the game's page tries again.",
                    slot.file_name,
                    failures.join("; "),
                    leftovers.join("; ")
                ));
            }

            // Later swap over an earlier one: keep the record, so Undo restores the originals.
            existing.mirror_first_copy();
            put_record(&mut manifest, existing);
            let _ = self.save_manifest(game, &mut manifest);
            analyze::invalidate_cache_for_path(install);
            return failed(format!(
                "{} was replaced in {} of {total} places, but not in {}. The game may still load \
                 the old build. Reverting puts back what was changed.",
                slot.file_name,
                total - failures.len(),
                failures.join("; ")
            ));
        }

        existing.mirror_first_copy();
        put_record(&mut manifest, existing.clone());
        self.save_manifest(game, &mut manifest)?;
        // The analyzer caches on the folder's write stamp, which overwriting in place
        // does not change.
        analyze::invalidate_cache_for_path(install);
        crate::log!(
            "[Swap] {}: {} -> {} ({}) in {} place(s).",
            game.name,
            slot.file_name,
            build.version,
            build.source_label,
            existing.copies.len()
        );
        Ok(existing)
    }

    fn installed_over(&self, game: &Game, copy: &SwappedCopy, file_name: &str) -> bool {
        swapped::installed_over(
            &self.store,
            Path::new(&game.install_path),
            &path_of(&copy.directory, file_name),
            copy.installed_sha256.as_deref(),
            copy.original_sha256.as_deref(),
        )
    }

    /// Whether undo may write at this copy: it is still the build this app installed, it
    /// is the game's own already (an undo that was interrupted), or all that has changed
    /// it since is an OptiScaler install laid over the swap.
    fn can_put_back(&self, game: &Game, copy: &SwappedCopy, file_name: &str) -> bool {
        still_ours(copy, file_name)
            || copy.original_sha256.as_deref().is_some_and(|h| {
                hash::sha256(path_of(&copy.directory, file_name)).is_some_and(|now| now == h)
            })
            || self.installed_over(game, copy, file_name)
    }

    /// Whether the file at this copy is known to be replaceable: a build this app put
    /// there, the game's own, or what an install laid over the swap. Stricter than
    /// [`still_ours`], which gives an old record with no hash the benefit of the doubt.
    fn wrote_or_stored(&self, game: &Game, copy: &SwappedCopy, file_name: &str) -> bool {
        let Some(now) = hash::sha256(path_of(&copy.directory, file_name)) else {
            return false;
        };
        copy.installed_sha256.as_ref() == Some(&now)
            || copy.pending_sha256.contains(&now)
            || copy.original_sha256.as_ref() == Some(&now)
            || self.installed_over(game, copy, file_name)
    }

    /// Where the file at a copy this app swapped is neither its build nor the stored
    /// original, a game update has replaced it: it becomes the original, and the older one
    /// is copied to the leftovers folder.
    fn refresh_original(
        &self,
        game: &Game,
        record: &mut SwappedCopy,
        copy: &SwapCopy,
        file_name: &str,
    ) -> Result<(), SwapError> {
        let target = path_of(&record.directory, file_name);
        let Some(now) = hash::sha256(&target) else {
            return Ok(());
        };
        if still_ours(record, file_name) || record.original_sha256.as_ref() == Some(&now) {
            return Ok(());
        }
        let install = Path::new(&game.install_path);
        let stored = self.store.files_dir(install).join(&record.backup_relative);
        let failed = |e: String| {
            SwapError::Failed(format!(
                "Could not back up the {file_name} the game now has in {}: {e}. Nothing was \
                 changed.",
                record.directory
            ))
        };
        if record.existed_before && stored.is_file() {
            swapped::keep_aside(install, file_name, &stored).map_err(|e| failed(e.to_string()))?;
        }
        self.store
            .backup_file_replacing(
                install,
                Path::new(&record.directory),
                file_name,
                Some(&record.backup_relative),
            )
            .map_err(|e| failed(e.to_string()))?;
        record.original_sha256 = Some(now);
        record.original_version = copy.version.clone();
        record.existed_before = true;
        crate::log!(
            "[Swap] The game has replaced {file_name} in {}; that file is its original now.",
            record.directory
        );
        Ok(())
    }

    /// Copies the stored originals of `copies` to the leftovers folder, ahead of the
    /// record that points to them being dropped.
    fn set_originals_aside(
        &self,
        install: &Path,
        file_name: &str,
        copies: &[SwappedCopy],
    ) -> Result<(), SwapError> {
        for copy in copies {
            let stored = self.store.files_dir(install).join(&copy.backup_relative);
            if !copy.existed_before || !stored.is_file() {
                continue;
            }
            let name = swapped::aside_name(install, &path_of(&copy.directory, file_name));
            let at = swapped::keep_aside(install, &name, &stored).map_err(|e| {
                SwapError::Failed(format!(
                    "Could not keep a copy of the original {file_name}: {e}. The record is kept."
                ))
            })?;
            crate::log!("[Swap] The original {name} is at {}", at.display());
        }
        Ok(())
    }

    fn drop_created(&self, install: &Path, created: &[String]) {
        for relative in created {
            try_delete_stored_backup(&self.store, install, relative);
        }
    }

    /// Puts each copy back, or removes it when nothing was there before. Returns what
    /// failed, as player-readable text.
    fn restore_copies(&self, game: &Game, file_name: &str, copies: &[SwappedCopy]) -> Vec<String> {
        let install = Path::new(&game.install_path);
        let mut failures = Vec::new();
        for copy in copies {
            let target = path_of(&copy.directory, file_name);
            discard_partial_copy(&target);
            // Already what undo promises: whatever the store holds by now stays out of it.
            if copy.existed_before
                && copy.original_sha256.is_some()
                && hash::sha256(&target) == copy.original_sha256
            {
                let stored = self.store.files_dir(install).join(&copy.backup_relative);
                if stored.is_file()
                    && hash::sha256(&stored) != copy.original_sha256
                    && let Err(e) = swapped::keep_aside(install, file_name, &stored)
                {
                    failures.push(format!("{} (could not keep a copy: {e})", copy.directory));
                }
                continue;
            }
            let result: Result<(), (String, Option<io::ErrorKind>)> = if copy.existed_before {
                match self.store.restore_file(
                    install,
                    Path::new(&copy.directory),
                    file_name,
                    Some(&copy.backup_relative),
                ) {
                    Ok(true) => {
                        if let Some(expected) =
                            copy.original_sha256.as_deref().filter(|h| !h.is_empty())
                            && let Some(restored) = hash::sha256(&target)
                            && restored != expected
                        {
                            crate::log!(
                                "[Swap] Restored {file_name} in {} but its hash does not match \
                                 what was recorded.",
                                copy.directory
                            );
                        }
                        Ok(())
                    }
                    Ok(false) => {
                        failures.push(format!(
                            "{} (its stored original is missing)",
                            copy.directory
                        ));
                        continue;
                    }
                    Err(e) => Err((e.to_string(), backup_error_kind(&e))),
                }
            } else if target.is_file() {
                // There was no file here before the swap, so putting it back means
                // removing ours.
                fsutil::remove_file(&target).map_err(|e| (e.to_string(), Some(e.kind())))
            } else {
                Ok(())
            };
            if let Err((message, kind)) = result {
                crate::log!(
                    "[Swap] Could not revert {file_name} in {}: {message}",
                    copy.directory
                );
                failures.push(format!(
                    "{} ({})",
                    copy.directory,
                    describe_write_failure(&message, kind, game)
                ));
            }
        }
        failures
    }

    /// Puts the game's own DLL back.
    ///
    /// Refuses when what is on disk is not the build this app installed: a game patch or
    /// another tool has been through, and restoring a backup from before that would undo
    /// their work. `force` is for a user who has been told that.
    ///
    /// A file about to be overwritten that this app cannot say it wrote is copied to the
    /// leftovers folder first. Returns where those copies are.
    pub fn revert(
        &self,
        game: &Game,
        swapped: &SwappedFile,
        force: bool,
    ) -> Result<Vec<PathBuf>, SwapError> {
        let mut swapped = swapped.clone();
        swapped.normalize();

        if !is_plain_file_name(&swapped.file_name) {
            return refused(format!("{} is not a plain file name.", swapped.file_name));
        }
        if swapped.copies.is_empty() {
            return refused(format!(
                "The record of the swap of {} names no location, so there is nothing to put \
                 back. Re-scan the game.",
                swapped.file_name
            ));
        }
        for copy in &swapped.copies {
            ensure_inside(game, &copy.directory)?;
        }
        refuse_while_running(game)?;

        // Check every copy before touching any: a partial revert would leave the game
        // mixing its original in one place with our build in another.
        if !force {
            for copy in &swapped.copies {
                if !self.can_put_back(game, copy, &swapped.file_name) {
                    return refused(format!(
                        "{} in {} is no longer the build this app installed \u{2014} the game has \
                         probably been patched, or another tool has replaced it. Restoring the \
                         older original over it would undo that change.",
                        swapped.file_name, copy.directory
                    ));
                }
            }
        }

        let install = Path::new(&game.install_path);
        let mut manifest = self.load_manifest(game)?;
        // Where an install was laid over this swap, asked before the files change.
        let under: Vec<&SwappedCopy> = swapped
            .copies
            .iter()
            .filter(|c| self.installed_over(game, c, &swapped.file_name))
            .collect();
        let mut kept = Vec::new();
        for copy in &swapped.copies {
            let target = path_of(&copy.directory, &swapped.file_name);
            if !target.is_file() || self.wrote_or_stored(game, copy, &swapped.file_name) {
                continue;
            }
            let name = swapped::aside_name(install, &target);
            let at = swapped::keep_aside(install, &name, &target).map_err(|e| {
                SwapError::Failed(format!(
                    "Could not keep a copy of the {} now in {}: {e}. Nothing was changed.",
                    swapped.file_name, copy.directory
                ))
            })?;
            crate::log!("[Swap] Kept the changed {name} at {}", at.display());
            kept.push(at);
        }
        let failures = self.restore_copies(game, &swapped.file_name, &swapped.copies);

        if !failures.is_empty() {
            // The record stays, so the copies that did revert are still accounted for and
            // the ones that did not can be tried again.
            analyze::invalidate_cache_for_path(install);
            return failed(format!(
                "{} could not be put back in {}. {}{}",
                swapped.file_name,
                failures.join("; "),
                if failures.len() < swapped.copies.len() {
                    "The other places were restored."
                } else {
                    "Nothing was restored."
                },
                if swapped.copies.iter().any(|c| c.existed_before) {
                    " The stored originals are kept."
                } else {
                    ""
                }
            ));
        }

        for copy in under {
            swapped::rebase_original(
                &self.store,
                install,
                &path_of(&copy.directory, &swapped.file_name),
                copy.existed_before,
            )?;
        }
        manifest
            .files
            .retain(|f| !f.file_name.eq_ignore_ascii_case(&swapped.file_name));
        self.save_manifest(game, &mut manifest)?;

        // Nothing is left to point at, so drop the stored originals too.
        for copy in &swapped.copies {
            try_delete_stored_backup(&self.store, install, &copy.backup_relative);
        }
        analyze::invalidate_cache_for_path(install);
        crate::log!(
            "[Swap] {}: reverted {} to the game's own build in {} place(s).",
            game.name,
            swapped.file_name,
            swapped.copies.len()
        );
        Ok(kept)
    }

    /// Restores every copy this app still owns, leaves any that something else has
    /// replaced, and clears the record either way. The way out once a game has patched a
    /// swapped DLL and an ordinary revert refuses. The originals of the copies left alone
    /// are kept: they become spent backups the Storage page can remove.
    ///
    /// Returns the directories left alone, for the caller to report.
    pub fn revert_what_remains(
        &self,
        game: &Game,
        swapped: &SwappedFile,
    ) -> Result<Vec<String>, SwapError> {
        let mut swapped = swapped.clone();
        swapped.normalize();
        refuse_while_running(game)?;

        let (ours, replaced): (Vec<SwappedCopy>, Vec<SwappedCopy>) = swapped
            .copies
            .iter()
            .cloned()
            .partition(|c| self.can_put_back(game, c, &swapped.file_name));

        if replaced.is_empty() {
            self.revert(game, &swapped, false)?;
            return Ok(Vec::new());
        }

        let install = Path::new(&game.install_path);
        self.set_originals_aside(install, &swapped.file_name, &replaced)?;

        if !ours.is_empty() {
            // A record naming only the copies still ours, so the tested revert path does
            // the restoring and drops exactly those stored originals. The hashes were
            // just checked, which is why it does not check them again.
            let restorable = SwappedFile {
                file_name: swapped.file_name.clone(),
                copies: ours,
                ..SwappedFile::default()
            };
            self.revert(game, &restorable, true)?;
        } else {
            let mut manifest = self.load_manifest(game)?;
            manifest
                .files
                .retain(|f| !f.file_name.eq_ignore_ascii_case(&swapped.file_name));
            self.save_manifest(game, &mut manifest)?;
            analyze::invalidate_cache_for_path(Path::new(&game.install_path));
        }

        crate::log!(
            "[Swap] {}: forgot the swap of {}. Something else had replaced it in {}, so those \
             were left alone and their originals are kept as spent backups.",
            game.name,
            swapped.file_name,
            if replaced.len() == 1 {
                "1 place".to_string()
            } else {
                format!("{} places", replaced.len())
            }
        );
        Ok(replaced.into_iter().map(|c| c.directory).collect())
    }

    /// Drops records whose file is no longer where it was installed (the game was moved,
    /// verified or reinstalled). The stored original is kept: it may be the only copy.
    /// Returns how many records were dropped.
    pub fn forget_stale_swaps(&self, game: &Game) -> Result<usize, SwapError> {
        let mut manifest = self.safe_manifest(game);
        for file in &mut manifest.files {
            file.normalize();
        }
        // Stale only when no copy survives: one copy of a multi-copy swap disappearing is
        // a partly verified game, not a swap that has gone away.
        let is_stale = |f: &SwappedFile| {
            f.copies.is_empty()
                || f.copies
                    .iter()
                    .all(|c| !path_of(&c.directory, &f.file_name).is_file())
        };
        let stale: Vec<String> = manifest
            .files
            .iter()
            .filter(|f| is_stale(f))
            .map(|f| f.file_name.clone())
            .collect();
        if stale.is_empty() {
            return Ok(0);
        }
        let install = Path::new(&game.install_path);
        let gone: Vec<SwappedFile> = manifest
            .files
            .iter()
            .filter(|f| is_stale(f))
            .cloned()
            .collect();
        for file in &gone {
            self.set_originals_aside(install, &file.file_name, &file.copies)?;
        }
        for name in &stale {
            crate::log!(
                "[Swap] {}: {name} is no longer where it was installed; forgetting the swap but \
                 keeping the backed-up original.",
                game.name
            );
        }
        manifest.files.retain(|f| !is_stale(f));
        self.save_manifest(game, &mut manifest)?;
        Ok(stale.len())
    }
}

fn unreadable(game: &Game, path: &Path, why: &str) -> SwapError {
    SwapError::Refused(format!(
        "The record of swapped files for {} could not be read ({why}). It is at {}; the \
         original DLLs are in the same folder under '{BACKUP_PREFIX}'.",
        game.name,
        path.display()
    ))
}

fn backup_error_kind(e: &BackupError) -> Option<io::ErrorKind> {
    match e {
        BackupError::Io { source, .. } => Some(source.kind()),
        _ => None,
    }
}

fn put_record(manifest: &mut SwapManifest, record: SwappedFile) {
    match manifest
        .files
        .iter_mut()
        .find(|f| f.file_name.eq_ignore_ascii_case(&record.file_name))
    {
        Some(slot) => *slot = record,
        None => manifest.files.push(record),
    }
}

/// What a detected component's file is, when it is there: the path a swap would write.
pub(crate) fn resolve_component_path(
    game: &Game,
    component: &DetectedComponent,
) -> Option<PathBuf> {
    crate::manage::dll_library::resolve_component_path(game, &component.relative_path)
}

/// Whether a swap of this file can be offered.
///
/// The one hard refusal is a file OptiScaler is already responsible for: `libxess.dll` is
/// on both lists, and two components each believing they own it would restore each
/// other's build over the game's original.
fn judge(
    file_name: &str,
    swapped: Option<&SwappedFile>,
    optiscaler: Option<&InstallationManifest>,
    fsr4_files: &HashSet<String>,
) -> SwapVerdict {
    // Part of the FSR 4 set, which is written and undone as one.
    if fsr4_files.contains(&file_name.to_lowercase()) {
        return SwapVerdict::no(format!(
            "{file_name} is part of the FSR 4 files this app set up in the game. Undo that \
             first (\u{201c}FSR 4 without OptiScaler\u{201d} on this page), then swap."
        ));
    }
    // A file this app has stopped swapping: reverting stays available, installing does not.
    if swappable::is_retired(file_name) {
        return SwapVerdict::no(format!(
            "This app does not swap {file_name}: OptiScaler installs and manages it instead. \
             Reverting to your game's own build still works."
        ));
    }
    // Already ours: reverting is always allowed, so this is not a refusal.
    if swapped.is_some() {
        return SwapVerdict::ok();
    }
    let Some(optiscaler) = optiscaler else {
        return SwapVerdict::ok();
    };
    if !optiscaler
        .operation_status
        .eq_ignore_ascii_case("committed")
    {
        return SwapVerdict::ok();
    }
    let owned = optiscaler
        .installed_files
        .iter()
        .chain(&optiscaler.expected_final_markers)
        .any(|f| f.eq_ignore_ascii_case(file_name));
    if owned {
        return SwapVerdict::no(format!(
            "OptiScaler installed this copy of {file_name}, so swapping it would fight the \
             OptiScaler install. Remove OptiScaler first, or change the upscaler from its \
             overlay instead."
        ));
    }
    // Not currently OptiScaler's, though on the list of files an install may replace:
    // allowed, since a later OptiScaler install would overwrite the swap.
    SwapVerdict::ok()
}

/// True when this copy is still the build this app installed. A missing file counts as
/// ours: there is nothing of anybody else's to overwrite.
fn still_ours(copy: &SwappedCopy, file_name: &str) -> bool {
    let path = path_of(&copy.directory, file_name);
    if !path.is_file() {
        return true;
    }
    let Some(actual) = hash::sha256(&path) else {
        return true;
    };
    match copy.installed_sha256.as_deref().filter(|h| !h.is_empty()) {
        Some(expected) => actual == expected,
        // An older record of an unfinished write says nothing about what may be here.
        None if copy.pending_sha256.is_empty() => true,
        None => {
            copy.pending_sha256.contains(&actual) || copy.original_sha256.as_ref() == Some(&actual)
        }
    }
}

/// Whether this app's swap still stands, by hashing what is actually in the game. A game
/// patch replaces the DLL, and restoring the older original would undo the patch.
pub fn standing_of(swapped: Option<&SwappedFile>) -> SwapStanding {
    let Some(swapped) = swapped else {
        return SwapStanding::NotOurs;
    };
    let mut swapped = swapped.clone();
    swapped.normalize();
    if swapped.copies.is_empty() {
        return SwapStanding::NotOurs;
    }
    let ours = swapped
        .copies
        .iter()
        .filter(|c| still_ours(c, &swapped.file_name))
        .count();
    if ours == swapped.copies.len() {
        SwapStanding::Intact
    } else if ours == 0 {
        SwapStanding::Replaced
    } else {
        SwapStanding::PartlyReplaced
    }
}

/// How many copies of this swap something else has replaced.
pub fn replaced_copies(swapped: &SwappedFile) -> usize {
    let mut swapped = swapped.clone();
    swapped.normalize();
    swapped
        .copies
        .iter()
        .filter(|c| !still_ours(c, &swapped.file_name))
        .count()
}

// ── FidelityFX generations ──────────────────────────────────────────────────

/// What the file now in the game is, by generation.
pub fn current_role(slot: &SwapSlot) -> FidelityFxRole {
    layout::identify(
        &slot.file_name,
        slot.version(),
        slot.copies.first().and_then(|c| c.fsr_version.as_deref()),
    )
}

/// What a candidate file on disk is, read out of the file itself.
pub fn role_of(file_name: &str, path: &Path) -> FidelityFxRole {
    if !path.is_file() {
        return FidelityFxRole::NotFidelityFx;
    }
    let file_version = pe::inspect(path).ok().and_then(|p| version_of(&p));
    let effect = fidelityfx_version::from_binary(path);
    layout::identify(file_name, file_version.as_deref(), effect.as_deref())
}

/// Why this build cannot replace what the game has, when the two are FidelityFX files of
/// different SDK generations; `None` when nothing is in the way. Both sides are read from
/// the binaries rather than trusted from a name.
pub fn cross_generation_reason(slot: &SwapSlot, candidate: FidelityFxRole) -> Option<String> {
    let current = current_role(slot);
    if current == FidelityFxRole::NotFidelityFx {
        return None;
    }
    layout::explain_mismatch(current, candidate).map(|why| format!("This build is {why}"))
}

/// The same guard for a candidate still on disk.
pub fn cross_generation_reason_for_path(slot: &SwapSlot, candidate: &Path) -> Option<String> {
    cross_generation_reason(slot, role_of(&slot.file_name, candidate))
}

/// How a build's version should read: for everything but FidelityFX the file version; for
/// a FidelityFX runtime the FSR version comes out of the binary.
pub fn describe_build(file_name: &str, version: &str, path: &Path) -> String {
    if !layout::is_fidelity_fx(file_name) {
        return version.to_string();
    }
    let effect = if path.is_file() {
        fidelityfx_version::from_binary(path)
    } else {
        None
    };
    layout::describe(file_name, Some(version), effect.as_deref())
}

#[cfg(test)]
#[path = "dll_tests.rs"]
mod tests;
