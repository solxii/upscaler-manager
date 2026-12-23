// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The install itself: `InstallOptiScaler` of Services/GameInstallationService.cs plus the
//! composition `ManagerService.InstallAsync` did around it, as one transaction.

use super::addons::{self, PreparedOmni};
use super::custom_upscaler;
use super::ini_select::{
    library_directory_in, nukem_frame_generation_keys, select_legacy_fsr4_update, select_upscaler,
};
use super::layout::{self, CRITICAL_FILES};
use super::ownership::{self, Ownership, file_name_of, in_own_folder, is_real_file, same_rel};
use super::paths::{is_plain_file_name, is_within, join_safe, relative_to};
use super::swapped::{self, SwapHeld};
use super::txn::Txn;
use super::{DriverFileInput, InstallError, Installer, OmniBuildInput};
use crate::analyze;
use crate::backup::BackupOutcome;
use crate::components::fsr4_shader_overrides as faster;
use crate::components::upscaler_choice::{self, UpscalerSelection};
use crate::components::walk;
use crate::components::{SpoofMethod, amd_driver_files, omniloader};
use crate::fsutil;
use crate::hash;
use crate::ini::{INI_FILE_NAME, IniKeyChange, modify_optiscaler_ini_key, read_ini_value};
use crate::models::{
    Game, InstallationManifest, IsoDateTime, KeyFileSnapshot, ManifestFileRecord, OptiScalerProfile,
};
use crate::profiles;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Where the FSR 4 upscaler comes from. Everything is a path to a file already on disk
/// (downloaded or imported by the component layer).
#[derive(Debug, Clone, Default)]
pub enum Fsr4Source {
    /// OptiScaler's own files only.
    #[default]
    OptiScalerOwn,
    /// The user's imported DLLs laid over the install: names OptiScaler ships are swapped
    /// in place (with loader-name equivalence), names in `inject_names` may be added.
    CustomDlls {
        dir: PathBuf,
        inject_names: Vec<String>,
    },
    /// A community INT8 build, installed under the name its release ships.
    Int8Community { dll: PathBuf, version: String },
    /// The faster FSR 4.1.1 build (already downloaded and checked), replacing the upscaler
    /// OptiScaler loads. The GPU check ([`faster::refusal_for`]) is the caller's. `name`
    /// is what the project calls it.
    FasterShaders { dll: PathBuf, name: String },
    /// Several builds behind the omniloader, switchable in the overlay.
    Omniloader { builds: Vec<OmniBuildInput> },
}

impl Fsr4Source {
    /// What upstream calls this build, for those that are one upscaler DLL of their own.
    /// An INT8 build named like AMD's driver file is not: OptiScaler loads that by name.
    fn build_name(&self) -> Option<&str> {
        match self {
            Self::FasterShaders { name, .. } => Some(name),
            Self::Int8Community { dll, version } => {
                let file = dll.file_name()?.to_string_lossy().into_owned();
                amd_driver_files::api_of(&file)
                    .is_none()
                    .then_some(version.as_str())
            }
            _ => None,
        }
    }
}

/// Takes our custom upscaler out of an installed game, when another source takes its
/// place without a reinstall.
pub(crate) fn retire_custom_upscaler(ctx: &mut Ctx) -> Result<(), InstallError> {
    let Some(name) = ctx.manifest.custom_upscaler.take() else {
        return Ok(());
    };
    let ours: Vec<String> = ctx
        .manifest
        .files_created
        .iter()
        .map(|r| r.relative_path.clone())
        .filter(|r| custom_upscaler::is_inside(r, &ctx.library, &name))
        .collect();
    for rel in ours {
        let path = join_safe(ctx.game_dir, &rel)?;
        if is_real_file(&path) {
            if ctx.own.keep_copy(&rel, &path) {
                ctx.keep(&rel, &path)?;
            }
            ctx.txn.remove(&path)?;
        }
        forget(ctx.manifest, &rel);
    }
    ctx.touch_ini()?;
    custom_upscaler::forget_in_ini(ctx.game_dir, &name, true)
        .map_err(|e| InstallError::io(&crate::ini::ini_path_in(ctx.game_dir), e))?;
    remove_emptied_folders(ctx.game_dir, ctx.manifest);
    Ok(())
}

/// The ini keys the Manager owns. Applied last, so they win over whatever a backend set.
/// Off toggles leave keys untouched (OptiScaler's auto behaviour).
#[derive(Debug, Clone, Default)]
pub struct ForcedIni {
    pub selection: UpscalerSelection,
    /// Model and force keys, named per release (see `components::fsr4::ini_keys`).
    pub fsr4_keys: Vec<IniKeyChange>,
    pub fsr4_watermark: bool,
    /// `[Menu] ShortcutKey`, when one is configured.
    pub menu_shortcut_key: Option<String>,
}

/// Everything one install needs, as plain inputs.
#[derive(Debug, Clone)]
pub struct InstallPlan {
    /// The extracted OptiScaler release.
    pub release_dir: PathBuf,
    pub optiscaler_version: Option<String>,
    /// The name OptiScaler.dll is installed under (`dxgi.dll`, `winmm.dll`, ...).
    pub injection_dll_name: String,
    /// Install here instead of the folder worked out from the game.
    pub override_game_dir: Option<PathBuf>,
    /// Profile to write into OptiScaler.ini; `None` keeps the release's own (or, over an
    /// existing ini, the player's settings).
    pub profile: Option<OptiScalerProfile>,
    /// The extracted fakenvapi release (only `nvapi64.dll` and `fakenvapi.ini` are used).
    pub fakenvapi_dir: Option<PathBuf>,
    /// The folder holding Nukem's `dlssg_to_fsr3_amd_is_better.dll`.
    pub nukem_dir: Option<PathBuf>,
    /// More folders of known-good copies, to recognise residue of an old install by hash.
    pub residue_cache_dirs: Vec<PathBuf>,
    pub fsr4: Fsr4Source,
    pub spoof: SpoofMethod,
    /// OptiPatcher.asi, required when `spoof` is [`SpoofMethod::OptiPatcher`].
    pub optipatcher_asi: Option<PathBuf>,
    pub driver_files: Vec<DriverFileInput>,
    pub ini: ForcedIni,
}

impl InstallPlan {
    pub fn new(release_dir: impl Into<PathBuf>) -> Self {
        Self {
            release_dir: release_dir.into(),
            optiscaler_version: None,
            injection_dll_name: crate::components::registry::DEFAULT_INJECTION_DLL.to_string(),
            override_game_dir: None,
            profile: None,
            fakenvapi_dir: None,
            nukem_dir: None,
            residue_cache_dirs: Vec::new(),
            fsr4: Fsr4Source::default(),
            spoof: SpoofMethod::default(),
            optipatcher_asi: None,
            driver_files: Vec::new(),
            ini: ForcedIni::default(),
        }
    }
}

/// One step of an install, for the words under the progress bar: "step 3 of 5: Writing
/// OptiScaler.ini". `n` counts from 1 and never passes `of`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallStep {
    pub text: String,
    pub n: usize,
    pub of: usize,
}

/// Numbers the steps of one install as they are reported.
struct Stepper<'a> {
    n: usize,
    of: usize,
    out: &'a mut dyn FnMut(&InstallStep),
}

impl Stepper<'_> {
    fn say(&mut self, text: &str) {
        self.n += 1;
        // A count that was off must still read sensibly: never "step 6 of 5".
        let of = self.of.max(self.n);
        (self.out)(&InstallStep {
            text: text.to_string(),
            n: self.n,
            of,
        });
    }
}

/// How many steps `install` reports for a plan: the release's files, the profile, fakenvapi,
/// Nukem's frame generation, the FSR 4 source, OptiPatcher, one per AMD driver file, and the
/// settings written last.
fn count_steps(plan: &InstallPlan, prep: &Prepared, profile: bool) -> usize {
    let backend = !matches!(plan.fsr4, Fsr4Source::OptiScalerOwn);
    let patcher = plan.spoof == SpoofMethod::OptiPatcher && plan.optipatcher_asi.is_some();
    1 + usize::from(profile)
        + usize::from(!prep.fake_files.is_empty())
        + usize::from(prep.nukem_dll.is_some())
        + usize::from(backend)
        + usize::from(patcher)
        + plan.driver_files.len()
        + 1
}

