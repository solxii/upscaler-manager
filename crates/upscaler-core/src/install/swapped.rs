// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Where an install and the swap features meet in one file of a game.
//!
//! Each keeps its own record of the same game, so each has to know what the other holds:
//!
//! * A file a swap wrote is never taken for an OptiScaler leftover, or swept away on
//!   removal: the swap record is what can still put the game's own back.
//! * A swap made first and installed over: the install stored the swapped file, so removing
//!   OptiScaler brings the swap back. Undoing that swap while OptiScaler is installed puts
//!   the game's own file in the game, and makes it what removal keeps there
//!   ([`rebase_original`]).
//! * A swap made over an installed file (older versions of this app allowed it): removing
//!   OptiScaler returns what was there before the install, and the swap record goes, as
//!   what it would "put back" is OptiScaler's own file.

use super::ownership::same_rel;
use super::paths::join_safe;
use crate::backup::{BackupError, BackupStore, atomic_write};
use crate::hash;
use crate::models::{
    Fsr4SwapManifest, InstallationManifest, ManifestFileRecord, SwapManifest, json,
};
use std::fs;
use std::path::{Path, PathBuf};

const DLL_RECORD: &str = "swaps.json";
const FSR4_RECORD: &str = "fsr4swap.json";

/// One place a swap record names.
#[derive(Debug, Clone)]
pub(crate) struct Held {
    path: String,
    pub(crate) installed: Option<String>,
}

fn key_of(path: &Path) -> String {
    let parent = path.parent().unwrap_or(Path::new(""));
    let parent = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
    parent
        .join(path.file_name().unwrap_or_default())
        .to_string_lossy()
        .to_lowercase()
}

fn read<T: serde::de::DeserializeOwned>(store: &BackupStore, key: &Path, name: &str) -> Option<T> {
    let bytes = fs::read(store.backup_root(key).join(name)).ok()?;
    json::from_slice(&bytes).ok()
}

/// Everything the swap records of one game name.
#[derive(Debug, Default)]
pub(crate) struct SwapHeld(Vec<Held>);

impl SwapHeld {
    pub(crate) fn load(store: &BackupStore, store_key: &Path) -> Self {
        let mut out = Vec::new();
        if let Some(mut m) = read::<SwapManifest>(store, store_key, DLL_RECORD) {
            for file in &mut m.files {
                file.normalize();
                for c in &file.copies {
                    out.push(Held {
                        path: key_of(&Path::new(&c.directory).join(&file.file_name)),
                        installed: c.installed_sha256.clone(),
                    });
                }
            }
        }
        if let Some(m) = read::<Fsr4SwapManifest>(store, store_key, FSR4_RECORD) {
            for f in m.files {
                out.push(Held {
                    path: key_of(&Path::new(&f.directory).join(&f.file_name)),
                    installed: f.installed_sha256,
                });
            }
        }
        Self(out)
    }

    /// What the swap records say about the game file at `rel`.
    pub(crate) fn at<'a>(&'a self, game_dir: &Path, rel: &str) -> impl Iterator<Item = &'a Held> {
        let key = (!self.0.is_empty())
            .then(|| join_safe(game_dir, rel).ok().map(|p| key_of(&p)))
            .flatten();
        self.0.iter().filter(move |h| Some(&h.path) == key.as_ref())
    }

    /// Whether the file at `path` is the build a swap wrote at `rel`.
    pub(crate) fn installed_at(&self, game_dir: &Path, rel: &str, path: &Path) -> bool {
        let mut at = self.at(game_dir, rel).peekable();
        if at.peek().is_none() {
            return false;
        }
        let now = hash::sha256(path);
        at.any(|h| eq_hash(h.installed.as_deref(), now.as_deref()))
    }

    pub(crate) fn covers(&self, game_dir: &Path, rel: &str) -> bool {
        self.at(game_dir, rel).next().is_some()
    }
}

fn eq_hash(a: Option<&str>, b: Option<&str>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b))
}

fn record_of<'a>(list: &'a [ManifestFileRecord], rel: &str) -> Option<&'a ManifestFileRecord> {
    list.iter().find(|r| same_rel(&r.relative_path, rel))
}

/// The install's manifest and the path it names `file` by, when it records `file`.
fn tracked(
    store: &BackupStore,
    store_key: &Path,
    file: &Path,
) -> Option<(InstallationManifest, PathBuf, String)> {
    let m = store.load_manifest(store_key)?;
    let game_dir = m
        .installed_game_directory
        .as_deref()
        .filter(|d| !d.is_empty())
        .map_or_else(|| store_key.to_path_buf(), PathBuf::from);
    let wanted = key_of(file);
    let rel = m
        .files_created
        .iter()
        .chain(&m.files_overwritten)
        .map(|r| &r.relative_path)
        .find(|rel| join_safe(&game_dir, rel).is_ok_and(|p| key_of(&p) == wanted))?
        .clone();
    Some((m, game_dir, rel))
}

/// Whether an OptiScaler install put `file` there, or replaced it.
pub(crate) fn installed_by_optiscaler(store: &BackupStore, store_key: &Path, file: &Path) -> bool {
    tracked(store, store_key, file).is_some()
}

