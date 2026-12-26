// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The component manager against a local server (no test touches the internet).

use super::*;
use crate::components::FasterFsr4Kind;
use crate::models::{AppConfiguration, RepositoryConfig};
use crate::net::client::RetryPolicy;
use crate::net::download::Transfer;
use crate::net::test_server::{Reply, Request, TestServer};
use crate::net::{CancelToken, GitHubClient, HttpClient, NetError, VersionUnavailable};
use crate::pe::test_data::{TEST_AMD64, TEST_I386, build_pe};
use std::cell::Cell;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

thread_local! {
    static NOW: Cell<i64> = const { Cell::new(1_800_000_000) };
}

fn fake_now() -> i64 {
    NOW.with(Cell::get)
}

fn advance_minutes(m: i64) {
    NOW.with(|n| n.set(n.get() + m * 60));
}

fn zip_of(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut buf);
        let o = zip::write::SimpleFileOptions::default();
        for (n, b) in entries {
            w.start_file(*n, o).unwrap();
            w.write_all(b).unwrap();
        }
        w.finish().unwrap();
    }
    buf.into_inner()
}

fn config() -> AppConfiguration {
    AppConfiguration {
        source_opti_scaler_extras: true,
        opti_scaler: RepositoryConfig::new("o", "OptiScaler"),
        opti_scaler_betas: RepositoryConfig::new("o", "Betas"),
        opti_scaler_nightly: RepositoryConfig::new("o", "Nightly"),
        opti_scaler_extras: RepositoryConfig::new("o", "Extras"),
        fakenvapi: RepositoryConfig::new("o", "fake"),
        nukem_fg: RepositoryConfig::new("o", "nukem"),
        opti_patcher: RepositoryConfig::new("o", "patcher"),
        ..Default::default()
    }
}

struct Fx {
    tmp: tempfile::TempDir,
    mgr: ComponentManager,
}

fn http() -> HttpClient {
    HttpClient::new(None).with_retry(RetryPolicy {
        max_retries: 0,
        backoff: vec![Duration::ZERO],
        attempt_timeout: Duration::from_secs(5),
    })
}

fn fx_at(base: &str, cfg: AppConfiguration) -> Fx {
    let tmp = tempfile::tempdir().unwrap();
    let http = http();
    let github = GitHubClient::new(http.clone()).with_base(base);
    let mgr = ComponentManager::with_parts(
        tmp.path().join("root"),
        tmp.path().join("root").join("Cache"),
        cfg,
        http,
        github,
    )
    .with_timing(
        fake_now,
        Duration::ZERO,
        vec![Duration::ZERO, Duration::ZERO],
    );
    Fx { tmp, mgr }
}

fn fx(server: &TestServer, cfg: AppConfiguration) -> Fx {
    fx_at(&server.url(""), cfg)
}

fn json_reply(body: &str) -> Reply {
    Reply::ok(body).header("Content-Type", "application/json")
}