/// What an install did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct InstallOutcome {
    pub game_dir: String,
    pub optiscaler_version: Option<String>,
    pub files_installed: usize,
    pub files_backed_up: usize,
    /// Things left out or worth telling the user (a profile that did not apply, a driver
    /// file that replaced an INT8 build).
    pub notes: Vec<String>,
}

pub(crate) fn eq_ic(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

pub(crate) fn contains_ic(list: &[String], item: &str) -> bool {
    list.iter().any(|x| eq_ic(x, item))
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A fresh 32-hex-digit id (`Guid.ToString("N")` in C#).
pub(crate) fn new_operation_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let mut h = Sha256::new();
    h.update(nanos.to_le_bytes());
    h.update(std::process::id().to_le_bytes());
    h.update(COUNTER.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    hex::encode(&h.finalize()[..16])
}

pub(crate) fn install_date_now() -> String {
    // yyyy-MM-dd HH:mm:ss; UTC, as there is no local-offset lookup in std.
    let now = IsoDateTime::utc_now();
    now.as_str()
        .get(..19)
        .map(|s| s.replace('T', " "))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------
// Manifest bookkeeping
// ---------------------------------------------------------------------------------------

/// `TrackManifestFileMutation`: records a file as overwritten (restore on revert) or
/// created (delete on revert).
pub(crate) fn track_mutation(
    manifest: &mut InstallationManifest,
    relative_path: &str,
    existed_before: bool,
    pre_install_hash: Option<String>,
    post_install_hash: Option<String>,
) {
    if relative_path.trim().is_empty() {
        return;
    }
    if existed_before {
        let pos = manifest
            .files_overwritten
            .iter()
            .position(|r| eq_ic(&r.relative_path, relative_path));
        let record = match pos {
            Some(i) => &mut manifest.files_overwritten[i],
            None => {
                manifest.files_overwritten.push(ManifestFileRecord {
                    relative_path: relative_path.to_string(),
                    backup_relative_path: Some(relative_path.to_string()),
                    ..Default::default()
                });
                manifest.files_overwritten.last_mut().expect("just pushed")
            }
        };
        supersede(record, post_install_hash.as_deref());
        record.existed_before = true;
        // An earlier install already recorded what the game's own file looked like; a
        // later pass over our own copy must not erase that.
        if pre_install_hash.is_some() {
            record.pre_install_sha256 = pre_install_hash;
        }
        record.post_install_sha256 = post_install_hash;
    } else {
        let pos = manifest
            .files_created
            .iter()
            .position(|r| eq_ic(&r.relative_path, relative_path));
        let record = match pos {
            Some(i) => &mut manifest.files_created[i],
            None => {
                manifest.files_created.push(ManifestFileRecord {
                    relative_path: relative_path.to_string(),
                    ..Default::default()
                });
                manifest.files_created.last_mut().expect("just pushed")
            }
        };
        supersede(record, post_install_hash.as_deref());
        record.existed_before = false;
        record.pre_install_sha256 = None;
        record.post_install_sha256 = post_install_hash;
    }
}

/// Keeps the hash `record` held, when another is about to take its place.
fn supersede(record: &mut ManifestFileRecord, next: Option<&str>) {
    if let Some(old) = record.post_install_sha256.clone()
        && Some(old.as_str()) != next
        && !record.replaced_sha256.contains(&old)
    {
        record.replaced_sha256.push(old);
    }
}

/// Once an operation has finished, only what it left counts as installed.
pub(crate) fn settle(m: &mut InstallationManifest) {
    for r in m.files_created.iter_mut().chain(&mut m.files_overwritten) {
        r.replaced_sha256.clear();
    }
}

fn capture_pre_install_key_snapshot(game_dir: &Path, injection_dll: &str) -> Vec<KeyFileSnapshot> {
    let mut keys: Vec<String> = CRITICAL_FILES.iter().map(|s| s.to_string()).collect();
    for extra in [
        injection_dll,
        "OptiScaler.ini",
        "nvapi64.dll",
        "dlssg_to_fsr3_amd_is_better.dll",
        "amd_fidelityfx_upscaler_dx12.dll",
        "amdxcffx64.dll",
    ] {
        if !contains_ic(&keys, extra) {
            keys.push(extra.to_string());
        }
    }
    let mut snaps: Vec<KeyFileSnapshot> = keys
        .into_iter()
        .map(|rel| {
            let full = game_dir.join(&rel);
            let existed = full.is_file();
            KeyFileSnapshot {
                sha256: existed.then(|| hash::sha256(&full)).flatten(),
                relative_path: rel,
                existed,
            }
        })
        .collect();
    snaps.sort_by_key(|s| s.relative_path.to_lowercase());
    snaps
}

/// Whether the stored copy of `rel` is a build a swap put there, and so what removal owes
/// the player back, even where its bytes are also OptiScaler's.
pub(crate) fn is_swapped_build(
    store: &crate::backup::BackupStore,
    store_key: &Path,
    game_dir: &Path,
    rel: &str,
    stored: &Path,
) -> bool {
    let swapped = SwapHeld::load(store, store_key);
    let sum = hash::sha256(stored);
    swapped.at(game_dir, rel).any(|h| h.installed == sum)
}

/// `relative` with each part spelled as the game folder already spells it.
fn spelled_in(game_dir: &Path, relative: &str) -> String {
    join_safe(game_dir, relative)
        .ok()
        .and_then(|p| relative_to(game_dir, &p))
        .unwrap_or_else(|| relative.to_string())
}

// ---------------------------------------------------------------------------------------
// Placing a file
// ---------------------------------------------------------------------------------------

/// What every placement works with: one game folder, its journal and its manifest.
pub(crate) struct Ctx<'a> {
    pub(crate) installer: &'a Installer,
    pub(crate) store_key: &'a Path,
    pub(crate) game_dir: &'a Path,
    pub(crate) txn: &'a mut Txn,
    pub(crate) manifest: &'a mut InstallationManifest,
    pub(crate) own: &'a Ownership,
    /// OptiScaler was already in the folder, so known libraries there are its own.
    pub(crate) witnessed: bool,
    /// Where the release in play keeps its libraries, relative to the game folder.
    pub(crate) library: String,
    /// Everything this operation placed.
    pub(crate) placed: Vec<String>,
    /// Files copied to the leftovers folder before being replaced or removed.
    pub(crate) kept: Vec<String>,
    /// What the swap records of this game name.
    pub(crate) swapped: SwapHeld,
}

impl Ctx<'_> {
    /// Copies `src` into the game as `relative` and records it so revert can undo it.
    ///
    /// The bookkeeping is the subtle part and is why every add-on shares this: never
    /// re-backup a file already protected by an original backup, and never mistake a file
    /// placed earlier for a game original. `previously_ours` covers a component whose
    /// records an OptiScaler update lost while its DLLs are still on disk.
    pub(crate) fn place(
        &mut self,
        relative: &str,
        src: &Path,
        previously_ours: bool,
        tag: &str,
    ) -> Result<(), InstallError> {
        let dest = join_safe(self.game_dir, relative)?;
        // Recorded under the name the file really has.
        let spelled = relative_to(self.game_dir, &dest);
        let relative = spelled
            .as_deref()
            .filter(|s| s.replace('\\', "/") != relative.replace('\\', "/"))
            .unwrap_or(relative);
        if !src.is_file() {
            return Err(InstallError::msg(format!(
                "The file to install was not found: {}",
                src.display()
            )));
        }
        let store = self.installer.store();
        let existed = dest.is_file();
        let dropped = self
            .manifest
            .dropped_originals
            .iter()
            .any(|d| same_rel(d, relative));
        // A file the game has put there since the record was made is its original now:
        // one that was OptiScaler's "original" and has been replaced, say by a file check,
        // or one a game update wrote over what was installed.
        let newer = existed
            && !self.swapped.installed_at(self.game_dir, relative, &dest)
            && self.record_of(relative).is_some_and(|r| {
                ownership::is_newer_game_file(self.own, r, &dest)
                    && !ownership::same_contents(&dest, src)
            });
        // A file in OptiScaler's own folders is never the game's; an unknown one there is
        // kept for the player.
        if newer && in_own_folder(relative) {
            self.keep(relative, &dest)?;
        }
        let came_back = existed
            && ((newer && !in_own_folder(relative))
                || (dropped && self.replaced_by_another(relative, &dest)));
        if came_back {
            crate::log!("[{tag}] {relative} is no longer ours; backing it up");
            // What was stored is older than what is there now.
            self.keep_stored_original(relative)?;
            self.manifest
                .files_created
                .retain(|r| !same_rel(&r.relative_path, relative));
            self.manifest
                .files_overwritten
                .retain(|r| !same_rel(&r.relative_path, relative));
            self.manifest
                .backed_up_files
                .retain(|r| !same_rel(r, relative));
            self.manifest
                .dropped_originals
                .retain(|d| !same_rel(d, relative));
        }

        let m = &*self.manifest;
        let prior_backed_up = m
            .files_overwritten
            .iter()
            .any(|r| eq_ic(&r.relative_path, relative))
            || contains_ic(&m.backed_up_files, relative);
        let mut prior_created = m
            .files_created
            .iter()
            .any(|r| eq_ic(&r.relative_path, relative))
            || previously_ours;
        if came_back {
            prior_created = false;
        }
        // OptiScaler's own file is replaced without being saved as the game's.
        let leftover = existed
            && !came_back
            && !prior_backed_up
            && !prior_created
            // What a swap put there is the player's, and comes back on removal.
            && !self.swapped.covers(self.game_dir, relative)
            && self.own.certain(relative, &dest, self.witnessed);
        if leftover {
            prior_created = true;
            if !ownership::same_contents(&dest, src) && self.own.keep_copy(relative, &dest) {
                let at = ownership::save_aside(self.game_dir, relative, &dest)
                    .map_err(|e| InstallError::io(&dest, e))?;
                crate::log!("[{tag}] Kept a copy of {relative} at {}", at.display());
                self.kept.push(relative.to_string());
            }
        }
        // An old record says nothing of what the install left here, so an unknown file
        // may be one a game update wrote since.
        if existed
            && !leftover
            && !came_back
            && (prior_backed_up || prior_created)
            && self
                .record_of(relative)
                .is_none_or(|r| r.post_install_sha256.is_none())
            && !ownership::changes_by_design(relative)
            && !self.swapped.installed_at(self.game_dir, relative, &dest)
            && !ownership::same_contents(&dest, src)
            && self.own.keep_copy(relative, &dest)
        {
            self.keep(relative, &dest)?;
            self.kept.push(relative.to_string());
        }
        let backup_in_store = !leftover
            && !dropped
            && join_safe(&store.files_dir(self.store_key), relative)
                .map(|p| p.is_file())
                .unwrap_or(false);

        let mut pre_hash = None;
        if existed && !prior_backed_up && !prior_created {
            pre_hash = hash::sha256(&dest);
            let outcome = if came_back {
                store.backup_file_replacing(self.store_key, self.game_dir, relative, None)?
            } else {
                store.backup_file(self.store_key, self.game_dir, relative, None)?
            };
            match outcome {
                BackupOutcome::BackedUp => {
                    crate::log!("[{tag}] Backed up existing {relative}");
                    self.manifest.backed_up_files.push(relative.to_string());
                }
                BackupOutcome::AlreadyBackedUp => {
                    // A copy no record claims. Where the game's file differs from it, that
                    // file is the newer one and is what removal must bring back.
                    crate::log!("[{tag}] A backup of {relative} was already stored");
                    pre_hash = self.store_newer(relative)?;
                    if !contains_ic(&self.manifest.backed_up_files, relative) {
                        self.manifest.backed_up_files.push(relative.to_string());
                    }
                }
                BackupOutcome::SourceMissing => {}
            }
        }

        // An original backup surviving in the store (from a previous install cycle) must
        // keep its "overwritten" record so uninstall restores it.
        let treat_as_original =
            (existed && !prior_created) || prior_backed_up || (prior_created && backup_in_store);
        if treat_as_original
            && (backup_in_store || came_back)
            && !contains_ic(&self.manifest.backed_up_files, relative)
        {
            self.manifest.backed_up_files.push(relative.to_string());
        }

        // Recorded and saved before the game is touched: whatever stops this now, removal
        // or recovery knows about the file. A record that cannot be saved stops the write.
        self.record_missing_directories(dest.parent().unwrap_or(self.game_dir));
        if !contains_ic(&self.manifest.installed_files, relative) {
            self.manifest.installed_files.push(relative.to_string());
        }
        track_mutation(
            self.manifest,
            relative,
            treat_as_original,
            pre_hash,
            hash::sha256(src),
        );
        self.save()?;
        self.txn.copy_in(src, &dest)?;
        self.placed.push(relative.to_string());
        Ok(())
    }

    fn record_of(&self, relative: &str) -> Option<&ManifestFileRecord> {
        let m = &*self.manifest;
        m.files_overwritten
            .iter()
            .chain(&m.files_created)
            .find(|r| same_rel(&r.relative_path, relative))
    }

    /// Copies the stored original of `relative`, about to be replaced in the store, to the
    /// leftovers folder.
    fn keep_stored_original(&mut self, relative: &str) -> Result<(), InstallError> {
        let stored = join_safe(&self.installer.store().files_dir(self.store_key), relative)?;
        if stored.is_file() {
            self.keep(relative, &stored)?;
        }
        Ok(())
    }

    /// Settles which of the game's file and an unclaimed stored copy is the original, and
    /// keeps the other. The game's file, unless OptiScaler is visibly in the folder: then
    /// it is as likely OptiScaler's, and the stored copy stays. Returns the hash of the
    /// copy the store holds.
    fn store_newer(&mut self, relative: &str) -> Result<Option<String>, InstallError> {
        let dest = join_safe(self.game_dir, relative)?;
        let stored = join_safe(&self.installer.store().files_dir(self.store_key), relative)?;
        if ownership::same_contents(&dest, &stored) {
            return Ok(hash::sha256(&stored));
        }
        if self.witnessed {
            self.keep(relative, &dest)?;
            self.kept.push(relative.to_string());
            return Ok(hash::sha256(&stored));
        }
        self.keep_stored_original(relative)?;
        self.installer.store().backup_file_replacing(
            self.store_key,
            self.game_dir,
            relative,
            None,
        )?;
        Ok(hash::sha256(&stored))
    }

    /// Lists the folders that creating `dir` would make.
    fn record_missing_directories(&mut self, dir: &Path) {
        let missing: Vec<PathBuf> = dir
            .ancestors()
            .take_while(|d| !d.exists())
            .map(Path::to_path_buf)
            .collect();
        for dir in missing.iter().rev() {
            self.mark_directory(dir);
        }
    }

    /// Creates `dir` inside the game, recorded first.
    pub(crate) fn make_directory(&mut self, dir: &Path) -> Result<(), InstallError> {
        self.record_missing_directories(dir);
        self.save()?;
        self.txn.mkdir_all(dir)?;
        Ok(())
    }

    /// Copies a file of the game folder to the leftovers folder before it goes.
    fn keep(&mut self, relative: &str, path: &Path) -> Result<(), InstallError> {
        let at = ownership::save_aside(self.game_dir, relative, path)
            .map_err(|e| InstallError::io(path, e))?;
        crate::log!("[Install] Kept a copy of {relative} at {}", at.display());
        self.kept.push(relative.to_string());
        Ok(())
    }

    /// True when the file at `dest` is neither what the install left there nor OptiScaler's.
    fn replaced_by_another(&self, relative: &str, dest: &Path) -> bool {
        let ours = self
            .manifest
            .files_created
            .iter()
            .find(|r| same_rel(&r.relative_path, relative))
            .and_then(|r| r.post_install_sha256.as_deref());
        let unchanged =
            ours.is_some_and(|h| hash::sha256(dest).is_some_and(|now| now.eq_ignore_ascii_case(h)));
        !unchanged && !self.own.certain(relative, dest, true)
    }

    /// Writes the manifest as it stands, so a crash can be recovered from what was done.
    pub(crate) fn save(&self) -> Result<(), InstallError> {
        self.installer
            .store()
            .save_manifest(self.store_key, self.manifest)?;
        Ok(())
    }

    /// Puts `relative` (or the directory) on the list of markers the analyzer expects.
    pub(crate) fn mark(&mut self, relative: &str) {
        let relative = &spelled_in(self.game_dir, relative);
        if !contains_ic(&self.manifest.expected_final_markers, relative) {
            self.manifest
                .expected_final_markers
                .push(relative.to_string());
        }
    }

    pub(crate) fn mark_directory(&mut self, dir: &Path) {
        if let Some(rel) = relative_to(self.game_dir, dir)
            && !contains_ic(&self.manifest.installed_directories, &rel)
        {
            self.manifest.installed_directories.push(rel);
        }
    }

    /// Remembers OptiScaler.ini before the first edit to it.
    pub(crate) fn touch_ini(&mut self) -> Result<(), InstallError> {
        let ini = crate::ini::ini_path_in(self.game_dir);
        // One this is about to create is recorded like any other new file.
        if !ini.exists() {
            track_mutation(self.manifest, INI_FILE_NAME, false, None, None);
            self.save()?;
        }
        self.txn.touch(&ini)
    }

    pub(crate) fn rel(&self, full: &Path) -> Result<String, InstallError> {
        relative_to(self.game_dir, full)
            .ok_or_else(|| InstallError::UnsafePath(full.display().to_string()))
    }
}

// ---------------------------------------------------------------------------------------
// Preflight
// ---------------------------------------------------------------------------------------

struct ReleaseFile {
    abs: PathBuf,
    rel: String,
}

fn list_release_files(dir: &Path) -> Vec<ReleaseFile> {
    let mut files = Vec::new();
    walk::for_each_file(dir, false, |p| {
        if let Some(rel) = relative_to(dir, p) {
            files.push(ReleaseFile {
                abs: p.to_path_buf(),
                rel,
            });
        }
        true
    });
    files
}

fn find_named(dir: &Path, name: &str) -> Vec<PathBuf> {
    list_release_files(dir)
        .into_iter()
        .filter(|f| eq_ic(file_name_of(&f.rel), name))
        .map(|f| f.abs)
        .collect()
}

/// Where a release keeps its libraries, from its own file list: the `OptiScaler`
/// subfolder where it ships one, else the folder OptiScaler itself is in.
pub(crate) fn release_library(files: &[String]) -> String {
    files
        .iter()
        .find_map(|f| {
            let (first, _) = f.split_once(['/', '\\'])?;
            first
                .eq_ignore_ascii_case("OptiScaler")
                .then(|| first.to_string())
        })
        .unwrap_or_default()
}

/// Folders the game directory must lie in: the game's own, never somewhere else.
pub(crate) fn allowed_roots(game: &Game) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if !game.install_path.is_empty() {
        roots.push(PathBuf::from(&game.install_path));
    }
    if let Some(dir) = Path::new(&game.executable_path).parent()
        && !game.executable_path.is_empty()
        && !dir.as_os_str().is_empty()
    {
        roots.push(dir.to_path_buf());
    }
    roots
}

pub(crate) fn inside_game(game: &Game, dir: &Path) -> bool {
    allowed_roots(game).iter().any(|r| is_within(r, dir))
}

struct Prepared {
    files: Vec<ReleaseFile>,
    main_dll: PathBuf,
    game_dir: PathBuf,
    store_key: PathBuf,
    fake_files: Vec<(String, PathBuf)>,
    nukem_dll: Option<PathBuf>,
    omni: Vec<PreparedOmni>,
    notes: Vec<String>,
}

fn preflight(game: &Game, plan: &InstallPlan) -> Result<Prepared, InstallError> {
    if !plan.release_dir.is_dir() {
        return Err(InstallError::msg(
            "Updates cache directory not found. Please download OptiScaler first.",
        ));
    }
    let files = list_release_files(&plan.release_dir);
    if files.is_empty() {
        return Err(InstallError::msg(
            "Cache directory is empty. Download update again.",
        ));
    }
    if !is_plain_file_name(&plan.injection_dll_name) {
        return Err(InstallError::msg(format!(
            "'{}' is not a usable file name for OptiScaler.",
            plan.injection_dll_name
        )));
    }
    let main_dll = ["OptiScaler.dll", "nvngx.dll"]
        .iter()
        .find_map(|name| {
            files
                .iter()
                .find(|f| eq_ic(file_name_of(&f.rel), name))
                .map(|f| f.abs.clone())
        })
        .ok_or_else(|| {
            InstallError::msg(
                "Installation failed because the downloaded package is corrupt or incomplete (missing OptiScaler.dll). Please delete this version from the cache and try the installation again.",
            )
        })?;

    // The folder: given, or worked out; always inside the game's own folders.
    let game_dir = match &plan.override_game_dir {
        Some(dir) => {
            crate::log!("[Install] Using override game directory: {}", dir.display());
            dir.clone()
        }
        None => layout::determine_install_directory(game).ok_or_else(|| {
            InstallError::msg(
                "Could not automatically detect the game directory. Please use Manual Install.",
            )
        })?,
    };
    if !game_dir.is_dir() {
        return Err(InstallError::msg(
            "Installation cancelled or valid directory not found.",
        ));
    }
    if !inside_game(game, &game_dir) {
        return Err(InstallError::msg(
            "The install folder is not inside the game's own folder, so nothing was written.",
        ));
    }
    let store_key = if game.install_path.is_empty() {
        game_dir.clone()
    } else {
        PathBuf::from(&game.install_path)
    };

    // Add-on packages: found before anything is written.
    let mut fake_files = Vec::new();
    if let Some(dir) = &plan.fakenvapi_dir {
        for name in ["nvapi64.dll", "fakenvapi.ini"] {
            if let Some(p) = find_named(dir, name).into_iter().next() {
                fake_files.push((name.to_string(), p));
            }
        }
        if fake_files.is_empty() {
            return Err(InstallError::msg(
                "Installation failed because the Fakenvapi package is corrupt or incomplete.",
            ));
        }
    }
    let nukem_dll = match &plan.nukem_dir {
        Some(dir) => Some(
            find_named(dir, "dlssg_to_fsr3_amd_is_better.dll")
                .into_iter()
                .next()
                .ok_or_else(|| {
                    InstallError::msg(
                        "Installation failed because the NukemFG package is corrupt or incomplete.",
                    )
                })?,
        ),
        None => None,
    };

    let mut omni = Vec::new();
    let mut notes = Vec::new();
    match &plan.fsr4 {
        Fsr4Source::OptiScalerOwn => {}
        Fsr4Source::CustomDlls { dir, .. } => {
            if !dir.is_dir() {
                return Err(InstallError::msg(
                    "No custom DLLs imported. Add them in Settings first.",
                ));
            }
        }
        Fsr4Source::Int8Community { dll, .. } => {
            if !dll.is_file() {
                return Err(InstallError::msg(
                    "The downloaded INT8 build is incomplete.",
                ));
            }
        }
        Fsr4Source::FasterShaders { dll, .. } => {
            if !dll.is_file() {
                return Err(InstallError::msg("The faster FSR 4 build is missing."));
            }
            // The release must ship the upscaler file the build replaces.
            let bundled = find_named(&plan.release_dir, faster::DLL_NAME)
                .into_iter()
                .next();
            let version = bundled
                .and_then(|p| crate::pe::inspect(&p).ok())
                .and_then(|i| i.file_version);
            if let Some(mismatch) = faster::base_mismatch(version.as_deref()) {
                return Err(InstallError::msg(mismatch));
            }
        }
        Fsr4Source::Omniloader { builds } => {
            if !omniloader::is_available() {
                return Err(InstallError::msg(
                    "This build of the app does not include the omniloader.",
                ));
            }
            let (prepared, skipped) = addons::prepare_omni_builds(builds)?;
            omni = prepared;
            notes = skipped;
        }
    }
    if plan.spoof == SpoofMethod::OptiPatcher
        && !plan.optipatcher_asi.as_deref().is_some_and(Path::is_file)
    {
        return Err(InstallError::msg(
            "OptiPatcher could not be found. Download it or use another Nvidia override.",
        ));
    }
    for file in &plan.driver_files {
        if !file.path.is_file() {
            return Err(InstallError::msg(format!(
                "The imported {} {} is gone. Import it again in Settings.",
                file.file_name(),
                file.version
            )));
        }
    }

    Ok(Prepared {
        files,
        main_dll,
        game_dir,
        store_key,
        fake_files,
        nukem_dll,
        omni,
        notes,
    })
}

// ---------------------------------------------------------------------------------------
// The forced ini keys
// ---------------------------------------------------------------------------------------

/// Writes the OptiScaler.ini keys the Manager is responsible for, and only those:
/// `[Upscalers]` and `[FSR] UpscalerIndex` from the chosen upscaler, the legacy
/// `[FSR] Fsr4Update` where a release still has it, the FSR 4 model and force keys, the
/// opt-in `[FSR] Fsr4EnableWatermark`, `[Spoofing] Dxgi`, `[Plugins] LoadAsiPlugins` for
/// OptiPatcher and `[Menu] ShortcutKey`.
pub fn apply_forced_ini_keys(
    game_dir: &Path,
    forced: &ForcedIni,
    spoof: SpoofMethod,
) -> std::io::Result<()> {
    // Only where the release still has the key; it is gone from current OptiScaler.
    select_legacy_fsr4_update(game_dir)?;

    // Which upscaler runs at all, and for the FidelityFX family which provider version:
    // the DX12 default is XeSS and the FSR keys are not read while it runs.
    let sel = &forced.selection;
    if sel.is_auto() {
        select_upscaler(game_dir, upscaler_choice::auto(), None)?;
        // Clear any provider index an earlier install left behind.
        modify_optiscaler_ini_key(game_dir, "FSR", "UpscalerIndex", "auto")?;
    } else {
        select_upscaler(game_dir, sel.choice(), sel.ffx_provider_index)?;
        if !sel.is_fidelity_fx() {
            modify_optiscaler_ini_key(game_dir, "FSR", "UpscalerIndex", "auto")?;
        }
    }
    for key in &forced.fsr4_keys {
        modify_optiscaler_ini_key(game_dir, &key.section, &key.key, &key.value)?;
    }
    if forced.fsr4_watermark {
        modify_optiscaler_ini_key(game_dir, "FSR", "Fsr4EnableWatermark", "true")?;
    }
    // Written on every install, including "auto": the ini is preserved across a reinstall,
    // so leaving the key alone would keep a force the user has since turned off.
    let dxgi = match spoof {
        SpoofMethod::On => "true",
        SpoofMethod::Off => "false",
        _ => "auto",
    };
    modify_optiscaler_ini_key(game_dir, "Spoofing", "Dxgi", dxgi)?;
    if spoof == SpoofMethod::OptiPatcher {
        modify_optiscaler_ini_key(game_dir, "Plugins", "LoadAsiPlugins", "true")?;
    }
    if let Some(key) = forced
        .menu_shortcut_key
        .as_deref()
        .filter(|k| !k.trim().is_empty())
    {
        modify_optiscaler_ini_key(game_dir, "Menu", "ShortcutKey", key)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// install
// ---------------------------------------------------------------------------------------

impl Installer {
    /// Installs OptiScaler and everything in `plan` into the game, under one manifest.
    ///
    /// All inputs are checked before the first write. If anything fails afterwards the
    /// game folder is put back exactly as it was (a failed first install leaves no store
    /// entry; a failed update leaves the previous install and its manifest).
    pub fn install(
        &self,
        game: &mut Game,
        plan: &InstallPlan,
        progress: &mut dyn FnMut(&InstallStep),
    ) -> Result<InstallOutcome, InstallError> {
        crate::log!(
            "[Install] Starting OptiScaler installation for game: {}",
            game.name
        );
        crate::log!(
            "[Install] Version: {:?}, Injection: {}",
            plan.optiscaler_version,
            plan.injection_dll_name
        );
        let mut prep = preflight(game, plan)?;
        let game_dir = prep.game_dir.clone();
        let store_key = prep.store_key.clone();
        crate::log!("[Install] Detected game directory: {}", game_dir.display());
        crate::log!(
            "[Install] External backup store: {}",
            self.store.backup_root(&store_key).display()
        );

        // An install that never committed leaves its originals in the store: put the game
        // back first, so what is backed up below is the game's own again.
        self.recover_store_entry(game, &store_key)?;
        self.clean_stale_stashes(&store_key);

        // Only a committed manifest is trusted (update mode).
        let prior = self
            .store
            .load_manifest(&store_key)
            .filter(|m| m.operation_status.eq_ignore_ascii_case("committed"));
        if let Some(p) = &prior {
            crate::log!(
                "[Install] Update mode - preserving {} original game file backup(s), tracking {} OptiScaler-created file(s)",
                p.files_overwritten.len() + p.backed_up_files.len(),
                p.files_created.len()
            );
        }

        // The player's settings, read before the release's ini lands on top of them.
        let wants_profile = plan
            .profile
            .as_ref()
            .is_some_and(|p| !p.ini_settings.is_empty());
        let existing_ini = crate::ini::ini_path_in(&game_dir);
        let preserved = if !wants_profile && existing_ini.is_file() {
            match profiles::create_profile_from_ini(&existing_ini, "__PreservedOnReinstall", "") {
                Ok(p) if !p.ini_settings.is_empty() => {
                    let keys: usize = p.ini_settings.values().map(|s| s.len()).sum();
                    crate::log!(
                        "[Install] Preserving {keys} existing OptiScaler.ini setting(s) across the reinstall"
                    );
                    Some(p)
                }
                Ok(_) => None,
                Err(e) => {
                    crate::log!(
                        "[Install] Could not read the existing OptiScaler.ini to preserve it: {e}"
                    );
                    None
                }
            }
        } else {
            None
        };

        // Every folder this install takes files from is a source of known copies.
        let mut caches = vec![plan.release_dir.clone()];
        caches.extend(plan.fakenvapi_dir.clone());
        caches.extend(plan.nukem_dir.clone());
        caches.extend(plan.residue_cache_dirs.iter().cloned());
        let own = Ownership::new(&caches);

        let mut manifest = self.start_manifest(&game_dir, plan, prior.as_ref());
        // Each install says anew where its FSR 4 comes from.
        manifest.includes_extras = false;
        manifest.extras_version = None;
        manifest.includes_custom_fsr_sdk = false;
        manifest.custom_fsr_sdk_version = None;
        let previous_custom = prior.as_ref().and_then(|p| p.custom_upscaler.clone());
        // Old backups of OptiScaler's own files are not carried forward. Only the manifest
        // changes now: the copies go once the update has committed.
        let files_dir = self.store.files_dir(&store_key);
        if prior.is_some() {
            own.heal(&files_dir, &mut manifest, &|rel, stored| {
                is_swapped_build(&self.store, &store_key, &game_dir, rel, stored)
            });
        }
        let witnessed = if prior.is_some() {
            !manifest.dropped_originals.is_empty()
        } else {
            own.folder_witness(&game_dir)
        };
        if prior.is_none() {
            manifest.optiscaler_was_present = witnessed;
        }
        let stash = self
            .store
            .backup_root(&store_key)
            .join(format!(".txn-{}", manifest.operation_id));
        let mut txn = Txn::new(&game_dir, stash);
        // Persisted as in-progress so a crash can be recovered later.
        self.store.save_manifest(&store_key, &manifest)?;

        let release: Vec<String> = prep.files.iter().map(|f| f.rel.clone()).collect();
        let mut kept;
        let placed;
        let result = {
            let mut ctx = Ctx {
                installer: self,
                store_key: &store_key,
                game_dir: &game_dir,
                txn: &mut txn,
                manifest: &mut manifest,
                own: &own,
                witnessed,
                library: release_library(&release),
                placed: Vec::new(),
                kept: Vec::new(),
                swapped: SwapHeld::load(&self.store, &store_key),
            };
            let installed = self.run_install(
                &mut ctx,
                game,
                plan,
                &mut prep,
                preserved,
                prior.is_some(),
                previous_custom.as_deref(),
                progress,
            );
            let retired = installed.and_then(|()| match &prior {
                Some(prior) => {
                    let previous = PreviousRelease {
                        library: addons::installed_library(prior, &game_dir),
                        files: previous_release_files(prior),
                    };
                    let retired = retire_previous_release(&mut ctx, prior, &previous)?;
                    if let Some(old) = prior.custom_upscaler.as_deref()
                        && ctx.manifest.custom_upscaler.as_deref() != Some(old)
                    {
                        ctx.touch_ini()?;
                        custom_upscaler::forget_in_ini(ctx.game_dir, old, false).map_err(|e| {
                            InstallError::io(&crate::ini::ini_path_in(ctx.game_dir), e)
                        })?;
                    }
                    if prior.includes_nukem_fg && !ctx.manifest.includes_nukem_fg {
                        reset_nukem_keys(&mut ctx)?;
                    }
                    Ok(retired)
                }
                None => Ok(Vec::new()),
            });
            kept = std::mem::take(&mut ctx.kept);
            placed = std::mem::take(&mut ctx.placed);
            retired
        };

        let mut retired_backups = Vec::new();
        let result = result.and_then(|backups| {
            retired_backups = backups;
            manifest.expected_final_markers = {
                let mut seen = Vec::<String>::new();
                for m in manifest.expected_final_markers.drain(..) {
                    if !contains_ic(&seen, &m) {
                        seen.push(m);
                    }
                }
                seen
            };
            settle(&mut manifest);
            manifest.operation_status = "committed".into();
            manifest.finished_at_utc = IsoDateTime::utc_now().as_str().to_string();
            self.store.save_manifest(&store_key, &manifest)?;
            Ok(())
        });

        if let Err(e) = result {
            crate::log!("[Install] Installation failed. Starting rollback. Error: {e}");
            let counts = txn.rollback();
            crate::log!(
                "[Install] Rollback completed. Restored={}, Deleted={}, Failed={}",
                counts.restored,
                counts.deleted,
                counts.failed
            );
            match prior {
                // The update did not happen: the previous install stands as it was.
                Some(prior) if counts.failed == 0 => {
                    let _ = self.store.save_manifest(&store_key, &prior);
                }
                _ => {
                    manifest.operation_status = "failed".into();
                    manifest.finished_at_utc = IsoDateTime::utc_now().as_str().to_string();
                    let _ = self.store.save_manifest(&store_key, &manifest);
                    if counts.failed == 0 {
                        self.store.delete_install_record(&store_key);
                    }
                }
            }
            return Err(if counts.failed == 0 {
                e
            } else {
                InstallError::msg(format!(
                    "{e} Some files could not be put back; the backup was kept so Repair can finish."
                ))
            });
        }
        txn.commit();
        if let Some(mut replaced) = prior.clone() {
            let was_replaced =
                |r: &ManifestFileRecord| placed.iter().any(|p| same_rel(p, &r.relative_path));
            replaced.files_created.retain(was_replaced);
            replaced.files_overwritten.retain(was_replaced);
            if let Err(e) =
                swapped::forget_swaps_on_top(&self.store, &store_key, &game_dir, &replaced)
            {
                crate::log!("[Install] Could not tidy the swap record: {e}");
            }
        }
        kept.extend(ownership::purge_dropped(&own, &game_dir, &files_dir, &manifest, true).kept);
        if !kept.is_empty() {
            prep.notes.push(format!(
                "Copies of {} file(s) that were replaced or removed are in {}.",
                kept.len(),
                ownership::leftovers_dir(&game_dir).display()
            ));
        }
        // Originals put back by this update no longer need their stored copy.
        for stored in retired_backups {
            if let Ok(p) = join_safe(&files_dir, &stored) {
                let _ = fsutil::remove_file(p);
            }
        }
        remove_emptied_folders(&game_dir, &mut manifest);
        if let Err(e) = self.store.save_manifest(&store_key, &manifest) {
            crate::log!("[Install] Could not tidy the manifest: {e}");
        }

        game.is_optiscaler_installed = true;
        if !matches!(plan.fsr4, Fsr4Source::Int8Community { .. }) {
            game.fsr4_extra_version = None;
        }
        if !matches!(plan.fsr4, Fsr4Source::CustomDlls { .. }) {
            game.custom_fsr_sdk_version = None;
        }
        game.fsr4_shader_build = match &plan.fsr4 {
            Fsr4Source::FasterShaders { name, .. } => Some(name.clone()),
            _ => None,
        };
        if let Some(v) = plan.optiscaler_version.as_deref().filter(|v| !v.is_empty()) {
            game.optiscaler_version = Some(v.to_string());
        }
        self.reanalyze(game);
        crate::log!(
            "[Install] OptiScaler installation completed successfully for {}",
            game.name
        );
        Ok(InstallOutcome {
            game_dir: game_dir.to_string_lossy().into_owned(),
            optiscaler_version: plan.optiscaler_version.clone(),
            files_installed: manifest.installed_files.len(),
            files_backed_up: manifest.backed_up_files.len(),
            notes: prep.notes,
        })
    }

    pub(crate) fn reanalyze(&self, game: &mut Game) {
        analyze::invalidate_cache_for_path(Path::new(&game.install_path));
        analyze::analyze_game(game, self, true);
        analyze::flush_cache_to_disk();
    }

    pub(crate) fn clean_stale_stashes(&self, store_key: &Path) {
        if let Ok(entries) = std::fs::read_dir(self.store.backup_root(store_key)) {
            for e in entries.flatten() {
                if e.file_name().to_string_lossy().starts_with(".txn-") {
                    let _ = fsutil::remove_dir_all(e.path());
                }
            }
        }
    }

    fn start_manifest(
        &self,
        game_dir: &Path,
        plan: &InstallPlan,
        prior: Option<&InstallationManifest>,
    ) -> InstallationManifest {
        let mut m = InstallationManifest {
            operation_id: new_operation_id(),
            operation_status: "in_progress".into(),
            started_at_utc: IsoDateTime::utc_now().as_str().to_string(),
            injection_method: plan.injection_dll_name.clone(),
            install_date: install_date_now(),
            optiscaler_version: plan.optiscaler_version.clone(),
            includes_optiscaler: true,
            // The exact directory used (already resolved for UE games): uninstall reads
            // it directly, avoiding re-detection.
            installed_game_directory: Some(game_dir.to_string_lossy().into_owned()),
            applied_profile_name: plan.profile.as_ref().map(|p| p.name.clone()),
            ..Default::default()
        };
        m.pre_install_key_files =
            capture_pre_install_key_snapshot(game_dir, &plan.injection_dll_name);
        if let Some(p) = prior {
            // The previous install's records stay: what it backed up is still the game's
            // original, what it created is still ours to delete.
            m.pre_install_key_files = p.pre_install_key_files.clone();
            m.files_created = p.files_created.clone();
            m.files_overwritten = p.files_overwritten.clone();
            m.installed_files = p.installed_files.clone();
            m.backed_up_files = p.backed_up_files.clone();
            m.installed_directories = p.installed_directories.clone();
            m.expected_final_markers = p.expected_final_markers.clone();
            m.includes_fakenvapi = p.includes_fakenvapi;
            m.includes_nukem_fg = p.includes_nukem_fg;
            m.includes_extras = p.includes_extras;
            m.includes_opti_patcher = p.includes_opti_patcher;
            m.includes_custom_fsr4_dll = p.includes_custom_fsr4_dll;
            m.includes_custom_fsr_sdk = p.includes_custom_fsr_sdk;
            m.extras_version = p.extras_version.clone();
            m.custom_fsr4_dll_version = p.custom_fsr4_dll_version.clone();
            m.custom_fsr_sdk_version = p.custom_fsr_sdk_version.clone();
            m.library_directory = p.library_directory.clone();
            m.release_files = p.release_files.clone();
            m.dropped_originals = p.dropped_originals.clone();
            m.optiscaler_was_present = p.optiscaler_was_present;
            ownership::seed_files_created(&mut m);
        }
        let marker = spelled_in(game_dir, &plan.injection_dll_name);
        if !contains_ic(&m.expected_final_markers, &marker) {
            m.expected_final_markers.push(marker);
        }
        m
    }

    #[allow(clippy::too_many_arguments)]
    fn run_install(
        &self,
        ctx: &mut Ctx,
        game: &mut Game,
        plan: &InstallPlan,
        prep: &mut Prepared,
        preserved: Option<OptiScalerProfile>,
        is_update: bool,
        previous_custom: Option<&str>,
        progress: &mut dyn FnMut(&InstallStep),
    ) -> Result<(), InstallError> {
        let game_dir = ctx.game_dir.to_path_buf();
        let version = plan.optiscaler_version.as_deref().unwrap_or("");

        // Residue of an earlier install that was never removed: with no valid backup, a
        // file that is certainly OptiScaler's is an orphan, and backing it up as an
        // "original" would corrupt the next uninstall. Deleted through the journal, so a
        // failure restores it.
        if !is_update {
            for residue in ownership::candidate_files(&game_dir) {
                let Ok(path) = join_safe(&game_dir, &residue) else {
                    continue;
                };
                if ctx.swapped.covers(&game_dir, &residue)
                    || !ctx.own.certain(&residue, &path, ctx.witnessed)
                {
                    continue;
                }
                // The player's own files in OptiScaler's folders stay where they are.
                if in_own_folder(&residue) && !ctx.own.recognised(&residue, &path) {
                    continue;
                }
                if ctx.own.keep_copy(&residue, &path) {
                    ctx.keep(&residue, &path)?;
                }
                match ctx.txn.remove(&path) {
                    Ok(()) => {
                        crate::log!("[Install] Deleted residue from previous install: {residue}")
                    }
                    Err(e) => crate::log!("[Install] Could not delete residue '{residue}': {e}"),
                }
            }
        }

        // The profile, or the settings the player already had, decided before the first step
        // so the count is known.
        let profile = plan
            .profile
            .as_ref()
            .filter(|p| !p.ini_settings.is_empty())
            .cloned()
            .or(preserved);
        let mut steps = Stepper {
            n: 0,
            of: count_steps(plan, prep, profile.is_some()),
            out: progress,
        };
        steps.say(&format!("Copying OptiScaler {version}"));
        // Step 1: the main DLL under the chosen injection name.
        crate::log!(
            "[Install] Installing main DLL as: {}",
            plan.injection_dll_name
        );
        let injection = plan.injection_dll_name.clone();
        ctx.place(&injection, &prep.main_dll, false, "Install")?;

        // Step 2: everything else the release ships.
        let main_names = ["OptiScaler.dll", "nvngx.dll"];
        let mut extra = 0;
        for f in &prep.files {
            if main_names.iter().any(|n| eq_ic(file_name_of(&f.rel), n)) {
                continue;
            }
            ctx.place(&f.rel, &f.abs, false, "Install")?;
            extra += 1;
        }
        crate::log!("[Install] Copied {extra} additional files");
        ctx.manifest.release_files = ctx.placed.clone();
        ctx.manifest.library_directory = Some(ctx.library.clone());

        // Step 2.5: the profile, or the settings the player already had.
        if let Some(profile) = profile {
            steps.say("Applying your OptiScaler settings");
            ctx.touch_ini()?;
            match profiles::write_optiscaler_ini_to_file(&game_dir, &profile) {
                Ok(()) => crate::log!(
                    "[Install] Generated OptiScaler.ini from profile: {}",
                    profile.name
                ),
                Err(e) => {
                    crate::log!(
                        "[Install] Warning: Failed to generate OptiScaler.ini from profile: {e}"
                    );
                    prep.notes.push(format!(
                        "The profile {} could not be applied.",
                        profile.name
                    ));
                }
            }
        }

        // Step 3: fakenvapi.
        if !prep.fake_files.is_empty() {
            steps.say("Adding fakenvapi");
            crate::log!("[Install] Installing Fakenvapi...");
            for (name, path) in &prep.fake_files {
                ctx.place(name, path, false, "Install")?;
            }
            ctx.manifest.includes_fakenvapi = true;
            ctx.mark("nvapi64.dll");
        }

        // Step 4: Nukem's frame generation, where OptiScaler looks for it first.
        if let Some(dll) = &prep.nukem_dll {
            steps.say("Adding frame generation");
            crate::log!("[Install] Installing NukemFG...");
            let lib = library_directory_in(&game_dir, &ctx.library);
            let rel = ctx.rel(&lib.join("dlssg_to_fsr3_amd_is_better.dll"))?;
            ctx.place(&rel, dll, false, "Install")?;
            // Enabled is needed too: OptiScaler defaults it to false, so the input alone
            // deploys the DLL and never turns frame generation on.
            ctx.touch_ini()?;
            let keys = nukem_frame_generation_keys(&game_dir);
            for key in &keys {
                modify_optiscaler_ini_key(&game_dir, &key.section, &key.key, &key.value)
                    .map_err(|e| InstallError::io(&crate::ini::ini_path_in(&game_dir), e))?;
            }
            crate::log!(
                "[Install] Frame generation set to Nukem's: {}",
                keys.iter()
                    .map(|k| k.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            ctx.manifest.includes_nukem_fg = true;
            ctx.mark(&rel);
        }

        // The FSR 4 source.
        // Where the release loads custom upscalers, the build goes there under its own
        // name, beside OptiScaler's upscaler and not over it.
        let custom = plan
            .fsr4
            .build_name()
            .filter(|_| custom_upscaler::supported(&plan.release_dir))
            .map(|label| {
                custom_upscaler::free_name(
                    &library_directory_in(&game_dir, &ctx.library),
                    custom_upscaler::name_for(label),
                    previous_custom,
                )
            });
        ctx.manifest.custom_upscaler = custom.clone();
        ctx.save()?;
        let backend_name = addons::place_backend(
            ctx,
            game,
            &plan.fsr4,
            &prep.omni,
            custom.as_deref(),
            &mut |m| steps.say(m.trim_end_matches('\u{2026}')),
            &mut prep.notes,
        )?;

        // OptiPatcher patches vendor checks in memory instead of spoofing the adapter.
        if plan.spoof == SpoofMethod::OptiPatcher
            && let Some(asi) = &plan.optipatcher_asi
        {
            steps.say("Adding OptiPatcher");
            addons::place_optipatcher(ctx, asi)?;
        }

        addons::place_driver_files_over(
            ctx,
            &plan.driver_files,
            backend_name.as_deref(),
            &mut prep.notes,
            &mut |m| steps.say(m.trim_end_matches('\u{2026}')),
        )?;
        set_aside_unchosen_driver_files(ctx, &mut prep.notes)?;

        // The keys the Manager owns, last, so they win over anything a backend set.
        steps.say("Writing OptiScaler.ini");
        ctx.touch_ini()?;
        apply_forced_ini_keys(&game_dir, &plan.ini, plan.spoof)
            .map_err(|e| InstallError::io(&crate::ini::ini_path_in(&game_dir), e))?;
        let dx12_driver = plan
            .driver_files
            .iter()
            .any(|f| f.api == amd_driver_files::AmdDriverApi::Dx12);
        if dx12_driver || !matches!(plan.fsr4, Fsr4Source::OptiScalerOwn) {
            custom_upscaler::select(&game_dir, &plan.ini.selection, custom.as_deref())
                .map_err(|e| InstallError::io(&crate::ini::ini_path_in(&game_dir), e))?;
        }
        if custom.is_none() && plan.fsr4.build_name().is_some() && !plan.driver_files.is_empty() {
            prep.notes.push(
                "On this OptiScaler version your AMD driver file may take precedence over the FSR 4 build you chose.".into(),
            );
        }
        Ok(())
    }
}

/// OptiScaler loads an AMD driver file beside it ahead of everything else, so one this
/// install did not place would run instead of what was chosen. It goes to the leftovers
/// folder, through the journal. One beside the game's executable that was not ours is also
/// stored as an original, so that removing OptiScaler puts it back; OptiScaler's own
/// folder holds no originals.
fn set_aside_unchosen_driver_files(
    ctx: &mut Ctx,
    notes: &mut Vec<String>,
) -> Result<(), InstallError> {
    let lib = library_directory_in(ctx.game_dir, &ctx.library);
    for name in ownership::root_files(&lib) {
        if amd_driver_files::api_of(&name).is_none() {
            continue;
        }
        let path = lib.join(&name);
        let rel = ctx.rel(&path)?;
        if ctx.placed.iter().any(|p| same_rel(p, &rel)) {
            continue;
        }
        let at = ownership::save_aside(ctx.game_dir, &rel, &path)
            .map_err(|e| InstallError::io(&path, e))?;
        let now = hash::sha256(&path);
        let ours = ctx.own.is_known_bytes(&path)
            || ctx
                .manifest
                .files_created
                .iter()
                .any(|r| same_rel(&r.relative_path, &rel) && r.post_install_sha256 == now);
        let recorded = ctx
            .manifest
            .files_overwritten
            .iter()
            .any(|r| same_rel(&r.relative_path, &rel));
        if !ours && !recorded && !in_own_folder(&rel) {
            let outcome =
                ctx.installer
                    .store()
                    .backup_file(ctx.store_key, ctx.game_dir, &rel, None)?;
            if outcome == BackupOutcome::AlreadyBackedUp {
                ctx.store_newer(&rel)?;
            }
            ctx.manifest.backed_up_files.push(rel.clone());
            ctx.manifest.files_overwritten.push(ManifestFileRecord {
                relative_path: rel.clone(),
                backup_relative_path: Some(rel.clone()),
                existed_before: true,
                pre_install_sha256: now,
                ..Default::default()
            });
        }
        // With no post-install hash the record says: absent while installed.
        for r in &mut ctx.manifest.files_overwritten {
            if same_rel(&r.relative_path, &rel) {
                supersede(r, None);
                r.post_install_sha256 = None;
            }
        }
        ctx.save()?;
        ctx.txn.remove(&path)?;
        let m = &mut *ctx.manifest;
        m.files_created
            .retain(|r| !same_rel(&r.relative_path, &rel));
        m.installed_files.retain(|f| !same_rel(f, &rel));
        m.expected_final_markers.retain(|f| !same_rel(f, &rel));
        crate::log!("[AmdDriver] Moved the unchosen {rel} to {}", at.display());
        notes.push(format!(
            "Moved a leftover AMD driver file ({name}) to {}: OptiScaler would have loaded it instead of what you chose.",
            ownership::leftovers_dir(ctx.game_dir).display()
        ));
    }
    Ok(())
}

/// Nukem's frame generation was retired by this update: the settings this app wrote to
/// turn it on go back to `auto`, where they are still exactly what was written.
fn reset_nukem_keys(ctx: &mut Ctx) -> Result<(), InstallError> {
    let dir = ctx.game_dir;
    let is = |key: &str, value: &str| {
        read_ini_value(dir, "FrameGen", key).is_some_and(|v| eq_ic(&v, value))
    };
    let replacement = is("FGNvngxReplacement", "Nukems");
    let input = is("FGInput", "nukems") || (replacement && is("FGInput", "nvngxfg"));
    let mut keys = Vec::new();
    if replacement {
        keys.push("FGNvngxReplacement");
    }
    if input {
        keys.push("FGInput");
        if is("Enabled", "true") {
            keys.push("Enabled");
        }
    }
    if keys.is_empty() {
        return Ok(());
    }
    ctx.touch_ini()?;
    let dir = ctx.game_dir;
    for key in keys {
        modify_optiscaler_ini_key(dir, "FrameGen", key, "auto")
            .map_err(|e| InstallError::io(&crate::ini::ini_path_in(dir), e))?;
        crate::log!("[Install] Nukem's frame generation is gone: [FrameGen] {key}=auto");
    }
    Ok(())
}

/// What an update is replacing.
struct PreviousRelease {
    library: String,
    /// The files the release itself placed, `None` when neither the manifest nor the cache
    /// says.
    files: Option<Vec<String>>,
}

fn previous_release_files(m: &InstallationManifest) -> Option<Vec<String>> {
    if !m.release_files.is_empty() {
        return Some(m.release_files.clone());
    }
    let mut files = addons::cached_release(m)?;
    for f in &mut files {
        if ["OptiScaler.dll", "nvngx.dll"]
            .iter()
            .any(|n| eq_ic(file_name_of(f), n))
        {
            f.clone_from(&m.injection_method);
        }
    }
    Some(files)
}

/// A file a previous component put in the library folder, which a release that keeps its
/// libraries elsewhere never reads.
fn is_library_add_on(under_library: &str) -> bool {
    let rel = under_library.replace('\\', "/").to_lowercase();
    let name = file_name_of(&rel);
    rel.starts_with("omni/")
        || rel == "plugins/optipatcher.asi"
        || name.ends_with(".omni.ini")
        || name.starts_with("amd_fidelityfx_")
        || name.starts_with("amdxcffx64")
        || name.starts_with("amdvkffx64")
        || name == "dlssg_to_fsr3_amd_is_better.dll"
}

/// After an update: takes out what the previous release placed and this install did not,
/// putting back the game's file where one had been replaced. Returns the stored copies to
/// drop once the update has committed.
fn retire_previous_release(
    ctx: &mut Ctx,
    prior: &InstallationManifest,
    previous: &PreviousRelease,
) -> Result<Vec<String>, InstallError> {
    let moved_library = !same_rel(&previous.library, &ctx.library);
    let was_release = |rel: &str| match &previous.files {
        Some(files) => files.iter().any(|f| same_rel(f, rel)),
        // Nothing says what the release shipped: only places and names that are its own.
        None => {
            in_own_folder(rel)
                || ownership::is_shipped_library_name(rel)
                || same_rel(rel, &prior.injection_method)
                || rel
                    .split(['/', '\\'])
                    .next()
                    .is_some_and(|first| first.eq_ignore_ascii_case("Licenses"))
        }
    };
    let unread = |rel: &str| {
        let rel = rel.replace('\\', "/");
        let under = if previous.library.is_empty() {
            Some(rel.as_str())
        } else {
            rel.split_once('/')
                .filter(|(first, _)| first.eq_ignore_ascii_case(&previous.library))
                .map(|(_, rest)| rest)
        };
        moved_library && under.is_some_and(is_library_add_on)
    };

    let old_custom = |rel: &str| {
        prior
            .custom_upscaler
            .as_deref()
            .is_some_and(|name| custom_upscaler::is_inside(rel, &previous.library, name))
    };

    let mut tracked: Vec<String> = Vec::new();
    for r in ctx
        .manifest
        .files_created
        .iter()
        .chain(&ctx.manifest.files_overwritten)
    {
        let rel = &r.relative_path;
        if !tracked.iter().any(|t| same_rel(t, rel))
            && !ctx.placed.iter().any(|p| same_rel(p, rel))
            && (was_release(rel) || unread(rel) || old_custom(rel))
        {
            tracked.push(rel.clone());
        }
    }

    let files_dir = ctx.installer.store().files_dir(ctx.store_key);
    let mut drop_after = Vec::new();
    for rel in tracked {
        let Ok(path) = join_safe(ctx.game_dir, &rel) else {
            continue;
        };
        let record = |list: &[ManifestFileRecord]| {
            list.iter()
                .find(|r| same_rel(&r.relative_path, &rel))
                .cloned()
        };
        let original = record(&ctx.manifest.files_overwritten);
        let post = original
            .clone()
            .or_else(|| record(&ctx.manifest.files_created))
            .and_then(|r| r.post_install_sha256);
        let mut keep = false;
        if path.exists() {
            let unchanged = post.as_deref().is_some_and(|h| {
                hash::sha256(&path).is_some_and(|now| now.eq_ignore_ascii_case(h))
            });
            // Changed since, and not into anything of ours: someone else's file now.
            if !is_real_file(&path) || (!unchanged && !ctx.own.certain(&rel, &path, true)) {
                crate::log!("[Install] Left '{rel}': it changed since it was installed");
                continue;
            }
            keep = !unchanged && ctx.own.keep_copy(&rel, &path);
        }
        if let Some(original) = original {
            let stored = original
                .backup_relative_path
                .filter(|b| !b.trim().is_empty())
                .unwrap_or_else(|| rel.clone());
            let kept = join_safe(&files_dir, &stored)?;
            if !kept.is_file() {
                continue;
            }
            if keep {
                ctx.keep(&rel, &path)?;
            }
            ctx.txn.copy_in(&kept, &path)?;
            drop_after.push(stored);
            crate::log!("[Install] Put the game's own '{rel}' back: this release does not use it");
        } else if path.exists() {
            if keep {
                ctx.keep(&rel, &path)?;
            }
            ctx.txn.remove(&path)?;
            crate::log!("[Install] Removed '{rel}' from the previous version");
        }
        forget(ctx.manifest, &rel);
    }
    Ok(drop_after)
}

/// Takes a retired file out of every list in the manifest.
fn forget(m: &mut InstallationManifest, rel: &str) {
    m.files_created.retain(|r| !same_rel(&r.relative_path, rel));
    m.files_overwritten
        .retain(|r| !same_rel(&r.relative_path, rel));
    m.installed_files.retain(|f| !same_rel(f, rel));
    m.backed_up_files.retain(|f| !same_rel(f, rel));
    m.expected_final_markers.retain(|f| !same_rel(f, rel));
    let name = file_name_of(rel);
    if name.eq_ignore_ascii_case("dlssg_to_fsr3_amd_is_better.dll") {
        m.includes_nukem_fg = m
            .installed_files
            .iter()
            .any(|f| eq_ic(file_name_of(f), name));
    }
    if name.eq_ignore_ascii_case("OptiPatcher.asi") {
        m.includes_opti_patcher = m
            .installed_files
            .iter()
            .any(|f| eq_ic(file_name_of(f), name));
    }
}

/// Drops the folders an update emptied, deepest first.
fn remove_emptied_folders(game_dir: &Path, m: &mut InstallationManifest) {
    let mut dirs = m.installed_directories.clone();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.len()));
    for d in dirs {
        if let Ok(p) = join_safe(game_dir, &d)
            && ownership::is_real_dir(&p)
            && fsutil::remove_dir(&p).is_ok()
        {
            m.installed_directories.retain(|x| *x != d);
        }
    }
}
