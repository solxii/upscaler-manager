// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Ports of PeFileInspectorTests, the PeExports tests (OmniloaderTests) and the
//! ReadVersionStrings tests (Fsr4SwapTests), plus malformed-input robustness checks.

use super::test_data::*;
use super::*;

fn write(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let p = dir.path().join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

#[test]
fn random_bytes_are_not_valid_pe() {
    let dir = tempfile::tempdir().unwrap();
    let info = inspect(&write(&dir, "a.dll", &[1, 2, 3, 4, 5, 6, 7, 8])).unwrap();
    assert!(!info.is_valid_pe);
    assert!(!info.is_64_bit);
}

#[test]
fn amd64_pe_is_valid_and_64_bit() {
    let dir = tempfile::tempdir().unwrap();
    let info = inspect(&write(&dir, "a.dll", &build_pe(TEST_AMD64, None, false))).unwrap();
    assert!(info.is_valid_pe && info.is_64_bit);
}

#[test]
fn i386_pe_is_valid_but_not_64_bit() {
    let info = inspect_bytes(&build_pe(TEST_I386, None, false));
    assert!(info.is_valid_pe);
    assert!(!info.is_64_bit);
}

#[test]
fn arm64_counts_as_64_bit() {
    assert!(inspect_bytes(&build_pe(0xAA64, None, false)).is_64_bit);
}

#[test]
fn version_resource_is_read_from_fixed_file_info() {
    for v in ["2.3.1.0", "4.1.1.0", "2.2.0.0"] {
        let info = inspect_bytes(&build_pe(TEST_AMD64, Some(v), false));
        assert_eq!(info.file_version.as_deref(), Some(v));
        assert_eq!(info.product_version.as_deref(), Some(v));
    }
}

#[test]
fn no_version_resource_leaves_versions_none() {
    let info = inspect_bytes(&build_pe(TEST_AMD64, None, false));
    assert_eq!(info.file_version, None);
}

#[test]
fn security_directory_toggles_signature_presence() {
    assert!(inspect_bytes(&build_pe(TEST_AMD64, None, true)).has_authenticode_signature);
    assert!(!inspect_bytes(&build_pe(TEST_AMD64, None, false)).has_authenticode_signature);
}

#[test]
fn missing_file_is_an_error_for_inspect() {
    let dir = tempfile::tempdir().unwrap();
    assert!(inspect(&dir.path().join("nope.dll")).is_err());
}

#[test]
fn empty_file_reads_as_unversioned_non_pe() {
    // UnversionedDllTests: empty stand-in DLLs report no PE and no version.
    let dir = tempfile::tempdir().unwrap();
    let info = inspect(&write(&dir, "nvngx_dlss.dll", &[])).unwrap();
    assert!(!info.is_valid_pe);
    assert_eq!(info.file_version, None);
}

#[test]
fn version_signature_across_chunk_boundary_is_found() {
    // Place VS_FIXEDFILEINFO so it straddles the 1 MiB chunk boundary.
    let mut bytes = build_pe(TEST_AMD64, None, false);
    bytes.resize((1 << 20) - 8, 0);
    for v in [
        0xFEEF_04BDu32,
        0x0001_0000,
        (4 << 16) | 1,
        7,
        (4 << 16) | 1,
        7,
    ] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    bytes.resize(2 << 20, 0);
    let info = inspect_bytes(&bytes);
    assert_eq!(info.file_version.as_deref(), Some("4.1.0.7"));
}

#[test]
fn exports_reads_every_exported_name() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(
        &dir,
        "a.dll",
        &build_pe_exporting(&["ffxQuery", "UpdateFfxApiProvider"]),
    );
    assert_eq!(exports::read(&p), ["ffxQuery", "UpdateFfxApiProvider"]);
}