/// Whether an install was laid over the file a swap wrote at `file`: it stored the
/// swapped file (`swapped`) as the original, and nothing but that install, or the swap's
/// own undo, has written there since.
pub(crate) fn installed_over(
    store: &BackupStore,
    store_key: &Path,
    file: &Path,
    swapped: Option<&str>,
    game_own: Option<&str>,
) -> bool {
    let Some((m, _, rel)) = tracked(store, store_key, file) else {
        return false;
    };
    let Some(record) = record_of(&m.files_overwritten, &rel) else {
        return false;
    };
    if !eq_hash(record.pre_install_sha256.as_deref(), swapped) {
        return false;
    }
    let now = hash::sha256(file);
    now.is_none()
        || eq_hash(now.as_deref(), record.post_install_sha256.as_deref())
        || eq_hash(now.as_deref(), game_own)
}

/// After a swap's undo under an install: what the install keeps as the original of `file`
/// becomes the game's own file, now in place (`existed`), or nothing, when the swap had
/// added the file and the one there belongs to OptiScaler.
pub(crate) fn rebase_original(
    store: &BackupStore,
    store_key: &Path,
    file: &Path,
    existed: bool,
) -> Result<(), BackupError> {
    let Some((mut m, game_dir, rel)) = tracked(store, store_key, file) else {
        return Ok(());
    };
    let Some(at) = m
        .files_overwritten
        .iter()
        .position(|r| same_rel(&r.relative_path, &rel))
    else {
        return Ok(());
    };
    let mut record = m.files_overwritten[at].clone();
    let stored = record
        .backup_relative_path
        .clone()
        .filter(|b| !b.trim().is_empty())
        .unwrap_or_else(|| record.relative_path.clone());
    if existed {
        // Stored before the manifest names it: a crash between leaves the game's own
        // file both in place and in the store.
        store.backup_file_replacing(store_key, &game_dir, &rel, Some(&stored))?;
        record.pre_install_sha256 = hash::sha256(file);
        record.post_install_sha256 = record.pre_install_sha256.clone();
        m.files_overwritten[at] = record;
    } else {
        m.files_overwritten.remove(at);
        m.backed_up_files.retain(|f| !same_rel(f, &rel));
        record.existed_before = false;
        record.backup_relative_path = None;
        record.pre_install_sha256 = None;
        if record_of(&m.files_created, &rel).is_none() {
            m.files_created.push(record);
        }
    }
    store.save_manifest(store_key, &m)?;
    if !existed && let Ok(old) = join_safe(&store.files_dir(store_key), &stored) {
        let _ = crate::fsutil::remove_file(old);
    }
    Ok(())
}

/// Once `m` has been reverted, drops the swaps that had been made over its files: the
/// game holds what it did before the install, and their stored "originals" are
/// OptiScaler's.
pub(crate) fn forget_swaps_on_top(
    store: &BackupStore,
    store_key: &Path,
    game_dir: &Path,
    m: &InstallationManifest,
) -> Result<(), BackupError> {
    let Some(mut swaps) = read::<SwapManifest>(store, store_key, DLL_RECORD) else {
        return Ok(());
    };
    let ours: Vec<(String, &ManifestFileRecord)> = m
        .files_created
        .iter()
        .chain(&m.files_overwritten)
        .filter_map(|r| {
            let path = join_safe(game_dir, &r.relative_path).ok()?;
            Some((key_of(&path), r))
        })
        .collect();
    let mut dropped = Vec::new();
    for file in &mut swaps.files {
        file.normalize();
        let name = file.file_name.clone();
        file.copies.retain(|c| {
            let key = key_of(&Path::new(&c.directory).join(&name));
            let on_top = ours.iter().any(|(k, r)| {
                *k == key
                    && eq_hash(
                        c.original_sha256.as_deref(),
                        r.post_install_sha256.as_deref(),
                    )
                    && !eq_hash(
                        c.installed_sha256.as_deref(),
                        r.pre_install_sha256.as_deref(),
                    )
            });
            if on_top {
                dropped.push(c.backup_relative.clone());
            }
            !on_top
        });
        file.mirror_first_copy();
    }
    if dropped.is_empty() {
        return Ok(());
    }
    swaps.files.retain(|f| !f.copies.is_empty());
    let text = json::to_string(&swaps)?;
    atomic_write(
        &store.backup_root(store_key).join(DLL_RECORD),
        text.as_bytes(),
    )?;
    for stored in dropped {
        crate::swap::dll::try_delete_stored_backup(store, store_key, &stored);
    }
    Ok(())
}

/// Copies a stored original that is about to be replaced to the game's leftovers folder.
pub(crate) fn keep_aside(
    game_dir: &Path,
    file_name: &str,
    stored: &Path,
) -> std::io::Result<PathBuf> {
    super::ownership::save_aside(game_dir, file_name, stored)
}

/// The name a game file is kept aside under: where it is in the game, else its own name.
pub(crate) fn aside_name(game_dir: &Path, file: &Path) -> String {
    super::paths::relative_to(game_dir, file).unwrap_or_else(|| {
        file.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    })
}
