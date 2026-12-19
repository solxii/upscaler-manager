// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
use super::*;
use std::io::Write;

fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let file = File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, data) in entries {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

fn make_seven_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let staging = tempfile::tempdir().unwrap();
    for (name, data) in entries {
        let p = staging.path().join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, data).unwrap();
    }
    sevenz_rust2::compress_to_path(staging.path(), path).unwrap();
}

#[test]
fn a_windows_archive_path_becomes_a_real_subfolder() {
    let p = safe_destination_path(Path::new("/d"), "OptiScaler\\OptiScaler.dll").unwrap();
    assert_eq!(p, Path::new("/d/OptiScaler/OptiScaler.dll"));
}

#[test]
fn the_deep_ones_too() {
    let p = safe_destination_path(Path::new("/d"), "a\\b/c\\d.dll").unwrap();
    assert_eq!(p, Path::new("/d/a/b/c/d.dll"));
}

#[test]
fn nothing_escapes_the_destination() {
    for bad in [
        "../x.dll",
        "..\\x.dll",
        "a/../../x.dll",
        "a\\..\\..\\x.dll",
        "C:\\Windows\\x.dll",
        "",
        "/",
        "./",
    ] {
        assert!(
            safe_destination_path(Path::new("/d"), bad).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn a_leading_separator_does_not_make_the_entry_absolute() {
    let p = safe_destination_path(Path::new("/d"), "/etc/passwd").unwrap();
    assert_eq!(p, Path::new("/d/etc/passwd"));
}

#[test]
fn dots_that_stay_inside_are_fine() {
    let p = safe_destination_path(Path::new("/d"), "a/../b.dll").unwrap();
    assert_eq!(p, Path::new("/d/b.dll"));
}

#[test]
fn an_entrys_own_name_is_read_whichever_separator_the_archive_used() {
    assert_eq!(
        entry_name("Kits/FidelityFX\\amd_fidelityfx_dx12.dll"),
        "amd_fidelityfx_dx12.dll"
    );
    assert_eq!(entry_name("a/b.dll"), "b.dll");
    assert_eq!(entry_name("b.dll"), "b.dll");
    assert_eq!(entry_name("dir/"), "");
}

#[test]
fn zip_extracts_with_folders() {
    let tmp = tempfile::tempdir().unwrap();
    let z = tmp.path().join("a.zip");
    make_zip(
        &z,
        &[
            ("OptiScaler\\OptiScaler.dll", b"dll"),
            ("readme.txt", b"hi"),
        ],
    );
    let out = tmp.path().join("out");
    assert_eq!(extract_all(&z, &out).unwrap(), 2);
    assert_eq!(
        fs::read(out.join("OptiScaler/OptiScaler.dll")).unwrap(),
        b"dll"
    );
}

#[test]
fn zip_slip_is_rejected_and_nothing_lands_outside() {
    let tmp = tempfile::tempdir().unwrap();
    let z = tmp.path().join("evil.zip");
    make_zip(&z, &[("../evil.txt", b"x")]);
    let out = tmp.path().join("out");
    let err = extract_all(&z, &out).unwrap_err();
    assert!(matches!(err, ArchiveError::Unsafe(_)), "{err}");
    assert!(!tmp.path().join("evil.txt").exists());
}

#[cfg(unix)]
#[test]
fn zip_symlink_entries_are_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let z = tmp.path().join("l.zip");
    let file = File::create(&z).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default();
    zip.add_symlink("link", "/etc", opts).unwrap();
    zip.start_file("ok.txt", opts).unwrap();
    zip.write_all(b"ok").unwrap();
    zip.finish().unwrap();
    let out = tmp.path().join("out");
    assert_eq!(extract_all(&z, &out).unwrap(), 1);
    assert!(fs::symlink_metadata(out.join("link")).is_err());
    assert!(out.join("ok.txt").exists());
}

#[cfg(unix)]
#[test]
fn a_symlink_already_in_the_target_is_never_written_through() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let out = tmp.path().join("out");
    fs::create_dir(&out).unwrap();
    std::os::unix::fs::symlink(&outside, out.join("escape")).unwrap();

    let z = tmp.path().join("a.zip");
    make_zip(&z, &[("escape/pwned.txt", b"x")]);
    let err = extract_all(&z, &out).unwrap_err();
    assert!(matches!(err, ArchiveError::Unsafe(_)), "{err}");
    assert!(!outside.join("pwned.txt").exists());
}

#[cfg(unix)]
#[test]
fn a_symlink_at_the_file_itself_is_refused_too() {
    let tmp = tempfile::tempdir().unwrap();
    let victim = tmp.path().join("victim.txt");
    fs::write(&victim, "keep").unwrap();
    let out = tmp.path().join("out");
    fs::create_dir(&out).unwrap();
    std::os::unix::fs::symlink(&victim, out.join("f.txt")).unwrap();
    let z = tmp.path().join("a.zip");
    make_zip(&z, &[("f.txt", b"overwritten")]);
    assert!(extract_all(&z, &out).is_err());
    assert_eq!(fs::read(&victim).unwrap(), b"keep");
}

#[test]
fn seven_zip_extracts() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a.7z");
    make_seven_zip(&a, &[("sub/one.dll", b"1"), ("two.dll", b"22")]);
    let out = tmp.path().join("out");
    assert_eq!(extract_all(&a, &out).unwrap(), 2);
    assert_eq!(fs::read(out.join("sub/one.dll")).unwrap(), b"1");
}

