// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Archive helpers of Services/ComponentManagementService.cs: unpacking a release into the
//! cache, the OptiScaler completeness check, and the Extras release unpack.

use super::error::Result;
use crate::archive::{self, ArchiveError};
use crate::components::fsr4::int8_build;
use crate::components::swappable;
use crate::log;
use crate::pe;
use std::fs;
use std::path::{Path, PathBuf};

/// Beside an unpacked Extras release: what its archive held, one entry key per line, so a
/// release with no INT8 build can say what it holds instead.
pub const ARCHIVE_LISTING_NAME: &str = "archive-contents.txt";

/// Where an archive entry lands under `destination_dir`, or an error when it would leave it.
/// Backslashes are separators. See [`archive::safe_destination_path`].
pub fn safe_destination_path(destination_dir: &Path, entry_path: &str) -> Result<PathBuf> {
    Ok(archive::safe_destination_path(destination_dir, entry_path)?)
}

/// An archive entry's own file name, without the folders above it.
pub fn archive_entry_name(key: &str) -> String {
    archive::entry_name(key)
}

/// Unpacks every file in an archive under `destination`, keeping the folders inside it, and
/// returns how many files were written.
pub fn extract_archive(archive_path: &Path, destination: &Path) -> Result<usize> {
    Ok(archive::extract_all(archive_path, destination)?)
}

/// A cached OptiScaler version is only usable if the main injectable DLL is present. An
/// interrupted download can leave a folder full of files but no OptiScaler.dll (or the
/// legacy nvngx.dll) - callers download again in that case.
pub fn optiscaler_cache_has_main_dll(cache_dir: &Path) -> bool {
    fn walk(dir: &Path) -> bool {
        let Ok(entries) = fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if walk(&path) {
                    return true;
                }
            } else if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
                && (name.eq_ignore_ascii_case("OptiScaler.dll")
                    || name.eq_ignore_ascii_case("nvngx.dll"))
            {
                return true;
            }
        }
        false
    }
    walk(cache_dir)
}

/// Unpacks an Extras release: its INT8 build, and any other DLL the swap screen can use.
/// Returns the names written.
///
/// why the INT8 names are named here and not left to the swap list: FSR's files were retired
/// from swapping in v0.29.0, and from then on a swap-list filter threw away the very DLL an
/// Extras release exists to deliver.
pub fn extract_extras_release(
    archive_path: &Path,
    extract_dir: &Path,
    version: &str,
) -> Result<Vec<String>> {
    fs::create_dir_all(extract_dir)?;
    let listing: Vec<String> = archive::list_files(archive_path)?
        .into_iter()
        .map(|m| m.key)
        .collect();
    let mut text = listing.join("\n");
    text.push('\n');
    fs::write(extract_dir.join(ARCHIVE_LISTING_NAME), text)?;
    log!("[ExtrasDownload] v{version} holds: {}", listing.join(", "));

    let written = archive::extract_flat(archive_path, extract_dir, &mut |name| {
        int8_build::is_known(name) || swappable::is_swappable(name)
    })
    .map_err(|e: ArchiveError| e)?;
    for name in &written {
        log!(
            "[ExtrasDownload] Extracted {name} to {}",
            extract_dir.join(name).display()
        );
    }
    Ok(written)
}

