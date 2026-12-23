// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Deciding whether a file in a game folder is OptiScaler's, and what happens to one that
//! is taken out.
//!
//! why it matters: a file judged the game's own is backed up and restored on removal. If it
//! was really a leftover of OptiScaler, "restoring" it puts OptiScaler back for good. If a
//! game's own file is judged OptiScaler's, removal deletes it. So the answer is "certain"
//! only with proof, and anything taken out on weaker proof is kept aside, not deleted.
//!
//! OptiScaler ships vendor libraries (FidelityFX, XeSS) that games ship too, sometimes byte
//! for byte. A matching hash on one of those proves nothing by itself: it counts only with
//! a witness, a sign that OptiScaler was already in that folder.

use super::paths::join_safe;
use crate::components::omniloader;
use crate::fsutil;
use crate::hash;
use crate::models::{InstallationManifest, ManifestFileRecord};
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Folders only OptiScaler creates.
const OWN_FOLDERS: &[&str] = &["OptiScaler", "D3D12_Optiscaler"];
/// The Agility SDK runtime OptiScaler unpacks while the game runs.
const RUNTIME_FOLDER: &str = "D3D12_Optiscaler";
/// Cache folders holding only files this app downloads or imports to put into games. The
/// swap library and custom DLLs are not here: they hold copies of games' own files.
const COMPONENT_CACHES: &[&str] = &[
    "OptiScaler",
    "Extras",
    "Fsr4ShaderOverrides",
    "Fakenvapi",
    "OptiPatcher",
    "NukemFG",
    "AmdDriverFiles",
];
/// Names no game ships.
const UNAMBIGUOUS_NAMES: &[&str] = &[
    "OptiScaler.dll",
    "OptiScaler.ini",
    "OptiScaler.log",
    "fakenvapi.ini",
    "fakenvapi.log",
];
/// The empty file OptiScaler's archives carry to be noticed by whoever unpacks them.
const ARCHIVE_MARKER: &str = "!! EXTRACT ALL FILES TO GAME FOLDER !!";
/// What else an archive unpacked by hand leaves that a game or another mod could name the
/// same: certainly OptiScaler's only where it matches a cached release byte for byte.
const ARCHIVE_EXTRAS: &[&str] = &[
    "setup_linux.sh",
    "setup_windows.bat",
    "Licenses/DirectX_LICENSE.txt",
    "Licenses/FidelityFX_v1_LICENSE.md",
    "Licenses/FidelityFX_v2_LICENSE.md",
    "Licenses/XeSS_LICENSE.txt",
];

fn is_archive_marker(rel: &str, path: &Path) -> bool {
    file_name_of(rel).eq_ignore_ascii_case(ARCHIVE_MARKER)
        && fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == 0)
}

/// The files still in the game under a name an OptiScaler archive uses.
pub(crate) fn archive_extras_in(game_dir: &Path) -> Vec<String> {
    ARCHIVE_EXTRAS
        .iter()
        .filter_map(|rel| {
            let path = join_safe(game_dir, rel).ok()?;
            is_real_file(&path)
                .then(|| super::paths::relative_to(game_dir, &path))
                .flatten()
        })
        .collect()
}

pub(crate) use crate::hash::same_contents;

pub(crate) fn file_name_of(rel: &str) -> &str {
    rel.rsplit(['/', '\\']).next().unwrap_or(rel)
}

/// Relative paths compared as the manifest writes them: either slash, any case.
pub(crate) fn same_rel(a: &str, b: &str) -> bool {
    a.replace('\\', "/").to_lowercase() == b.replace('\\', "/").to_lowercase()
}

fn first_folder(rel: &str) -> Option<&str> {
    rel.split_once(['/', '\\']).map(|(first, _)| first)
}

pub(crate) fn in_own_folder(rel: &str) -> bool {
    first_folder(rel).is_some_and(|f| OWN_FOLDERS.iter().any(|o| o.eq_ignore_ascii_case(f)))
}

fn in_runtime_folder(rel: &str) -> bool {
    let mut parts: Vec<&str> = rel.split(['/', '\\']).collect();
    parts.pop();
    parts.iter().any(|p| p.eq_ignore_ascii_case(RUNTIME_FOLDER))
}

