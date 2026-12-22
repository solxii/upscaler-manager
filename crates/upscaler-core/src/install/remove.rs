// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Taking OptiScaler out again, and finishing or undoing an install that never committed:
//! `UninstallOptiScaler`, `RecoverIncompleteInstallIfNeeded`, `RollbackFailedInstall`,
//! `ValidateAndHealPostUninstall` and `ForceRemoveAllArtifacts` of
//! Services/GameInstallationService.cs.

use super::engine::{contains_ic, eq_ic, inside_game};
use super::layout::{self, KNOWN_ARTIFACTS, KNOWN_DIRECTORIES};
use super::ownership::{self, Ownership, file_name_of, in_own_folder, same_rel};
use super::paths::{is_within, join_safe, same_path};
use super::swapped::{self, SwapHeld};
use super::txn::RollbackCounts;
use super::{InstallError, Installer};
use crate::backup::MigrationOutcome;
use crate::fsutil::{self, copy_atomic};
use crate::hash;
use crate::models::{Game, InstallationManifest, json};
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

const LEGACY_BACKUP_FOLDER: &str = "OptiScalerBackup";
const LEGACY_MANIFEST: &str = "optiscaler_manifest.json";
/// Legacy manifests sit at `<game>/OptiScalerBackup/`, or under a UE `Binaries/Win64`.
const LEGACY_SEARCH_DEPTH: usize = 6;

/// What an uninstall did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct UninstallReport {
    pub game_dir: String,
    /// False when there was no manifest and the pre-manifest cleanup ran instead.
    pub used_manifest: bool,
    pub deleted: usize,
    pub restored: usize,
    /// Originals the backup no longer holds.
    pub missing_backups: Vec<String>,
    /// Things that could not be done. When a restore failed the backup is kept.
    pub failed: Vec<String>,
    /// What was deleted from the game folder.
    pub deleted_files: Vec<String>,
    /// What was put back as the game's own.
    pub restored_files: Vec<String>,
    /// Files this app could not vouch for, copied or moved to `moved_to` instead of lost.
    pub moved_aside: Vec<String>,
    pub moved_to: Option<String>,
    /// Libraries under a shared name whose owner is in real doubt: the game's own or
    /// OptiScaler's. Only the store that sold the game can say.
    pub uncertain: Vec<String>,
    /// There is real reason to doubt that the game folder holds the game's own files and
    /// only those. `uncertain` may be empty: a file that is gone cannot be listed.
    pub check_files: bool,
}

impl UninstallReport {
    fn note_deleted(&mut self, rel: &str) {
        self.deleted += 1;
        crate::log!("[Uninstall] Deleted: {rel}");
        self.deleted_files.push(rel.to_string());
    }

    fn note_restored(&mut self, rel: &str) {
        self.restored += 1;
        crate::log!("[Uninstall] Restored the game's own: {rel}");
        self.restored_files.push(rel.to_string());
    }

    fn note_moved(&mut self, game_dir: &Path, rel: &str) {
        let to = ownership::leftovers_dir(game_dir)
            .to_string_lossy()
            .into_owned();
        crate::log!("[Uninstall] Kept aside in {to}: {rel}");
        self.moved_to = Some(to);
        if !self.moved_aside.iter().any(|r| same_rel(r, rel)) {
            self.moved_aside.push(rel.to_string());
        }
    }

    fn note_uncertain(&mut self, rel: &str) {
        self.check_files = true;
        if !self.uncertain.iter().any(|r| same_rel(r, rel)) {
            crate::log!("[Uninstall] May be the game's own or OptiScaler's: {rel}");
            self.uncertain.push(rel.to_string());
        }
    }

    fn was_restored(&self, rel: &str) -> bool {
        self.restored_files.iter().any(|r| same_rel(r, rel))
    }
}

/// Takes `rel` out of the game, keeping a copy first when `keep` says the file may be the
/// player's or the game's. A copy that cannot be made leaves the file where it is.
fn take_out(game_dir: &Path, rel: &str, keep: bool, report: &mut UninstallReport) {
    let Ok(path) = join_safe(game_dir, rel) else {
        return;
    };
    // A folder on the way may since have become a link: nothing outside is touched.
    if super::paths::ensure_inside(game_dir, &path).is_err() {
        crate::log!("[Uninstall] Left '{rel}': it now leads outside the game folder");
        return;
    }
    let Ok(kind) = fs::symlink_metadata(&path).map(|m| m.file_type()) else {
        return;
    };
    // A link is removed as a link; what it points at is not ours to copy.
    if kind.is_dir() {
        return;
    }
    if keep && kind.is_file() {
        if let Err(e) = ownership::save_aside(game_dir, rel, &path) {
            report
                .failed
                .push(format!("{rel}: could not be moved aside: {e}"));
            return;
        }
        report.note_moved(game_dir, rel);
    }
    match fsutil::remove_file(&path) {
        Ok(()) if keep && kind.is_file() => {}
        Ok(()) => report.note_deleted(rel),
        Err(e) => report.failed.push(format!("{rel}: {e}")),
    }
}

