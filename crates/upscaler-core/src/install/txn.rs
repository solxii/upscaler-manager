// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The undo journal behind "a failure midway rolls back what was written". Not in the C#
//! app, which rolled back from the manifest alone and so could not put back an OptiScaler
//! file an update had replaced.
//!
//! Before the first change to a path the journal remembers what was there (a copy in a
//! stash folder, or "nothing"). Every write lands in a temp file and is renamed into
//! place, so a failure leaves the old file or nothing, never a torn one.

use super::{InstallError, paths};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const TEMP_SUFFIX: &str = ".um-tmp";

enum Prior {
    Absent,
    Stashed(PathBuf),
}

/// What a rollback did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RollbackCounts {
    pub restored: usize,
    pub deleted: usize,
    /// Paths that could not be put back; the caller keeps its backups when this is not 0.
    pub failed: usize,
}

pub(crate) struct Txn {
    game_dir: PathBuf,
    stash: PathBuf,
    seen: HashMap<PathBuf, Prior>,
    order: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
    counter: usize,
}

fn temp_path_for(dst: &Path) -> PathBuf {
    let mut name = dst.file_name().unwrap_or_default().to_os_string();
    name.push(TEMP_SUFFIX);
    dst.with_file_name(name)
}

/// Copies to a temp file beside `dst`, then renames over it.
pub(crate) fn copy_atomic(src: &Path, dst: &Path) -> io::Result<()> {
    let tmp = temp_path_for(dst);
    let result = fs::copy(src, &tmp)
        .and_then(|_| fs::File::open(&tmp)?.sync_all())
        .and_then(|_| fs::rename(&tmp, dst));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

impl Txn {
    pub(crate) fn new(game_dir: &Path, stash: PathBuf) -> Self {
        Self {
            game_dir: game_dir.to_path_buf(),
            stash,
            seen: HashMap::new(),
            order: Vec::new(),
            dirs: Vec::new(),
            counter: 0,
        }
    }

    /// Remembers the state of `path` before its first change. Idempotent.
    pub(crate) fn touch(&mut self, path: &Path) -> Result<(), InstallError> {
        paths::ensure_inside(&self.game_dir, path)?;
        if self.seen.contains_key(path) {
            return Ok(());
        }
        let prior = if path.is_file() {
            fs::create_dir_all(&self.stash).map_err(|e| InstallError::io(&self.stash, e))?;
            self.counter += 1;
            let kept = self.stash.join(format!("{}.bak", self.counter));
            fs::copy(path, &kept).map_err(|e| InstallError::io(&kept, e))?;
            Prior::Stashed(kept)
        } else if path.exists() {
            return Err(InstallError::Message(format!(
                "{} is not a file, so it was left alone.",
                path.display()
            )));
        } else {
            Prior::Absent
        };
        self.seen.insert(path.to_path_buf(), prior);
        self.order.push(path.to_path_buf());
        Ok(())
    }

    /// Creates `dir` and its missing parents, returning the ones this call created,
    /// outermost first.
    pub(crate) fn mkdir_all(&mut self, dir: &Path) -> Result<Vec<PathBuf>, InstallError> {
        paths::ensure_inside(&self.game_dir, &dir.join("x"))?;
        let mut missing = Vec::new();
        let mut cur = dir.to_path_buf();
        while !cur.exists() {
            missing.push(cur.clone());
            if !cur.pop() {
                break;
            }
        }
        missing.reverse();
        for d in &missing {
            fs::create_dir(d).map_err(|e| InstallError::io(d, e))?;
            self.dirs.push(d.clone());
        }
        Ok(missing)
    }

    /// Copies `src` to `dst` (creating folders), keeping what was at `dst`. Returns the
    /// folders it had to create.
    pub(crate) fn copy_in(&mut self, src: &Path, dst: &Path) -> Result<Vec<PathBuf>, InstallError> {
        self.touch(dst)?;
        let created = match dst.parent() {
            Some(p) => self.mkdir_all(p)?,
            None => Vec::new(),
        };
        copy_atomic(src, dst).map_err(|e| InstallError::io(dst, e))?;
        Ok(created)
    }

    /// Deletes a file the journal can bring back.
    pub(crate) fn remove(&mut self, path: &Path) -> Result<(), InstallError> {
        self.touch(path)?;
        match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(InstallError::io(path, e)),
            _ => Ok(()),
        }
    }

    /// Puts everything back, last change first.
    pub(crate) fn rollback(&mut self) -> RollbackCounts {
        let mut counts = RollbackCounts::default();
        for path in self.order.drain(..).rev() {
            match self.seen.remove(&path) {
                Some(Prior::Stashed(kept)) => match copy_atomic(&kept, &path) {
                    Ok(()) => counts.restored += 1,
                    Err(e) => {
                        crate::log!("[Install] Could not restore '{}': {e}", path.display());
                        counts.failed += 1;
                    }
                },
                Some(Prior::Absent) if path.is_file() => match fs::remove_file(&path) {
                    Ok(()) => counts.deleted += 1,
                    Err(e) => {
                        crate::log!("[Install] Could not delete '{}': {e}", path.display());
                        counts.failed += 1;
                    }
                },
                Some(Prior::Absent) => {}
                None => {}
            }
        }
        for dir in self.dirs.drain(..).rev() {
            let _ = fs::remove_dir(&dir); // only when empty
        }
        if counts.failed == 0 {
            self.finish();
        }
        counts
    }

    /// The change stands: drops the stash.
    pub(crate) fn commit(mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        let _ = fs::remove_dir_all(&self.stash);
    }
}

impl Txn {
    /// A path for a scratch file that lives (and dies) with this journal.
    pub(crate) fn scratch(&self, name: &str) -> Result<PathBuf, InstallError> {
        fs::create_dir_all(&self.stash).map_err(|e| InstallError::io(&self.stash, e))?;
        Ok(self.stash.join(name))
    }
}
