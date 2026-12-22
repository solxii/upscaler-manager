// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/Fsr4SwapService.cs: FSR 4 without OptiScaler, by replacing the game's
//! own FidelityFX files, and taking it out again as one unit.
//!
//! A set of files that only work together is not a swap of one DLL, so this keeps its own
//! record (`fsr4swap.json`) beside the swap record: every file it overwrote has its
//! original in the per-game backup store under `fsr4swap/`, every file it created is
//! listed, and undo restores the lot. The plan itself comes from
//! [`crate::components::fsr4_swap`]; this module reads the files, checks the guards and
//! does the writing.
//!
//! Safety: every target lies inside the game folder; every overwritten file is backed up
//! and verified before anything is written; the record is saved before the first
//! overwrite; a failed write puts back everything written so far.

use super::dll::{
    DllSwapService, SwapError, SwapStanding, backup_relative_for, describe_write_failure,
    discard_partial_copy, ensure_inside, is_plain_file_name, refuse_while_running,
    running_process_in, try_delete_stored_backup, utc_now_text,
};
use crate::analyze;
use crate::backup::{self, BackupError, BackupOutcome, BackupStore};
use crate::components::fidelityfx_files::{self, version_of};
use crate::components::fidelityfx_layout::{self as layout, FidelityFxRole};
use crate::components::fsr4_swap::{self, FidelityFxFile, Fsr4Plan, Fsr4Sources, Fsr4StepKind};
use crate::components::{fidelityfx_version, omniloader};
use crate::fsutil::{self, copy_atomic as install_file};
use crate::hash;
use crate::install::swapped;
use crate::models::{Fsr4SwapFile, Fsr4SwapManifest, Game, json};
use crate::pe;
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const MANIFEST_FILE_NAME: &str = "fsr4swap.json";

/// Where the originals go inside the per-game backup store, clear of the single-file swaps'.
const BACKUP_PREFIX: &str = "fsr4swap";

fn manifest_path(store: &BackupStore, game_dir: &Path) -> PathBuf {
    store.backup_root(game_dir).join(MANIFEST_FILE_NAME)
}

/// Whether the game directory has an FSR 4 record, for the Storage page, which works from
/// backup folders and must not offer to delete originals this depends on. An unreadable
/// record counts: it may still point at the only copy of a file.
pub fn has_record_for_directory(store: &BackupStore, game_dir: &Path) -> bool {
    let Ok(bytes) = fs::read(manifest_path(store, game_dir)) else {
        return false;
    };
    match json::from_slice::<Fsr4SwapManifest>(&bytes) {
        Ok(m) => !m.files.is_empty(),
        Err(_) => true,
    }
}

/// The (lower-case) names of the files this route wrote in a game, for the single-file
/// swap list to leave alone.
pub(crate) fn written_names(store: &BackupStore, game_dir: &Path) -> HashSet<String> {
    fs::read(manifest_path(store, game_dir))
        .ok()
        .and_then(|b| json::from_slice::<Fsr4SwapManifest>(&b).ok())
        .map(|m| {
            m.files
                .into_iter()
                .map(|f| f.file_name.to_lowercase())
                .collect()
        })
        .unwrap_or_default()
}

/// The FSR 4 upscaler a DLL is, read from its exports and version, or the reason it
/// cannot be one. A driver-style build (amdxcffx64.dll) needs a host to load it, and an
/// SDK 2 loader exports the same five functions as an upscaler, so the name alone is not
/// enough: a file under an unfamiliar name needs an FSR version table.
pub fn read_upscaler(path: &Path) -> Result<FidelityFxFile, String> {
    match omniloader::classify(path) {
        omniloader::OmniBuildKind::DriverStyle => {
            return Err(
                "it is a driver-style build (amdxcffx64.dll), which needs OptiScaler to load it"
                    .to_string(),
            );
        }
        omniloader::OmniBuildKind::NotUpscaler => {
            return Err("it is not an FSR upscaler".to_string());
        }
        omniloader::OmniBuildKind::Module => {}
    }

    let info = pe::inspect(path).unwrap_or_default();
    if !info.is_valid_pe || !info.is_64_bit {
        return Err("it is not a 64-bit DLL".to_string());
    }

    let effect = fidelityfx_version::from_binary(path);
    let by_name =
        fidelityfx_files::identify(path).is_some_and(|f| f.role == FidelityFxRole::Upscaler);
    if !by_name && effect.is_none() {
        return Err(
            "it carries no FSR version table, so it cannot be told apart from an SDK 2 loader"
                .to_string(),
        );
    }

    Ok(FidelityFxFile {
        full_path: path.to_path_buf(),
        role: FidelityFxRole::Upscaler,
        version: version_of(&info),
        fsr_version: effect,
    })
}

