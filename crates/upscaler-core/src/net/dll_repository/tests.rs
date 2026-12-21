// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
use super::*;
use crate::net::client::RetryPolicy;
use crate::net::test_server::{Reply, TestServer};
use std::io::Write;

/// Records copied verbatim out of the live manifest, so a shape change shows up as a real
/// failure instead of a test that agrees with a guess.
const REAL_MANIFEST_EXCERPT: &str = r#"
{
  "dlss": [
    {
      "version": "310.9.1.0", "version_number": 87304723644776448,
      "internal_name": "CL 39275453", "internal_name_extra": "", "additional_label": "",
      "md5_hash": "5E1FCE0BFB18F2A2FBEE6AFB7A5A2E6C", "zip_md5_hash": "9F86D081884C7D659A2FEAA0C55AD015",
      "download_url": "https://dlss-swapper-downloads.beeradmoore.com/dlss/dlss_v310.9.1.0_5E1FCE0BFB18F2A2FBEE6AFB7A5A2E6C.zip",
      "file_description": "NGX DLSS - DVS PRODUCTION", "signed_datetime": "2025-08-01T00:00:00Z",
      "is_signature_valid": true, "is_dev_file": false, "file_size": 58000000,
      "zip_file_size": 50000000, "dll_source": "TechPowerUp"
    }
  ],
  "xess": [
    {
      "version": "1.0.0.59", "version_number": 281474976710715, "internal_name": "",
      "internal_name_extra": "", "additional_label": "",
      "md5_hash": "FEB7639E1043D0DC88D638C21871F566", "zip_md5_hash": "C88B7EA94FD1113A404BC88B77BBFFC9",
      "download_url": "https://dlss-swapper-downloads.beeradmoore.com/xess/xess_v1.0.0.59_FEB7639E1043D0DC88D638C21871F566.zip",
      "file_description": "XeSS SDK", "signed_datetime": "0001-01-01T00:00:00",
      "is_signature_valid": true, "is_dev_file": false, "file_size": 9271976,
      "zip_file_size": 3558544, "dll_source": "XeSS.SDK.1.0.zip"
    },
    {
      "version": "1.1.0.18", "version_number": 281479271677970, "internal_name": "",
      "internal_name_extra": "", "additional_label": "",
      "md5_hash": "C9FB6BB716A087FD537790BEBE710D4C", "zip_md5_hash": "F9D81641F23A0B0802EAA5C35C7825D0",
      "download_url": "https://dlss-swapper-downloads.beeradmoore.com/xess/xess_v1.1.0.18_C9FB6BB716A087FD537790BEBE710D4C.zip",
      "file_description": "XeSS SDK", "signed_datetime": "0001-01-01T00:00:00",
      "is_signature_valid": true, "is_dev_file": false, "file_size": 15275688,
      "zip_file_size": 7323839, "dll_source": "Forza Horizon 5"
    }
  ],
  "directstorage": [],
  "known_dlls": {}
}"#;

fn file_for(name: &str) -> RepositoryFile {
    *for_file(Some(name)).unwrap_or_else(|| panic!("{name} is not covered by the archive."))
}

#[test]
fn builds_are_read_out_of_the_live_manifest_shape() {
    let builds = parse_builds(REAL_MANIFEST_EXCERPT, &file_for("libxess.dll"));
    assert_eq!(builds.len(), 2);
    let forza = builds.iter().find(|b| b.version == "1.1.0.18").unwrap();
    assert_eq!(forza.file_name, "libxess.dll");
    assert_eq!(forza.provenance, "Forza Horizon 5");
    assert_eq!(forza.zip_md5, "F9D81641F23A0B0802EAA5C35C7825D0");
    assert_eq!(forza.dll_md5, "C9FB6BB716A087FD537790BEBE710D4C");
    assert_eq!(forza.zip_file_size, 7_323_839);
    assert!(forza.signature_valid && !forza.is_dev_file);
}

#[test]
fn the_version_keyed_on_is_the_one_read_off_a_real_file() {
    let re = regex::Regex::new(r"^\d+(\.\d+){3}$").unwrap();
    for b in parse_builds(REAL_MANIFEST_EXCERPT, &file_for("libxess.dll")) {
        assert!(re.is_match(&b.version), "{}", b.version);
    }
}

#[test]
fn a_dlss_record_with_no_label_falls_back_to_its_internal_name() {
    let builds = parse_builds(REAL_MANIFEST_EXCERPT, &file_for("nvngx_dlss.dll"));
    assert_eq!(builds.len(), 1);
    assert_eq!(builds[0].version, "310.9.1.0");
    assert_eq!(builds[0].label, "CL 39275453");
}