fn in_licenses(rel: &str) -> bool {
    first_folder(rel).is_some_and(|f| f.eq_ignore_ascii_case("Licenses"))
}

/// A library name OptiScaler ships and a game may ship as well.
pub(crate) fn is_shipped_library_name(rel: &str) -> bool {
    let n = file_name_of(rel).to_lowercase();
    n.ends_with(".dll") && (n.starts_with("amd_fidelityfx_") || n.starts_with("libx"))
}

/// A library a game may ship under this very name. AMD's driver files are not: no game
/// has one of its own.
pub(crate) fn is_shared_library(rel: &str) -> bool {
    let name = file_name_of(rel);
    name.to_lowercase().ends_with(".dll")
        && is_shared_name(rel)
        && crate::components::amd_driver_files::api_of(name).is_none()
}

/// A name a game, a driver or another tool could also have put there.
fn is_shared_name(rel: &str) -> bool {
    let n = file_name_of(rel).to_lowercase();
    in_licenses(rel)
        || n.starts_with("amd")
        || n.starts_with("libx")
        || n.starts_with("nvngx_")
        || n.starts_with("sl.")
        || n.starts_with("d3d12core")
}

fn is_unambiguous(rel: &str) -> bool {
    let n = file_name_of(rel);
    UNAMBIGUOUS_NAMES.iter().any(|u| u.eq_ignore_ascii_case(n))
}

/// An old manifest lists what it created only as "installed and not an original". Once
/// anything is added to `files_created`, that list alone is read, so it has to hold them
/// all.
pub(crate) fn seed_files_created(m: &mut InstallationManifest) {
    if !m.files_created.is_empty() {
        return;
    }
    m.files_created = m
        .installed_files
        .iter()
        .filter(|f| {
            !m.backed_up_files.iter().any(|b| same_rel(b, f))
                && !m
                    .files_overwritten
                    .iter()
                    .any(|r| same_rel(&r.relative_path, f))
        })
        .map(|f| ManifestFileRecord {
            relative_path: f.clone(),
            ..Default::default()
        })
        .collect();
}

/// Settings and logs change by design.
pub(crate) fn changes_by_design(rel: &str) -> bool {
    let lower = rel.to_lowercase();
    lower.ends_with(".ini") || lower.ends_with(".log")
}

/// Whether the file at `path` is something the install's records do not account for: not
/// what was written there (`record.post`, or a step of an unfinished operation), not the
/// original, and not OptiScaler's. A game update or a file check put it there, so it is
/// newer than anything stored and nothing goes over it.
///
/// `false` where the record cannot tell: no hash of what was written, except for a driver
/// file the install took out of the way, where anything present is new.
pub(crate) fn is_newer_game_file(
    own: &Ownership,
    record: &ManifestFileRecord,
    path: &Path,
) -> bool {
    let rel = &record.relative_path;
    if !is_real_file(path) || changes_by_design(rel) {
        return false;
    }
    let set_aside = record.existed_before
        && record.post_install_sha256.is_none()
        && crate::components::amd_driver_files::api_of(file_name_of(rel)).is_some();
    if record.post_install_sha256.is_none() && !set_aside {
        return false;
    }
    let Some(now) = hash::sha256(path) else {
        return false;
    };
    let known = record
        .post_install_sha256
        .iter()
        .chain(&record.replaced_sha256)
        .chain(&record.pre_install_sha256)
        .any(|h| h.eq_ignore_ascii_case(&now));
    !known && !own.certain(rel, path, true)
}

/// A regular file, not a link to one.
pub(crate) fn is_real_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

pub(crate) fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// What the app knows to be OptiScaler's or a component of it. The caches are indexed on
/// first use and only files of a matching size are ever hashed.
pub(crate) struct Ownership {
    caches: Vec<PathBuf>,
    by_size: OnceCell<HashMap<u64, Vec<PathBuf>>>,
    hashes: RefCell<HashMap<PathBuf, Option<String>>>,
}

