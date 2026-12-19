// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Components/FidelityFxProviderScanner.cs.
//!
//! Finds the FidelityFX library in a directory and reads the FSR versions it provides.
//!
//! The point of doing this over a cache directory rather than only over a game folder: the
//! install screen has to answer "which FSR versions will I be able to choose from" before
//! the install happens. Reading the game's current library answers the wrong question - a
//! game about to receive an FSR 4 INT8 build has no FSR 4 in it yet. The libraries this app
//! is about to copy in are already on disk, in the component caches, so those are read.

use super::{fidelityfx_version, walk};
use crate::models::version_order::compare_descending;
use regex::Regex;
use std::path::Path;
use std::sync::OnceLock;

/// What FSR versions a FidelityFX library can provide, and which file said so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfxProviders {
    pub versions: Vec<String>,
    pub from_file: String,
}

/// Files worth reading, in priority order. The SDK 2 upscaler module decides the FSR
/// version where one is present; the SDK 1 monolith carries the providers itself;
/// `amdxcffx64.dll` is what a community INT8 build ships as on recent releases.
const CANDIDATES: [&str; 3] = [
    "amd_fidelityfx_upscaler_dx12.dll",
    "amdxcffx64.dll",
    "amd_fidelityfx_dx12.dll",
];

/// The providers of the first FidelityFX library found under `directory`, or `None` when
/// there is none. Searches recursively, because release layouts move between versions.
pub fn from_directory(directory: Option<&Path>) -> Option<FfxProviders> {
    let directory = directory.filter(|d| !d.as_os_str().is_empty() && d.is_dir())?;
    for candidate in CANDIDATES {
        let mut result = None;
        walk::for_each_file(directory, false, |path| {
            if !walk::name_is(path, candidate) {
                return true;
            }
            let versions = fidelityfx_version::all_from_binary(path);
            if versions.is_empty() {
                return true;
            }
            result = Some(FfxProviders {
                versions,
                from_file: path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            });
            false
        });
        if result.is_some() {
            return result;
        }
    }
    None
}

/// The FSR version a community build's release tag names - "FSR_4.1.1b" is 4.1.1.
///
/// A fallback for a version that has not been downloaded yet, where there is no binary to
/// read. The Extras releases are tagged by the FSR version they carry, which makes the tag
/// a reasonable statement of what the build provides - but it is the author's label rather
/// than something read out of the file, so it is only used when the file is not there.
pub fn version_from_release_tag(tag: Option<&str>) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(\d+)\.(\d+)\.(\d+)").expect("static pattern"));
    let tag = tag.filter(|t| !t.trim().is_empty())?;
    let m = re.captures(tag)?;
    Some(format!("{}.{}.{}", &m[1], &m[2], &m[3]))
}