#[test]
fn an_empty_section_or_unknown_key_yields_nothing() {
    let f = |key| RepositoryFile {
        manifest_key: key,
        file_name: "x.dll",
        vendor: "V",
    };
    assert!(parse_builds(REAL_MANIFEST_EXCERPT, &f("directstorage")).is_empty());
    assert!(parse_builds(REAL_MANIFEST_EXCERPT, &f("not_a_key")).is_empty());
}

#[test]
fn a_record_missing_what_an_install_needs_is_skipped() {
    let json = r#"{ "xess": [
        { "version": "1.0.0.1", "zip_md5_hash": "AA", "download_url": "" },
        { "version": "1.0.0.2", "zip_md5_hash": "", "download_url": "https://example.invalid/a.zip" },
        { "version": "", "zip_md5_hash": "BB", "download_url": "https://example.invalid/b.zip" },
        { "version": "1.0.0.4", "zip_md5_hash": "CC", "download_url": "https://example.invalid/c.zip" } ] }"#;
    let builds = parse_builds(json, &file_for("libxess.dll"));
    assert_eq!(builds.len(), 1);
    assert_eq!(builds[0].version, "1.0.0.4");
}

#[test]
fn an_error_page_instead_of_the_index_yields_nothing() {
    for body in ["<html><body>404</body></html>", "[1,2,3]", ""] {
        assert!(
            parse_builds(body, &file_for("nvngx_dlss.dll")).is_empty(),
            "{body:?}"
        );
    }
}

#[test]
fn a_wrong_type_where_a_string_belongs_is_ignored_rather_than_throwing() {
    let json = r#"{ "xess": [ { "version": 42, "zip_md5_hash": "AA", "download_url": "https://example.invalid/a.zip",
                  "dll_source": null, "file_size": "big" } ] }"#;
    assert!(parse_builds(json, &file_for("libxess.dll")).is_empty());
}

#[test]
fn the_archive_covers_all_nine_files_with_distinct_keys() {
    assert_eq!(ALL.len(), 9);
    let mut keys: Vec<_> = ALL.iter().map(|f| f.manifest_key).collect();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), 9);
    let mut names: Vec<_> = ALL
        .iter()
        .map(|f| f.file_name.to_ascii_lowercase())
        .collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 9);
}

#[test]
fn the_archive_has_no_fsr4_and_must_not_pretend_otherwise() {
    assert!(!covers(Some("amdxcffx64.dll")));
    assert!(!covers(Some("amd_fidelityfx_upscaler_dx12.dll")));
}

#[test]
fn file_names_are_matched_case_insensitively() {
    assert!(covers(Some("NVNGX_DLSS.DLL")));
    assert!(covers(Some("LibXeSS_DX11.dll")));
    assert!(!covers(None));
}

#[test]
fn provenance_records_both_the_mirror_and_where_the_file_came_from() {
    let build = parse_builds(REAL_MANIFEST_EXCERPT, &file_for("libxess.dll"))
        .into_iter()
        .find(|b| b.version == "1.1.0.18")
        .unwrap();
    let label = source_label_for(&build);
    assert!(
        label.contains(SOURCE_NAME) && label.contains("Forza Horizon 5"),
        "{label}"
    );
}

#[test]
fn provenance_still_names_the_mirror_when_the_index_records_no_origin() {
    let json = r#"{ "xell": [ { "version": "1.0.0.1", "zip_md5_hash": "AA", "download_url": "https://example.invalid/a.zip" } ] }"#;
    let build = parse_builds(json, &file_for("libxell.dll")).remove(0);
    assert_eq!(
        source_label_for(&build),
        format!("from the {SOURCE_NAME} archive")
    );
}

#[test]
fn sizes_are_described_in_units_a_player_reads() {
    assert_eq!(describe_size(0), "");
    assert_eq!(describe_size(-1), "");
    assert_eq!(describe_size(2_406_675), "2.3 MB");
    assert_eq!(describe_size(50_000_000), "47.7 MB");
    assert_eq!(describe_size(12_288), "12 KB");
}

// ---- the cache and the network, against a local server ----------------------------

fn service(server: &TestServer, dir: &Path, enabled: bool) -> DllRepositoryService {
    let http = HttpClient::new(None).with_retry(RetryPolicy {
        max_retries: 0,
        backoff: vec![Duration::ZERO],
        attempt_timeout: Duration::from_secs(5),
    });
    DllRepositoryService::new(http, enabled)
        .with_cache_dir(dir.to_path_buf())
        .with_manifest_url(&server.url("/manifest.json"))
}