/// The SDK 2 loader and frame generation module among DLLs that come from one place. The
/// frame generation module is taken from the loader's own set only: pairing it with
/// another set's loader is a guess.
pub fn find_companions(dlls: &[PathBuf]) -> (Option<FidelityFxFile>, Option<FidelityFxFile>) {
    let identified: Vec<FidelityFxFile> = dlls
        .iter()
        .filter_map(|p| fidelityfx_files::identify(p))
        .collect();
    find_companions_in(&identified)
}

/// The same, for files that have already been identified.
pub fn find_companions_in(
    identified: &[FidelityFxFile],
) -> (Option<FidelityFxFile>, Option<FidelityFxFile>) {
    let Some(loader) = identified.iter().find(|f| f.role == FidelityFxRole::Loader) else {
        return (None, None);
    };
    (
        Some(loader.clone()),
        identified
            .iter()
            .find(|f| f.role == FidelityFxRole::FrameGeneration)
            .cloned(),
    )
}

fn kind_of(kind: Fsr4StepKind) -> &'static str {
    match kind {
        Fsr4StepKind::ReplaceRuntimeWithLoader => "loader",
        Fsr4StepKind::AddFrameGeneration => "frame generation",
        _ => "upscaler",
    }
}

fn target_of(file: &Fsr4SwapFile) -> PathBuf {
    fsutil::join_case(Path::new(&file.directory), &file.file_name)
}

/// True when a file is still what this app wrote, or still what was there before (which is
/// how a write that stopped halfway looks). A missing file counts too.
fn still_ours(file: &Fsr4SwapFile) -> bool {
    let path = target_of(file);
    if !path.is_file() {
        return true;
    }
    let Some(expected) = file.installed_sha256.as_deref().filter(|h| !h.is_empty()) else {
        return true;
    };
    match hash::sha256(&path) {
        Some(actual) => actual == expected || Some(&actual) == file.original_sha256.as_ref(),
        None => true,
    }
}

/// Whether the files this app wrote are still the ones in the game.
pub fn standing_of(manifest: Option<&Fsr4SwapManifest>) -> SwapStanding {
    let Some(manifest) = manifest.filter(|m| !m.files.is_empty()) else {
        return SwapStanding::NotOurs;
    };
    let ours = manifest.files.iter().filter(|f| still_ours(f)).count();
    if ours == manifest.files.len() {
        SwapStanding::Intact
    } else if ours == 0 {
        SwapStanding::Replaced
    } else {
        SwapStanding::PartlyReplaced
    }
}

/// FSR 4 without OptiScaler: set up, describe and undo.
pub struct Fsr4SwapService {
    swaps: DllSwapService,
}

impl Fsr4SwapService {
    /// Over the app-data backup store.
    pub fn new() -> Result<Self, SwapError> {
        Ok(Self {
            swaps: DllSwapService::new()?,
        })
    }

    pub fn with_store(store: BackupStore) -> Self {
        Self {
            swaps: DllSwapService::with_store(store),
        }
    }

    fn store(&self) -> &BackupStore {
        self.swaps.store()
    }

    fn path_for(&self, game: &Game) -> PathBuf {
        manifest_path(self.store(), Path::new(&game.install_path))
    }