/// Merges several provider lists into one, newest first and without duplicates.
///
/// Union rather than replacement, because an install does not necessarily remove what the
/// game already had: OptiScaler loads whichever library ends up in the folder, and both the
/// game's own and the one being installed can be there. A missing list is an empty slice.
pub fn merge(lists: &[&[String]]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut merged: Vec<String> = lists
        .iter()
        .flat_map(|l| l.iter())
        .filter(|v| !v.trim().is_empty())
        .filter(|v| seen.insert(v.to_uppercase()))
        .cloned()
        .collect();
    merged.sort_by(|a, b| compare_descending(a, b));
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn table(versions: &[&str]) -> Vec<u8> {
        let mut b = vec![0u8];
        for v in versions {
            b.extend_from_slice(v.as_bytes());
            b.push(0);
            b.extend_from_slice(&[0x11, 0x22, 0x33, 0x00]);
        }
        b
    }

    fn write_library(root: &Path, relative: &str, versions: &[&str]) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, table(versions)).unwrap();
    }

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_upscaler_module_is_preferred_over_the_older_monolith() {
        let dir = tempfile::tempdir().unwrap();
        write_library(dir.path(), "amd_fidelityfx_dx12.dll", &["3.1.2", "2.3.2"]);
        write_library(
            dir.path(),
            "amd_fidelityfx_upscaler_dx12.dll",
            &["4.1.1", "3.1.5"],
        );
        let found = from_directory(Some(dir.path())).unwrap();
        assert_eq!(found.from_file, "amd_fidelityfx_upscaler_dx12.dll");
        assert_eq!(found.versions, ["4.1.1", "3.1.5"]);
    }

    #[test]
    fn the_name_a_recent_community_build_ships_as_is_read() {
        let dir = tempfile::tempdir().unwrap();
        write_library(dir.path(), "amdxcffx64.dll", &["4.1.1"]);
        let found = from_directory(Some(dir.path())).unwrap();
        assert_eq!(found.from_file, "amdxcffx64.dll");
        assert_eq!(found.versions, ["4.1.1"]);
    }

    #[test]
    fn a_library_is_found_in_a_subdirectory() {
        let dir = tempfile::tempdir().unwrap();
        write_library(
            dir.path(),
            "bin/x64/amd_fidelityfx_upscaler_dx12.dll",
            &["4.0.2"],
        );
        assert_eq!(
            from_directory(Some(dir.path())).unwrap().versions,
            ["4.0.2"]
        );
    }

    #[test]
    fn nothing_is_claimed_for_a_directory_with_no_library() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(from_directory(Some(dir.path())), None);
        assert_eq!(from_directory(Some(&dir.path().join("nope"))), None);
        assert_eq!(from_directory(None), None);
        assert_eq!(from_directory(Some(Path::new(""))), None);
    }

    #[test]
    fn a_file_that_is_not_a_fidelityfx_library_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("amd_fidelityfx_upscaler_dx12.dll"),
            "not a binary",
        )
        .unwrap();
        assert_eq!(from_directory(Some(dir.path())), None);
    }

    #[test]
    fn the_installs_versions_are_merged_with_the_games_own() {
        let merged = merge(&[
            &strs(&["4.1.1", "3.1.5", "2.3.4"]),
            &strs(&["3.1.2", "2.3.2", "1.1.1"]),
        ]);
        assert_eq!(
            merged,
            ["4.1.1", "3.1.5", "3.1.2", "2.3.4", "2.3.2", "1.1.1"]
        );
    }

    #[test]
    fn merging_is_a_union_because_an_install_need_not_remove_what_was_there() {
        let merged = merge(&[&strs(&["4.1.1", "3.1.5"]), &strs(&["3.1.5", "3.1.2"])]);
        assert_eq!(merged, ["4.1.1", "3.1.5", "3.1.2"]);
    }

    #[test]
    fn merging_copes_with_nothing_to_merge() {
        assert!(merge(&[&[], &[]]).is_empty());
        assert_eq!(merge(&[&[], &strs(&["4.1.1"])]), ["4.1.1"]);
    }

    #[test]
    fn merged_versions_are_ordered_numerically_not_as_text() {
        assert_eq!(
            merge(&[&strs(&["3.1.9", "3.1.2"]), &strs(&["3.1.10"])]),
            ["3.1.10", "3.1.9", "3.1.2"]
        );
    }

    #[test]
    fn a_release_tag_names_the_version_when_there_is_no_binary_yet() {
        assert_eq!(
            version_from_release_tag(Some("FSR_4.1.1b")).as_deref(),
            Some("4.1.1")
        );
        assert_eq!(
            version_from_release_tag(Some("4.0.2d")).as_deref(),
            Some("4.0.2")
        );
        assert_eq!(
            version_from_release_tag(Some("v4.1.0")).as_deref(),
            Some("4.1.0")
        );
    }

    #[test]
    fn a_tag_with_no_version_in_it_claims_nothing() {
        for tag in [Some("latest"), Some("nightly"), Some("4.1"), Some(""), None] {
            assert_eq!(version_from_release_tag(tag), None, "{tag:?}");
        }
    }

    #[test]
    fn reading_a_cached_build_beats_reading_its_tag() {
        let dir = tempfile::tempdir().unwrap();
        write_library(dir.path(), "amdxcffx64.dll", &["4.1.1", "3.1.5"]);
        assert_eq!(from_directory(Some(dir.path())).unwrap().versions.len(), 2);
    }
}