#[test]
fn the_index_is_fetched_once_cached_and_listed_newest_first() {
    let server = TestServer::start(|_| Reply::ok(REAL_MANIFEST_EXCERPT));
    let dir = tempfile::tempdir().unwrap();
    let svc = service(&server, dir.path(), true);
    let cancel = CancelToken::new();
    let list = svc.available("libxess.dll", &|_, v| v == "1.0.0.59", &cancel);
    assert_eq!(
        list.iter().map(|b| b.version.as_str()).collect::<Vec<_>>(),
        ["1.1.0.18", "1.0.0.59"]
    );
    assert!(!list[0].in_library && list[1].in_library);
    svc.available("nvngx_dlss.dll", &|_, _| false, &cancel);
    assert_eq!(server.requests().len(), 1);
    assert!(dir.path().join("manifest.json").exists());

    // A new service (a new session) reads the fresh disk copy: still one request.
    service(&server, dir.path(), true).warm(&cancel);
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn a_file_the_archive_does_not_cover_lists_nothing_without_a_request() {
    let server = TestServer::start(|_| Reply::ok(REAL_MANIFEST_EXCERPT));
    let dir = tempfile::tempdir().unwrap();
    let list = service(&server, dir.path(), true).available(
        "amdxcffx64.dll",
        &|_, _| false,
        &CancelToken::new(),
    );
    assert!(list.is_empty() && server.requests().is_empty());
}

#[test]
fn switched_off_it_never_connects() {
    let server = TestServer::start(|_| Reply::ok(REAL_MANIFEST_EXCERPT));
    let dir = tempfile::tempdir().unwrap();
    let svc = service(&server, dir.path(), false);
    assert!(
        svc.available("libxess.dll", &|_, _| false, &CancelToken::new())
            .is_empty()
    );
    let build = parse_builds(REAL_MANIFEST_EXCERPT, &file_for("libxess.dll")).remove(0);
    let r = svc.download(&build, None, &CancelToken::new(), |_| Ok(()));
    assert!(matches!(r, Err(NetError::Disabled)));
    assert!(server.requests().is_empty());
}

#[test]
fn a_stale_index_is_used_when_the_network_is_down() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("manifest.json");
    fs::write(&path, REAL_MANIFEST_EXCERPT).unwrap();
    let old = SystemTime::now() - Duration::from_secs(3 * 24 * 3600);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let server = TestServer::start(|_| Reply::status(500));
    let list = service(&server, dir.path(), true).available(
        "libxess.dll",
        &|_, _| false,
        &CancelToken::new(),
    );
    assert_eq!(list.len(), 2);
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn an_error_page_served_with_200_does_not_replace_a_good_cache() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("manifest.json");
    fs::write(&path, REAL_MANIFEST_EXCERPT).unwrap();
    let old = SystemTime::now() - Duration::from_secs(3 * 24 * 3600);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let server = TestServer::start(|_| Reply::ok("<html>captive portal</html>"));
    let list = service(&server, dir.path(), true).available(
        "libxess.dll",
        &|_, _| false,
        &CancelToken::new(),
    );
    assert_eq!(list.len(), 2);
    assert_eq!(fs::read_to_string(&path).unwrap(), REAL_MANIFEST_EXCERPT);
}

#[test]
fn no_index_anywhere_is_an_empty_list_not_an_error() {
    let server = TestServer::start(|_| Reply::status(500));
    let dir = tempfile::tempdir().unwrap();
    assert!(
        service(&server, dir.path(), true)
            .available("libxess.dll", &|_, _| false, &CancelToken::new())
            .is_empty()
    );
}

#[test]
fn the_cached_index_lives_under_the_apps_cache_and_can_be_deleted() {
    let _scope = crate::paths::ScopedAppData::new();
    assert!(DllRepositoryService::default_root().starts_with(crate::paths::cache()));
    let server = TestServer::start(|_| Reply::ok("{}"));
    let svc =
        DllRepositoryService::new(HttpClient::new(None), true).with_manifest_url(&server.url("/m"));
    fs::create_dir_all(svc.root()).unwrap();
    let index = svc.root().join("manifest.json");
    fs::write(&index, "{}").unwrap();
    svc.forget_cached_index();
    assert!(!index.exists());
}

#[test]
fn forgetting_an_index_that_is_not_there_is_not_an_error() {
    let server = TestServer::start(|_| Reply::ok("{}"));
    let dir = tempfile::tempdir().unwrap();
    let svc = service(&server, dir.path(), true);
    svc.forget_cached_index();
    svc.forget_cached_index();
}

// ---- downloading -------------------------------------------------------------------

fn zip_with(name: &str, data: &[u8]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut buf);
    zip.start_file(
        name,
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )
    .unwrap();
    zip.write_all(data).unwrap();
    zip.finish().unwrap();
    buf.into_inner()
}

fn md5_hex(data: &[u8]) -> String {
    hex::encode_upper(Md5::digest(data))
}