/// A GitHub that knows every list and counts the calls.
fn github(
    server_url: Arc<std::sync::OnceLock<String>>,
    calls: Arc<AtomicUsize>,
) -> impl Fn(&Request) -> Reply {
    move |r: &Request| {
        calls.fetch_add(1, Ordering::SeqCst);
        let base = server_url.get().cloned().unwrap_or_default();
        let t = r.target.as_str();
        let rel = |tag: &str, pre: bool, asset: &str| {
            format!(
                r#"{{"tag_name":"{tag}","prerelease":{pre},"zipball_url":"{base}/zip/{tag}","assets":[{{"name":"{asset}","browser_download_url":"{base}/dl/{asset}"}}]}}"#
            )
        };
        match t {
            "/repos/o/OptiScaler/releases?per_page=30" => json_reply(&format!(
                "[{},{}]",
                rel("v0.9.4", false, "Opti-0.9.4.7z"),
                rel("v0.9.3", false, "Opti-0.9.3.zip")
            )),
            "/repos/o/Betas/releases?per_page=30" => {
                json_reply(&format!("[{}]", rel("v0.9.5-pre1", true, "Beta.zip")))
            }
            "/repos/o/Nightly/releases?per_page=30" => {
                json_reply(&format!("[{}]", rel("nightly-20260101", true, "N.zip")))
            }
            "/repos/o/Extras/releases?per_page=30" => {
                json_reply(&format!("[{}]", rel("v4.0.2d", false, "extras.zip")))
            }
            "/repos/o/fake/releases?per_page=30" => {
                json_reply(&format!("[{}]", rel("v1.3.4", false, "fake.zip")))
            }
            "/repos/o/patcher/releases?per_page=30" => {
                json_reply(&format!("[{}]", rel("rolling", false, "OptiPatcher.asi")))
            }
            "/repos/o/nukem/releases/latest" => json_reply(r#"{"tag_name":"v0.1.2"}"#),
            _ => Reply::status(404),
        }
    }
}

fn github_server() -> (TestServer, Arc<AtomicUsize>) {
    let url = Arc::new(std::sync::OnceLock::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let s = TestServer::start(github(url.clone(), calls.clone()));
    url.set(s.url("")).unwrap();
    (s, calls)
}

// -- Listing and the cooldown ---------------------------------------------------------

#[test]
fn a_check_lists_every_component_and_keeps_the_caches() {
    let (server, calls) = github_server();
    let mut f = fx(&server, config());
    f.mgr.check_for_updates(false, &CancelToken::new()).unwrap();

    assert_eq!(
        f.mgr.optiscaler_available_versions(),
        ["0.9.4", "0.9.3", "0.9.5-pre1", "nightly-20260101"]
    );
    assert_eq!(f.mgr.latest_stable_version(), Some("0.9.4"));
    assert_eq!(f.mgr.latest_beta_version(), Some("0.9.5-pre1"));
    assert!(f.mgr.is_beta("0.9.5-PRE1") && f.mgr.is_nightly("nightly-20260101"));
    assert_eq!(f.mgr.extras_available_versions(), ["4.0.2d"]);
    assert_eq!(f.mgr.latest_fakenvapi_version(), Some("1.3.4"));
    assert_eq!(f.mgr.latest_optipatcher_version(), Some("rolling"));
    assert_eq!(f.mgr.latest_nukem_fg_version(), Some("0.1.2"));
    assert!(f.mgr.is_optiscaler_update_available());
    assert_eq!(calls.load(Ordering::SeqCst), 7);

    // The cache files are there and the check time is recorded; settings are not written.
    let root = f.tmp.path().join("root");
    for n in [
        "optiscaler_releases_cache.json",
        "extras_cache.json",
        "fakenvapi_cache.json",
        "optipatcher_cache.json",
        "last_check.txt",
    ] {
        assert!(root.join(n).is_file(), "{n}");
    }
    assert!(!root.join("config.json").exists());

    // A new manager over the same folder serves the lists with no network at all.
    let dead = fx_at("http://127.0.0.1:1", config());
    drop(dead);
    let again = ComponentManager::with_parts(
        root.clone(),
        root.join("Cache"),
        f.mgr.config().clone(),
        http(),
        GitHubClient::new(http()).with_base("http://127.0.0.1:1"),
    );
    assert_eq!(again.latest_stable_version(), Some("0.9.4"));
    assert_eq!(again.extras_available_versions(), ["4.0.2d"]);
}

/// Another project's repository that is gone must not hide the stable releases, and a
/// source that is switched off is not contacted.
#[test]
fn a_missing_beta_list_and_a_switched_off_source_leave_the_rest() {
    let url = Arc::new(std::sync::OnceLock::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let extras = Arc::new(AtomicUsize::new(0));
    let all = github(url.clone(), calls);
    let seen = extras.clone();
    let server = TestServer::start(move |r: &Request| {
        if r.target.contains("/Betas/") {
            return Reply::status(404);
        }
        if r.target.contains("/Extras/") {
            seen.fetch_add(1, Ordering::SeqCst);
        }
        all(r)
    });
    url.set(server.url("")).unwrap();
    let mut f = fx(
        &server,
        AppConfiguration {
            source_opti_scaler_extras: false,
            ..config()
        },
    );
    f.mgr.check_for_updates(false, &CancelToken::new()).unwrap();
    assert_eq!(
        f.mgr.optiscaler_available_versions(),
        ["0.9.4", "0.9.3", "nightly-20260101"]
    );
    assert_eq!(extras.load(Ordering::SeqCst), 0);
    assert!(f.mgr.extras_available_versions().is_empty());
}

/// Switched on again within the cooldown, its list is read at once and only its list.
#[test]
fn switching_extras_on_reads_its_list_despite_the_cooldown() {
    let (server, calls) = github_server();
    let mut f = fx(
        &server,
        AppConfiguration {
            source_opti_scaler_extras: false,
            ..config()
        },
    );
    f.mgr.check_for_updates(false, &CancelToken::new()).unwrap();
    assert!(f.mgr.extras_available_versions().is_empty());
    let before = calls.load(Ordering::SeqCst);
    f.mgr
        .update_configuration(|c| c.source_opti_scaler_extras = true);
    f.mgr.list_extras(&CancelToken::new()).unwrap();
    assert_eq!(f.mgr.extras_available_versions(), ["4.0.2d"]);
    assert_eq!(calls.load(Ordering::SeqCst), before + 1);
}

#[test]
fn the_cooldown_holds_back_a_second_check() {
    let (server, calls) = github_server();
    let mut f = fx(&server, config());
    let cancel = CancelToken::new();
    f.mgr.check_for_updates(false, &cancel).unwrap();
    let after_first = calls.load(Ordering::SeqCst);

    advance_minutes(10);
    f.mgr.check_for_updates(false, &cancel).unwrap();
    assert_eq!(
        calls.load(Ordering::SeqCst),
        after_first,
        "inside 15 minutes"
    );

    // Forced: the cooldown is 1 minute, so 10 minutes is enough.
    f.mgr.check_for_updates(true, &cancel).unwrap();
    assert!(calls.load(Ordering::SeqCst) > after_first);

    let n = calls.load(Ordering::SeqCst);
    advance_minutes(16);
    f.mgr.check_for_updates(false, &cancel).unwrap();
    assert!(calls.load(Ordering::SeqCst) > n, "after 15 minutes");
}

#[test]
fn the_cooldown_survives_a_restart() {
    let (server, calls) = github_server();
    let mut f = fx(&server, config());
    f.mgr.check_for_updates(false, &CancelToken::new()).unwrap();
    let n = calls.load(Ordering::SeqCst);

    let root = f.tmp.path().join("root");
    let mut restarted = ComponentManager::with_parts(
        root.clone(),
        root.join("Cache"),
        config(),
        http(),
        GitHubClient::new(http()).with_base(&server.url("")),
    )
    .with_timing(fake_now, Duration::ZERO, vec![]);
    advance_minutes(5);
    restarted
        .check_for_updates(false, &CancelToken::new())
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), n);
}

#[test]
fn with_the_switch_off_nothing_is_listed_until_the_player_asks() {
    let (server, calls) = github_server();
    let cfg = AppConfiguration {
        check_component_releases: false,
        ..config()
    };
    let mut f = fx(&server, cfg);
    let cancel = CancelToken::new();
    f.mgr.check_for_updates(false, &cancel).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(f.mgr.optiscaler_available_versions().is_empty());
    assert!(f.mgr.stored_last_check().is_none());
    assert!(f.mgr.fsr4_overrides_releases(false, &cancel).is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // The player asked.
    f.mgr.check_for_updates(true, &cancel).unwrap();
    assert!(calls.load(Ordering::SeqCst) > 0);
    assert_eq!(f.mgr.latest_stable_version(), Some("0.9.4"));

    // And the next switch-off check serves the cache, still without a call.
    let n = calls.load(Ordering::SeqCst);
    advance_minutes(60);
    f.mgr.check_for_updates(false, &cancel).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), n);
    assert_eq!(f.mgr.latest_stable_version(), Some("0.9.4"));
}

#[test]
fn a_rate_limit_is_reported_and_the_cache_is_kept() {
    let server = TestServer::start(|_| {
        Reply::status(403)
            .header("x-ratelimit-reset", "1900000000")
            .header("x-ratelimit-remaining", "0")
    });
    let mut f = fx(&server, config());
    let e = f
        .mgr
        .check_for_updates(false, &CancelToken::new())
        .unwrap_err();
    assert!(e.is_rate_limited());
    assert!(f.mgr.last_error().is_some());
    // The attempt was recorded before the call, so the cooldown holds even now.
    assert!(f.mgr.stored_last_check().is_some());
}

