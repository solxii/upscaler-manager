// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
use super::*;
use crate::net::client::{HttpClient, RetryPolicy};
use crate::net::test_server::{Reply, TestServer};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::sync::Mutex;
use std::time::Duration;

fn payload_dir(names: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for n in names {
        fs::write(dir.path().join(n), "x").unwrap();
    }
    dir
}

#[test]
fn a_payload_keeping_the_same_name_is_recognised() {
    let d = payload_dir(&["UpscalerManager", "update.sh", "config.json", "VERSION"]);
    assert_eq!(
        find_payload_executable_name(d.path(), "UpscalerManager").as_deref(),
        Some("UpscalerManager")
    );
}

#[test]
fn a_renamed_payload_is_found_by_elimination() {
    let d = payload_dir(&[
        "UpscalerManager",
        "update.sh",
        "update.ps1",
        "config.json",
        "VERSION",
    ]);
    assert_eq!(
        find_payload_executable_name(d.path(), "PreviousName").as_deref(),
        Some("UpscalerManager")
    );
}

#[test]
fn loose_native_libraries_are_not_mistaken_for_the_app() {
    let d = payload_dir(&[
        "UpscalerManager",
        "libSkiaSharp.so",
        "libHarfBuzzSharp.so",
        "update.sh",
        "config.json",
        "VERSION",
        "README.md",
    ]);
    assert_eq!(
        find_payload_executable_name(d.path(), "PreviousName").as_deref(),
        Some("UpscalerManager")
    );
}

#[test]
fn the_windows_executable_is_found() {
    let d = payload_dir(&[
        "UpscalerManager.exe",
        "update.ps1",
        "config.json",
        "VERSION",
    ]);
    assert_eq!(
        find_payload_executable_name(d.path(), "PreviousName.exe").as_deref(),
        Some("UpscalerManager.exe")
    );
}

#[test]
fn an_ambiguous_payload_is_not_guessed_at() {
    let d = payload_dir(&["UpscalerManager", "SomethingElse", "update.sh"]);
    assert_eq!(find_payload_executable_name(d.path(), "PreviousName"), None);
}

#[test]
fn normalize_version_strips_prefix_and_build_metadata() {
    for (raw, want) in [
        ("v0.6.0", "0.6.0"),
        ("0.6.0", "0.6.0"),
        ("0.6.0+abc123", "0.6.0"),
        ("v0.6.0+build.5", "0.6.0"),
        ("  v1.2.3 ", "1.2.3"),
    ] {
        assert_eq!(normalize_version(Some(raw)).as_deref(), Some(want), "{raw}");
    }
}

#[test]
fn normalize_version_blank_is_none() {
    for raw in [None, Some(""), Some("   ")] {
        assert_eq!(normalize_version(raw), None);
    }
}

#[test]
fn is_newer_compares_versions() {
    for (cur, lat, want) in [
        ("0.5.0", "0.6.0", true),
        ("0.6.0", "0.6.0", false),
        ("0.6.1", "0.6.0", false),
        ("0.6.0", "v0.7.0", true),
        ("0.9.9", "1.0.0", true),
        ("0.6.0+abc", "0.6.0", false),
        ("0.36.0-test.4", "0.35.2", false),
        ("0.36.0-test.4", "0.36.0", true),
        ("0.35.2", "0.36.0-test.4", true),
    ] {
        assert_eq!(is_newer(Some(cur), Some(lat)), want, "{cur} -> {lat}");
    }
}

#[test]
fn is_newer_with_a_missing_side_is_false() {
    assert!(!is_newer(Some("0.6.0"), None));
    assert!(!is_newer(None, Some("0.6.0")));
}

#[test]
fn is_newer_unparseable_versions_fall_back_to_inequality() {
    assert!(is_newer(Some("nightly-a"), Some("nightly-b")));
    assert!(!is_newer(Some("nightly-a"), Some("nightly-a")));
}