/// Empties one of OptiScaler's own folders. Files the app knows are deleted; anything else
/// may be the player's (a driver file, a plugin) and is moved aside. Links are left alone,
/// so nothing outside the game is ever touched.
fn clear_own_folder(
    own: &Ownership,
    held: &SwapHeld,
    game_dir: &Path,
    rel: &str,
    report: &mut UninstallReport,
) {
    let Ok(dir) = join_safe(game_dir, rel) else {
        return;
    };
    if !ownership::is_real_dir(&dir) {
        return;
    }
    for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
        let Ok(kind) = e.file_type() else { continue };
        let inner = format!("{rel}/{}", e.file_name().to_string_lossy());
        // What the record names is already gone; other folders in `custom/` are the
        // player's own upscalers.
        if kind.is_dir() && rel.eq_ignore_ascii_case("OptiScaler/custom") {
            crate::log!("[Uninstall] Left the custom upscaler folder '{inner}' alone");
            continue;
        }
        if kind.is_dir() {
            clear_own_folder(own, held, game_dir, &inner, report);
        } else if kind.is_file() && !held.covers(game_dir, &inner) {
            let keep = !own.recognised(&inner, &e.path());
            take_out(game_dir, &inner, keep, report);
        } else {
            crate::log!("[Uninstall] Left the link '{inner}' alone");
        }
    }
    if fsutil::remove_dir(&dir).is_ok() {
        crate::log!("[Uninstall] Removed folder: {rel}");
    }
}

/// After the revert: what is certainly OptiScaler's and was not on any list. A file that
/// says it is OptiScaler goes in any case. Known libraries go only when `witnessed`, which
/// is when OptiScaler was in this folder before the install being removed.
fn sweep(
    own: &Ownership,
    held: &SwapHeld,
    game_dir: &Path,
    witnessed: bool,
    report: &mut UninstallReport,
) {
    for rel in ownership::candidate_files(game_dir) {
        // What a swap put there is its record's to take back.
        if in_own_folder(&rel) || report.was_restored(&rel) || held.covers(game_dir, &rel) {
            continue;
        }
        let Ok(path) = join_safe(game_dir, &rel) else {
            continue;
        };
        let ours = if witnessed {
            own.certain(&rel, &path, true)
        } else {
            own.is_optiscaler_dll(&path)
        };
        if ours {
            // Known by its bytes alone, under a name the game may ship: it may have been
            // the game's, which would now be missing it.
            let weak = ownership::is_shared_library(&rel) && !own.is_optiscaler_dll(&path);
            take_out(game_dir, &rel, own.keep_copy(&rel, &path), report);
            if weak {
                report.note_uncertain(&rel);
            }
        }
    }
}

/// OptiScaler's own folders, whatever case the release spelled them in.
fn clear_own_folders(
    own: &Ownership,
    held: &SwapHeld,
    game_dir: &Path,
    report: &mut UninstallReport,
) {
    for folder in ["OptiScaler", "D3D12_Optiscaler"] {
        for name in ownership::folders_named(game_dir, folder) {
            clear_own_folder(own, held, game_dir, &name, report);
        }
        let link = game_dir.join(folder);
        if fs::symlink_metadata(&link).is_ok_and(|m| m.is_symlink()) {
            crate::log!("[Uninstall] Left the link '{folder}' alone");
        }
    }
}

/// Looks at what is left, or was put back, under a name the game and OptiScaler could
/// both use. `seen` says OptiScaler is known to have been in the folder before the install
/// being removed; without that, only a file identical to one of ours is in doubt.
fn list_uncertain(own: &Ownership, game_dir: &Path, seen: bool, report: &mut UninstallReport) {
    report.check_files |= seen;
    let mut names = report.restored_files.clone();
    names.extend(ownership::root_files(game_dir));
    for name in names {
        let Ok(path) = join_safe(game_dir, &name) else {
            continue;
        };
        let shipped = ownership::is_shipped_library_name(&name);
        if (seen && shipped) || (ownership::is_shared_library(&name) && own.is_known_bytes(&path)) {
            report.note_uncertain(&name);
        } else if shipped {
            crate::log!("[Uninstall] '{name}' has a name OptiScaler also uses; left as it is.");
        }
    }
}

/// A recorded file that is not as the install left it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerifyIssue {
    pub relative_path: String,
    pub missing: bool,
}

/// What [`Installer::repair`] found and did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RepairReport {
    /// An install that never committed was rolled back.
    pub recovered_incomplete_install: bool,
    pub issues: Vec<VerifyIssue>,
}

fn find_legacy_manifest(root: &Path, depth: usize) -> Option<PathBuf> {
    let entries = fs::read_dir(root).ok()?;
    let mut dirs = Vec::new();
    for e in entries.flatten() {
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_file() && eq_ic(&e.file_name().to_string_lossy(), LEGACY_MANIFEST) {
            return Some(e.path());
        }
        if kind.is_dir() && depth > 0 {
            dirs.push(e.path());
        }
    }
    dirs.sort();
    dirs.into_iter()
        .find_map(|d| find_legacy_manifest(&d, depth - 1))
}

