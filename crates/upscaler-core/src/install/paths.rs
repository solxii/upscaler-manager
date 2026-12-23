// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Path rules for the installer: every path that came from a manifest or a package is
//! checked here before it is joined onto a game folder. Part of the port of
//! Services/GameInstallationService.cs (the C# code trusted manifest paths as written).

use super::InstallError;
use crate::fsutil::join_case;
use std::path::{Component, Path, PathBuf};

/// The parts of a manifest-style relative path (either slash), or `None` when it is empty,
/// absolute, names a drive, or climbs out with `..`.
pub(crate) fn safe_parts(relative: &str) -> Option<Vec<&str>> {
    if relative.starts_with(['/', '\\']) {
        return None;
    }
    let mut parts = Vec::new();
    for part in relative.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') || part.contains('\0') {
            return None;
        }
        parts.push(part);
    }
    (!parts.is_empty()).then_some(parts)
}

/// `base` + a manifest-style relative path, refusing anything that could leave `base`.
pub(crate) fn join_safe(base: &Path, relative: &str) -> Result<PathBuf, InstallError> {
    let parts = safe_parts(relative).ok_or_else(|| InstallError::UnsafePath(relative.into()))?;
    // Each step in the folder's own spelling where one exists.
    Ok(parts
        .into_iter()
        .fold(base.to_path_buf(), |at, part| join_case(&at, part)))
}

/// The path of `full` below `base`, spelled with the platform separator as the C# app wrote
/// it into manifests. `None` when `full` is not below `base`.
pub(crate) fn relative_to(base: &Path, full: &Path) -> Option<String> {
    let rel = normalize(full)
        .strip_prefix(normalize(base))
        .ok()?
        .to_owned();
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    (!parts.is_empty()).then(|| parts.join(std::path::MAIN_SEPARATOR_STR))
}

/// Lexical clean-up (`.` and `..` resolved, no symlink lookups), like `Path.GetFullPath`.
pub(crate) fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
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

fn fold(path: &Path) -> String {
    let s = path.to_string_lossy().into_owned();
    if cfg!(windows) { s.to_lowercase() } else { s }
}

/// True when `path` is `root` or lies below it (lexically).
pub(crate) fn is_within(root: &Path, path: &Path) -> bool {
    let (root, path) = (normalize(root), normalize(path));
    if root.as_os_str().is_empty() {
        return false;
    }
    if cfg!(windows) {
        PathBuf::from(fold(&path)).starts_with(fold(&root))
    } else {
        path.starts_with(root)
    }
}

pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    fold(&normalize(a)) == fold(&normalize(b))
}

/// Refuses a destination whose existing part resolves, through a symlink, outside
/// `game_dir`. Nothing is written to a game folder by following a link out of it.
pub(crate) fn ensure_inside(game_dir: &Path, dest: &Path) -> Result<(), InstallError> {
    let root = std::fs::canonicalize(game_dir).map_err(|e| InstallError::io(game_dir, e))?;
    let mut probe = dest.to_path_buf();
    // A destination that is itself a link is replaced, not followed; judge its parent.
    probe.pop();
    while !probe.exists() {
        if !probe.pop() {
            return Ok(());
        }
    }
    let real = std::fs::canonicalize(&probe).map_err(|e| InstallError::io(&probe, e))?;
    if real.starts_with(&root) {
        Ok(())
    } else {
        Err(InstallError::UnsafePath(dest.display().to_string()))
    }
}

/// A single file name: no separators, nothing that climbs.
pub(crate) fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', ':', '\0'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsafe_relative_paths_are_refused() {
        for bad in [
            "",
            "/etc/passwd",
            "\\x",
            "..",
            "a/../../b",
            "C:\\x",
            "a/..",
            "./",
        ] {
            assert!(safe_parts(bad).is_none(), "{bad:?}");
        }
        assert_eq!(safe_parts("a\\b/c").unwrap(), ["a", "b", "c"]);
        assert!(join_safe(Path::new("/g"), "../x").is_err());
    }

    #[test]
    fn within_is_lexical_and_exact() {
        assert!(is_within(Path::new("/g/game"), Path::new("/g/game/bin")));
        assert!(is_within(Path::new("/g/game"), Path::new("/g/game")));
        assert!(!is_within(Path::new("/g/game"), Path::new("/g/game2")));
        assert!(!is_within(Path::new("/g/game"), Path::new("/g/game/../x")));
    }
}