#[test]
fn select_asset_url_matches_rid_by_suffix() {
    for (name, rid, ok) in [
        ("UpscalerManager-0.9.0-linux-x64.zip", "linux-x64", true),
        ("UpscalerManager-0.9.0-win-x64.zip", "win-x64", true),
        ("UpscalerManager-0.9.0-osx-arm64.zip", "osx-arm64", true),
        ("UpscalerManager-0.9.0-linux-x64.zip", "win-x64", false),
        ("UpscalerManager-0.9.0-osx-x64.zip", "osx-arm64", false),
    ] {
        let got = select_asset_url([(name, "https://example/dl")], rid);
        assert_eq!(got, ok.then_some("https://example/dl"), "{name} {rid}");
    }
}

#[test]
fn select_asset_url_picks_the_matching_rid_among_many() {
    let assets = [
        ("UpscalerManager-0.9.0-win-x64.zip", "u-win"),
        ("UpscalerManager-0.9.0-linux-x64.zip", "u-linux"),
        ("UpscalerManager-0.9.0-osx-arm64.zip", "u-mac"),
    ];
    assert_eq!(select_asset_url(assets, "linux-x64"), Some("u-linux"));
}

#[test]
fn current_rid_has_os_and_arch() {
    let rid = current_rid();
    assert!(
        regex::Regex::new("^(win|linux|osx)-")
            .unwrap()
            .is_match(&rid),
        "{rid}"
    );
}

#[test]
fn self_update_command_linux_runs_the_shell_script_with_wait_relaunch_force() {
    let (file, args) = build_self_update_command(Path::new("/opt/osm"), 1234, false);
    assert_eq!(file, "/bin/sh");
    for want in ["update.sh", "--wait-pid 1234", "--relaunch", "--force"] {
        assert!(args.contains(want), "{args}");
    }
}

#[test]
fn self_update_command_windows_runs_powershell_with_wait_relaunch_force() {
    let (file, args) = build_self_update_command(Path::new("C:\\osm"), 4321, true);
    assert_eq!(file, "powershell");
    for want in [
        "update.ps1",
        "-WaitPid 4321",
        "-Relaunch",
        "-Force",
        "-ExecutionPolicy Bypass",
    ] {
        assert!(args.contains(want), "{args}");
    }
}