fn delete_file(path: &Path) -> bool {
    path.is_file() && fsutil::remove_file(path).is_ok()
}

/// Restores `relative` from `backup_dir` into `game_dir`; false when the backup has no such
/// file or anything fails.
fn try_restore(
    game_dir: &Path,
    backup_dir: &Path,
    relative: &str,
    backup_relative: Option<&str>,
) -> bool {
    let effective = backup_relative
        .filter(|b| !b.trim().is_empty())
        .unwrap_or(relative);
    let (Ok(src), Ok(dst)) = (
        join_safe(backup_dir, effective),
        join_safe(game_dir, relative),
    ) else {
        return false;
    };
    if !src.is_file() {
        return false;
    }
    if let Some(dir) = dst.parent()
        && fsutil::create_dir_all(dir).is_err()
    {
        return false;
    }
    copy_atomic(&src, &dst).is_ok()
}

fn in_backed_up(m: &InstallationManifest, rel: &str) -> bool {
    m.files_overwritten
        .iter()
        .any(|r| eq_ic(&r.relative_path, rel))
        || contains_ic(&m.backed_up_files, rel)
}

/// Undoes a failed or interrupted install from its manifest: deletes what it created, puts
/// back what it replaced.
fn rollback_from_manifest(
    game_dir: &Path,
    backup_dir: &Path,
    m: &InstallationManifest,
) -> RollbackCounts {
    let mut counts = RollbackCounts::default();
    let created: Vec<&str> = if m.files_created.is_empty() {
        // Older manifests: whatever was installed and was not an original.
        m.installed_files
            .iter()
            .map(String::as_str)
            .filter(|f| !in_backed_up(m, f))
            .collect()
    } else {
        m.files_created
            .iter()
            .map(|r| r.relative_path.as_str())
            .collect()
    };
    for rel in created {
        if let Ok(p) = join_safe(game_dir, rel)
            && delete_file(&p)
        {
            counts.deleted += 1;
        }
    }
    if m.files_overwritten.is_empty() {
        for rel in &m.backed_up_files {
            if try_restore(game_dir, backup_dir, rel, Some(rel)) {
                counts.restored += 1;
            }
        }
    } else {
        for r in m.files_overwritten.iter().filter(|r| r.existed_before) {
            if try_restore(
                game_dir,
                backup_dir,
                &r.relative_path,
                r.backup_relative_path.as_deref(),
            ) {
                counts.restored += 1;
            }
        }
    }
    counts
}

/// After a rollback or uninstall: removes residue the install created, re-restores
/// overwritten files that are missing or differ, and sweeps known artifacts that the
/// manifest says OptiScaler created. Never deletes a file the game owned.
fn validate_and_heal(game_dir: &Path, backup_dir: &Path, manifest: Option<&InstallationManifest>) {
    let pre: HashMap<String, &crate::models::KeyFileSnapshot> = manifest
        .map(|m| {
            m.pre_install_key_files
                .iter()
                .filter(|s| !s.relative_path.trim().is_empty())
                .map(|s| (s.relative_path.to_lowercase(), s))
                .collect()
        })
        .unwrap_or_default();
    let (mut deleted, mut restored) = (0, 0);

    if let Some(m) = manifest {
        for r in &m.files_created {
            if let Ok(p) = join_safe(game_dir, &r.relative_path)
                && delete_file(&p)
            {
                deleted += 1;
                crate::log!(
                    "[Uninstall][Validate] Removed residue created by install: {}",
                    r.relative_path
                );
            }
        }
        for r in m.files_overwritten.iter().filter(|r| r.existed_before) {
            let Ok(target) = join_safe(game_dir, &r.relative_path) else {
                continue;
            };
            let current = target.is_file().then(|| hash::sha256(&target)).flatten();
            let mismatch = r.pre_install_sha256.as_deref().is_some_and(|h| {
                !h.is_empty()
                    && Some(h.to_uppercase()) != current.as_ref().map(|c| c.to_uppercase())
            });
            if (!target.is_file() || mismatch)
                && try_restore(
                    game_dir,
                    backup_dir,
                    &r.relative_path,
                    r.backup_relative_path.as_deref(),
                )
            {
                restored += 1;
                crate::log!(
                    "[Uninstall][Validate] Restored overwritten file from backup: {}",
                    r.relative_path
                );
            }
        }
    }

    for rel in KNOWN_ARTIFACTS.iter().filter(|r| !r.ends_with('/')) {
        let Ok(full) = join_safe(game_dir, rel) else {
            continue;
        };
        if !full.is_file() {
            continue;
        }
        // Backed up means the game owned it.
        if manifest.is_some_and(|m| in_backed_up(m, rel)) {
            continue;
        }
        if let Some(snap) = pre.get(&rel.to_lowercase()).filter(|s| s.existed) {
            let current = hash::sha256(&full);
            let mismatch = snap.sha256.as_deref().is_some_and(|h| {
                !h.is_empty() && Some(h.to_uppercase()) != current.map(|c| c.to_uppercase())
            });
            if mismatch && try_restore(game_dir, backup_dir, rel, Some(rel)) {
                restored += 1;
                crate::log!("[Uninstall][Validate] Restored key file to pre-install state: {rel}");
            }
            continue;
        }
        // Only delete what the manifest says OptiScaler created.
        let created =
            manifest.is_some_and(|m| m.files_created.iter().any(|f| eq_ic(&f.relative_path, rel)));
        if created && delete_file(&full) {
            deleted += 1;
            crate::log!("[Uninstall][Validate] Removed known residue: {rel}");
        }
    }
    crate::log!(
        "[Uninstall][Validate] Validation completed. Restored={restored}, ResiduesRemoved={deleted}"
    );
}