#[test]
fn another_failure_is_kept_in_last_error_and_not_raised() {
    let server = TestServer::start(|_| Reply::status(500));
    let mut f = fx(&server, config());
    f.mgr.check_for_updates(false, &CancelToken::new()).unwrap();
    assert!(f.mgr.last_error().is_some());
    assert!(f.mgr.optiscaler_available_versions().is_empty());
}

#[test]
fn a_cancelled_check_says_so() {
    let (server, _) = github_server();
    let mut f = fx(&server, config());
    let cancel = CancelToken::new();
    cancel.cancel();
    let e = f.mgr.check_for_updates(false, &cancel).unwrap_err();
    assert!(e.is_cancelled());
}

// -- OptiScaler download ---------------------------------------------------------------

fn opti_package() -> Vec<u8> {
    zip_of(&[
        ("OptiScaler.ini", b"[Upscaling]\n".to_vec()),
        ("OptiScaler\\OptiScaler.dll", b"MZ".to_vec()),
        (
            "OptiScaler\\D3D12_Optiscaler\\D3D12Core.dll",
            b"MZ".to_vec(),
        ),
    ])
}

fn opti_server(package: Vec<u8>) -> (TestServer, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let url = Arc::new(std::sync::OnceLock::<String>::new());
    let u = url.clone();
    let s = TestServer::start(move |r| {
        c.fetch_add(1, Ordering::SeqCst);
        let base = u.get().cloned().unwrap_or_default();
        match r.target.as_str() {
            // Only the beta repo knows these versions, and only without a "v".
            t if t.starts_with("/repos/o/Betas/releases/tags/")
                && !t.starts_with("/repos/o/Betas/releases/tags/v")
                && !t.ends_with("9.9.9") =>
            {
                json_reply(&format!(
                    r#"{{"assets":[{{"browser_download_url":"{base}/dl/pkg.zip"}}]}}"#
                ))
            }
            "/dl/pkg.zip" => Reply::ok(package.clone()),
            _ => Reply::status(404),
        }
    });
    url.set(s.url("")).unwrap();
    (s, calls)
}

#[test]
fn optiscaler_is_downloaded_unpacked_and_remembered() {
    let (server, calls) = opti_server(opti_package());
    let mut f = fx(&server, config());
    let mut seen = Vec::new();
    let dir = f
        .mgr
        .ensure_optiscaler(
            "0.9.5-pre1",
            Some(&mut |t: Transfer| seen.push(t.percent())),
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(dir, f.mgr.optiscaler_cache_path("0.9.5-pre1"));
    // The Windows-built archive became real folders.
    assert!(dir.join("OptiScaler").join("OptiScaler.dll").is_file());
    assert!(
        dir.join("OptiScaler")
            .join("D3D12_Optiscaler")
            .join("D3D12Core.dll")
            .is_file()
    );
    assert_eq!(seen.last(), Some(&100.0));
    assert_eq!(f.mgr.optiscaler_version(), Some("0.9.5-pre1"));
    let saved = fs::read_to_string(f.tmp.path().join("root").join("versions.json")).unwrap();
    assert!(saved.contains("\"OptiScalerVersion\""));
    assert_eq!(f.mgr.downloaded_optiscaler_versions(), ["0.9.5-pre1"]);
    assert!(f.mgr.is_optiscaler_cache_complete("0.9.5-pre1"));

    // Second time: from the cache, no request at all.
    let n = calls.load(Ordering::SeqCst);
    f.mgr
        .ensure_optiscaler("0.9.5-pre1", None, &CancelToken::new())
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), n);
}

#[test]
fn a_cache_with_no_main_dll_is_discarded_and_fetched_again() {
    let (server, _) = opti_server(opti_package());
    let mut f = fx(&server, config());
    let stale = f.mgr.optiscaler_cache_path("1.0-stale");
    fs::create_dir_all(&stale).unwrap();
    fs::write(stale.join("libxess.dll"), "x").unwrap();
    let dir = f
        .mgr
        .ensure_optiscaler("1.0-stale", None, &CancelToken::new())
        .unwrap();
    assert!(!dir.join("libxess.dll").exists());
    assert!(dir.join("OptiScaler").join("OptiScaler.dll").is_file());
}

#[test]
fn a_package_without_the_main_dll_leaves_nothing_behind() {
    let (server, _) = opti_server(zip_of(&[("readme.txt", b"x".to_vec())]));
    let mut f = fx(&server, config());
    let e = f
        .mgr
        .ensure_optiscaler("2.0-incomplete", None, &CancelToken::new())
        .unwrap_err();
    assert!(e.to_string().contains("incomplete"), "{e}");
    assert!(!f.mgr.optiscaler_cache_path("2.0-incomplete").exists());
    let unpacking = f.tmp.path().join("root").join("Cache").join("Unpacking");
    assert_eq!(fs::read_dir(unpacking).unwrap().count(), 0);
    assert_eq!(f.mgr.optiscaler_version(), None);
}

#[test]
fn an_unknown_version_is_unavailable() {
    let (server, _) = opti_server(opti_package());
    let mut f = fx(&server, config());
    let e = f
        .mgr
        .ensure_optiscaler("9.9.9", None, &CancelToken::new())
        .unwrap_err();
    match e {
        ManageError::Unavailable(VersionUnavailable { reason, .. }) => {
            assert!(reason.contains("No downloadable asset"));
        }
        other => panic!("{other}"),
    }
    assert!(!f.mgr.optiscaler_cache_path("9.9.9").exists());
    assert!(
        f.mgr
            .ensure_optiscaler("", None, &CancelToken::new())
            .unwrap_err()
            .to_string()
            .contains("cannot be empty")
    );
}

