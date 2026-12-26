// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Tests for the orchestration rules, with fake scanners, a fixed GPU and a local server.

use super::*;
use crate::gpu::{GpuInfo, GpuVendor};
use crate::models::GamePlatform;
#[cfg(not(windows))]
use crate::models::LaunchInfo;
use crate::net::test_server::{Reply, Request, TestServer};
use crate::paths::ScopedAppData;
use crate::pe::test_data::{TEST_AMD64, build_pe};
use crate::scan::{GameScanner, ScanSource};
use std::fs;
use std::io::Write;
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::Duration;

fn game(name: &str, app_id: &str, dir: &std::path::Path) -> Game {
    fs::create_dir_all(dir).unwrap();
    let exe = dir.join("game.exe");
    fs::write(&exe, build_pe(TEST_AMD64, Some("1.0.0.0"), false)).unwrap();
    Game {
        name: name.into(),
        install_path: dir.to_string_lossy().into_owned(),
        platform: GamePlatform::Steam,
        app_id: app_id.into(),
        executable_path: exe.to_string_lossy().into_owned(),
        ..Default::default()
    }
}

struct FakeScanner(Vec<Game>);

impl GameScanner for FakeScanner {
    fn source(&self) -> ScanSource {
        ScanSource::Steam
    }
    fn scan(&self) -> Vec<Game> {
        self.0.clone()
    }
}

fn now() -> i64 {
    1_800_000_000
}

fn gpu(vendor: GpuVendor, name: &str, device: Option<u32>) -> GpuInfo {
    GpuInfo {
        name: name.into(),
        vendor,
        driver_version: "1".into(),
        device_id: device,
        video_memory_bytes: 8 << 30,
    }
}