#[test]
fn extract_named_matches_the_base_name_case_insensitively() {
    let tmp = tempfile::tempdir().unwrap();
    let z = tmp.path().join("a.zip");
    make_zip(&z, &[("lib\\NvNgx_Dlss.dll", b"dlss"), ("other.txt", b"x")]);
    let dest = tmp.path().join("stage").join("nvngx_dlss.dll");
    extract_named(&z, "nvngx_dlss.dll", &dest).unwrap();
    assert_eq!(fs::read(dest).unwrap(), b"dlss");
}

#[test]
fn extract_named_says_what_the_archive_holds_instead() {
    let tmp = tempfile::tempdir().unwrap();
    let z = tmp.path().join("a.zip");
    make_zip(&z, &[("other.txt", b"x")]);
    let err = extract_named(&z, "libxess.dll", &tmp.path().join("d.dll")).unwrap_err();
    let text = err.to_string();
    assert!(text.contains("does not contain libxess.dll"), "{text}");
    assert!(text.contains("other.txt"), "{text}");
    assert!(!tmp.path().join("d.dll").exists());
}

#[test]
fn extract_named_never_builds_the_destination_from_the_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let z = tmp.path().join("a.zip");
    make_zip(&z, &[("../../x.dll", b"x")]);
    let dest = tmp.path().join("stage").join("x.dll");
    extract_named(&z, "x.dll", &dest).unwrap();
    assert!(dest.exists());
    assert!(!tmp.path().join("x.dll").exists());
}

#[test]
fn extract_flat_keeps_only_what_is_wanted() {
    let tmp = tempfile::tempdir().unwrap();
    let z = tmp.path().join("a.zip");
    make_zip(&z, &[("a/keep.dll", b"1"), ("a/skip.txt", b"2")]);
    let out = tmp.path().join("out");
    let names = extract_flat(&z, &out, &mut |n| n.ends_with(".dll")).unwrap();
    assert_eq!(names, vec!["keep.dll"]);
    assert!(out.join("keep.dll").exists());
    assert!(!out.join("skip.txt").exists());
}

#[test]
fn list_files_skips_folders() {
    let tmp = tempfile::tempdir().unwrap();
    let z = tmp.path().join("a.zip");
    make_zip(&z, &[("d/f.txt", b"1")]);
    let list = list_files(&z).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].key, "d/f.txt");
}

#[test]
fn driver_files_come_out_of_an_installer_with_an_archive_behind_it() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("inner.7z");
    make_seven_zip(
        &a,
        &[
            ("Packages/Drivers/a/amdxcffx64.dll", b"first"),
            ("Packages/Drivers/b/amdxcffx64.dll", b"second"),
            ("Packages/readme.txt", b"x"),
        ],
    );
    let exe = tmp.path().join("amd-installer.exe");
    let mut bytes = vec![b'M', b'Z'];
    bytes.extend(std::iter::repeat_n(0x90u8, 5000));
    bytes.extend(b"7z"); // a near miss in the program part
    bytes.extend(fs::read(&a).unwrap());
    fs::write(&exe, bytes).unwrap();

    let out = tmp.path().join("out");
    let files = extract_driver_files(&exe, &out, &mut |n| n == "amdxcffx64.dll").unwrap();
    assert_eq!(files.len(), 2);
    let mut contents: Vec<_> = files.iter().map(|f| fs::read(f).unwrap()).collect();
    contents.sort();
    assert_eq!(contents, vec![b"first".to_vec(), b"second".to_vec()]);
    assert_ne!(files[0].parent(), files[1].parent());
}

#[test]
fn a_plain_program_holds_no_driver_files() {
    let tmp = tempfile::tempdir().unwrap();
    let exe = tmp.path().join("setup.exe");
    fs::write(&exe, vec![b'M'; 3000]).unwrap();
    let files = extract_driver_files(&exe, &tmp.path().join("o"), &mut |_| true).unwrap();
    assert!(files.is_empty());
}

#[test]
fn seven_zip_is_found_across_a_read_boundary() {
    let mut data = vec![0u8; (1 << 20) - 3];
    data.extend(SEVEN_ZIP_SIGNATURE);
    data.extend([0u8, 4]);
    data.extend([1u8; 10]);
    let at = find_seven_zip(&mut io::Cursor::new(&data)).unwrap();
    assert_eq!(at, Some(((1 << 20) - 3) as u64));
}

#[test]
fn a_signature_without_version_zero_is_not_an_archive() {
    let mut data = vec![0u8; 100];
    data.extend(SEVEN_ZIP_SIGNATURE);
    data.extend([9u8, 4]);
    assert_eq!(find_seven_zip(&mut io::Cursor::new(&data)).unwrap(), None);
}

#[test]
fn rar_is_recognised_by_its_signature() {
    assert_eq!(
        ArchiveKind::sniff(b"Rar!\x1a\x07\x01\x00"),
        Some(ArchiveKind::Rar)
    );
    assert_eq!(ArchiveKind::sniff(b"PK\x03\x04"), Some(ArchiveKind::Zip));
    assert_eq!(ArchiveKind::sniff(b"hello"), None);
}

#[test]
fn rar_without_a_tool_says_what_to_install() {
    // The message is the contract; whether a tool is installed here varies.
    let msg = ArchiveError::RarToolMissing.to_string();
    assert!(msg.contains("unrar") && msg.contains("7z") && msg.contains("bsdtar"));
}

#[cfg(unix)]
#[test]
fn an_executable_stays_executable() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let z = tmp.path().join("a.zip");
    let file = File::create(&z).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o4755);
    zip.start_file("app", opts).unwrap();
    zip.write_all(b"bin").unwrap();
    zip.finish().unwrap();
    let out = tmp.path().join("out");
    extract_all(&z, &out).unwrap();
    // setuid is dropped, rwx kept.
    assert_eq!(
        fs::metadata(out.join("app")).unwrap().permissions().mode() & 0o7777,
        0o755
    );
}