#[test]
fn when_github_is_unreachable_the_cached_url_is_used() {
    let (files, _) = opti_server(opti_package());
    let mut f = fx_at("http://127.0.0.1:1", config());
    // A cache from an earlier check names the package.
    f.mgr
        .opti_cache
        .releases
        .push(crate::models::OptiScalerReleaseEntry {
            version: "0.9.4".into(),
            download_url: Some(files.url("/dl/pkg.zip")),
            ..Default::default()
        });
    let dir = f
        .mgr
        .ensure_optiscaler("0.9.4", None, &CancelToken::new())
        .unwrap();
    assert!(dir.join("OptiScaler").join("OptiScaler.dll").is_file());

    // With no cached URL either, the error says GitHub is unreachable.
    let e = f
        .mgr
        .ensure_optiscaler("0.9.9", None, &CancelToken::new())
        .unwrap_err();
    assert!(e.to_string().contains("GitHub is unreachable"), "{e}");
}

#[test]
fn a_failed_attempt_is_retried() {
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    let pkg = opti_package();
    let server = TestServer::start(move |r| match r.target.as_str() {
        "/dl/pkg.zip" => {
            if h.fetch_add(1, Ordering::SeqCst) == 0 {
                Reply::status(500)
            } else {
                Reply::ok(pkg.clone())
            }
        }
        _ => Reply::status(404),
    });
    let mut f = fx_at("http://127.0.0.1:1", config());
    f.mgr
        .opti_cache
        .releases
        .push(crate::models::OptiScalerReleaseEntry {
            version: "1.0".into(),
            download_url: Some(server.url("/dl/pkg.zip")),
            ..Default::default()
        });
    f.mgr
        .ensure_optiscaler("1.0", None, &CancelToken::new())
        .unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 2);
}

#[test]
fn a_cancelled_download_leaves_nothing() {
    let (server, _) = opti_server(opti_package());
    let mut f = fx(&server, config());
    let cancel = CancelToken::new();
    cancel.cancel();
    let e = f
        .mgr
        .ensure_optiscaler("3.0-cancel", None, &cancel)
        .unwrap_err();
    assert!(e.is_cancelled());
    assert!(!f.mgr.optiscaler_cache_path("3.0-cancel").exists());
}

#[test]
fn a_second_request_for_the_same_version_is_refused_while_one_runs() {
    let g = super::download::hold_for_test("busy-version");
    let mut f = fx_at("http://127.0.0.1:1", config());
    let e = f
        .mgr
        .ensure_optiscaler("busy-version", None, &CancelToken::new())
        .unwrap_err();
    assert!(e.to_string().contains("already in progress"), "{e}");
    drop(g);
}

// -- Extras ----------------------------------------------------------------------------------

fn extras_server(entries: Vec<(&'static str, Vec<u8>)>) -> TestServer {
    let pkg = zip_of(&entries);
    let url = Arc::new(std::sync::OnceLock::<String>::new());
    let u = url.clone();
    let s = TestServer::start(move |r| match r.target.as_str() {
        "/repos/o/Extras/releases/tags/v4.0.2d" => json_reply(&format!(
            r#"{{"assets":[{{"name":"notes.txt","browser_download_url":"{0}/n"}},{{"name":"x.zip","browser_download_url":"{0}/dl/x.zip"}}]}}"#,
            u.get().cloned().unwrap_or_default()
        )),
        "/dl/x.zip" => Reply::ok(pkg.clone()),
        _ => Reply::status(404),
    });
    url.set(s.url("")).unwrap();
    s
}

#[test]
fn the_int8_build_is_unpacked_and_wrong_architecture_files_are_dropped() {
    let server = extras_server(vec![
        (
            "FSR4_INT8/amdxcffx64.dll",
            build_pe(TEST_AMD64, Some("4.0.2.0"), false),
        ),
        ("libxess.dll", build_pe(TEST_I386, Some("2.0.0.0"), false)),
        ("readme.txt", b"hi".to_vec()),
    ]);
    let mut f = fx(&server, config());
    let dll = f
        .mgr
        .ensure_extras_dll("4.0.2d", None, &CancelToken::new())
        .unwrap();
    assert_eq!(dll.file_name().unwrap(), "amdxcffx64.dll");
    let dir = f.mgr.extras_cache_path("4.0.2d");
    assert!(!dir.join("libxess.dll").exists(), "32-bit DLL kept");
    assert!(!dir.join("readme.txt").exists());
    assert!(dir.join("archive-contents.txt").is_file());
    assert_eq!(f.mgr.extras_int8_dll("4.0.2d"), Some(dll));
}

#[test]
fn a_release_without_the_int8_dll_says_what_it_holds() {
    let server = extras_server(vec![("notes/readme.txt", b"hi".to_vec())]);
    let mut f = fx(&server, config());
    let e = f
        .mgr
        .ensure_extras_dll("4.0.2d", None, &CancelToken::new())
        .unwrap_err();
    let text = e.to_string();
    assert!(text.contains("no FSR 4 INT8 DLL"), "{text}");
    assert!(
        text.contains("amdxcffx64.dll or amd_fidelityfx_upscaler_dx12.dll"),
        "{text}"
    );
    assert!(text.contains("it holds readme.txt."), "{text}");
}

#[test]
fn an_extras_version_with_no_asset_is_unavailable() {
    let server = extras_server(vec![]);
    let mut f = fx(&server, config());
    let e = f
        .mgr
        .ensure_extras_release("1.2.3", None, &CancelToken::new())
        .unwrap_err();
    assert!(matches!(e, ManageError::Unavailable(_)));
}

// -- fakenvapi and OptiPatcher ---------------------------------------------------------------

#[test]
fn fakenvapi_falls_back_to_the_source_zip() {
    let pkg = zip_of(&[("nvapi64.dll", b"MZ".to_vec())]);
    let url = Arc::new(std::sync::OnceLock::<String>::new());
    let u = url.clone();
    let server = TestServer::start(move |r| match r.target.as_str() {
        "/repos/o/fake/releases/tags/v1.3.4" => json_reply(&format!(
            r#"{{"assets":[],"zipball_url":"{}/zip/1.3.4"}}"#,
            u.get().cloned().unwrap_or_default()
        )),
        "/zip/1.3.4" => Reply::ok(pkg.clone()),
        _ => Reply::status(404),
    });
    url.set(server.url("")).unwrap();
    let mut f = fx(&server, config());
    let dir = f
        .mgr
        .ensure_fakenvapi("1.3.4", None, &CancelToken::new())
        .unwrap();
    assert!(dir.join("nvapi64.dll").is_file());
    assert!(f.mgr.is_fakenvapi_cached("1.3.4"));
    assert_eq!(f.mgr.downloaded_fakenvapi_versions(), ["1.3.4"]);
    // Cached: no second lookup.
    let n = server.requests().len();
    f.mgr
        .ensure_fakenvapi("1.3.4", None, &CancelToken::new())
        .unwrap();
    assert_eq!(server.requests().len(), n);
}

#[test]
fn the_legacy_flat_fakenvapi_cache_moves_into_a_default_folder() {
    let f = fx_at("http://127.0.0.1:1", config());
    let root = f.mgr.fakenvapi_cache_root();
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("nvapi64.dll"), "x").unwrap();
    assert_eq!(f.mgr.downloaded_fakenvapi_versions(), ["default"]);
    assert!(root.join("default").join("nvapi64.dll").is_file());
}