impl Installer {
    /// The game directory a manifest names, when it is a real folder inside the game; else
    /// `fallback`.
    fn manifest_game_dir(game: &Game, m: &InstallationManifest, fallback: &Path) -> PathBuf {
        match m.installed_game_directory.as_deref() {
            Some(d) if !d.is_empty() && Path::new(d).is_dir() => {
                if inside_game(game, Path::new(d)) {
                    return PathBuf::from(d);
                }
                crate::log!("[Uninstall] Ignored a game directory outside the game: {d}");
                fallback.to_path_buf()
            }
            _ => fallback.to_path_buf(),
        }
    }

    /// Rolls back a store entry whose install never committed (status other than
    /// "committed"), then drops the entry. Returns true when there was one.
    pub(crate) fn recover_store_entry(
        &self,
        game: &Game,
        store_key: &Path,
    ) -> Result<bool, InstallError> {
        let Some(m) = self.store.load_manifest(store_key) else {
            return Ok(false);
        };
        if m.operation_status.eq_ignore_ascii_case("committed") {
            return Ok(false);
        }
        let fallback = if store_key.is_dir() {
            store_key
        } else {
            Path::new("")
        };
        let game_dir = Self::manifest_game_dir(game, &m, fallback);
        if !game_dir.is_dir() {
            return Ok(false);
        }
        crate::log!(
            "[Recovery] Found incomplete install manifest (status={}). Starting recovery for: {}",
            m.operation_status,
            game_dir.display()
        );
        let files = self.store.files_dir(store_key);
        let counts = rollback_from_manifest(&game_dir, &files, &m);
        validate_and_heal(&game_dir, &files, Some(&m));
        crate::log!(
            "[Recovery] Completed. Restored={}, Deleted={}",
            counts.restored,
            counts.deleted
        );
        // The backup goes only once every original is back where it belongs.
        let all_back = m
            .files_overwritten
            .iter()
            .filter(|r| r.existed_before)
            .all(|r| {
                join_safe(&game_dir, &r.relative_path).is_ok_and(|p| p.is_file())
                    || join_safe(
                        &files,
                        r.backup_relative_path
                            .as_deref()
                            .unwrap_or(&r.relative_path),
                    )
                    .map(|p| !p.is_file())
                    .unwrap_or(true)
            });
        if all_back {
            self.store.delete_install_record(store_key);
        } else {
            return Err(InstallError::msg(
                "An earlier install did not finish and some original files could not be put back. The backup was kept; use Repair.",
            ));
        }
        Ok(true)
    }

    /// Finishes or rolls back an install that never committed (`RecoverIncompleteInstallIfNeeded`).
    /// `install_root` is the game's install folder. True when something was recovered.
    pub fn recover_incomplete_install(&self, install_root: &Path) -> bool {
        if install_root.as_os_str().is_empty() || !install_root.is_dir() {
            return false;
        }
        let pseudo = Game {
            install_path: install_root.to_string_lossy().into_owned(),
            ..Default::default()
        };
        // The external store first.
        match self.recover_store_entry(&pseudo, install_root) {
            Ok(true) => return true,
            Ok(false) => {}
            Err(e) => {
                crate::log!("[Recovery] {e}");
                return false;
            }
        }
        // Then a legacy in-folder manifest.
        let Some(path) = find_legacy_manifest(install_root, LEGACY_SEARCH_DEPTH) else {
            return false;
        };
        let Some(m) = fs::read(&path).ok().and_then(|b| {
            json::from_slice::<Option<InstallationManifest>>(&b)
                .ok()
                .flatten()
        }) else {
            return false;
        };
        if m.operation_status.eq_ignore_ascii_case("committed") {
            return false;
        }
        let fallback = path
            .parent()
            .and_then(Path::parent)
            .unwrap_or(Path::new(""));
        let game_dir = Self::manifest_game_dir(&pseudo, &m, fallback);
        if !game_dir.is_dir() || !is_within(install_root, &game_dir) {
            return false;
        }
        let backup_dir = game_dir.join(LEGACY_BACKUP_FOLDER);
        crate::log!(
            "[Recovery] Found incomplete install manifest (status={}). Starting recovery for: {}",
            m.operation_status,
            game_dir.display()
        );
        let counts = rollback_from_manifest(&game_dir, &backup_dir, &m);
        validate_and_heal(&game_dir, &backup_dir, Some(&m));
        crate::log!(
            "[Recovery] Completed. Restored={}, Deleted={}",
            counts.restored,
            counts.deleted
        );
        true
    }