fn index(dir: &Path, out: &mut HashMap<u64, Vec<PathBuf>>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let Ok(meta) = e.metadata() else { continue };
        if meta.is_dir() {
            index(&e.path(), out);
        } else if meta.is_file() {
            out.entry(meta.len()).or_default().push(e.path());
        }
    }
}

impl Ownership {
    /// The app's component caches, plus the folders the caller is installing from.
    pub(crate) fn new(extra: &[PathBuf]) -> Self {
        let cache = crate::paths::cache();
        let mut caches: Vec<PathBuf> = COMPONENT_CACHES.iter().map(|c| cache.join(c)).collect();
        caches.extend(extra.iter().cloned());
        Self {
            caches,
            by_size: OnceCell::new(),
            hashes: RefCell::default(),
        }
    }

    fn hash_of(&self, path: &Path) -> Option<String> {
        self.hashes
            .borrow_mut()
            .entry(path.to_path_buf())
            .or_insert_with(|| hash::sha256(path))
            .clone()
    }

    fn matches_cache(&self, path: &Path, name_wanted: Option<&str>) -> bool {
        let Ok(len) = fs::metadata(path).map(|m| m.len()) else {
            return false;
        };
        let by_size = self.by_size.get_or_init(|| {
            let mut out = HashMap::new();
            for dir in &self.caches {
                index(dir, &mut out);
            }
            out
        });
        let candidates: Vec<&PathBuf> = by_size
            .get(&len)
            .into_iter()
            .flatten()
            .filter(|c| name_wanted.is_none_or(|n| crate::components::walk::name_is(c, n)))
            .collect();
        if candidates.is_empty() {
            return false;
        }
        // Not memoised: the path is a game or backup file that may change under us.
        let Some(own) = hash::sha256(path) else {
            return false;
        };
        candidates
            .into_iter()
            .any(|c| self.hash_of(c).is_some_and(|h| h == own))
    }

    /// True when the file says it is OptiScaler, or is a cached release's OptiScaler.dll,
    /// whatever name it was injected under. Another mod's dxgi.dll is neither.
    pub(crate) fn is_optiscaler_dll(&self, path: &Path) -> bool {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        // Backup copies keep their names, so the extension test holds for them too.
        if !matches!(ext.as_str(), "dll" | "asi") || !path.is_file() {
            return false;
        }
        let strings = crate::pe::read_version_strings(path);
        let is = |value: &Option<String>, want: &str| {
            value
                .as_deref()
                .is_some_and(|v| v.eq_ignore_ascii_case(want))
        };
        is(&strings.original_filename, "OptiScaler.dll")
            || is(&strings.file_description, "OptiScaler")
            || self.matches_cache(path, Some("OptiScaler.dll"))
    }

    pub(crate) fn is_known_bytes(&self, path: &Path) -> bool {
        // Every empty file is like every other: a cache holding one says nothing.
        if fs::metadata(path).is_ok_and(|m| m.len() == 0) {
            return false;
        }
        let same_length = |b: &[u8]| fs::metadata(path).is_ok_and(|m| m.len() == b.len() as u64);
        omniloader::embedded()
            .is_some_and(|b| same_length(b) && fs::read(path).is_ok_and(|f| f == b))
            || self.matches_cache(path, None)
    }

    /// Whether the file at `path` (a game file, or a stored copy of one) that belongs at
    /// `rel` is certainly OptiScaler's. `witnessed`: see the module notes.
    pub(crate) fn certain(&self, rel: &str, path: &Path, witnessed: bool) -> bool {
        if !is_real_file(path) {
            return false;
        }
        in_own_folder(rel)
            || is_unambiguous(rel)
            || is_archive_marker(rel, path)
            || self.is_optiscaler_dll(path)
            || ((witnessed || !is_shared_name(rel)) && self.is_known_bytes(path))
    }

    /// Whether this very file is one the app knows, so deleting it loses nothing.
    pub(crate) fn recognised(&self, rel: &str, path: &Path) -> bool {
        in_runtime_folder(rel)
            || is_unambiguous(rel)
            || is_archive_marker(rel, path)
            || self.is_optiscaler_dll(path)
            || self.is_known_bytes(path)
    }