#[test]
fn optipatcher_is_cached_by_tag_except_rolling() {
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    let server = TestServer::start(move |r| match r.target.as_str() {
        "/dl/OptiPatcher.asi" => {
            h.fetch_add(1, Ordering::SeqCst);
            Reply::ok("asi")
        }
        _ => Reply::status(404),
    });
    let mut f = fx_at("http://127.0.0.1:1", config());
    for v in ["1.0", "rolling"] {
        f.mgr
            .optipatcher_cache
            .releases
            .push(crate::models::OptiPatcherReleaseEntry {
                version: v.into(),
                download_url: Some(server.url("/dl/OptiPatcher.asi")),
                is_latest: false,
            });
    }
    let c = CancelToken::new();
    let p = f.mgr.ensure_optipatcher("1.0", None, &c).unwrap();
    assert_eq!(fs::read_to_string(&p).unwrap(), "asi");
    f.mgr.ensure_optipatcher("1.0", None, &c).unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    f.mgr.ensure_optipatcher("rolling", None, &c).unwrap();
    f.mgr.ensure_optipatcher("rolling", None, &c).unwrap();
    assert_eq!(
        hits.load(Ordering::SeqCst),
        3,
        "rolling is fetched every time"
    );
    assert_eq!(f.mgr.downloaded_optipatcher_versions(), ["1.0", "rolling"]);
}

#[test]
fn a_download_is_checked_against_the_digest_and_size_github_publishes() {
    let url = Arc::new(std::sync::OnceLock::<String>::new());
    let published = url.clone();
    let server = TestServer::start(move |r| {
        let release = |digest: String, size: usize| {
            Reply::ok(format!(
                r#"{{"assets":[{{"name":"OptiPatcher.asi","browser_download_url":"{}/dl","size":{size},"digest":"sha256:{digest}"}}]}}"#,
                published.get().unwrap()
            ))
        };
        match r.target.as_str() {
            "/repos/o/patcher/releases/tags/vgood" => release(sha_of(b"asi"), 3),
            "/repos/o/patcher/releases/tags/vchanged" => release(sha_of(b"other"), 3),
            "/repos/o/patcher/releases/tags/vshort" => release(sha_of(b"asi"), 4),
            "/dl" => Reply::ok("asi"),
            _ => Reply::status(404),
        }
    });
    url.set(server.url("")).unwrap();
    let mut f = fx(&server, config());
    let c = CancelToken::new();
    // The address is already known from the list: the file is checked all the same.
    f.mgr
        .optipatcher_cache
        .releases
        .push(crate::models::OptiPatcherReleaseEntry {
            version: "changed".into(),
            download_url: Some(server.url("/dl")),
            is_latest: false,
        });
    assert!(f.mgr.ensure_optipatcher("good", None, &c).is_ok());
    for bad in ["changed", "short"] {
        assert!(f.mgr.ensure_optipatcher(bad, None, &c).is_err(), "{bad}");
        assert!(
            !f.mgr
                .optipatcher_cache_path(bad)
                .join("OptiPatcher.asi")
                .exists()
        );
    }
}

// -- FSR 4 shader overrides -------------------------------------------------------------------

fn override_zip(version: &str) -> Vec<u8> {
    zip_of(&[
        (
            "exact/amd_fidelityfx_upscaler_dx12.dll",
            build_pe(TEST_AMD64, Some(version), false),
        ),
        (
            "lossy/amd_fidelityfx_upscaler_dx12.dll",
            build_pe(TEST_AMD64, Some(version), false),
        ),
    ])
}

fn sha_of(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}

#[test]
fn an_override_build_is_checked_against_githubs_checksum_and_the_base_version() {
    let pkg = override_zip("4.1.1.2740");
    let sum = sha_of(&pkg);
    let pkg2 = pkg.clone();
    let server = TestServer::start(move |r| match r.target.as_str() {
        "/dl/o.zip" => Reply::ok(pkg2.clone()),
        _ => Reply::status(404),
    });
    let f = fx_at("http://127.0.0.1:1", config());
    let asset = |sha: Option<String>| ReleaseAsset {
        name: "fsr4.1.1-cyboman.zip".into(),
        url: server.url("/dl/o.zip"),
        sha256: sha,
    };
    let c = CancelToken::new();

    // A wrong checksum: refused, and nothing stays.
    let e = f
        .mgr
        .ensure_fsr4_override(
            "dll-1",
            &asset(Some("00".repeat(32))),
            FasterFsr4Kind::Exact,
            None,
            &c,
        )
        .unwrap_err();
    assert!(e.to_string().contains("does not match the checksum"), "{e}");
    assert!(
        !f.mgr
            .cache_dir()
            .join("Fsr4ShaderOverrides/dll-1/fsr4.1.1-cyboman/exact")
            .exists()
    );

    // The right one (upper or lower case), then the cache serves it.
    let dll = f
        .mgr
        .ensure_fsr4_override(
            "dll-1",
            &asset(Some(sum.to_uppercase())),
            FasterFsr4Kind::Lossy,
            None,
            &c,
        )
        .unwrap();
    assert!(dll.ends_with(
        "Fsr4ShaderOverrides/dll-1/fsr4.1.1-cyboman/lossy/amd_fidelityfx_upscaler_dx12.dll"
    ));
    let n = server.requests().len();
    f.mgr
        .ensure_fsr4_override("dll-1", &asset(None), FasterFsr4Kind::Lossy, None, &c)
        .unwrap();
    assert_eq!(server.requests().len(), n);
}