fn build_for(server: &TestServer, zip: &[u8], dll: &[u8]) -> RepositoryBuild {
    RepositoryBuild {
        file_name: "libxess.dll".into(),
        version: "1.1.0.18".into(),
        label: String::new(),
        provenance: String::new(),
        download_url: server.url("/xess.zip"),
        zip_md5: md5_hex(zip),
        dll_md5: md5_hex(dll),
        file_size: dll.len() as i64,
        zip_file_size: zip.len() as i64,
        is_dev_file: false,
        signature_valid: true,
        in_library: false,
    }
}

#[test]
fn a_good_download_is_verified_extracted_and_handed_to_the_importer() {
    let zip = zip_with("bin/LibXeSS.dll", b"the dll");
    let z2 = zip.clone();
    let server = TestServer::start(move |_| Reply::ok(z2.clone()));
    let dir = tempfile::tempdir().unwrap();
    let build = build_for(&server, &zip, b"the dll");
    let mut seen = 0.0;
    let mut cb = |t: Transfer| seen = t.fraction();
    let got = service(&server, dir.path(), true)
        .download(&build, Some(&mut cb), &CancelToken::new(), |p| {
            Ok(fs::read(p).unwrap())
        })
        .unwrap();
    assert_eq!(got, b"the dll");
    assert!((seen - 1.0).abs() < 1e-9);
}

#[test]
fn a_wrong_zip_hash_stops_before_anything_is_opened() {
    let zip = zip_with("libxess.dll", b"the dll");
    let z2 = zip.clone();
    let server = TestServer::start(move |_| Reply::ok(z2.clone()));
    let dir = tempfile::tempdir().unwrap();
    let mut build = build_for(&server, &zip, b"the dll");
    build.zip_md5 = "00".repeat(16);
    let called = std::cell::Cell::new(false);
    let err = service(&server, dir.path(), true)
        .download(&build, None, &CancelToken::new(), |_| {
            called.set(true);
            Ok(())
        })
        .unwrap_err();
    assert!(matches!(err, NetError::HashMismatch(_)));
    assert!(
        err.to_string().contains("archive does not match")
            && err.to_string().contains("Nothing was added.")
    );
    assert!(!called.get());
}

#[test]
fn a_wrong_dll_hash_is_refused_before_import() {
    let zip = zip_with("libxess.dll", b"the dll");
    let z2 = zip.clone();
    let server = TestServer::start(move |_| Reply::ok(z2.clone()));
    let dir = tempfile::tempdir().unwrap();
    let mut build = build_for(&server, &zip, b"the dll");
    build.dll_md5 = "11".repeat(16);
    let err = service(&server, dir.path(), true)
        .download(&build, None, &CancelToken::new(), |_| Ok(()))
        .unwrap_err();
    assert!(
        err.to_string().contains("libxess.dll inside the archive"),
        "{err}"
    );
}

#[test]
fn an_empty_dll_hash_in_the_index_skips_that_gate() {
    let zip = zip_with("libxess.dll", b"the dll");
    let z2 = zip.clone();
    let server = TestServer::start(move |_| Reply::ok(z2.clone()));
    let dir = tempfile::tempdir().unwrap();
    let mut build = build_for(&server, &zip, b"the dll");
    build.dll_md5.clear();
    service(&server, dir.path(), true)
        .download(&build, None, &CancelToken::new(), |_| Ok(()))
        .unwrap();
}

#[test]
fn an_archive_without_the_file_says_what_it_holds() {
    let zip = zip_with("something_else.dll", b"x");
    let z2 = zip.clone();
    let server = TestServer::start(move |_| Reply::ok(z2.clone()));
    let dir = tempfile::tempdir().unwrap();
    let build = build_for(&server, &zip, b"x");
    let err = service(&server, dir.path(), true)
        .download(&build, None, &CancelToken::new(), |_| Ok(()))
        .unwrap_err();
    let text = err.to_string();
    assert!(
        text.contains("does not contain libxess.dll") && text.contains("something_else.dll"),
        "{text}"
    );
}

#[test]
fn an_importer_refusal_propagates() {
    let zip = zip_with("libxess.dll", b"x");
    let z2 = zip.clone();
    let server = TestServer::start(move |_| Reply::ok(z2.clone()));
    let dir = tempfile::tempdir().unwrap();
    let build = build_for(&server, &zip, b"x");
    let err = service(&server, dir.path(), true)
        .download(&build, None, &CancelToken::new(), |_| -> Result<()> {
            Err(NetError::Other("not a 64-bit Windows DLL".into()))
        })
        .unwrap_err();
    assert_eq!(err.to_string(), "not a 64-bit Windows DLL");
}