    /// Whether a file being taken out of the game must be copied aside first: it is not
    /// known, or it is a library the game could have shipped itself.
    pub(crate) fn keep_copy(&self, rel: &str, path: &Path) -> bool {
        if in_runtime_folder(rel)
            || is_unambiguous(rel)
            || is_archive_marker(rel, path)
            || self.is_optiscaler_dll(path)
        {
            return false;
        }
        if !self.is_known_bytes(path) {
            return true;
        }
        !in_own_folder(rel) && !in_licenses(rel) && is_shared_name(rel)
    }

    /// Whether the game folder shows that OptiScaler is in it now.
    pub(crate) fn folder_witness(&self, game_dir: &Path) -> bool {
        is_real_file(&crate::ini::ini_path_in(game_dir))
            || root_files(game_dir)
                .iter()
                .any(|name| self.is_optiscaler_dll(&game_dir.join(name)))
    }

    /// Drops from the originals every entry whose stored copy is OptiScaler's: an earlier
    /// version of this app backed up OptiScaler's own files as the game's, and restoring
    /// them would put OptiScaler back. They become files the install created. Only the
    /// manifest changes here; [`purge_dropped`] removes the copies once it is saved.
    pub(crate) fn heal(
        &self,
        files_dir: &Path,
        m: &mut InstallationManifest,
        swapped_in: &dyn Fn(&str, &Path) -> bool,
    ) -> usize {
        let mut originals: Vec<(String, String)> = m
            .files_overwritten
            .iter()
            .filter(|r| r.existed_before)
            .map(|r| {
                let stored = r
                    .backup_relative_path
                    .clone()
                    .filter(|b| !b.trim().is_empty())
                    .unwrap_or_else(|| r.relative_path.clone());
                (r.relative_path.clone(), stored)
            })
            .collect();
        for rel in &m.backed_up_files {
            if !originals.iter().any(|(r, _)| same_rel(r, rel)) {
                originals.push((rel.clone(), rel.clone()));
            }
        }
        // Proof that the folder was already modded when these were taken.
        let witnessed = originals.iter().any(|(rel, stored)| {
            join_safe(files_dir, stored).is_ok_and(|p| {
                is_real_file(&p)
                    && (file_name_of(rel).eq_ignore_ascii_case(crate::ini::INI_FILE_NAME)
                        || self.is_optiscaler_dll(&p))
            })
        });
        let healed: Vec<(String, String)> = originals
            .into_iter()
            .filter(|(rel, stored)| {
                join_safe(files_dir, stored)
                    .is_ok_and(|p| !swapped_in(rel, &p) && self.certain(rel, &p, witnessed))
            })
            .collect();
        if healed.is_empty() {
            return 0;
        }
        let is_healed = |rel: &str| healed.iter().any(|(r, _)| same_rel(r, rel));
        seed_files_created(m);
        for (rel, stored) in &healed {
            let post = m
                .files_overwritten
                .iter()
                .find(|r| same_rel(&r.relative_path, rel))
                .and_then(|r| r.post_install_sha256.clone());
            if !m
                .files_created
                .iter()
                .any(|r| same_rel(&r.relative_path, rel))
            {
                m.files_created.push(ManifestFileRecord {
                    relative_path: rel.clone(),
                    post_install_sha256: post,
                    ..Default::default()
                });
            }
            if !m.dropped_originals.iter().any(|d| same_rel(d, stored)) {
                m.dropped_originals.push(stored.clone());
            }
            crate::log!(
                "[Ownership] '{rel}' was saved as one of the game's files, but it is OptiScaler's. It will not be restored."
            );
        }
        m.files_overwritten.retain(|r| !is_healed(&r.relative_path));
        m.backed_up_files.retain(|r| !is_healed(r));
        for snap in &mut m.pre_install_key_files {
            if is_healed(&snap.relative_path) {
                snap.existed = false;
                snap.sha256 = None;
            }
        }
        healed.len()
    }
}

/// What [`purge_dropped`] did.
#[derive(Debug, Default)]
pub(crate) struct Purged {
    /// Stored copies also kept in the leftovers folder.
    pub(crate) kept: Vec<String>,
    /// Copies that could not be kept, and so are still where they were.
    pub(crate) failed: Vec<String>,
}