#[test]
fn an_override_of_another_base_version_is_refused() {
    let pkg = override_zip("4.0.2.0");
    let server = TestServer::start(move |_| Reply::ok(pkg.clone()));
    let f = fx_at("http://127.0.0.1:1", config());
    let a = ReleaseAsset {
        name: "x.zip".into(),
        url: server.url("/x.zip"),
        sha256: None,
    };
    let e = f
        .mgr
        .ensure_fsr4_override(
            "dll-2",
            &a,
            FasterFsr4Kind::Exact,
            None,
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(e.to_string().contains("4.0.2.0, not 4.1.1.2740"), "{e}");
    assert!(
        !f.mgr
            .cache_dir()
            .join("Fsr4ShaderOverrides/dll-2/x/exact")
            .exists()
    );
}

#[test]
fn the_override_list_is_kept_and_served_when_the_switch_is_off() {
    let server = TestServer::start(|r| {
        if r.target
            .starts_with("/repos/zgauthier2000/fsr4-shader-performance-overrides/releases")
        {
            json_reply(
                r#"[{"tag_name":"dll-1","assets":[{"name":"a.zip","browser_download_url":"u","digest":"sha256:AB"}]}]"#,
            )
        } else {
            Reply::status(404)
        }
    });
    let mut f = fx(&server, config());
    let c = CancelToken::new();
    let listed = f.mgr.fsr4_overrides_releases(false, &c);
    assert_eq!(listed[0].tag, "dll-1");
    assert_eq!(listed[0].assets[0].sha256.as_deref(), Some("ab"));

    f.mgr.config_mut().check_component_releases = false;
    let n = server.requests().len();
    assert_eq!(f.mgr.fsr4_overrides_releases(false, &c), listed);
    assert_eq!(server.requests().len(), n);
    assert_eq!(f.mgr.fsr4_overrides_releases(true, &c), listed);
    assert!(server.requests().len() > n);

    // Unreachable: the kept list still serves.
    let dead = ComponentManager::with_parts(
        f.tmp.path().join("root"),
        f.tmp.path().join("root").join("Cache"),
        config(),
        http(),
        GitHubClient::new(http()).with_base("http://127.0.0.1:1"),
    );
    assert_eq!(dead.fsr4_overrides_releases(false, &c), listed);
}

// -- NukemFG (bring your own) ------------------------------------------------------------------

struct Yes;
impl ManualComponentProvider for Yes {
    fn provide(&self, r: &ManualComponentRequest) -> bool {
        assert_eq!(r.required_file_name, "dlssg_to_fsr3_amd_is_better.dll");
        true
    }
}

#[test]
fn a_manually_provided_nukem_mod_is_recorded() {
    let mut f = fx_at("http://127.0.0.1:1", config());
    assert!(
        !f.mgr.provide_nukem_fg_manually(false),
        "the default provider declines"
    );
    assert_eq!(f.mgr.nukem_fg_version(), None);

    let tmp = tempfile::tempdir().unwrap();
    let mut m = ComponentManager::with_parts(
        tmp.path().to_path_buf(),
        tmp.path().join("Cache"),
        config(),
        http(),
        GitHubClient::new(http()),
    )
    .with_manual_provider(Box::new(Yes));
    assert!(m.provide_nukem_fg_manually(true));
    assert_eq!(m.nukem_fg_version(), Some("manual"));
    assert!(
        fs::read_to_string(tmp.path().join("versions.json"))
            .unwrap()
            .contains("NukemFGVersion")
    );
}

#[test]
fn local_versions_written_the_c_sharp_way_are_read() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(
        tmp.path().join("versions.json"),
        "\u{feff}{\"OptiScalerVersion\":\"0.9.3\",\"FakenvapiVersion\":\"1.2\"}",
    )
    .unwrap();
    let m = ComponentManager::with_parts(
        tmp.path().to_path_buf(),
        tmp.path().join("Cache"),
        config(),
        http(),
        GitHubClient::new(http()),
    );
    assert_eq!(m.optiscaler_version(), Some("0.9.3"));
    assert_eq!(m.fakenvapi_version(), Some("1.2"));
    let _: PathBuf = m.current_optiscaler_cache_path();
}

#[test]
fn a_custom_version_is_listed_and_not_duplicated() {
    let tmp = tempfile::tempdir().unwrap();
    let mut m = ComponentManager::with_parts(
        tmp.path().to_path_buf(),
        tmp.path().join("Cache"),
        config(),
        http(),
        GitHubClient::new(http()),
    );
    m.add_custom_version("my-build");
    m.add_custom_version("MY-BUILD");
    assert_eq!(m.optiscaler_available_versions(), ["my-build"]);
    fs::create_dir_all(m.optiscaler_cache_path("my-build")).unwrap();
    fs::create_dir_all(m.optiscaler_cache_path("Licenses")).unwrap();
    fs::create_dir_all(m.optiscaler_cache_path("0.9.1")).unwrap();
    assert_eq!(m.downloaded_optiscaler_versions(), ["0.9.1", "my-build"]);
    assert_eq!(m.custom_versions(), ["my-build"]);
    let _ = NetError::Disabled;
}