    /// Reads the install against its manifest: recorded files that are gone or changed.
    /// OptiScaler.ini and logs change by design and are not reported as changed.
    pub fn verify(&self, game: &Game) -> Vec<VerifyIssue> {
        let key = Path::new(&game.install_path);
        let Some(m) = self
            .store
            .load_manifest(key)
            .filter(|m| m.operation_status.eq_ignore_ascii_case("committed"))
        else {
            return Vec::new();
        };
        let game_dir = Self::manifest_game_dir(game, &m, key);
        let mut issues = Vec::new();
        for r in m.files_created.iter().chain(&m.files_overwritten) {
            let Ok(path) = join_safe(&game_dir, &r.relative_path) else {
                continue;
            };
            // A driver file the install took out of OptiScaler's way, to be put back later.
            let set_aside = r.existed_before
                && r.post_install_sha256.is_none()
                && crate::components::amd_driver_files::api_of(file_name_of(&r.relative_path))
                    .is_some();
            if set_aside && !path.exists() {
                continue;
            }
            if !path.is_file() {
                issues.push(VerifyIssue {
                    relative_path: r.relative_path.clone(),
                    missing: true,
                });
                continue;
            }
            let volatile = r.relative_path.to_lowercase().ends_with(".ini")
                || r.relative_path.to_lowercase().ends_with(".log");
            let expected = r.post_install_sha256.as_deref().filter(|h| !h.is_empty());
            if let Some(expected) = expected
                && !volatile
                && hash::sha256(&path).is_some_and(|h| !h.eq_ignore_ascii_case(expected))
            {
                issues.push(VerifyIssue {
                    relative_path: r.relative_path.clone(),
                    missing: false,
                });
            }
        }
        issues
    }

    /// Repairs what can be repaired without downloading: rolls back an install that never
    /// committed and clears leftovers of one; reports recorded files that are gone or changed.
    pub fn repair(&self, game: &mut Game) -> Result<RepairReport, InstallError> {
        let key = PathBuf::from(&game.install_path);
        let recovered = self.recover_store_entry(game, &key)?;
        self.clean_stale_stashes(&key);
        let issues = self.verify(game);
        if recovered {
            self.reanalyze(game);
        }
        Ok(RepairReport {
            recovered_incomplete_install: recovered,
            issues,
        })
    }