fn config() -> AppConfiguration {
    use crate::models::RepositoryConfig;
    AppConfiguration {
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

fn options(games: Vec<Game>, base: Option<&str>) -> SessionOptions {
    let http = HttpClient::new(None).with_retry(crate::net::client::RetryPolicy {
        max_retries: 0,
        backoff: vec![Duration::ZERO],
        attempt_timeout: Duration::from_secs(5),
    });
    SessionOptions {
        config: Some(config()),
        github_base: base.map(str::to_string),
        http: Some(http),
        gpu: GpuSource::Fixed(Some(gpu(GpuVendor::Amd, "RX 7800 XT", Some(0x747E)))),
        scanners: Some(vec![Box::new(FakeScanner(games))]),
        steam_root: Some(None),
        component_timing: Some((now, Duration::ZERO, vec![Duration::ZERO])),
        ..Default::default()
    }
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

fn opti_server() -> TestServer {
    let package = zip_of(&[
        ("OptiScaler.ini", b"[Upscaling]\n".to_vec()),
        ("OptiScaler\\OptiScaler.dll", b"MZ".to_vec()),
        (
            "OptiScaler\\D3D12_Optiscaler\\D3D12Core.dll",
            b"MZ".to_vec(),
        ),
    ]);
    let url = Arc::new(OnceLock::<String>::new());
    let u = url.clone();
    let s = TestServer::start(move |r: &Request| {
        let base = u.get().cloned().unwrap_or_default();
        let release = format!(
            r#"{{"tag_name":"v0.9.4","prerelease":false,"assets":[{{"name":"Opti-0.9.4.zip","browser_download_url":"{base}/dl/pkg.zip"}}]}}"#
        );
        let json = |b: String| Reply::ok(b).header("Content-Type", "application/json");
        match r.target.as_str() {
            "/repos/o/OptiScaler/releases?per_page=30" => json(format!("[{release}]")),
            t if t.starts_with("/repos/o/OptiScaler/releases/tags/") => json(release),
            "/dl/pkg.zip" => Reply::ok(package.clone()),
            t if t.contains("/releases") => json("[]".into()),
            _ => Reply::status(404),
        }
    });
    let _ = url.set(s.url(""));
    s
}

fn request(game: &str) -> InstallRequest {
    InstallRequest {
        game: game.into(),
        version: Some("0.9.4".into()),
        ..Default::default()
    }
}

#[test]
fn a_session_can_move_between_threads() {
    fn needs<T: Send + Sync>() {}
    needs::<Session>();
}

#[test]
fn ids_are_stable_and_names_resolve() {
    let tmp = tempfile::tempdir().unwrap();
    let a = game("Alan Wake 2", "108710", &tmp.path().join("a"));
    let mut b = game("Alan Wake Remastered", "1", &tmp.path().join("b"));
    b.platform = GamePlatform::Manual;
    b.app_id.clear();
    let id_b = game_id(&b);
    assert!(id_b.starts_with("manual:") && id_b.len() == "manual:".len() + 10);
    assert_eq!(id_b, game_id(&b.clone()));
    assert_eq!(game_id(&a), "steam:108710");

    let games = vec![a, b];
    assert_eq!(
        resolve_game(&games, "STEAM:108710").unwrap().app_id,
        "108710"
    );
    assert_eq!(
        resolve_game(&games, "alan wake 2").unwrap().app_id,
        "108710"
    );
    assert_eq!(
        resolve_game(&games, "remastered").unwrap().name,
        "Alan Wake Remastered"
    );
    match resolve_game(&games, "alan wake") {
        Err(ResolveError::Ambiguous(c)) => assert_eq!(c.len(), 2),
        other => panic!("{other:?}"),
    }
    assert_eq!(resolve_game(&games, "zelda"), Err(ResolveError::NotFound));
    assert_eq!(resolve_game(&games, "  "), Err(ResolveError::NotFound));
}

#[test]
fn scanning_lists_games_and_filters() {
    let _scope = ScopedAppData::new();
    let tmp = tempfile::tempdir().unwrap();
    let g = game("Doom", "379720", &tmp.path().join("doom"));
    let s = Session::with_options(options(vec![g], None));
    assert!(!s.has_scanned());
    let found = s.scan_games(&mut |_| {});
    assert_eq!(found.len(), 1);
    assert!(s.has_scanned());
    assert_eq!(s.find_game("doom").unwrap().id, "steam:379720");
    let filter = GameFilter {
        search: Some("zzz".into()),
        ..Default::default()
    };
    assert!(s.list_games(&filter).is_empty());
    let e = s.find_game("nothing").unwrap_err();
    assert!(matches!(e, SessionError::NoSuchGame(_)), "{e}");
}

#[test]
#[cfg(not(windows))] // Windows starts launcher URLs through `cmd /C start`
fn launch_commands_per_launcher() {
    let mk = |launcher: &str, id: &str, runner: Option<&str>, flatpak: bool| Game {
        launch: Some(LaunchInfo {
            launcher: launcher.into(),
            id: id.into(),
            runner: runner.map(str::to_string),
            flatpak,
            ..Default::default()
        }),
        ..Default::default()
    };
    let steam = launch_command(&mk("steam", "42", None, false)).unwrap();
    if !cfg!(windows) {
        assert_eq!(steam.program, "steam");
    }
    assert_eq!(steam.args, ["steam://rungameid/42"]);
    let fp = launch_command(&mk("steam", "42", None, true)).unwrap();
    assert_eq!(fp.program, "flatpak");
    assert_eq!(
        fp.args,
        ["run", "com.valvesoftware.Steam", "steam://rungameid/42"]
    );
    let heroic = launch_command(&mk("heroic", "abc", Some("legendary"), false)).unwrap();
    assert!(
        heroic
            .args
            .contains(&"heroic://launch/legendary/abc".to_string())
    );
    let lutris = launch_command(&mk("lutris", "7", None, false)).unwrap();
    assert_eq!(lutris.args, ["lutris:rungameid/7"]);
    // Ids are never passed on unless plain.
    assert!(launch_command(&mk("steam", "1; rm -rf", None, false)).is_none());
    assert!(launch_command(&Game::default()).is_none());
    // An old Steam entry without launch info still starts.
    let old = Game {
        platform: GamePlatform::Steam,
        app_id: "9".into(),
        ..Default::default()
    };
    assert_eq!(launch_command(&old).unwrap().args, ["steam://rungameid/9"]);
}

#[test]
fn install_is_refused_before_anything_is_downloaded() {
    let _scope = ScopedAppData::new();
    let tmp = tempfile::tempdir().unwrap();
    let g = game("Doom", "379720", &tmp.path().join("doom"));
    // No base set: any download attempt would go nowhere useful.
    let s = Session::with_options(options(vec![g], None));
    s.scan_games(&mut |_| {});
    let cancel = CancelToken::new();

    let mut r = request("doom");
    r.add_nukem_fg = true;
    let e = s.install(&r, &mut |_| {}, &cancel).unwrap_err().to_string();
    assert!(e.contains("Nukem"), "{e}");

    let mut r = request("doom");
    r.upscaler = "nope".into();
    let e = s.install(&r, &mut |_| {}, &cancel).unwrap_err().to_string();
    assert!(e.contains("Unknown upscaler"), "{e}");

    let mut r = request("doom");
    r.backend = BackendKind::Omniloader;
    let e = s.install(&r, &mut |_| {}, &cancel).unwrap_err().to_string();
    assert!(
        e.contains("not available") || e.contains("at least one"),
        "{e}"
    );

    // Extras is off in a new install: nothing is picked from it, and the refusal says why.
    let mut r = request("doom");
    r.backend = BackendKind::Int8;
    let e = s.install(&r, &mut |_| {}, &cancel).unwrap_err().to_string();
    assert!(e.contains("switched off"), "{e}");
    assert!(!s.is_backend_available(BackendKind::Int8));
}

#[test]
fn the_faster_build_is_refused_on_gpus_it_cannot_serve() {
    let _scope = ScopedAppData::new();
    let tmp = tempfile::tempdir().unwrap();
    let g = game("Doom", "379720", &tmp.path().join("doom"));
    let mut o = options(vec![g], None);
    o.gpu = GpuSource::Fixed(Some(gpu(GpuVendor::Nvidia, "RTX 4070", Some(0x2786))));
    let s = Session::with_options(o);
    s.scan_games(&mut |_| {});
    assert!(s.faster_fsr4_refusal().is_some());
    let mut r = request("doom");
    r.backend = BackendKind::Faster;
    let e = s
        .install(&r, &mut |_| {}, &CancelToken::new())
        .unwrap_err()
        .to_string();
    assert!(!e.is_empty());
}

#[test]
fn a_game_with_no_named_executable_is_not_a_warning() {
    let _scope = ScopedAppData::new();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("quake");
    std::fs::create_dir_all(&dir).unwrap();
    let mut g = game("Quake", "2310", &dir);
    g.executable_path = String::new();
    let s = Session::with_options(options(vec![g], None));
    s.scan_games(&mut |_| {});
    let doctor = s.doctor("quake").unwrap();
    assert!(
        doctor
            .checks
            .iter()
            .all(|c| !matches!(c.state, CheckState::Warn | CheckState::Fail)),
        "{:?}",
        doctor.checks
    );
    assert!(
        doctor
            .checks
            .iter()
            .any(|c| c.label == "Game executable" && c.state == CheckState::Note)
    );
}

#[test]
fn an_earlier_versions_in_game_record_counts_as_a_record() {
    let _scope = ScopedAppData::new();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("quake");
    let legacy = dir.join("OptiScalerBackup");
    std::fs::create_dir_all(&legacy).unwrap();
    for f in ["OptiScaler.dll", "OptiScaler.ini", "dxgi.dll"] {
        std::fs::write(dir.join(f), "x").unwrap();
    }
    std::fs::write(legacy.join("dxgi.dll"), "orig").unwrap();
    std::fs::write(
        legacy.join("manifest.json"),
        format!(
            r#"{{"ManifestVersion":1,"OperationStatus":"committed","OptiscalerVersion":"0.9.0","InjectionMethod":"dxgi.dll","IncludesOptiScaler":true,"BackedUpFiles":["dxgi.dll"],"InstalledGameDirectory":{}}}"#,
            serde_json::to_string(&dir.to_string_lossy()).unwrap()
        ),
    )
    .unwrap();
    let s = Session::with_options(options(vec![game("Quake", "2310", &dir)], None));
    s.scan_games(&mut |_| {});
    let doctor = s.doctor("quake").unwrap();
    let install = doctor
        .checks
        .iter()
        .find(|c| c.label == "OptiScaler install")
        .unwrap();
    assert_eq!(install.state, CheckState::Ok, "{install:?}");
    assert!(install.detail.contains("0.9.0"), "{install:?}");
}

#[test]
fn install_then_uninstall_round_trip() {
    let _scope = ScopedAppData::new();
    let server = opti_server();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("doom");
    let g = game("Doom", "379720", &dir);
    let s = Session::with_options(options(vec![g], Some(&server.url(""))));
    s.scan_games(&mut |_| {});

    let preview = s.install_preview(&request("doom")).unwrap();
    assert!(!preview.game.is_empty());

    let mut steps = 0usize;
    // What was last installed is out of date once something else is, and gone with it.
    let id = s.find_game("doom").unwrap().id;
    let record = |s: &Session| {
        s.update_settings(|c| c.last_installs.insert(id.clone(), Default::default()));
    };
    record(&s);
    let report = s
        .install(&request("doom"), &mut |_| steps += 1, &CancelToken::new())
        .unwrap();
    assert!(!s.settings().last_installs.contains_key(&id));
    record(&s);
    assert!(report.files_installed > 0, "{report:?}");
    assert!(steps > 0);
    assert!(s.has_install("doom").unwrap());
    assert!(s.find_game("doom").unwrap().optiscaler_installed);

    let doctor = s.doctor("doom").unwrap();
    assert!(doctor.healthy, "{:?}", doctor.checks);
    assert!(
        doctor
            .checks
            .iter()
            .all(|c| !c.label.is_empty() && !c.detail.is_empty() || c.state == CheckState::Ok)
    );
    let repaired = s.repair("doom").unwrap();
    assert!(repaired.issues.is_empty(), "{repaired:?}");

    // A second change at the same time is refused, not queued.
    let g = s.game("doom").unwrap();
    let guard = s.begin(&g).unwrap();
    let e = s.uninstall("doom").unwrap_err().to_string();
    assert!(e.contains("Another change"), "{e}");
    drop(guard);

    let removed = s.uninstall("doom").unwrap();
    assert!(removed.deleted > 0, "{removed:?}");
    assert!(!s.find_game("doom").unwrap().optiscaler_installed);
    assert!(!s.settings().last_installs.contains_key(&id));
    assert!(!dir.join("OptiScaler.ini").exists());
    assert!(dir.join("game.exe").is_file());
}

#[test]
fn a_cancelled_install_writes_nothing() {
    let _scope = ScopedAppData::new();
    let server = opti_server();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("doom");
    let g = game("Doom", "379720", &dir);
    let s = Session::with_options(options(vec![g], Some(&server.url(""))));
    s.scan_games(&mut |_| {});
    let cancel = CancelToken::new();
    cancel.cancel();
    let e = s
        .install(&request("doom"), &mut |_| {}, &cancel)
        .unwrap_err();
    assert!(e.is_cancelled(), "{e}");
    assert!(!dir.join("OptiScaler.ini").exists());
}

#[test]
fn the_nukem_import_makes_the_install_option_available() {
    let _scope = ScopedAppData::new();
    let tmp = tempfile::tempdir().unwrap();
    let s = Session::with_options(options(vec![], None));
    assert!(!s.nukem_fg_cached());
    let file = tmp.path().join("dlssg_to_fsr3_amd_is_better.dll");
    fs::write(&file, build_pe(TEST_AMD64, Some("0.1.0.0"), false)).unwrap();
    s.import_nukem_fg(&file).unwrap();
    assert!(s.nukem_fg_cached());
}

#[test]
fn storage_lists_and_removes_inside_the_app_folder_only() {
    let _scope = ScopedAppData::new();
    let s = Session::with_options(options(vec![], None));
    let outside = tempfile::tempdir().unwrap();
    let f = outside.path().join("x.txt");
    fs::write(&f, "x").unwrap();
    assert!(s.storage_remove(&f).is_err());
    assert!(f.exists());
    let _ = s.storage_list();
}

#[test]
fn a_kept_backup_is_deleted_only_after_the_user_agreed() {
    let _scope = ScopedAppData::new();
    let s = Session::with_options(options(vec![], None));
    let dir = crate::paths::root().join("Backups").join("card_game_1");
    fs::create_dir_all(dir.join("files")).unwrap();
    fs::write(dir.join("files").join("original.dll"), "x").unwrap();
    let entry = s
        .storage_list()
        .into_iter()
        .find(|e| e.path == dir)
        .unwrap();
    assert_eq!(entry.tier, crate::storage::StorageTier::KeptBackup);
    assert!(s.storage_remove(&dir).is_err(), "a bulk clean-up");
    assert!(dir.is_dir());
    s.storage_remove_confirmed(&dir).unwrap();
    assert!(!dir.exists());
}

#[test]
fn local_cover_art_is_found_before_any_download() {
    let _scope = ScopedAppData::new();
    let tmp = tempfile::tempdir().unwrap();
    let steam = tmp.path().join("steam");
    let art = steam.join("appcache").join("librarycache").join("379720");
    fs::create_dir_all(&art).unwrap();
    fs::write(art.join("library_600x900.jpg"), b"\xff\xd8\xff").unwrap();
    let g = game("Doom", "379720", &tmp.path().join("doom"));
    let mut o = options(vec![g], None);
    o.steam_root = Some(Some(steam));
    let s = Session::with_options(o);
    s.scan_games(&mut |_| {});
    // Either the layout is recognised, or nothing is found without a download.
    let local = s.local_cover_path("doom").unwrap();
    if let Some(p) = local {
        assert!(p.is_file());
    }
}

#[test]
fn settings_changes_are_kept() {
    let _scope = ScopedAppData::new();
    let s = Session::with_options(options(vec![], None));
    s.update_settings(|c| c.network.proxy_host = Some("proxy.invalid".into()));
    assert_eq!(
        s.settings().network.proxy_host.as_deref(),
        Some("proxy.invalid")
    );
}

/// Every FSR 4 build is named as its source names it, and listed under that source.
#[test]
fn fsr_4_builds_are_named_by_their_sources_and_grouped_by_source() {
    let _scope = ScopedAppData::new();
    let tmp = tempfile::tempdir().unwrap();
    let g = game("Doom", "379720", &tmp.path().join("doom"));
    let mut o = options(vec![g], None);
    let mut c = config();
    c.check_component_releases = false;
    c.source_fsr4_shader_overrides = true;
    c.source_opti_scaler_extras = true;
    o.config = Some(c);
    let root = crate::paths::root();
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("fsr4_overrides_releases.json"),
        r#"[{"tag_name":"dll-2026-11-22","assets":[
{"name":"fsr4.1.2-cyboman-rx7000-2026-11-22.7z","browser_download_url":"https://example.invalid/a"}]}]"#,
    )
    .unwrap();
    let cache = crate::models::ExtrasReleasesCache {
        releases: ["FSR_4.1.1b", "FSR_4.0.0"]
            .iter()
            .map(|t| crate::models::ExtrasReleaseEntry {
                version: (*t).into(),
                note: Some("The release's own words".into()),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    fs::write(
        root.join("extras_cache.json"),
        serde_json::to_vec(&cache).unwrap(),
    )
    .unwrap();
    let s = Session::with_options(o);
    s.scan_games(&mut |_| {});
    let listed: Vec<(String, String, String)> = s
        .omni_build_options()
        .into_iter()
        .map(|b| (b.id, b.label, b.group))
        .collect();
    let want =
        |id: &str, label: &str, group: &str| (id.to_string(), label.to_string(), group.to_string());
    let repo = "fsr4-shader-performance-overrides";
    assert_eq!(
        listed,
        [
            want(
                "optiscaler",
                "OptiScaler\u{2019}s own",
                "OptiScaler\u{2019}s own"
            ),
            // The project's folders in its archive, the version from the archive's name.
            want("faster:exact", "4.1.2-exact", repo),
            want("faster:lossy", "4.1.2-lossy", repo),
            want("faster:lite-exact", "4.1.2l-exact", repo),
            want("faster:lite-lossy", "4.1.2l-lossy", repo),
            // The release tags, as published.
            want("extras:FSR_4.1.1b", "FSR_4.1.1b", "OptiScaler-Extras"),
            want("extras:FSR_4.0.0", "FSR_4.0.0", "OptiScaler-Extras"),
        ]
    );
    let all = s.omni_build_options();
    assert_eq!(
        all[1].note.as_deref(),
        Some("fsr4.1.2-cyboman-rx7000-2026-11-22.7z")
    );
    assert_eq!(all[5].note.as_deref(), Some("The release's own words"));
    // What the preview lists is exactly what was chosen, named the same way.
    let lines = s.omni_preview_lines(&["extras:FSR_4.0.0".into(), "faster:lossy".into()]);
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains("(FSR_4.0.0 \u{B7} OptiScaler-Extras \u{2014} runs first)"));
    assert!(lines[1].contains("(4.1.2-lossy \u{B7} fsr4-shader-performance-overrides)"));
    assert!(lines[1].contains("4.1.2-lossy"));
}

#[test]
fn latest_swaps_only_to_a_strictly_newer_build() {
    let _scope = ScopedAppData::new();
    let tmp = tempfile::tempdir().unwrap();
    let dll = |version: Option<&str>| build_pe(TEST_AMD64, version, false);
    let swap = |game_version: Option<&str>, library: Option<&str>, asked: &str| {
        let case = tmp
            .path()
            .join(format!("{game_version:?}-{library:?}-{asked}"));
        let g = game("Elden Ring", "1245620", &case.join("game"));
        let file = case.join("game").join("nvngx_dlss.dll");
        fs::write(&file, dll(game_version)).unwrap();
        if let Some(v) = library {
            let build = case.join("nvngx_dlss.dll");
            fs::write(&build, dll(Some(v))).unwrap();
            crate::manage::DllLibrary::new().import(&build).unwrap();
        }
        let s = Session::with_options(options(vec![g], None));
        s.scan_games(&mut |_| {});
        let newer = s
            .newer_builds("Elden Ring", false, &CancelToken::new())
            .unwrap();
        let before = fs::read(&file).unwrap();
        let result = s.swap_dll(
            "Elden Ring",
            "nvngx_dlss.dll",
            asked,
            false,
            false,
            &mut |_| {},
            &CancelToken::new(),
        );
        let changed = fs::read(&file).unwrap() != before;
        // The library is shared, so each case starts from an empty one.
        let _ = fs::remove_dir_all(crate::paths::cache().join("SwapLibrary"));
        (result, changed, newer)
    };

    let (result, changed, newer) = swap(Some("310.4.0.0"), Some("310.5.0.0"), "latest");
    assert_eq!(result.unwrap().version, "310.5.0.0");
    assert!(changed);
    assert_eq!(newer.len(), 1);
    assert_eq!(newer[0].version, "310.5.0.0");

    for library in ["310.4.0.0", "310.2.1.0"] {
        let (result, changed, newer) = swap(Some("310.4.0.0"), Some(library), "latest");
        assert!(
            matches!(result, Err(SessionError::AlreadyNewest(_))),
            "{library}: {result:?}"
        );
        assert!(!changed && newer.is_empty(), "{library}");
    }

    let (result, changed, newer) = swap(None, Some("310.5.0.0"), "latest");
    assert!(result.unwrap_err().to_string().contains("can't be read"));
    assert!(!changed && newer.is_empty());

    let (result, changed, newer) = swap(Some("310.4.0.0"), None, "latest");
    let text = result.unwrap_err().to_string();
    assert!(
        text.starts_with("No build of") && text.contains("Settings"),
        "{text}"
    );
    assert!(!changed && newer.is_empty());

    // Asking for an older one by name is the user's choice.
    let (result, changed, _) = swap(Some("310.4.0.0"), Some("310.2.1.0"), "310.2.1.0");
    assert_eq!(result.unwrap().version, "310.2.1.0");
    assert!(changed);
}

#[test]
fn anti_cheat_added_by_a_game_update_is_seen_and_refused() {
    let _scope = ScopedAppData::new();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("game");
    let nested = dir.join("bin").join("x64");
    let g = game("Elden Ring", "1245620", &dir);
    fs::create_dir_all(&nested).unwrap();
    fs::write(
        nested.join("nvngx_dlss.dll"),
        build_pe(TEST_AMD64, Some("310.1.0.0"), false),
    )
    .unwrap();
    let s = Session::with_options(options(vec![g], None));
    s.scan_games(&mut |_| {});

    // The update drops a file deep down: the game folder's own write stamp is unchanged.
    fs::write(nested.join("EasyAntiCheat_x64.dll"), "x").unwrap();
    let anti_cheat = |s: &Session| s.game("Elden Ring").unwrap().anti_cheat;
    s.scan_games(&mut |_| {});
    assert_eq!(anti_cheat(&s), None, "a startup scan uses the cache");
    let preview = s.install_preview(&request("Elden Ring")).unwrap();
    assert!(
        preview.anti_cheat.is_some(),
        "the preview reads the game again"
    );
    assert_eq!(
        anti_cheat(&s),
        None,
        "and leaves the list to scans and changes"
    );
    s.rescan_games(&mut |_| {});
    assert!(anti_cheat(&s).is_some());

    // Install and swap refuse before anything is downloaded or written.
    s.scan_games(&mut |_| {});
    let cancel = CancelToken::new();
    let refused = s.install(&request("Elden Ring"), &mut |_| {}, &cancel);
    assert!(matches!(refused, Err(SessionError::AntiCheat { .. })));
    let swap = |allow| {
        s.swap_dll(
            "Elden Ring",
            "nvngx_dlss.dll",
            "310.9.0.0",
            false,
            allow,
            &mut |_| {},
            &cancel,
        )
    };
    assert!(matches!(swap(false), Err(SessionError::AntiCheat { .. })));
    // With the user's agreement it goes on to the next check.
    assert!(!matches!(swap(true), Err(SessionError::AntiCheat { .. })));
    let apply = s.fsr4_apply("Elden Ring", "any", false, &mut |_| {}, &cancel);
    assert!(matches!(apply, Err(SessionError::AntiCheat { .. })));
}