    /// The record, or `None` when there is none. An error when it exists and cannot be
    /// read: writing over a game whose originals it names would lose them.
    pub fn load(&self, game: &Game) -> Result<Option<Fsr4SwapManifest>, SwapError> {
        let path = self.path_for(game);
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(unreadable(game, &path, &e.to_string())),
        };
        json::from_slice::<Fsr4SwapManifest>(&bytes)
            .map(Some)
            .map_err(|e| unreadable(game, &path, &e.to_string()))
    }

    /// The record for describing state: `None` when there is none or it cannot be read.
    pub fn current(&self, game: &Game) -> Option<Fsr4SwapManifest> {
        match self.load(game) {
            Ok(Some(m)) if !m.files.is_empty() => Some(m),
            Ok(_) => None,
            Err(e) => {
                crate::log!("[Fsr4] {e}");
                None
            }
        }
    }

    /// True when this app has FSR 4 files in the game.
    pub fn is_active(&self, game: &Game) -> bool {
        self.current(game).is_some()
    }

    fn save(&self, game: &Game, manifest: &mut Fsr4SwapManifest) -> Result<(), SwapError> {
        manifest.game_name = game.name.clone();
        let text = json::to_string(manifest).map_err(BackupError::from)?;
        backup::atomic_write(&self.path_for(game), text.as_bytes())?;
        Ok(())
    }

    /// Removes the record. False when it is still there, and so are its stored originals
    /// to be.
    fn forget(&self, game: &Game) -> bool {
        let path = self.path_for(game);
        if path.is_file()
            && let Err(e) = fsutil::remove_file(&path)
        {
            crate::log!("[Fsr4] Could not remove the record {}: {e}", path.display());
            return false;
        }
        true
    }

    // ── What can be done here ───────────────────────────────────────────────

    /// Every FidelityFX DX12 file in the game, found by contents as well as by name.
    pub fn scan(game: &Game) -> Vec<FidelityFxFile> {
        fidelityfx_files::scan(Path::new(&game.install_path))
    }

    /// True when OptiScaler is installed in the game, which brings FidelityFX files of its own.
    pub fn optiscaler_installed(&self, game: &Game) -> bool {
        if game.is_optiscaler_installed {
            return true;
        }
        if !game.executable_path.is_empty()
            && let Some(exe_dir) = Path::new(&game.executable_path).parent()
            && !exe_dir.as_os_str().is_empty()
            && self.store().has_valid_backup(exe_dir)
        {
            return true;
        }
        !game.install_path.is_empty()
            && self.store().has_valid_backup(Path::new(&game.install_path))
    }

    /// What stands in the way of setting this up now, in terms a player can act on, or
    /// `None`. Checked again when the files are written.
    pub fn refusal(&self, game: &Game) -> Option<String> {
        match self.load(game) {
            Ok(Some(m)) if !m.files.is_empty() => {
                return Some(format!(
                    "FSR 4 is already set up in {}. Undo it first to pick another build.",
                    game.name
                ));
            }
            Err(e) => return Some(e.to_string()),
            _ => {}
        }

        if self.optiscaler_installed(game) {
            return Some(format!(
                "OptiScaler is installed in {}, and it brings FidelityFX files of its own. \
                 Remove OptiScaler first, or pick FSR 4 in its install options instead.",
                game.name
            ));
        }

        match self.swaps.load_manifest(game) {
            Ok(m) => {
                let swapped: Vec<&str> = m
                    .files
                    .iter()
                    .filter(|f| layout::is_fidelity_fx(&f.file_name))
                    .map(|f| f.file_name.as_str())
                    .collect();
                if !swapped.is_empty() {
                    return Some(format!(
                        "{} was swapped from the upscaler libraries list. Put it back there \
                         first, so the game's own file is not lost.",
                        swapped.join(", ")
                    ));
                }
            }
            Err(e) => return Some(e.to_string()),
        }

        running_process_in(Path::new(&game.install_path)).map(|running| {
            format!(
                "{} looks like it is running ({running}). Close it first \u{2014} a DLL the game \
                 already has open cannot be replaced.",
                game.name
            )
        })
    }

    /// What setting up FSR 4 would do to this game, file by file. `game_files` defaults to
    /// a scan of the game folder.
    pub fn plan(
        &self,
        game: &Game,
        sources: &Fsr4Sources,
        game_files: Option<&[FidelityFxFile]>,
    ) -> Fsr4Plan {
        match game_files {
            Some(files) => fsr4_swap::plan(files, sources),
            None => fsr4_swap::plan(&Self::scan(game), sources),
        }
    }

    // ── Doing it ────────────────────────────────────────────────────────────

    /// Writes the files in `plan`, backing up whatever they replace.
    ///
    /// Back up every file and verify each backup, write the record, and only then
    /// overwrite anything. If a write fails, everything written so far is put back at
    /// once: half a set (a loader with no module behind it) is worse than none.
    pub fn apply(
        &self,
        game: &Game,
        plan: &Fsr4Plan,
        sources: &Fsr4Sources,
    ) -> Result<Fsr4SwapManifest, SwapError> {
        if let Some(reason) = &plan.refusal {
            return Err(SwapError::Refused(reason.clone()));
        }
        if let Some(blocked) = self.refusal(game) {
            return Err(SwapError::Refused(blocked));
        }

        let install = Path::new(&game.install_path);
        let mut seen: HashSet<String> = HashSet::new();
        for step in &plan.steps {
            if step.source_path.as_os_str().is_empty() || !step.source_path.is_file() {
                return Err(SwapError::MissingFile(format!(
                    "The file for {} is not available yet. Nothing was changed.",
                    step.file_name
                )));
            }
            if !is_plain_file_name(&step.file_name) {
                return Err(SwapError::Refused(format!(
                    "{} is not a plain file name. Nothing was changed.",
                    step.file_name
                )));
            }
            ensure_inside(game, &step.directory.to_string_lossy())?;
            let key = step
                .directory
                .join(&step.file_name)
                .to_string_lossy()
                .to_lowercase();
            if !seen.insert(key.clone()) {
                return Err(SwapError::Refused(format!(
                    "{key} would be written twice. Nothing was changed."
                )));
            }
        }

        let mut manifest = Fsr4SwapManifest {
            game_name: game.name.clone(),
            build_label: sources.label.clone(),
            build_version: sources.upscaler_version.clone().unwrap_or_default(),
            loses_frame_generation: plan.loses_frame_generation,
            applied_at_utc: utc_now_text(),
            ..Fsr4SwapManifest::default()
        };

        // ── Phase 1: back up everything that is there, and check each backup ──
        let mut created: Vec<String> = Vec::new();
        let phase1 = (|| -> Result<(), SwapError> {
            for step in &plan.steps {
                let directory = step.directory.to_string_lossy().into_owned();
                let target = fsutil::join_case(&step.directory, &step.file_name);
                let mut record = Fsr4SwapFile {
                    directory: directory.clone(),
                    file_name: step.file_name.clone(),
                    kind: kind_of(step.kind).to_string(),
                    existed_before: target.is_file(),
                    installed_sha256: hash::sha256(&step.source_path),
                    backup_relative: backup_relative_for(
                        &game.install_path,
                        &directory,
                        &step.file_name,
                        BACKUP_PREFIX,
                    ),
                    ..Fsr4SwapFile::default()
                };

                if record.existed_before {
                    record.original_sha256 = hash::sha256(&target);
                    record.original_version =
                        pe::inspect(&target).ok().and_then(|p| version_of(&p));

                    let outcome = self
                        .store()
                        .backup_file(
                            install,
                            &step.directory,
                            &step.file_name,
                            Some(&record.backup_relative),
                        )
                        .map_err(|e| {
                            SwapError::Failed(format!(
                                "Could not back up the game's own {} in {directory}: {e}; \
                                 nothing was changed.",
                                step.file_name
                            ))
                        })?;
                    if outcome == BackupOutcome::SourceMissing {
                        return Err(SwapError::Failed(format!(
                            "Could not back up the game's own {} in {directory}; nothing was \
                             changed.",
                            step.file_name
                        )));
                    }
                    if outcome == BackupOutcome::BackedUp {
                        created.push(record.backup_relative.clone());
                    }
                    let stored = hash::sha256(
                        self.store()
                            .files_dir(install)
                            .join(&record.backup_relative),
                    );
                    if record.original_sha256.is_some() && stored != record.original_sha256 {
                        return Err(SwapError::Failed(format!(
                            "The stored original of {} for {directory} does not match the file \
                             there now, so it is not safe to overwrite it. If an earlier setup \
                             was forgotten, remove its backup on the Storage page and try \
                             again. Nothing was changed.",
                            step.file_name
                        )));
                    }
                }
                manifest.files.push(record);
            }
            // Written before the first overwrite, so a crash halfway leaves a record
            // that Undo can finish from.
            self.save(game, &mut manifest)
        })();
        if let Err(e) = phase1 {
            for relative in &created {
                try_delete_stored_backup(self.store(), install, relative);
            }
            return Err(e);
        }

        // ── Phase 2: write ──────────────────────────────────────────────────
        let phase2 = (|| -> Result<(), (String, Option<io::ErrorKind>)> {
            for (step, record) in plan.steps.iter().zip(&manifest.files) {
                let target = fsutil::join_case(&step.directory, &step.file_name);
                install_file(&step.source_path, &target)
                    .map_err(|e| (e.to_string(), Some(e.kind())))?;
                if hash::sha256(&target) != record.installed_sha256 {
                    return Err((
                        format!(
                            "{} in {} did not copy correctly.",
                            step.file_name, record.directory
                        ),
                        None,
                    ));
                }
            }
            Ok(())
        })();

        if let Err((message, kind)) = phase2 {
            crate::log!(
                "[Fsr4] {}: writing failed ({message}); putting everything back.",
                game.name
            );
            let failures = self.restore_files(game, &manifest.files);
            let put = if failures.is_empty() {
                if self.forget(game) {
                    self.drop_backups(game, &manifest.files);
                }
                "Everything that was written has been put back.".to_string()
            } else {
                format!(
                    "Some files could not be put back ({}); Undo on the game's page tries again.",
                    failures.join("; ")
                )
            };
            analyze::invalidate_cache_for_path(install);
            return Err(SwapError::Failed(format!(
                "FSR 4 could not be written: {}. {put}",
                describe_write_failure(&message, kind, game)
            )));
        }

        analyze::invalidate_cache_for_path(install);
        crate::log!(
            "[Fsr4] {}: {} {} written to {} file(s), {} frame generation.",
            game.name,
            sources.label,
            sources.upscaler_version.as_deref().unwrap_or(""),
            manifest.files.len(),
            if plan.loses_frame_generation {
                "without"
            } else {
                "with"
            }
        );
        Ok(manifest)
    }

    // ── Undoing it ──────────────────────────────────────────────────────────

    fn require_record(&self, game: &Game) -> Result<Fsr4SwapManifest, SwapError> {
        match self.load(game)? {
            Some(m) if !m.files.is_empty() => {
                for file in &m.files {
                    // A record read from disk is not trusted to point outside the game.
                    ensure_inside(game, &file.directory)?;
                    if !is_plain_file_name(&file.file_name) {
                        return Err(SwapError::Refused(format!(
                            "{} is not a plain file name.",
                            file.file_name
                        )));
                    }
                }
                Ok(m)
            }
            _ => Err(SwapError::Refused(format!(
                "There is no FSR 4 setup in {} to undo.",
                game.name
            ))),
        }
    }

    /// Puts the game's own files back and removes the ones this route created.
    ///
    /// Refuses when a file is no longer what this app wrote: a game patch or another tool
    /// has been through, and restoring an older original would undo their work. `force`
    /// is for a user who has been told that.
    ///
    /// A file about to be overwritten that this app cannot say it wrote is copied to the
    /// leftovers folder first. Returns where those copies are.
    pub fn revert(&self, game: &Game, force: bool) -> Result<Vec<PathBuf>, SwapError> {
        let manifest = self.require_record(game)?;
        refuse_while_running(game)?;

        // Every file is checked before any is touched: a partial undo would leave a
        // loader from one set beside a module from another.
        if !force && let Some(file) = manifest.files.iter().find(|f| !self.can_put_back(game, f)) {
            return Err(SwapError::Refused(format!(
                "{} in {} is no longer the file this app wrote \u{2014} the game has probably \
                 been patched, or another tool has replaced it. Restoring the older original \
                 over it would undo that change.",
                file.file_name, file.directory
            )));
        }

        let install = Path::new(&game.install_path);
        let kept = self.keep_changed(game, &manifest.files)?;
        let failures = self.put_back(game, &manifest.files)?;
        if !failures.is_empty() {
            analyze::invalidate_cache_for_path(install);
            return Err(SwapError::Failed(format!(
                "FSR 4 could not be fully undone: {}. The record is kept, so Undo can be tried \
                 again, and the stored originals are kept.",
                failures.join("; ")
            )));
        }

        if self.forget(game) {
            self.drop_backups(game, &manifest.files);
        }
        analyze::invalidate_cache_for_path(install);
        crate::log!(
            "[Fsr4] {}: put the game's own files back ({} file(s)).",
            game.name,
            manifest.files.len()
        );
        Ok(kept)
    }

    /// Restores every file this app still owns, leaves any that something else has
    /// replaced, and clears the record either way: the way out once a game has patched a
    /// file. Returns the paths left alone.
    pub fn revert_what_remains(&self, game: &Game) -> Result<Vec<String>, SwapError> {
        let manifest = self.require_record(game)?;
        refuse_while_running(game)?;

        let (ours, replaced): (Vec<Fsr4SwapFile>, Vec<Fsr4SwapFile>) = manifest
            .files
            .iter()
            .cloned()
            .partition(|f| self.can_put_back(game, f));

        let install = Path::new(&game.install_path);
        self.set_originals_aside(game, &replaced)?;
        self.keep_changed(game, &ours)?;
        let failures = self.put_back(game, &ours)?;
        if !failures.is_empty() {
            analyze::invalidate_cache_for_path(install);
            return Err(SwapError::Failed(format!(
                "FSR 4 could not be fully undone: {}. The record is kept.",
                failures.join("; ")
            )));
        }

        // The originals of the files left alone stay in the store too: the Storage page can
        // remove them as spent backups.
        if self.forget(game) {
            self.drop_backups(game, &ours);
        }
        analyze::invalidate_cache_for_path(install);
        crate::log!(
            "[Fsr4] {}: forgot the FSR 4 setup; {} file(s) had been replaced since and were left \
             alone.",
            game.name,
            replaced.len()
        );
        Ok(replaced
            .iter()
            .map(|f| target_of(f).to_string_lossy().into_owned())
            .collect())
    }

    /// Drops the record when none of its files is in the game any more. The stored
    /// originals are copied to the leftovers folder first, where they can be found.
    pub fn forget_stale(&self, game: &Game) -> bool {
        let Some(manifest) = self.current(game) else {
            return false;
        };
        if manifest.files.iter().any(|f| target_of(f).is_file()) {
            return false;
        }
        if let Err(e) = self.set_originals_aside(game, &manifest.files) {
            crate::log!("[Fsr4] {e}");
            return false;
        }
        self.forget(game);
        crate::log!(
            "[Fsr4] {}: the FSR 4 files are gone from the game; forgetting the record.",
            game.name
        );
        true
    }

    /// Copies to the leftovers folder each file about to be overwritten that this app
    /// cannot say it wrote.
    fn keep_changed(&self, game: &Game, files: &[Fsr4SwapFile]) -> Result<Vec<PathBuf>, SwapError> {
        let install = Path::new(&game.install_path);
        let mut kept = Vec::new();
        for file in files {
            let target = target_of(file);
            let Some(now) = hash::sha256(&target) else {
                continue;
            };
            if file.installed_sha256.as_ref() == Some(&now)
                || file.original_sha256.as_ref() == Some(&now)
                || self.installed_over(game, file)
            {
                continue;
            }
            let name = swapped::aside_name(install, &target);
            let at = swapped::keep_aside(install, &name, &target).map_err(|e| {
                SwapError::Failed(format!(
                    "Could not keep a copy of the {name} now in the game: {e}. Nothing was \
                     changed."
                ))
            })?;
            crate::log!("[Fsr4] Kept the changed {name} at {}", at.display());
            kept.push(at);
        }
        Ok(kept)
    }

    /// Copies the stored originals of `files` to the leftovers folder, ahead of the record
    /// that points to them being dropped.
    fn set_originals_aside(&self, game: &Game, files: &[Fsr4SwapFile]) -> Result<(), SwapError> {
        let install = Path::new(&game.install_path);
        for file in files {
            let stored = self.store().files_dir(install).join(&file.backup_relative);
            if !file.existed_before || !stored.is_file() {
                continue;
            }
            let name = swapped::aside_name(install, &target_of(file));
            let at = swapped::keep_aside(install, &name, &stored).map_err(|e| {
                SwapError::Failed(format!(
                    "Could not keep a copy of the original {name}: {e}. The record is kept."
                ))
            })?;
            crate::log!("[Fsr4] The original {name} is at {}", at.display());
        }
        Ok(())
    }

    fn installed_over(&self, game: &Game, file: &Fsr4SwapFile) -> bool {
        swapped::installed_over(
            self.store(),
            Path::new(&game.install_path),
            &target_of(file),
            file.installed_sha256.as_deref(),
            file.original_sha256.as_deref(),
        )
    }

    /// As [`still_ours`], or changed only by an OptiScaler install laid over this setup.
    fn can_put_back(&self, game: &Game, file: &Fsr4SwapFile) -> bool {
        still_ours(file) || self.installed_over(game, file)
    }

    /// Undoes `files`, telling an install laid over them what the game's own now is.
    /// Returns what failed.
    fn put_back(&self, game: &Game, files: &[Fsr4SwapFile]) -> Result<Vec<String>, SwapError> {
        let under: Vec<&Fsr4SwapFile> = files
            .iter()
            .filter(|f| self.installed_over(game, f))
            .collect();
        // A file this setup added, and an install has since taken over, stays: it is
        // OptiScaler's now.
        let restore: Vec<Fsr4SwapFile> = files
            .iter()
            .filter(|f| f.existed_before || !under.iter().any(|u| target_of(u) == target_of(f)))
            .cloned()
            .collect();
        let failures = self.restore_files(game, &restore);
        if failures.is_empty() {
            for file in under {
                swapped::rebase_original(
                    self.store(),
                    Path::new(&game.install_path),
                    &target_of(file),
                    file.existed_before,
                )?;
            }
        }
        Ok(failures)
    }

    /// Puts each file back, or removes it when nothing was there before. Returns what failed.
    fn restore_files(&self, game: &Game, files: &[Fsr4SwapFile]) -> Vec<String> {
        let install = Path::new(&game.install_path);
        let mut failures = Vec::new();
        for file in files {
            let target = target_of(file);
            discard_partial_copy(&target);
            let result: Result<(), (String, Option<io::ErrorKind>)> = if file.existed_before {
                match self.store().restore_file(
                    install,
                    Path::new(&file.directory),
                    &file.file_name,
                    Some(&file.backup_relative),
                ) {
                    Ok(true) => {
                        if let Some(expected) =
                            file.original_sha256.as_deref().filter(|h| !h.is_empty())
                            && let Some(restored) = hash::sha256(&target)
                            && restored != expected
                        {
                            crate::log!(
                                "[Fsr4] Restored {} in {} but its hash does not match what was \
                                 recorded.",
                                file.file_name,
                                file.directory
                            );
                        }
                        Ok(())
                    }
                    Ok(false) => {
                        failures.push(format!(
                            "{} in {} (its stored original is missing)",
                            file.file_name, file.directory
                        ));
                        continue;
                    }
                    Err(e) => Err((
                        e.to_string(),
                        match &e {
                            BackupError::Io { source, .. } => Some(source.kind()),
                            _ => None,
                        },
                    )),
                }
            } else if target.is_file() {
                fsutil::remove_file(&target).map_err(|e| (e.to_string(), Some(e.kind())))
            } else {
                Ok(())
            };
            if let Err((message, kind)) = result {
                crate::log!(
                    "[Fsr4] Could not put back {} in {}: {message}",
                    file.file_name,
                    file.directory
                );
                failures.push(format!(
                    "{} in {} ({})",
                    file.file_name,
                    file.directory,
                    describe_write_failure(&message, kind, game)
                ));
            }
        }
        failures
    }

    fn drop_backups(&self, game: &Game, files: &[Fsr4SwapFile]) {
        for file in files.iter().filter(|f| f.existed_before) {
            try_delete_stored_backup(
                self.store(),
                Path::new(&game.install_path),
                &file.backup_relative,
            );
        }
    }
}

fn unreadable(game: &Game, path: &Path, why: &str) -> SwapError {
    SwapError::Refused(format!(
        "The record of the FSR 4 files in {} could not be read ({why}). It is at {}; the \
         original files are in the same folder under '{BACKUP_PREFIX}'.",
        game.name,
        path.display()
    ))
}

#[cfg(test)]
#[path = "fsr4_tests.rs"]
mod tests;