    /// Reverts the install: deletes what it created, puts the originals back from the
    /// backup, removes the folders it made, and drops the backup once all that worked.
    pub fn uninstall(&self, game: &mut Game) -> Result<UninstallReport, InstallError> {
        let exe = Path::new(&game.executable_path);
        let exe_dir = (!game.executable_path.is_empty())
            .then(|| exe.parent().map(Path::to_path_buf))
            .flatten();
        let install = (!game.install_path.is_empty()).then(|| PathBuf::from(&game.install_path));
        let root_dir = [exe_dir.clone(), install.clone()]
            .into_iter()
            .flatten()
            .find(|d| d.is_dir())
            .ok_or_else(|| {
                InstallError::msg(format!(
                    "Invalid game directory: ExecutablePath='{}', InstallPath='{}'",
                    game.executable_path, game.install_path
                ))
            })?;

        // Priority 1: the external backup store.
        let mut candidates: Vec<PathBuf> = Vec::new();
        if exe.is_file()
            && let Some(d) = &exe_dir
        {
            candidates.push(d.clone());
        }
        if let Some(i) = install.as_ref().filter(|i| i.is_dir()) {
            candidates.push(i.clone());
            let phoenix = i.join("Phoenix").join("Binaries").join("Win64");
            if phoenix.is_dir() {
                candidates.push(phoenix);
            }
        }
        let mut game_dir: Option<PathBuf> = None;
        let mut store_key: Option<PathBuf> = None;
        let mut manifest: Option<InstallationManifest> = None;
        for c in &candidates {
            if self.store.has_valid_backup(c) {
                let m = self.store.load_manifest(c);
                game_dir = Some(match &m {
                    Some(m) => Self::manifest_game_dir(game, m, c),
                    None => c.clone(),
                });
                crate::log!(
                    "[Uninstall] Found external backup for '{}' at store key: {}, game dir: {}",
                    game.name,
                    c.display(),
                    game_dir
                        .as_ref()
                        .map(|d| d.display().to_string())
                        .unwrap_or_default()
                );
                manifest = m;
                store_key = Some(c.clone());
                break;
            }
        }
        let using_store = store_key.is_some();

        // Priority 2: a legacy in-folder manifest.
        if !using_store && let Some(path) = find_legacy_manifest(&root_dir, LEGACY_SEARCH_DEPTH) {
            match fs::read(&path).map(|b| json::from_slice::<Option<InstallationManifest>>(&b)) {
                Ok(Ok(m)) => manifest = m,
                Ok(Err(e)) => crate::log!(
                    "[Uninstall] Corrupt legacy manifest at '{}': {e}",
                    path.display()
                ),
                Err(e) => crate::log!(
                    "[Uninstall] Corrupt legacy manifest at '{}': {e}",
                    path.display()
                ),
            }
            let fallback = path
                .parent()
                .and_then(Path::parent)
                .unwrap_or(&root_dir)
                .to_path_buf();
            game_dir = Some(match &manifest {
                Some(m) => Self::manifest_game_dir(game, m, &fallback),
                None => fallback,
            });
        }

        // Priority 3: re-detection.
        let game_dir =
            game_dir.unwrap_or_else(|| layout::detect_correct_install_directory(&root_dir));
        if !game_dir.is_dir() || !(inside_game(game, &game_dir) || is_within(&root_dir, &game_dir))
        {
            return Err(InstallError::msg(format!(
                "Could not determine installation directory for '{}'.",
                game.name
            )));
        }

        let legacy_backup_dir = game_dir.join(LEGACY_BACKUP_FOLDER);

        // A legacy folder and no external backup: migrate now, in case the startup
        // migration was skipped.
        if !using_store {
            let legacy_manifest = legacy_backup_dir.join(LEGACY_MANIFEST);
            if legacy_manifest.is_file() {
                match self.store.migrate_from_legacy(&legacy_manifest) {
                    Ok(out)
                        if out != MigrationOutcome::NotMigrated
                            && self.store.has_valid_backup(&game_dir) =>
                    {
                        manifest = self.store.load_manifest(&game_dir);
                        store_key = Some(game_dir.clone());
                        crate::log!(
                            "[Uninstall] On-demand migration completed for '{}'",
                            game.name
                        );
                    }
                    Ok(_) => {}
                    Err(e) => {
                        crate::log!(
                            "[Uninstall] On-demand migration failed, using legacy folder directly: {e}"
                        );
                    }
                }
            }
        }
        let key = store_key.clone().unwrap_or_else(|| game_dir.clone());
        let mut report = UninstallReport {
            game_dir: game_dir.to_string_lossy().into_owned(),
            used_manifest: manifest.is_some(),
            ..Default::default()
        };

        let own = Ownership::new(&[]);
        let stored_here = store_key.is_some();
        let files_dir = if stored_here {
            self.store.files_dir(&key)
        } else {
            legacy_backup_dir.clone()
        };
        if let Some(m) = &mut manifest {
            // Backups an earlier version took of OptiScaler's own files are not restored.
            // Saved before the copies go, so an interrupted removal cannot lose track.
            own.heal(&files_dir, m, &|rel, stored| {
                super::engine::is_swapped_build(&self.store, &key, &game_dir, rel, stored)
            });
            if stored_here {
                self.store.save_manifest(&key, m)?;
            }
            // A legacy backup folder has no saved record of this, and goes as a whole.
            let purged = ownership::purge_dropped(&own, &game_dir, &files_dir, m, stored_here);
            for rel in purged.kept {
                report.note_moved(&game_dir, &rel);
            }
            report.failed.extend(purged.failed);
        }

        let seen;
        let mut held = SwapHeld::load(&self.store, &key);
        if let Some(m) = &manifest {
            // Originals dropped by healing count: the game's own copy of one may be gone.
            seen = m.optiscaler_was_present || !m.dropped_originals.is_empty();
            self.revert_with_manifest(&own, &key, &game_dir, &legacy_backup_dir, m, &mut report);
            if report.failed.is_empty() {
                match swapped::forget_swaps_on_top(&self.store, &key, &game_dir, m) {
                    Ok(()) => held = SwapHeld::load(&self.store, &key),
                    Err(e) => report.failed.push(format!("The swap record: {e}")),
                }
            }
            sweep(
                &own,
                &held,
                &game_dir,
                !m.dropped_originals.is_empty(),
                &mut report,
            );
            clear_own_folders(&own, &held, &game_dir, &mut report);
        } else {
            seen = self.revert_without_manifest(
                &own,
                &held,
                &game_dir,
                &legacy_backup_dir,
                &mut report,
            );
        }

        // Runtime files no game would have (created when the game runs with OptiScaler),
        // unless one of them is a game original that was just restored.
        for name in ["OptiScaler.log", "fakenvapi.log", "fakenvapi.ini"] {
            let restored = manifest.as_ref().is_some_and(|m| in_backed_up(m, name));
            if !restored
                && let Ok(p) = join_safe(&game_dir, name)
                && delete_file(&p)
            {
                report.note_deleted(name);
            }
        }
        list_uncertain(&own, &game_dir, seen, &mut report);

        // The backup goes only when everything that had to be restored was.
        if report.failed.is_empty() {
            self.store.delete_install_record(&key);
        } else {
            crate::log!(
                "[Uninstall] Kept the backup: {} problem(s).",
                report.failed.len()
            );
        }
        if legacy_backup_dir.is_dir()
            && report.failed.is_empty()
            && let Err(e) = fsutil::remove_dir_all(&legacy_backup_dir)
        {
            crate::log!("[Uninstall] Could not remove legacy backup directory: {e}");
        }

        // The UI reflects it at once.
        game.is_optiscaler_installed = false;
        game.optiscaler_version = None;
        game.fsr4_extra_version = None;
        game.fsr4_shader_build = None;
        game.custom_fsr4_dll_version = None;
        game.custom_fsr_sdk_version = None;
        self.reanalyze(game);
        Ok(report)
    }