#[test]
fn a_save_keeps_what_another_process_saved_meanwhile() {
    let (server, _calls) = github_server();
    let mut mine = fx(&server, config());
    let root = mine.tmp.path().join("root");
    let file = root.join("config.json");
    mine.mgr.update_configuration(|c| c.language = "it".into());
    // A second process, started on the same folder.
    let mut other = ComponentManager::with_parts(
        root.clone(),
        root.join("Cache"),
        crate::config::load(&file).unwrap(),
        http(),
        GitHubClient::new(http()).with_base(&server.url("")),
    );
    mine.mgr.update_configuration(|c| {
        c.scan_sources.custom_folders.push("/mnt/games".into());
        c.game_recipes.insert("steam:1".into(), "Mine".into());
        c.theme = "dark".into();
    });
    other.update_configuration(|c| {
        c.scan_sources.scan_epic = false;
        c.game_recipes.insert("steam:2".into(), "Theirs".into());
    });
    mine.mgr.update_configuration(|c| c.theme = String::new());
    other.add_custom_version("my-build");

    let saved = crate::config::load(&file).unwrap();
    assert_eq!(saved.language, "it");
    assert_eq!(saved.scan_sources.custom_folders, ["/mnt/games"]);
    assert!(!saved.scan_sources.scan_epic);
    assert_eq!(saved.game_recipes.len(), 2);
    assert_eq!(saved.theme, "", "set back to the default");
    assert_eq!(saved.custom_opti_scaler_versions, ["my-build"]);
}