#[test]
fn exports_empty_for_no_exports_or_not_a_dll() {
    let dir = tempfile::tempdir().unwrap();
    assert!(
        exports::read(&write(
            &dir,
            "plain.dll",
            &build_pe(TEST_AMD64, None, false)
        ))
        .is_empty()
    );
    assert!(exports::read(&write(&dir, "text.dll", b"not a dll at all, just text")).is_empty());
    assert!(exports::read(&dir.path().join("missing.dll")).is_empty());
}

#[test]
fn exports_from_versioned_pe() {
    let bytes = build_versioned_pe_exporting("4.1.1.2740", &["a", "b"], None, None);
    assert_eq!(exports::read_bytes(&bytes), ["a", "b"]);
}

#[test]
fn version_resource_names_what_the_dll_was_built_as() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(
        &dir,
        "renamed.dll",
        &build_versioned_pe_exporting(
            "4.1.1.2740",
            &["x"],
            Some("amd_fidelityfx_upscaler_dx12.dll"),
            Some("AMD FidelityFX Upscaler"),
        ),
    );
    let s = read_version_strings(&p);
    assert_eq!(
        s.original_filename.as_deref(),
        Some("amd_fidelityfx_upscaler_dx12.dll")
    );
    assert_eq!(
        s.file_description.as_deref(),
        Some("AMD FidelityFX Upscaler")
    );
    // The fixed file info is found in the same file.
    assert_eq!(
        inspect_bytes(&std::fs::read(&p).unwrap())
            .file_version
            .as_deref(),
        Some("4.1.1.2740")
    );
}

#[test]
fn version_strings_absent_read_as_none() {
    let dir = tempfile::tempdir().unwrap();
    let none = PeVersionStrings::default();
    assert_eq!(
        read_version_strings(&write(
            &dir,
            "a.dll",
            &build_pe(TEST_AMD64, Some("1.0.0.0"), false)
        )),
        none
    );
    assert_eq!(
        read_version_strings(&write(&dir, "b.dll", b"not a dll at all")),
        none
    );
    assert_eq!(read_version_strings(&dir.path().join("missing.dll")), none);
}

#[test]
fn version_strings_only_one_present() {
    let bytes = build_versioned_pe_exporting("1.2.3.4", &[], Some("only.dll"), None);
    let s = read_version_strings_bytes(&bytes);
    assert_eq!(s.original_filename.as_deref(), Some("only.dll"));
    assert_eq!(s.file_description, None);
}

fn fixtures() -> Vec<Vec<u8>> {
    vec![
        build_pe(TEST_AMD64, Some("2.3.1.0"), true),
        build_pe_exporting(&["ffxQuery", "UpdateFfxApiProvider"]),
        build_versioned_pe_exporting("4.1.1.2740", &["a", "b"], Some("o.dll"), Some("desc")),
    ]
}

fn exercise(bytes: &[u8]) {
    let _ = inspect_bytes(bytes);
    let _ = exports::read_bytes(bytes);
    let _ = read_version_strings_bytes(bytes);
}

#[test]
fn truncated_files_never_panic() {
    for f in fixtures() {
        for len in 0..f.len() {
            exercise(&f[..len]);
        }
    }
}

#[test]
fn corrupted_bytes_never_panic() {
    for f in fixtures() {
        for i in 0..f.len().min(0x600) {
            for fill in [0x00u8, 0xFF, 0x80, 0x7F] {
                let mut m = f.clone();
                m[i] = fill;
                exercise(&m);
            }
        }
    }
}

#[test]
fn garbage_never_panics() {
    let mut x: u64 = 0x1234_5678_9ABC_DEF0;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for _ in 0..200 {
        let len = (next() % 2048) as usize;
        let mut bytes: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        if bytes.len() > 0x44 && next() % 2 == 0 {
            // Make it look like a PE so the deeper paths run.
            bytes[0] = b'M';
            bytes[1] = b'Z';
            bytes[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());
            bytes[0x40..0x44].copy_from_slice(b"PE\0\0");
        }
        exercise(&bytes);
    }
}