#[test]
fn the_check_is_skipped_without_a_connection_when_switched_off() {
    let server = TestServer::start(|_| Reply::ok(r#"{"tag_name":"v999.0.0"}"#));
    let svc = service(&server);
    let cfg = AppConfiguration {
        check_app_updates: false,
        ..Default::default()
    };
    assert!(svc.check_if_enabled(&cfg).is_none());
    assert!(server.requests().is_empty());
    let on = svc.check_if_enabled(&AppConfiguration::default()).unwrap();
    assert!(on.update_available);
}

fn service(server: &TestServer) -> AppUpdateService {
    let http = HttpClient::new(None).with_retry(RetryPolicy {
        max_retries: 0,
        backoff: vec![Duration::ZERO],
        attempt_timeout: Duration::from_secs(5),
    });
    AppUpdateService::new(
        RepositoryConfig::new("solxii", "upscaler-manager"),
        GitHubClient::new(http).with_base(&server.url("")),
    )
}

#[test]
fn check_reads_the_latest_tag_from_the_repository() {
    let server = TestServer::start(|_| Reply::ok(r#"{"tag_name":"v999.1.0"}"#));
    let check = service(&server).check();
    assert_eq!(check.latest_version.as_deref(), Some("999.1.0"));
    assert!(check.update_available);
    assert_eq!(
        server.requests()[0].target,
        "/repos/solxii/upscaler-manager/releases/latest"
    );
}

#[test]
fn check_never_fails_it_reports_no_update() {
    for status in [404u16, 403, 500] {
        let server = TestServer::start(move |_| Reply::status(status));
        let check = service(&server).check();
        assert!(
            !check.update_available && check.latest_version.is_none(),
            "{status}"
        );
    }
    let blank = AppUpdateService::new(
        RepositoryConfig::default(),
        GitHubClient::new(HttpClient::new(None)).with_base("http://127.0.0.1:1"),
    );
    assert!(!blank.check().update_available);
}

#[test]
fn a_current_or_older_release_is_not_an_update() {
    let server = TestServer::start(|_| Reply::ok(r#"{"tag_name":"v0.0.1"}"#));
    assert!(!service(&server).check().update_available);
}

#[test]
fn the_releases_page_is_built_from_the_repository() {
    let server = TestServer::start(|_| Reply::ok("{}"));
    assert_eq!(
        service(&server).releases_page_url(),
        "https://github.com/solxii/upscaler-manager/releases"
    );
}

// ---- the full in-process update, against a local server -------------------------

struct FakeHost {
    exe: PathBuf,
    restarted: Mutex<Option<(PathBuf, Vec<String>)>>,
}

impl SelfUpdateHost for FakeHost {
    fn current_exe(&self) -> Option<PathBuf> {
        Some(self.exe.clone())
    }
    fn launch_args(&self) -> Vec<String> {
        vec!["--gamescope".into(), UPDATED_MARKER.into()]
    }
    fn restart(&self, exe: &Path, args: &[String]) -> std::result::Result<(), String> {
        *self.restarted.lock().unwrap() = Some((exe.to_path_buf(), args.to_vec()));
        Ok(())
    }
}

fn package(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut buf);
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (n, d) in files {
        zip.start_file(*n, opts).unwrap();
        zip.write_all(d).unwrap();
    }
    zip.finish().unwrap();
    buf.into_inner()
}

fn update_server(zip: Vec<u8>, digest: Option<String>) -> TestServer {
    let name = format!("UpscalerManager-1.0.0-{}.zip", current_rid());
    TestServer::start(move |req| {
        if req.target.ends_with("/releases/latest") {
            // The asset URL needs the server's own port, which the Host header gives.
            let host = req.header("host").unwrap_or("127.0.0.1");
            let digest = digest
                .as_ref()
                .map(|d| format!(r#","digest":"sha256:{d}""#))
                .unwrap_or_default();
            Reply::ok(format!(
                r#"{{"tag_name":"v1.0.0","assets":[{{"name":"{name}","browser_download_url":"http://{host}/asset.zip","size":{}{digest}}}]}}"#,
                zip.len()
            ))
        } else {
            Reply::ok(zip.clone())
        }
    })
}

#[test]
fn the_update_swaps_files_and_restarts_with_the_marker_once() {
    let zip = package(&[
        ("UpscalerManager", b"new binary"),
        ("assets/icon.png", b"png"),
        ("VERSION", b"1.0.0"),
    ]);
    let digest = hex::encode(Sha256::digest(&zip));
    let server = update_server(zip, Some(digest));
    let install = tempfile::tempdir().unwrap();
    fs::write(install.path().join("UpscalerManager"), "old binary").unwrap();
    fs::write(install.path().join("config.json"), "keep me").unwrap();
    let host = FakeHost {
        exe: install.path().join("UpscalerManager"),
        restarted: Mutex::new(None),
    };

    let mut messages = Vec::new();
    service(&server)
        .run_in_process_update(
            &host,
            &mut |m| messages.push(m.to_string()),
            &CancelToken::new(),
        )
        .unwrap();

    assert_eq!(
        fs::read(install.path().join("UpscalerManager")).unwrap(),
        b"new binary"
    );
    assert_eq!(
        fs::read(install.path().join("assets/icon.png")).unwrap(),
        b"png"
    );
    assert_eq!(
        fs::read(install.path().join("config.json")).unwrap(),
        b"keep me"
    );
    assert!(!install.path().join(".osm-update").exists());
    let (exe, args) = host.restarted.lock().unwrap().clone().unwrap();
    assert_eq!(exe, install.path().join("UpscalerManager"));
    assert_eq!(
        args,
        vec!["--gamescope".to_string(), UPDATED_MARKER.to_string()]
    );
    assert_eq!(
        messages.first().map(String::as_str),
        Some("Finding the latest release...")
    );
    assert_eq!(messages.last().map(String::as_str), Some("Restarting..."));
}

#[test]
fn a_renamed_application_is_installed_and_the_old_one_removed() {
    let zip = package(&[("NewName", b"new binary"), ("update.sh", b"#!/bin/sh")]);
    let server = update_server(zip, None);
    let install = tempfile::tempdir().unwrap();
    fs::write(install.path().join("OldName"), "old").unwrap();
    let host = FakeHost {
        exe: install.path().join("OldName"),
        restarted: Mutex::new(None),
    };
    service(&server)
        .run_in_process_update(&host, &mut |_| {}, &CancelToken::new())
        .unwrap();
    assert!(!install.path().join("OldName").exists());
    assert_eq!(
        host.restarted.lock().unwrap().clone().unwrap().0,
        install.path().join("NewName")
    );
}

#[test]
fn a_package_that_does_not_match_its_recorded_hash_changes_nothing() {
    let zip = package(&[("UpscalerManager", b"tampered")]);
    let server = update_server(zip, Some("00".repeat(32)));
    let install = tempfile::tempdir().unwrap();
    fs::write(install.path().join("UpscalerManager"), "old binary").unwrap();
    let host = FakeHost {
        exe: install.path().join("UpscalerManager"),
        restarted: Mutex::new(None),
    };
    let err = service(&server)
        .run_in_process_update(&host, &mut |_| {}, &CancelToken::new())
        .unwrap_err();
    assert!(err.starts_with("Update failed:"), "{err}");
    assert_eq!(
        fs::read(install.path().join("UpscalerManager")).unwrap(),
        b"old binary"
    );
    assert!(host.restarted.lock().unwrap().is_none());
    assert!(!install.path().join(".osm-update").exists());
}

#[test]
fn a_package_without_the_application_is_refused() {
    let zip = package(&[("notes.txt", b"hi"), ("a", b"1"), ("b", b"2")]);
    let server = update_server(zip, None);
    let install = tempfile::tempdir().unwrap();
    fs::write(install.path().join("UpscalerManager"), "old binary").unwrap();
    let host = FakeHost {
        exe: install.path().join("UpscalerManager"),
        restarted: Mutex::new(None),
    };
    let err = service(&server)
        .run_in_process_update(&host, &mut |_| {}, &CancelToken::new())
        .unwrap_err();
    assert_eq!(err, "The update package does not contain the application.");
    assert_eq!(
        fs::read(install.path().join("UpscalerManager")).unwrap(),
        b"old binary"
    );
}

#[test]
fn a_package_with_a_path_traversal_entry_is_refused() {
    let zip = package(&[("UpscalerManager", b"x"), ("../escaped", b"x")]);
    let server = update_server(zip, None);
    let install = tempfile::tempdir().unwrap();
    let inner = install.path().join("app");
    fs::create_dir(&inner).unwrap();
    fs::write(inner.join("UpscalerManager"), "old").unwrap();
    let host = FakeHost {
        exe: inner.join("UpscalerManager"),
        restarted: Mutex::new(None),
    };
    assert!(
        service(&server)
            .run_in_process_update(&host, &mut |_| {}, &CancelToken::new())
            .is_err()
    );
    assert!(!install.path().join("escaped").exists());
    assert!(!inner.join("escaped").exists());
}

#[test]
fn no_asset_for_this_platform_is_reported() {
    let server = TestServer::start(|_| {
        Reply::ok(
            r#"{"tag_name":"v1.0.0","assets":[{"name":"x-other-os.zip","browser_download_url":"http://x/y.zip"}]}"#,
        )
    });
    let install = tempfile::tempdir().unwrap();
    fs::write(install.path().join("UpscalerManager"), "old").unwrap();
    let host = FakeHost {
        exe: install.path().join("UpscalerManager"),
        restarted: Mutex::new(None),
    };
    let err = service(&server)
        .run_in_process_update(&host, &mut |_| {}, &CancelToken::new())
        .unwrap_err();
    assert_eq!(err, "No download was found for this platform.");
}

#[test]
fn a_failed_restart_says_the_app_is_already_updated() {
    struct Failing(PathBuf);
    impl SelfUpdateHost for Failing {
        fn current_exe(&self) -> Option<PathBuf> {
            Some(self.0.clone())
        }
        fn launch_args(&self) -> Vec<String> {
            vec![]
        }
        fn restart(&self, _: &Path, _: &[String]) -> std::result::Result<(), String> {
            Err("errno 13".into())
        }
    }
    let server = update_server(package(&[("UpscalerManager", b"new")]), None);
    let install = tempfile::tempdir().unwrap();
    fs::write(install.path().join("UpscalerManager"), "old").unwrap();
    let err = service(&server)
        .run_in_process_update(
            &Failing(install.path().join("UpscalerManager")),
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(
        err.contains("errno 13") && err.contains("already updated"),
        "{err}"
    );
}

// ---- update channels -------------------------------------------------------------

fn release(tag: &str, prerelease: bool, draft: bool) -> Release {
    Release {
        tag_name: Some(tag.to_string()),
        prerelease,
        draft,
        assets: Vec::new(),
    }
}

fn tags_picked(current: &str, releases: &[Release]) -> Option<String> {
    pick_testing_update(current, releases).and_then(|r| r.tag_name.clone())
}

#[test]
fn testing_builds_sit_below_their_release_and_order_by_run_number() {
    for (cur, lat, want) in [
        ("0.37.0-test.212", "0.37.0-test.213", true),
        ("0.37.0-test.213", "0.37.0-test.212", false),
        ("0.37.0-test.9", "0.37.0-test.10", true),
        ("0.37.0-test.212", "0.37.0", true),
        ("0.37.0", "0.37.0-test.213", false),
        ("0.36.0", "0.37.0-test.1", true),
        ("0.37.0-test.1", "0.36.9", false),
        ("0.37.0-test.212", "0.37.0-test.212", false),
        ("0.37.0-test.212", "v0.37.1-test.1", true),
    ] {
        assert_eq!(is_newer_build(Some(cur), Some(lat)), want, "{cur} -> {lat}");
    }
}

#[test]
fn the_testing_channel_offers_the_newest_of_releases_and_testing_builds() {
    let list = [
        release("v0.37.0-test.212", true, false),
        release("v0.36.0", false, false),
        release("v0.37.0-test.210", true, false),
        release("v0.35.2", false, false),
    ];
    assert_eq!(
        tags_picked("0.36.0", &list).as_deref(),
        Some("v0.37.0-test.212")
    );
    assert_eq!(
        tags_picked("0.37.0-test.210", &list).as_deref(),
        Some("v0.37.0-test.212")
    );
    assert_eq!(tags_picked("0.37.0-test.212", &list), None);
}

#[test]
fn the_release_a_testing_build_became_is_offered_over_it() {
    let list = [
        release("v0.37.0", false, false),
        release("v0.37.0-test.212", true, false),
    ];
    assert_eq!(
        tags_picked("0.37.0-test.212", &list).as_deref(),
        Some("v0.37.0")
    );
    assert_eq!(tags_picked("0.37.0", &list), None);
}

#[test]
fn drafts_and_unplaceable_tags_are_never_offered() {
    let list = [
        release("v9.0.0", false, true),
        release("v8.0.0-test.1", true, true),
        release("nightly", true, false),
        release("v7.0.0-rc.1", true, false),
        release("v0.36.0", false, false),
    ];
    assert_eq!(tags_picked("0.35.0", &list).as_deref(), Some("v0.36.0"));
    assert_eq!(tags_picked("0.36.0", &list), None);
    assert_eq!(tags_picked("0.36.0", &[]), None);
}

#[test]
fn only_testing_builds_are_flagged_as_testing() {
    assert!(is_testing_version("0.37.0-test.212"));
    assert!(!is_testing_version("0.37.0"));
    assert!(!is_testing_version("nightly"));
}

fn channel_server() -> TestServer {
    TestServer::start(|req| {
        if req.target.contains("/releases/latest") {
            Reply::ok(r#"{"tag_name":"v0.0.5"}"#)
        } else {
            // The testing build carries a package for this platform, and an older one with
            // none for any platform is passed over.
            Reply::ok(format!(
                r#"[{{"tag_name":"v999.0.0-test.8","prerelease":true,"assets":[]}},
                    {{"tag_name":"v999.0.0-test.7","prerelease":true,"assets":[
                      {{"name":"UpscalerManager-999.0.0-test.7-{rid}.zip",
                        "browser_download_url":"https://example.invalid/a.zip"}}]}},
                    {{"tag_name":"v0.0.5","prerelease":false}}]"#,
                rid = current_rid()
            ))
        }
    })
}

#[test]
fn the_stable_channel_reads_only_the_latest_release() {
    let server = channel_server();
    let check = service(&server).check();
    assert_eq!(check.latest_version.as_deref(), Some("0.0.5"));
    assert!(!check.latest_is_testing);
    assert_eq!(server.requests().len(), 1);
    assert!(server.requests()[0].target.ends_with("/releases/latest"));
}

#[test]
fn the_stable_channel_never_offers_a_testing_build() {
    let server = TestServer::start(|_| Reply::ok(r#"{"tag_name":"v999.0.0-test.3"}"#));
    let check = service(&server).check();
    assert!(!check.update_available && !check.latest_is_testing);
}

#[test]
fn the_testing_channel_offers_and_flags_a_testing_build() {
    let server = channel_server();
    let check = service(&server)
        .with_channel(UpdateChannel::Testing)
        .check();
    assert_eq!(check.latest_version.as_deref(), Some("999.0.0-test.7"));
    assert!(check.update_available && check.latest_is_testing);
    assert!(server.requests()[0].target.contains("/releases?"));
}

#[test]
fn the_update_channel_reads_from_config_and_defaults_to_stable() {
    let old: AppConfiguration = serde_json::from_str(r#"{"Language":"en"}"#).unwrap();
    assert_eq!(old.update_channel, UpdateChannel::Stable);
    for (json, want) in [
        (r#"{"UpdateChannel":"Testing"}"#, UpdateChannel::Testing),
        (r#"{"UpdateChannel":"Stable"}"#, UpdateChannel::Stable),
        (r#"{"UpdateChannel":"Nightly"}"#, UpdateChannel::Stable),
        (r#"{"UpdateChannel":7}"#, UpdateChannel::Stable),
        (r#"{"UpdateChannel":null}"#, UpdateChannel::Stable),
    ] {
        let c: AppConfiguration = serde_json::from_str(json).unwrap();
        assert_eq!(c.update_channel, want, "{json}");
    }
    let mut c = AppConfiguration::default();
    assert!(
        serde_json::to_value(&c)
            .unwrap()
            .get("UpdateChannel")
            .is_none()
    );
    c.update_channel = UpdateChannel::Testing;
    assert_eq!(
        serde_json::to_value(&c).unwrap()["UpdateChannel"],
        "Testing"
    );
}

#[test]
fn testing_builds_are_the_next_patch_so_they_follow_the_release_they_come_after() {
    let list = [
        release("v0.37.1-test.215", true, false),
        release("v0.37.0", false, false),
    ];
    // On 0.37.0 the Testing channel offers the newer testing build.
    assert_eq!(
        tags_picked("0.37.0", &list).as_deref(),
        Some("v0.37.1-test.215")
    );
    // On that build, Stable does not offer 0.37.0 (older), but does offer 0.37.1 and 0.38.0.
    assert!(!is_newer_build(Some("0.37.1-test.215"), Some("0.37.0")));
    assert!(is_newer_build(Some("0.37.1-test.215"), Some("0.37.1")));
    assert!(is_newer_build(Some("0.37.1-test.215"), Some("0.38.0")));
}

#[test]
fn testing_builds_without_a_package_for_this_platform_are_passed_over() {
    let with = |tag: &str, names: &[&str]| Release {
        assets: names
            .iter()
            .map(|n| crate::net::github::Asset {
                name: (*n).to_string(),
                browser_download_url: format!("https://example.invalid/{n}"),
                size: None,
                digest: None,
            })
            .collect(),
        ..release(tag, true, false)
    };
    let linux_only = with(
        "v0.37.1-test.220",
        &["UpscalerManager-0.37.1-test.220-linux-x64.zip"],
    );
    assert!(!is_untestable_here(&linux_only, "linux-x64"));
    assert!(is_untestable_here(&linux_only, "win-x64"));
    // A release always counts, whatever it carries.
    assert!(!is_untestable_here(
        &release("v0.37.1", false, false),
        "win-x64"
    ));
}
