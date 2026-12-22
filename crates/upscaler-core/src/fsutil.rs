// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The file operations every write into a game folder or the backup store goes through.
//!
//! A copy lands in a temp file beside its destination and is renamed into place, so a
//! failure leaves the old file or nothing, never a torn one. Read-only files are handled:
//! the copy keeps the source's mode, and on Windows the read-only attribute is cleared
//! before a file is renamed over or deleted.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Ends the name of a copy that has not been renamed into place yet.
pub(crate) const TEMP_SUFFIX: &str = ".um-tmp";

/// `base/name`, spelled as the folder already spells it where only the case differs. A
/// Windows game (and Wine) reads `DXGI.dll` and `dxgi.dll` as one file, so writing the
/// second beside the first on Linux would leave which of the two loads to chance.
pub(crate) fn join_case(base: &Path, name: impl AsRef<Path>) -> PathBuf {
    let name = name.as_ref();
    let exact = base.join(name);
    if fs::symlink_metadata(&exact).is_ok() {
        return exact;
    }
    let Some(wanted) = name.to_str().map(str::to_lowercase) else {
        return exact;
    };
    let mut matches: Vec<_> = fs::read_dir(base)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name())
        .filter(|n| n.to_str().is_some_and(|n| n.to_lowercase() == wanted))
        .collect();
    matches.sort();
    matches
        .into_iter()
        .next()
        .map_or(exact, |found| base.join(found))
}

pub(crate) fn temp_path_for(dst: &Path) -> PathBuf {
    let mut name = dst.file_name().unwrap_or_default().to_os_string();
    name.push(TEMP_SUFFIX);
    dst.with_file_name(name)
}

#[cfg(unix)]
fn make_writable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut p = fs::metadata(path)?.permissions();
    if p.mode() & 0o200 == 0 {
        p.set_mode(p.mode() | 0o200);
        fs::set_permissions(path, p)?;
    }
    Ok(())
}

#[cfg(not(unix))]
#[allow(clippy::permissions_set_readonly_false)]
fn make_writable(path: &Path) -> io::Result<()> {
    let mut p = fs::metadata(path)?.permissions();
    if p.readonly() {
        p.set_readonly(false);
        fs::set_permissions(path, p)?;
    }
    Ok(())
}

/// Windows refuses to rename over, or delete, a file marked read-only. Elsewhere that is
/// the folder's permission, not the file's, so nothing is changed.
fn unlock(path: &Path) {
    if cfg!(windows) && fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        let _ = make_writable(path);
    }
}

/// Copies `src` to the new file `tmp`, flushed to disk and with `src`'s permissions.
fn copy_synced(src: &Path, tmp: &Path) -> io::Result<()> {
    // Left over from an interrupted run, possibly read-only.
    if fs::symlink_metadata(tmp).is_ok() {
        unlock(tmp);
        fs::remove_file(tmp)?;
    }
    fs::copy(src, tmp)?;
    let mode = fs::metadata(src)?.permissions();
    // Flushing needs a handle opened for writing: Windows refuses a read-only one.
    make_writable(tmp)?;
    fs::OpenOptions::new().write(true).open(tmp)?.sync_all()?;
    fs::set_permissions(tmp, mode)
}

/// Copies `src` over `dst` through a temp file. On failure `dst` is as it was.
pub(crate) fn copy_atomic(src: &Path, dst: &Path) -> io::Result<()> {
    let tmp = temp_path_for(dst);
    fault::point()?;
    let result = copy_synced(src, &tmp).and_then(|()| {
        fault::point()?;
        unlock(dst);
        fs::rename(&tmp, dst)
    });
    if result.is_err() {
        unlock(&tmp);
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Writes `bytes` to a temp file beside `path` and renames it into place.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let tmp = temp_path_for(path);
    fault::point()?;
    let result = fs::File::create(&tmp)
        .and_then(|mut f| {
            f.write_all(bytes)?;
            f.sync_all()
        })
        .and_then(|()| {
            fault::point()?;
            unlock(path);
            fs::rename(&tmp, path)
        });
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

pub(crate) fn remove_file(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    fault::point()?;
    unlock(path);
    fs::remove_file(path)
}

pub(crate) fn remove_dir(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    fault::point()?;
    fs::remove_dir(path)
}

pub(crate) fn remove_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    fault::point()?;
    fs::remove_dir_all(path)
}

pub(crate) fn create_dir(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    fault::point()?;
    fs::create_dir(path)
}

pub(crate) fn create_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    fault::point()?;
    fs::create_dir_all(path)
}

/// Fault injection for tests: stops the process's work at a chosen file operation, the way
/// a power cut would, or makes that one operation fail.
pub(crate) mod fault {
    #[cfg(not(test))]
    #[inline]
    pub(crate) fn point() -> std::io::Result<()> {
        Ok(())
    }

    #[cfg(test)]
    pub(crate) use imp::*;

    #[cfg(test)]
    mod imp {
        use std::cell::Cell;
        use std::io;
        use std::panic::{self, AssertUnwindSafe};

        #[derive(Clone, Copy, PartialEq)]
        enum Plan {
            Off,
            Crash(usize),
            Fail(usize),
        }

        thread_local! {
            static PLAN: Cell<Plan> = const { Cell::new(Plan::Off) };
            static SEEN: Cell<usize> = const { Cell::new(0) };
        }

        struct Crashed;

        /// Called before each file operation.
        pub(crate) fn point() -> io::Result<()> {
            let n = SEEN.get();
            SEEN.set(n + 1);
            match PLAN.get() {
                Plan::Crash(at) if n == at => panic::resume_unwind(Box::new(Crashed)),
                Plan::Fail(at) if n == at => Err(io::Error::other("injected failure")),
                _ => Ok(()),
            }
        }

        fn run<T>(plan: Plan, f: impl FnOnce() -> T) -> Option<T> {
            SEEN.set(0);
            PLAN.set(plan);
            let result = panic::catch_unwind(AssertUnwindSafe(f));
            PLAN.set(Plan::Off);
            match result {
                Ok(v) => Some(v),
                Err(e) if e.is::<Crashed>() => None,
                Err(e) => panic::resume_unwind(e),
            }
        }

        /// Runs `f` and stops it before its file operation number `at` (from 0), with no
        /// further code of its own running. `None` when it stopped, `Some` when `f` had
        /// fewer operations and finished.
        pub(crate) fn crash_at<T>(at: usize, f: impl FnOnce() -> T) -> Option<T> {
            run(Plan::Crash(at), f)
        }

        /// Runs `f` with its file operation number `at` returning an error.
        pub(crate) fn fail_at<T>(at: usize, f: impl FnOnce() -> T) -> T {
            run(Plan::Fail(at), f).expect("no crash was planned")
        }

        /// How many file operations `f` makes.
        pub(crate) fn count<T>(f: impl FnOnce() -> T) -> usize {
            run(Plan::Off, f);
            SEEN.get()
        }
    }
}