    fn revert_with_manifest(
        &self,
        own: &Ownership,
        key: &Path,
        game_dir: &Path,
        legacy_backup_dir: &Path,
        m: &InstallationManifest,
        report: &mut UninstallReport,
    ) {
        // Step 1: delete files created by the install; v2 tracking first, else the legacy
        // list. Anything that is also an original is restored, not deleted.
        let to_delete: Vec<&str> = if m.files_created.is_empty() {
            m.installed_files.iter().map(String::as_str).collect()
        } else {
            m.files_created
                .iter()
                .map(|f| f.relative_path.as_str())
                .collect()
        };
        let mut seen: Vec<&str> = Vec::new();
        for rel in to_delete {
            if seen.iter().any(|s| eq_ic(s, rel)) || in_backed_up(m, rel) {
                continue;
            }
            seen.push(rel);
            let Ok(p) = join_safe(game_dir, rel) else {
                crate::log!("[Uninstall] Skipped unsafe path in the manifest: '{rel}'");
                continue;
            };
            if fs::symlink_metadata(&p).is_err() {
                continue;
            }
            let post = m
                .files_created
                .iter()
                .find(|r| same_rel(&r.relative_path, rel))
                .and_then(|r| r.post_install_sha256.as_deref());
            let unchanged = post
                .is_some_and(|h| hash::sha256(&p).is_some_and(|now| now.eq_ignore_ascii_case(h)));
            // Settings and logs change by design.
            let lower = rel.to_lowercase();
            let changes = lower.ends_with(".ini") || lower.ends_with(".log");
            let mut keep = false;
            if m.dropped_originals.iter().any(|d| same_rel(d, rel)) {
                // It was once listed as the game's, and the game may have it back since.
                if !unchanged {
                    if !own.certain(rel, &p, true) {
                        report.note_uncertain(rel);
                        continue;
                    }
                    keep = own.keep_copy(rel, &p);
                }
            } else if in_own_folder(rel) && post.is_some() && !unchanged && !changes {
                keep = !own.recognised(rel, &p);
            }
            take_out(game_dir, rel, keep, report);
        }

        // Step 2: restore overwritten files, from the store or the legacy folder.
        let restores: Vec<(String, Option<String>)> = if m.files_overwritten.is_empty() {
            m.backed_up_files
                .iter()
                .map(|f| (f.clone(), None))
                .collect()
        } else {
            m.files_overwritten
                .iter()
                .map(|r| (r.relative_path.clone(), r.backup_relative_path.clone()))
                .collect()
        };
        for (rel, backup_rel) in restores {
            match self
                .store
                .restore_file(key, game_dir, &rel, backup_rel.as_deref())
            {
                Ok(true) => report.note_restored(&rel),
                Ok(false) => {
                    if try_restore(game_dir, legacy_backup_dir, &rel, backup_rel.as_deref()) {
                        report.note_restored(&rel);
                    } else {
                        crate::log!("[Uninstall] The backup holds no original of '{rel}'.");
                        report.missing_backups.push(rel);
                    }
                }
                Err(e) => {
                    crate::log!("[Uninstall] Failed to restore '{rel}': {e}");
                    report.failed.push(format!("{rel}: {e}"));
                }
            }
        }

        // Step 3: the folders the install made, deepest first, when empty.
        let mut dirs: Vec<&String> = m.installed_directories.iter().collect();
        dirs.sort_by_key(|d| std::cmp::Reverse(d.len()));
        for d in dirs {
            if let Ok(p) = join_safe(game_dir, d)
                && p.is_dir()
            {
                let _ = fsutil::remove_dir(&p); // fails when not empty, which is the point
            }
        }

        // Step 3b: OptiScaler's own folders that may hold untracked files. D3D12_Optiscaler
        // is nobody else's. The others are common game folder names: Licenses goes only when
        // the install made it, plugins only when it is empty.
        for known in KNOWN_DIRECTORIES {
            let Ok(p) = join_safe(game_dir, known) else {
                continue;
            };
            if !p.is_dir() {
                continue;
            }
            let ours = known.eq_ignore_ascii_case("D3D12_Optiscaler")
                || (known.eq_ignore_ascii_case("Licenses")
                    && contains_ic(&m.installed_directories, known));
            let result = if ours {
                fsutil::remove_dir_all(&p)
            } else {
                fsutil::remove_dir(&p)
            };
            if result.is_ok() {
                crate::log!("[Uninstall] Removed known OptiScaler directory: {known}");
            }
        }
    }