/// Disposes of the stored copies [`Ownership::heal`] dropped, keeping aside those that may
/// be a game's or a player's. `remove` deletes them from the store: only once the manifest
/// saying so is saved, so that an interrupted run is simply run again.
pub(crate) fn purge_dropped(
    own: &Ownership,
    game_dir: &Path,
    files_dir: &Path,
    m: &InstallationManifest,
    remove: bool,
) -> Purged {
    let mut out = Purged::default();
    for rel in &m.dropped_originals {
        let Ok(stored) = join_safe(files_dir, rel) else {
            continue;
        };
        if !is_real_file(&stored) {
            continue;
        }
        if own.keep_copy(rel, &stored) {
            match save_aside(game_dir, rel, &stored) {
                Ok(at) => {
                    crate::log!("[Ownership] Kept a copy of '{rel}' at {}", at.display());
                    out.kept.push(rel.clone());
                }
                Err(e) => {
                    crate::log!("[Ownership] Could not keep a copy of '{rel}': {e}");
                    out.failed
                        .push(format!("{rel}: could not be kept aside: {e}"));
                    continue;
                }
            }
        }
        if remove && let Err(e) = fsutil::remove_file(&stored) {
            crate::log!("[Ownership] Could not drop the stored copy of '{rel}': {e}");
        }
    }
    out
}

/// Where files taken out of this game are kept for the player.
pub(crate) fn leftovers_dir(game_dir: &Path) -> PathBuf {
    crate::paths::root()
        .join("Leftovers")
        .join(crate::backup::compute_game_slug(game_dir))
}

/// Copies `src` into the game's leftovers folder as `rel`, never over a different file.
pub(crate) fn save_aside(game_dir: &Path, rel: &str, src: &Path) -> io::Result<PathBuf> {
    let base =
        join_safe(&leftovers_dir(game_dir), rel).map_err(|e| io::Error::other(e.to_string()))?;
    let mut dest = base.clone();
    let mut n = 1;
    while dest.exists() {
        if hash::same_contents(src, &dest) {
            return Ok(dest);
        }
        let mut name = base.file_name().unwrap_or_default().to_os_string();
        name.push(format!(".{n}"));
        dest = base.with_file_name(name);
        n += 1;
    }
    if let Some(dir) = dest.parent() {
        fsutil::create_dir_all(dir)?;
    }
    fsutil::copy_atomic(src, &dest)?;
    if !hash::same_contents(src, &dest) {
        return Err(io::Error::other("the copy does not match"));
    }
    Ok(dest)
}

/// The names of the regular files directly in `dir`.
pub(crate) fn root_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The folders directly in `dir` with this name in any case; links are not followed.
pub(crate) fn folders_named(dir: &Path, name: &str) -> Vec<String> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.eq_ignore_ascii_case(name))
        .collect()
}

fn walk_into(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(kind) = e.file_type() else { continue };
        let rel = format!("{prefix}/{}", e.file_name().to_string_lossy());
        if kind.is_file() {
            out.push(rel);
        } else if kind.is_dir() {
            walk_into(&e.path(), &rel, out);
        }
    }
}

/// Every place in a game folder where an earlier OptiScaler could have left a file: the
/// folder itself, OptiScaler's own folders, `Licenses` and `plugins`. Links are skipped.
pub(crate) fn candidate_files(game_dir: &Path) -> Vec<String> {
    let mut out = root_files(game_dir);
    for folder in OWN_FOLDERS.iter().chain(&["Licenses", "plugins"]) {
        for name in folders_named(game_dir, folder) {
            walk_into(&game_dir.join(&name), &name, &mut out);
        }
    }
    out.retain(|rel| !in_custom_upscalers(rel));
    out
}

/// Custom upscalers are folders a player makes too: only what a record names is ours.
pub(crate) fn in_custom_upscalers(rel: &str) -> bool {
    rel.replace('\\', "/")
        .to_lowercase()
        .starts_with("optiscaler/custom/")
}