/// True for a valid 64-bit Windows DLL; unreadable files are not.
pub(crate) fn is_valid_x64_dll(path: &Path) -> bool {
    pe::inspect(path)
        .map(|i| i.is_valid_pe && i.is_64_bit)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pe::test_data::{TEST_AMD64, build_pe};
    use std::io::Write;

    fn zip_file(dir: &Path, entries: &[(&str, &[u8])]) -> PathBuf {
        let path = dir.join(format!("a{}.zip", entries.len()));
        let mut w = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        for (n, b) in entries {
            w.start_file(*n, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(b).unwrap();
        }
        w.finish().unwrap();
        path
    }

    #[test]
    fn a_partial_cache_without_the_main_dll_is_incomplete() {
        let d = tempfile::tempdir().unwrap();
        for f in [
            "amd_fidelityfx_dx12.dll",
            "libxess.dll",
            "OptiScaler.ini",
            "setup_linux.sh",
        ] {
            fs::write(d.path().join(f), "x").unwrap();
        }
        assert!(!optiscaler_cache_has_main_dll(d.path()));
    }

    #[test]
    fn a_cache_with_a_main_dll_is_complete_whatever_its_case_or_depth() {
        for name in ["OptiScaler.dll", "nvngx.dll", "optiscaler.dll"] {
            let d = tempfile::tempdir().unwrap();
            fs::write(d.path().join("amd_fidelityfx_dx12.dll"), "x").unwrap();
            fs::write(d.path().join(name), "x").unwrap();
            assert!(optiscaler_cache_has_main_dll(d.path()), "{name}");
        }
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("OptiScaler")).unwrap();
        fs::write(d.path().join("OptiScaler").join("OptiScaler.dll"), "x").unwrap();
        assert!(optiscaler_cache_has_main_dll(d.path()));
    }

    #[test]
    fn a_missing_folder_is_incomplete() {
        let d = tempfile::tempdir().unwrap();
        assert!(!optiscaler_cache_has_main_dll(&d.path().join("nope")));
    }

    #[test]
    fn a_windows_path_becomes_a_real_subfolder_and_nothing_escapes() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            safe_destination_path(d.path(), "OptiScaler\\OptiScaler.dll").unwrap(),
            d.path().join("OptiScaler").join("OptiScaler.dll")
        );
        assert_eq!(
            safe_destination_path(d.path(), "OptiScaler\\D3D12_OptiScaler\\D3D12Core.dll").unwrap(),
            d.path()
                .join("OptiScaler")
                .join("D3D12_OptiScaler")
                .join("D3D12Core.dll")
        );
        for evil in [
            "..\\..\\evil.dll",
            "../../evil.dll",
            "C:\\Windows\\System32\\evil.dll",
        ] {
            assert!(safe_destination_path(d.path(), evil).is_err(), "{evil}");
        }
        // A leading separator does not make the entry absolute.
        assert!(
            safe_destination_path(d.path(), "/etc/passwd")
                .unwrap()
                .starts_with(d.path())
        );
    }

    #[test]
    fn a_release_laid_out_like_a_windows_archive_unpacks_and_is_usable() {
        let d = tempfile::tempdir().unwrap();
        let zip = zip_file(
            d.path(),
            &[
                ("OptiScaler.ini", b"MZ"),
                ("OptiScaler\\OptiScaler.dll", b"MZ"),
                ("OptiScaler\\amd_fidelityfx_upscaler_dx12.dll", b"MZ"),
                ("OptiScaler\\D3D12_OptiScaler\\D3D12Core.dll", b"MZ"),
            ],
        );
        let into = d.path().join("cache");
        assert_eq!(extract_archive(&zip, &into).unwrap(), 4);
        assert!(into.join("OptiScaler").join("OptiScaler.dll").is_file());
        assert!(
            into.join("OptiScaler")
                .join("D3D12_OptiScaler")
                .join("D3D12Core.dll")
                .is_file()
        );
        assert!(optiscaler_cache_has_main_dll(&into));
    }

    #[test]
    fn an_entrys_own_name_is_read_whichever_separator_the_archive_used() {
        for (key, want) in [
            (
                "Kits\\FidelityFX\\amd_fidelityfx_dx12.dll",
                "amd_fidelityfx_dx12.dll",
            ),
            (
                "Kits/FidelityFX/amd_fidelityfx_dx12.dll",
                "amd_fidelityfx_dx12.dll",
            ),
            ("nvngx_dlss.dll", "nvngx_dlss.dll"),
        ] {
            assert_eq!(archive_entry_name(key), want);
        }
    }

    // Every Extras release ships the INT8 build as amd_fidelityfx_upscaler_dx12.dll or
    // amdxcffx64.dll - names the swap screen has not offered since v0.29.0, which is what
    // made the unpack throw them away.
    #[test]
    fn the_int8_build_is_unpacked_though_fsr_is_no_longer_swapped() {
        for entry in [
            "amd_fidelityfx_upscaler_dx12.dll",
            "FSR4_INT8_4.1.1b/amdxcffx64.dll",
        ] {
            let d = tempfile::tempdir().unwrap();
            let pe = build_pe(TEST_AMD64, None, false);
            let zip = zip_file(d.path(), &[(entry, &pe), ("readme.txt", b"hi")]);
            let out = d.path().join("out");
            let written = extract_extras_release(&zip, &out, "test").unwrap();
            let name = archive_entry_name(entry);
            assert_eq!(written, std::slice::from_ref(&name));
            assert!(out.join(&name).is_file());
            assert_eq!(int8_build::find_in(&out), Some(out.join(&name)));
        }
    }

    #[test]
    fn what_the_archive_held_is_kept_for_the_error() {
        let d = tempfile::tempdir().unwrap();
        let zip = zip_file(d.path(), &[("notes/readme.txt", b"hi")]);
        let out = d.path().join("out");
        extract_extras_release(&zip, &out, "test").unwrap();
        let listing = fs::read_to_string(out.join(ARCHIVE_LISTING_NAME)).unwrap();
        assert!(listing.lines().any(|l| l == "notes/readme.txt"));
    }
}