    /// Installs from before manifests: only names that are unambiguously OptiScaler's are
    /// deleted, because without a record nothing says a game did not ship `nvapi64.dll`.
    /// Returns whether OptiScaler was seen in the folder.
    fn revert_without_manifest(
        &self,
        own: &Ownership,
        held: &SwapHeld,
        game_dir: &Path,
        legacy_backup_dir: &Path,
        report: &mut UninstallReport,
    ) -> bool {
        let mut dirs = vec![game_dir.to_path_buf()];
        let alt = layout::detect_correct_install_directory(game_dir);
        if !same_path(&alt, game_dir) {
            dirs.push(alt);
        }
        // Read before anything is restored or deleted.
        let witnessed: Vec<bool> = dirs.iter().map(|d| own.folder_witness(d)).collect();
        for dir in &dirs {
            let inner = dir.join(LEGACY_BACKUP_FOLDER);
            if !inner.is_dir() {
                continue;
            }
            let mut files = Vec::new();
            crate::components::walk::for_each_file(&inner, false, |p| {
                files.push(p.to_path_buf());
                true
            });
            for f in files {
                let Some(rel) = super::paths::relative_to(&inner, &f) else {
                    continue;
                };
                if eq_ic(&rel, LEGACY_MANIFEST) {
                    continue;
                }
                // A stored copy of OptiScaler is not the game's to get back.
                if own.is_optiscaler_dll(&f) {
                    continue;
                }
                if try_restore(dir, &inner, &rel, None) {
                    report.note_restored(&rel);
                } else {
                    report.failed.push(format!("{rel}: could not be restored"));
                }
            }
            if report.failed.is_empty() {
                let _ = fsutil::remove_dir_all(&inner);
            }
        }
        let backup_present = legacy_backup_dir.is_dir();
        for dir in &dirs {
            for artifact in KNOWN_ARTIFACTS.iter().filter(|a| !a.ends_with('/')) {
                let Ok(path) = join_safe(dir, artifact) else {
                    continue;
                };
                if !path.is_file() {
                    continue;
                }
                let name = artifact.rsplit('/').next().unwrap_or(artifact);
                let unambiguous = artifact.to_lowercase().starts_with("optiscaler")
                    || name.to_lowercase().starts_with("fakenvapi")
                    || name.eq_ignore_ascii_case("dlssg_to_fsr3_amd_is_better.dll")
                    || name.eq_ignore_ascii_case("OptiPatcher.asi")
                    || name.starts_with("setup_")
                    || name.starts_with("!!");
                if unambiguous && !backup_present && delete_file(&path) {
                    report.note_deleted(artifact);
                } else if !unambiguous {
                    crate::log!(
                        "[Uninstall] Left '{artifact}': there is no record that OptiScaler put it there."
                    );
                }
            }
        }
        let seen = witnessed.contains(&true);
        for (dir, witnessed) in dirs.iter().zip(witnessed) {
            sweep(own, held, dir, witnessed, report);
            clear_own_folders(own, held, dir, report);
            let _ = fsutil::remove_dir(dir.join("Licenses")); // only when empty
        }
        seen
    }

    /// Deletes every known OptiScaler artifact, and any extra files named, unconditionally.
    /// The last resort the C# app kept but never called; `plugins` and `Licenses` go only
    /// when empty (see the module notes).
    pub fn force_remove_all_artifacts(&self, game_dir: &Path, extra_files: &[String]) -> usize {
        let mut dirs = vec![game_dir.to_path_buf()];
        let alt = layout::detect_correct_install_directory(game_dir);
        if !same_path(&alt, game_dir) {
            dirs.push(alt);
        }
        let mut deleted = 0;
        for dir in &dirs {
            for artifact in KNOWN_ARTIFACTS.iter().filter(|a| !a.ends_with('/')) {
                if let Ok(p) = join_safe(dir, artifact)
                    && delete_file(&p)
                {
                    deleted += 1;
                    crate::log!("[Uninstall][ForceClean] Deleted file: {artifact}");
                }
            }
            for known in KNOWN_DIRECTORIES {
                let Ok(p) = join_safe(dir, known) else {
                    continue;
                };
                if p.is_dir() {
                    let _ = if known.eq_ignore_ascii_case("D3D12_Optiscaler") {
                        fsutil::remove_dir_all(&p)
                    } else {
                        fsutil::remove_dir(&p)
                    };
                }
            }
            let backup = dir.join(LEGACY_BACKUP_FOLDER);
            if backup.is_dir() {
                let _ = fsutil::remove_dir_all(&backup);
            }
            for extra in extra_files {
                if let Ok(p) = join_safe(dir, extra)
                    && delete_file(&p)
                {
                    deleted += 1;
                }
            }
        }
        crate::log!("[Uninstall][ForceClean] Final sweep completed. Files removed: {deleted}");
        deleted
    }
}