#[test]
fn a_release_check_does_not_touch_the_settings_file() {
    let (server, _calls) = github_server();
    let mut f = fx(&server, config());
    let file = f.tmp.path().join("root").join("config.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    // Written by another process after this one started.
    let mut newer = config();
    newer.language = "de".into();
    crate::config::save(&file, &newer).unwrap();
    let before = fs::read(&file).unwrap();
    f.mgr.check_for_updates(true, &CancelToken::new()).unwrap();
    assert_eq!(fs::read(&file).unwrap(), before);
}

// -- A GitHub that does not answer ------------------------------------------------------------

/// Accepts connections and never says anything; counts them.
fn silent_server() -> (String, Arc<AtomicUsize>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let accepted = Arc::new(AtomicUsize::new(0));
    let count = accepted.clone();
    std::thread::spawn(move || {
        let mut open = Vec::new();
        for stream in listener.incoming() {
            count.fetch_add(1, Ordering::SeqCst);
            open.push(stream);
        }
    });
    (base, accepted)
}

/// A manager whose listings wait `attempt` each and `limit` in all.
fn impatient(base: &str, attempt: Duration, limit: Duration) -> Fx {
    let mut f = fx_at(base, config());
    let http = HttpClient::new(None).with_retry(RetryPolicy {
        max_retries: 1,
        backoff: vec![Duration::from_millis(10)],
        attempt_timeout: attempt,
    });
    f.mgr.github = GitHubClient::new(http).with_base(base);
    f.mgr.check_limit = limit;
    f
}

fn keep_a_list(mgr: &mut ComponentManager) {
    let entry = |version: &str, is_beta: bool| crate::models::OptiScalerReleaseEntry {
        version: version.into(),
        is_beta,
        is_latest_stable: !is_beta,
        is_latest_beta: is_beta,
        ..Default::default()
    };
    crate::manage::releases::merge_into_releases_cache(
        &mut mgr.opti_cache,
        vec![entry("0.7.0", false), entry("0.8.0-beta", true)],
    );
    crate::manage::releases::rebuild_optiscaler(&mgr.opti_cache, &mut mgr.opti);
}

#[test]
fn the_real_listing_times_are_short() {
    let listing = RetryPolicy::listing();
    assert_eq!(listing.attempt_timeout, Duration::from_secs(8));
    assert_eq!(listing.max_retries, 1);
    assert_eq!(listing.backoff, [Duration::from_secs(1)]);
    assert_eq!(
        HttpClient::new(None).listing_policy().attempt_timeout,
        listing.attempt_timeout
    );
    assert_eq!(
        HttpClient::new(None).listing_policy().max_retries,
        listing.max_retries
    );
    let f = fx_at("http://127.0.0.1:1", config());
    assert_eq!(f.mgr.check_limit, Duration::from_secs(20));
}

#[test]
fn a_silent_github_is_given_up_on_once_and_the_kept_list_stays() {
    let (base, accepted) = silent_server();
    let mut f = impatient(&base, Duration::from_millis(200), Duration::from_secs(5));
    keep_a_list(&mut f.mgr);
    let c = CancelToken::new();

    let started = std::time::Instant::now();
    f.mgr.check_for_updates(false, &c).unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    // One request and its retry; the other repositories are not asked.
    assert_eq!(accepted.load(Ordering::SeqCst), 2);
    assert!(f.mgr.last_error().is_some());
    assert_eq!(f.mgr.latest_stable_version(), Some("0.7.0"));
    assert_eq!(f.mgr.latest_beta_version(), Some("0.8.0-beta"));

    // Nor is it asked again unasked straight away, by the check or the other listing.
    f.mgr.opti = Default::default();
    f.mgr.check_for_updates(false, &c).unwrap();
    f.mgr.fsr4_overrides_releases(false, &c);
    assert_eq!(accepted.load(Ordering::SeqCst), 2);
    assert!(f.mgr.last_error().is_some());

    // The person asking still gets a try, and so does a later moment.
    f.mgr.fsr4_overrides_releases(true, &c);
    assert_eq!(accepted.load(Ordering::SeqCst), 4);
    advance_minutes(2);
    f.mgr.check_for_updates(false, &c).unwrap();
    assert_eq!(accepted.load(Ordering::SeqCst), 6);
}

#[test]
fn the_whole_check_ends_at_its_limit() {
    let (base, _) = silent_server();
    // Each attempt alone would take far longer than the whole check may.
    let mut f = impatient(&base, Duration::from_secs(30), Duration::from_millis(300));
    let started = std::time::Instant::now();
    f.mgr.check_for_updates(false, &CancelToken::new()).unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn cancelling_a_check_of_a_silent_github_works_at_once() {
    let (base, _) = silent_server();
    let mut f = impatient(&base, Duration::from_secs(30), Duration::from_secs(60));
    let cancel = CancelToken::new();
    let other = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        other.cancel();
    });
    let started = std::time::Instant::now();
    let err = f.mgr.check_for_updates(false, &cancel).unwrap_err();
    assert!(err.is_cancelled(), "{err}");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn one_repository_failing_does_not_stop_the_others() {
    for (broken, reply) in [
        ("Betas", Reply::status(404)),
        ("Betas", Reply::ok("not a list")),
        ("OptiScaler", Reply::status(404)),
    ] {
        let status = reply.status;
        let body = reply.body.clone();
        let server = TestServer::start(move |r| {
            if r.target.starts_with(&format!("/repos/o/{broken}/releases")) {
                let mut reply = Reply::ok(body.clone());
                reply.status = status;
                reply
            } else {
                Reply::ok("[]")
            }
        });
        let mut f = fx(&server, config());
        keep_a_list(&mut f.mgr);
        f.mgr.check_for_updates(false, &CancelToken::new()).unwrap();
        let asked: Vec<String> = server.requests().iter().map(|r| r.target.clone()).collect();
        for repo in [
            "OptiScaler",
            "Betas",
            "Nightly",
            "fake",
            "Extras",
            "patcher",
            "nukem",
        ] {
            assert!(
                asked
                    .iter()
                    .any(|a| a.starts_with(&format!("/repos/o/{repo}/"))),
                "{broken} {status}: {repo} not asked: {asked:?}"
            );
        }
        assert_eq!(f.mgr.latest_stable_version(), Some("0.7.0"), "{broken}");
        assert_eq!(f.mgr.latest_beta_version(), Some("0.8.0-beta"), "{broken}");
    }
}

#[test]
fn a_new_stable_list_leaves_the_beta_mark_when_the_beta_list_fails() {
    let server = TestServer::start(|r| {
        if r.target.starts_with("/repos/o/OptiScaler/releases") {
            Reply::ok(
                r#"[{"tag_name":"v0.9.0","assets":[{"name":"a.zip","browser_download_url":"https://x/a.zip"}]}]"#,
            )
        } else {
            Reply::status(500)
        }
    });
    let mut f = fx(&server, config());
    keep_a_list(&mut f.mgr);
    f.mgr.check_for_updates(false, &CancelToken::new()).unwrap();
    assert_eq!(f.mgr.latest_stable_version(), Some("0.9.0"));
    assert_eq!(f.mgr.latest_beta_version(), Some("0.8.0-beta"));
}

// -- What a failure leaves in the cache -------------------------------------------------------

#[test]
fn a_failed_fetch_of_the_rolling_patcher_keeps_the_copy_held() {
    let down = Arc::new(AtomicUsize::new(0));
    let d = down.clone();
    let server = TestServer::start(move |r| match r.target.as_str() {
        "/dl/OptiPatcher.asi" if d.load(Ordering::SeqCst) == 0 => Reply::ok("asi"),
        _ => Reply::status(500),
    });
    let mut f = fx_at("http://127.0.0.1:1", config());
    f.mgr
        .optipatcher_cache
        .releases
        .push(crate::models::OptiPatcherReleaseEntry {
            version: "rolling".into(),
            download_url: Some(server.url("/dl/OptiPatcher.asi")),
            is_latest: true,
        });
    let c = CancelToken::new();
    let p = f.mgr.ensure_optipatcher("rolling", None, &c).unwrap();
    down.store(1, Ordering::SeqCst);
    assert!(f.mgr.ensure_optipatcher("rolling", None, &c).is_err());
    assert_eq!(fs::read_to_string(&p).unwrap(), "asi");
}

/// A page that is not the list, say a hotel's sign-in page, must not replace the kept one.
#[test]
fn an_unreadable_answer_leaves_the_kept_override_list() {
    let junk = Arc::new(AtomicUsize::new(0));
    let j = junk.clone();
    let server = TestServer::start(move |_| {
        if j.load(Ordering::SeqCst) == 0 {
            json_reply(
                r#"[{"tag_name":"dll-1","assets":[{"name":"a.zip","browser_download_url":"u"}]}]"#,
            )
        } else {
            Reply::ok("<html>Sign in</html>")
        }
    });
    let f = fx(&server, config());
    let c = CancelToken::new();
    let listed = f.mgr.fsr4_overrides_releases(false, &c);
    junk.store(1, Ordering::SeqCst);
    assert_eq!(f.mgr.fsr4_overrides_releases(true, &c), listed);
    assert_eq!(f.mgr.fsr4_overrides_kept_releases(), listed);
}

/// A second copy of the app finishes the same release while this one's download fails.
#[test]
fn a_failed_download_leaves_a_release_another_copy_completed() {
    let url = Arc::new(std::sync::OnceLock::<String>::new());
    let cache = Arc::new(std::sync::OnceLock::<PathBuf>::new());
    let (u, held) = (url.clone(), cache.clone());
    let server = TestServer::start(move |r| match r.target.as_str() {
        "/repos/o/OptiScaler/releases/tags/v1.0" => json_reply(&format!(
            r#"{{"assets":[{{"name":"p.zip","browser_download_url":"{}/dl/p.zip"}}]}}"#,
            u.get().unwrap()
        )),
        "/dl/p.zip" => {
            let dir = held.get().unwrap();
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("OptiScaler.dll"), "theirs").unwrap();
            Reply::status(500)
        }
        _ => Reply::status(404),
    });
    url.set(server.url("")).unwrap();
    let mut f = fx(&server, config());
    cache.set(f.mgr.optiscaler_cache_path("1.0")).unwrap();
    let _ = f.mgr.ensure_optiscaler("1.0", None, &CancelToken::new());
    assert!(f.mgr.is_optiscaler_cache_complete("1.0"));
}

/// The lists and versions kept on disk are replaced whole or not at all.
#[test]
fn a_stop_while_saving_leaves_the_kept_files_as_they_were() {
    let (server, _) = github_server();
    let mut f = fx(&server, config());
    let root = f.tmp.path().join("root");
    f.mgr.check_for_updates(false, &CancelToken::new()).unwrap();
    f.mgr.local_versions.opti_scaler_version = Some("0.9.3".into());
    f.mgr.save_local_versions();
    let read = |name: &str| fs::read_to_string(root.join(name)).unwrap();
    let before = (
        read("versions.json"),
        read("optiscaler_releases_cache.json"),
    );
    f.mgr.local_versions.opti_scaler_version = Some("0.9.4".into());
    f.mgr.opti_cache.releases.clear();
    crate::fsutil::fault::crash_at(0, || f.mgr.save_local_versions());
    crate::fsutil::fault::crash_at(0, || f.mgr.save_opti_cache());
    assert_eq!(
        (
            read("versions.json"),
            read("optiscaler_releases_cache.json")
        ),
        before
    );
}
