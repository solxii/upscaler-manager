// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Recursive file listing shared by the scanners in this module: the stand-in for
//! `Directory.EnumerateFiles(..., AllDirectories)` with `IgnoreInaccessible`.

use std::fs;
use std::path::{Path, PathBuf};

/// True for entries .NET's default `AttributesToSkip` (Hidden | System) leaves out: on
/// Linux that is every name starting with a dot.
fn is_hidden(entry: &fs::DirEntry) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
        entry
            .metadata()
            .is_ok_and(|m| m.file_attributes() & HIDDEN_OR_SYSTEM != 0)
    }
    #[cfg(not(windows))]
    {
        entry.file_name().to_string_lossy().starts_with('.')
    }
}

/// Calls `visit` for every file under `root`, a directory's own files before its
/// subdirectories, each in name order so results do not depend on the filesystem.
/// `visit` returns false to stop. Unreadable directories are skipped. Symlinked
/// directories are not entered (no loops); symlinked files count as files.
pub fn for_each_file(root: &Path, skip_hidden: bool, mut visit: impl FnMut(&Path) -> bool) {
    let mut queue = std::collections::VecDeque::from([root.to_path_buf()]);
    while let Some(dir) = queue.pop_front() {
        let Ok(read) = fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<fs::DirEntry> = read.filter_map(Result::ok).collect();
        entries.sort_by_key(fs::DirEntry::file_name);
        let mut subdirs: Vec<PathBuf> = Vec::new();
        for entry in entries {
            if skip_hidden && is_hidden(&entry) {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            let (is_file, is_dir) = if kind.is_symlink() {
                match fs::metadata(&path) {
                    Ok(m) => (m.is_file(), false),
                    Err(_) => continue,
                }
            } else {
                (kind.is_file(), kind.is_dir())
            };
            if is_dir {
                subdirs.push(path);
            } else if is_file && !visit(&path) {
                return;
            }
        }
        queue.extend(subdirs);
    }
}

/// Case-insensitive (ASCII) file name equality, the way these tables match.
pub fn name_is(path: &Path, name: &str) -> bool {
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
}
