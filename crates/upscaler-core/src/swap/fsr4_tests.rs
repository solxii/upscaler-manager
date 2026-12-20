// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Ports of the service tests in tests/UpscalerManager.Core.Tests/Fsr4SwapTests.cs (the
//! planner's own tests live with it in components::fsr4_swap).

use super::*;
use crate::components::fidelityfx_layout::FidelityFxRole;
use crate::models::{InstallationManifest, SwapManifest, SwappedFile};
use crate::pe::test_data::{
    TEST_AMD64, build_pe, build_pe_exporting, build_versioned_pe_exporting,
};
use crate::swap::dll::{DllSwapService, SwapStanding};
use crate::swap::fixtures::Env;
use std::fs;

const FFX: [&str; 5] = [
    "ffxConfigure",
    "ffxCreateContext",
    "ffxDestroyContext",
    "ffxDispatch",
    "ffxQuery",
];

fn module(version: &str) -> Vec<u8> {
    build_versioned_pe_exporting(version, &FFX, None, None)
}

fn put(dir: &Path, name: &str, bytes: Vec<u8>) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, bytes).unwrap();
    path
}

fn version(path: &Path) -> String {
    pe::inspect(path)
        .unwrap()
        .file_version
        .unwrap_or_else(|| "none".into())
}

struct Fsr4Env {
    env: Env,
    exe_dir: PathBuf,
    sources: PathBuf,
    service: Fsr4SwapService,
}

impl Fsr4Env {
    fn new() -> Self {
        let env = Env::new();
        let exe_dir = env.game_dir.join("bin").join("x64");
        fs::create_dir_all(&exe_dir).unwrap();
        let sources = env.tmp.path().join("sources");
        fs::create_dir_all(&sources).unwrap();
        let service = Fsr4SwapService::new().unwrap();
        Self {
            env,
            exe_dir,
            sources,
            service,
        }
    }

    fn monolith(&self) -> PathBuf {
        put(
            &self.exe_dir,
            "amd_fidelityfx_dx12.dll",
            build_pe(TEST_AMD64, Some("1.0.1.41314"), false),
        )
    }

    fn sources(&self, loader: bool, frame_generation: bool) -> Fsr4Sources {
        let upscaler = put(
            &self.sources,
            "amd_fidelityfx_upscaler_dx12.dll",
            module("4.1.1.2740"),
        );
        let loader_file = loader.then(|| {
            fidelityfx_files::identify(&put(
                &self.sources,
                "amd_fidelityfx_loader_dx12.dll",
                module("2.3.0.2740"),
            ))
            .unwrap()
        });
        let frames = frame_generation.then(|| {
            fidelityfx_files::identify(&put(
                &self.sources,
                "amd_fidelityfx_framegeneration_dx12.dll",
                module("4.0.1.2740"),
            ))
            .unwrap()
        });
        Fsr4Sources {
            upscaler_path: upscaler,
            label: "Test build".into(),
            upscaler_version: Some("4.1.1.2740".into()),
            loader: loader_file,
            frame_generation: frames,
        }
    }

    fn prepare(&self, loader: bool, frames: bool) -> (Fsr4Plan, Fsr4Sources) {
        let sources = self.sources(loader, frames);
        (self.service.plan(&self.env.game, &sources, None), sources)
    }

    fn stored(&self, relative: &str) -> PathBuf {
        self.service
            .store()
            .files_dir(&self.env.game_dir)
            .join(relative)
    }
}

// ── Where the files come from ───────────────────────────────────────────────

#[test]
fn an_upscaler_under_the_name_amd_uses_is_accepted() {
    let f = Fsr4Env::new();
    let upscaler = read_upscaler(&put(
        &f.sources,
        "amd_fidelityfx_upscaler_dx12.dll",
        module("4.1.1.2740"),
    ))
    .unwrap();
    assert_eq!(upscaler.version.as_deref(), Some("4.1.1.2740"));
}

#[test]
fn a_driver_style_build_is_not_usable_without_a_host() {
    let f = Fsr4Env::new();
    let path = put(
        &f.sources,
        "amdxcffx64.dll",
        build_pe_exporting(&["UpdateFfxApiProvider"]),
    );
    assert!(read_upscaler(&path).unwrap_err().contains("driver-style"));
}

#[test]
fn a_file_under_another_name_needs_an_fsr_version_table() {
    let f = Fsr4Env::new();
    let bare = put(&f.sources, "my-build.dll", build_pe_exporting(&FFX));
    assert!(read_upscaler(&bare).unwrap_err().contains("version table"));

    let mut table = build_pe_exporting(&FFX);
    table.extend_from_slice(b"4.1.1\x003.1.5\x00");
    assert!(read_upscaler(&put(&f.sources, "my-fsr4.dll", table)).is_ok());
}

#[test]
fn the_loader_and_frame_generation_are_found_in_a_release_even_under_the_old_name() {
    let f = Fsr4Env::new();
    let release = vec![
        put(&f.sources, "amd_fidelityfx_dx12.dll", module("2.3.0.2740")),
        put(
            &f.sources,
            "amd_fidelityfx_upscaler_dx12.dll",
            module("4.1.1.2740"),
        ),
        put(
            &f.sources,
            "amd_fidelityfx_framegeneration_dx12.dll",
            module("4.0.1.2740"),
        ),
    ];
    let (loader, frames) = find_companions(&release);
    assert_eq!(loader.unwrap().file_name(), "amd_fidelityfx_dx12.dll");
    assert_eq!(
        frames.unwrap().file_name(),
        "amd_fidelityfx_framegeneration_dx12.dll"
    );
}

#[test]
fn an_sdk1_runtime_is_not_a_loader() {
    let f = Fsr4Env::new();
    let files = vec![
        put(
            &f.sources,
            "amd_fidelityfx_dx12.dll",
            build_pe(TEST_AMD64, Some("1.0.1.41314"), false),
        ),
        put(
            &f.sources,
            "amd_fidelityfx_framegeneration_dx12.dll",
            module("4.0.1.2740"),
        ),
    ];
    let (loader, frames) = find_companions(&files);
    assert!(loader.is_none());
    assert!(frames.is_none()); // a module of nobody's set is not paired with a loader
}

// ── Doing it, and undoing it ────────────────────────────────────────────────

#[test]
fn a_set_is_written_and_every_byte_comes_back() {
    let f = Fsr4Env::new();
    let runtime = f.monolith();
    let original = fs::read(&runtime).unwrap();
    let (plan, sources) = f.prepare(true, true);

    let manifest = f.service.apply(&f.env.game, &plan, &sources).unwrap();

    assert_eq!(version(&runtime), "2.3.0.2740");
    assert_eq!(
        version(&f.exe_dir.join("amd_fidelityfx_upscaler_dx12.dll")),
        "4.1.1.2740"
    );
    assert_eq!(
        version(&f.exe_dir.join("amd_fidelityfx_framegeneration_dx12.dll")),
        "4.0.1.2740"
    );
    assert_eq!(manifest.files.len(), 3);
    assert!(f.service.is_active(&f.env.game));
    assert_eq!(
        standing_of(f.service.current(&f.env.game).as_ref()),
        SwapStanding::Intact
    );

    let replaced: Vec<_> = manifest.files.iter().filter(|x| x.existed_before).collect();
    assert_eq!(replaced.len(), 1);
    assert_eq!(
        fs::read(f.stored(&replaced[0].backup_relative)).unwrap(),
        original
    );
    assert_eq!(
        manifest.files.iter().filter(|x| !x.existed_before).count(),
        2
    );

    f.service.revert(&f.env.game, false).unwrap();

    assert_eq!(fs::read(&runtime).unwrap(), original);
    assert!(!f.exe_dir.join("amd_fidelityfx_upscaler_dx12.dll").exists());
    assert!(
        !f.exe_dir
            .join("amd_fidelityfx_framegeneration_dx12.dll")
            .exists()
    );
    assert!(!f.service.is_active(&f.env.game));
    assert!(!f.stored(&replaced[0].backup_relative).exists());
}

#[test]
fn a_split_games_upscaler_comes_back_too() {
    let f = Fsr4Env::new();
    let upscaler = put(
        &f.exe_dir,
        "amd_fidelityfx_upscaler_dx12.dll",
        module("4.0.3.604"),
    );
    let loader = put(
        &f.exe_dir,
        "amd_fidelityfx_loader_dx12.dll",
        module("2.1.0.604"),
    );
    let (upscaler_before, loader_before) =
        (fs::read(&upscaler).unwrap(), fs::read(&loader).unwrap());
    let (plan, sources) = f.prepare(true, true);

    f.service.apply(&f.env.game, &plan, &sources).unwrap();
    assert_eq!(version(&upscaler), "4.1.1.2740");
    assert_eq!(fs::read(&loader).unwrap(), loader_before); // not part of the set

    f.service.revert(&f.env.game, false).unwrap();
    assert_eq!(fs::read(&upscaler).unwrap(), upscaler_before);
}

#[test]
fn the_fallback_writes_the_upscaler_over_the_old_file_and_reverts_it() {
    let f = Fsr4Env::new();
    let runtime = f.monolith();
    let original = fs::read(&runtime).unwrap();
    let (plan, sources) = f.prepare(false, false);

    let manifest = f.service.apply(&f.env.game, &plan, &sources).unwrap();
    assert_eq!(version(&runtime), "4.1.1.2740");
    assert!(manifest.loses_frame_generation);
    assert!(!f.exe_dir.join("amd_fidelityfx_upscaler_dx12.dll").exists());

    f.service.revert(&f.env.game, false).unwrap();
    assert_eq!(fs::read(&runtime).unwrap(), original);
}

#[test]
fn every_copy_is_backed_up_separately() {
    let f = Fsr4Env::new();
    let first = f.monolith();
    let second = put(
        &f.env.game_dir.join("Engine/ThirdParty"),
        "amd_fidelityfx_dx12.dll",
        build_pe(TEST_AMD64, Some("1.0.2.38022"), false),
    );
    let (plan, sources) = f.prepare(true, true);

    f.service.apply(&f.env.game, &plan, &sources).unwrap();
    assert_eq!(version(&first), "2.3.0.2740");
    assert_eq!(version(&second), "2.3.0.2740");

    f.service.revert(&f.env.game, false).unwrap();
    assert_eq!(version(&first), "1.0.1.41314");
    assert_eq!(version(&second), "1.0.2.38022"); // not the first copy's original
}

#[test]
fn it_is_refused_while_optiscaler_is_installed() {
    let mut f = Fsr4Env::new();
    let runtime = f.monolith();
    let before = fs::read(&runtime).unwrap();
    let (plan, sources) = f.prepare(true, true);
    f.env.game.is_optiscaler_installed = true;

    let err = f.service.apply(&f.env.game, &plan, &sources).unwrap_err();
    assert!(err.to_string().contains("OptiScaler"));
    assert_eq!(fs::read(&runtime).unwrap(), before);
    assert!(!f.service.is_active(&f.env.game));
}

#[test]
fn it_is_refused_over_a_tracked_optiscaler_install() {
    let f = Fsr4Env::new();
    f.monolith();
    let (plan, sources) = f.prepare(true, true);
    f.service
        .store()
        .save_manifest(&f.env.game_dir, &InstallationManifest::default())
        .unwrap();
    assert!(
        f.service
            .apply(&f.env.game, &plan, &sources)
            .unwrap_err()
            .to_string()
            .contains("OptiScaler")
    );
}

#[test]
fn it_is_refused_while_a_fidelityfx_file_is_swapped_the_other_way() {
    let f = Fsr4Env::new();
    let runtime = f.monolith();
    let (plan, sources) = f.prepare(true, true);
    let root = f.service.store().backup_root(&f.env.game_dir);
    fs::create_dir_all(&root).unwrap();
    let manifest = SwapManifest {
        files: vec![SwappedFile {
            file_name: "amd_fidelityfx_dx12.dll".into(),
            ..SwappedFile::default()
        }],
        ..SwapManifest::default()
    };
    fs::write(root.join("swaps.json"), json::to_string(&manifest).unwrap()).unwrap();

    let before = fs::read(&runtime).unwrap();
    let err = f.service.apply(&f.env.game, &plan, &sources).unwrap_err();
    assert!(err.to_string().contains("swapped"));
    assert_eq!(fs::read(&runtime).unwrap(), before);
}

#[test]
fn it_is_refused_while_another_set_is_in_place() {
    let f = Fsr4Env::new();
    f.monolith();
    let (plan, sources) = f.prepare(true, true);
    f.service.apply(&f.env.game, &plan, &sources).unwrap();
    assert!(
        f.service
            .apply(&f.env.game, &plan, &sources)
            .unwrap_err()
            .to_string()
            .contains("already")
    );
}

#[test]
fn it_is_refused_while_the_game_is_running() {
    if !Path::new("/proc").is_dir() {
        return;
    }
    let f = Fsr4Env::new();
    let exe = std::env::current_exe().unwrap();
    let host = exe.parent().unwrap();
    let mut game = f.env.game.clone();
    game.install_path = host.to_string_lossy().into_owned();
    let runtime = put(
        host,
        "amd_fidelityfx_dx12.dll",
        build_pe(TEST_AMD64, Some("1.0.1.41314"), false),
    );
    let result = {
        let sources = f.sources(true, true);
        let files = vec![fidelityfx_files::identify(&runtime).unwrap()];
        let plan = f.service.plan(&game, &sources, Some(&files));
        f.service.apply(&game, &plan, &sources)
    };
    let unchanged = version(&runtime);
    let _ = fs::remove_file(&runtime);
    assert!(result.unwrap_err().to_string().contains("running"));
    assert_eq!(unchanged, "1.0.1.41314");
}

#[test]
fn a_plan_for_nothing_is_refused() {
    let f = Fsr4Env::new();
    let (_, sources) = f.prepare(true, true);
    let err = f
        .service
        .apply(&f.env.game, &Fsr4Plan::refused("nothing"), &sources)
        .unwrap_err();
    assert!(matches!(err, SwapError::Refused(_)));
}

#[test]
fn a_file_that_cannot_be_written_puts_back_what_was_written_before() {
    let f = Fsr4Env::new();
    let runtime = f.monolith();
    let original = fs::read(&runtime).unwrap();
    // The frame generation module's name is taken by a folder, so the copy fails after the
    // upscaler has already gone in: nothing may be left half done.
    fs::create_dir(f.exe_dir.join("amd_fidelityfx_framegeneration_dx12.dll")).unwrap();
    let (plan, sources) = f.prepare(true, true);

    let err = f.service.apply(&f.env.game, &plan, &sources).unwrap_err();
    assert!(matches!(err, SwapError::Failed(_)));
    assert!(err.to_string().contains("put back"), "{err}");
    assert_eq!(fs::read(&runtime).unwrap(), original);
    assert!(!f.exe_dir.join("amd_fidelityfx_upscaler_dx12.dll").exists());
    assert!(!f.service.is_active(&f.env.game));
    assert!(!DllSwapService::with_store(f.service.store().clone()).has_swaps(&f.env.game));
    // No stored original or temp file is left behind either.
    assert!(!f.stored("fsr4swap").exists());
}

#[test]
fn a_patched_file_stops_an_ordinary_undo_and_is_left_alone_by_the_other_one() {
    let f = Fsr4Env::new();
    let runtime = f.monolith();
    let (plan, sources) = f.prepare(true, true);
    f.service.apply(&f.env.game, &plan, &sources).unwrap();

    // The game patches its loader.
    fs::write(&runtime, build_pe(TEST_AMD64, Some("9.9.9.9"), false)).unwrap();
    let patched = fs::read(&runtime).unwrap();

    assert_eq!(
        standing_of(f.service.current(&f.env.game).as_ref()),
        SwapStanding::PartlyReplaced
    );
    assert!(
        f.service
            .revert(&f.env.game, false)
            .unwrap_err()
            .to_string()
            .contains("no longer")
    );
    assert!(f.exe_dir.join("amd_fidelityfx_upscaler_dx12.dll").is_file()); // nothing was touched

    let left = f.service.revert_what_remains(&f.env.game).unwrap();
    assert_eq!(left, vec![runtime.to_string_lossy().into_owned()]);
    assert_eq!(fs::read(&runtime).unwrap(), patched);
    assert!(!f.exe_dir.join("amd_fidelityfx_upscaler_dx12.dll").exists());
    assert!(!f.service.is_active(&f.env.game));
}

#[test]
fn force_restores_the_original_even_over_a_patch() {
    let f = Fsr4Env::new();
    let runtime = f.monolith();
    let original = fs::read(&runtime).unwrap();
    let (plan, sources) = f.prepare(true, true);
    f.service.apply(&f.env.game, &plan, &sources).unwrap();
    fs::write(&runtime, build_pe(TEST_AMD64, Some("9.9.9.9"), false)).unwrap();

    f.service.revert(&f.env.game, true).unwrap();
    assert_eq!(fs::read(&runtime).unwrap(), original);
}

#[test]
fn a_missing_original_backup_keeps_the_record_so_undo_can_be_tried_again() {
    let f = Fsr4Env::new();
    let runtime = f.monolith();
    let (plan, sources) = f.prepare(true, true);
    let manifest = f.service.apply(&f.env.game, &plan, &sources).unwrap();
    let replaced = manifest.files.iter().find(|x| x.existed_before).unwrap();
    fs::remove_file(f.stored(&replaced.backup_relative)).unwrap();

    assert!(matches!(
        f.service.revert(&f.env.game, false),
        Err(SwapError::Failed(_))
    ));
    assert!(f.service.is_active(&f.env.game));
    assert!(runtime.is_file());
}

#[test]
fn the_record_is_forgotten_when_the_game_no_longer_has_the_files() {
    let f = Fsr4Env::new();
    f.monolith();
    let (plan, sources) = f.prepare(true, true);
    f.service.apply(&f.env.game, &plan, &sources).unwrap();
    assert!(!f.service.forget_stale(&f.env.game));

    fs::remove_dir_all(&f.exe_dir).unwrap();
    assert!(f.service.forget_stale(&f.env.game));
    assert!(!f.service.is_active(&f.env.game));
}

// ── How the rest of the app sees it ─────────────────────────────────────────

#[test]
fn the_single_file_swap_list_leaves_the_set_alone() {
    let mut f = Fsr4Env::new();
    f.monolith();
    let (plan, sources) = f.prepare(true, true);
    f.service.apply(&f.env.game, &plan, &sources).unwrap();
    f.env.game.detected_components = vec![f.env.component("amd_fidelityfx_dx12.dll", "2.3.0.2740")];
    f.env.game.detected_components[0].relative_path = "bin/x64/amd_fidelityfx_dx12.dll".into();

    let slots = DllSwapService::with_store(f.service.store().clone()).slots(&f.env.game);
    assert_eq!(slots.len(), 1);
    assert!(!slots[0].verdict.allowed);
    assert!(slots[0].verdict.reason.contains("FSR 4"));
}

#[test]
fn the_storage_page_knows_the_backups_are_needed() {
    let f = Fsr4Env::new();
    f.monolith();
    let swaps = DllSwapService::with_store(f.service.store().clone());
    assert!(!swaps.has_swaps_for_directory(&f.env.game_dir));

    let (plan, sources) = f.prepare(true, true);
    f.service.apply(&f.env.game, &plan, &sources).unwrap();
    assert!(swaps.has_swaps_for_directory(&f.env.game_dir));
    assert!(swaps.has_swaps(&f.env.game));

    f.service.revert(&f.env.game, false).unwrap();
    assert!(!swaps.has_swaps_for_directory(&f.env.game_dir));
}

#[test]
fn a_corrupt_record_is_not_taken_for_nothing_set_up() {
    let f = Fsr4Env::new();
    f.monolith();
    let (plan, sources) = f.prepare(true, true);
    let root = f.service.store().backup_root(&f.env.game_dir);
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join(MANIFEST_FILE_NAME), "{ not json").unwrap();

    assert!(matches!(
        f.service.apply(&f.env.game, &plan, &sources),
        Err(SwapError::Refused(_))
    ));
    assert!(has_record_for_directory(f.service.store(), &f.env.game_dir));
}

// ── Written the C# way, and safety ──────────────────────────────────────────

#[test]
fn a_set_recorded_by_the_csharp_app_is_undone() {
    let f = Fsr4Env::new();
    let runtime = f.monolith();
    let original = fs::read(&runtime).unwrap();
    // Lay it out as the C# app does: original under fsr4swap/<slug>/, record beside it.
    let relative = "fsr4swap/bin_x64/amd_fidelityfx_dx12.dll";
    f.service
        .store()
        .backup_file(
            &f.env.game_dir,
            &f.exe_dir,
            "amd_fidelityfx_dx12.dll",
            Some(relative),
        )
        .unwrap();
    let loader = put(&f.sources, "amd_fidelityfx_dx12.dll", module("2.3.0.2740"));
    fs::copy(&loader, &runtime).unwrap();
    let new = put(
        &f.exe_dir,
        "amd_fidelityfx_upscaler_dx12.dll",
        module("4.1.1.2740"),
    );
    let record = serde_json::json!({
        "ManifestVersion": 1, "GameName": "Test Game", "BuildLabel": "Test build",
        "BuildVersion": "4.1.1.2740", "LosesFrameGeneration": true,
        "AppliedAtUtc": "2025-01-02T03:04:05.1234567Z",
        "Files": [
            {"Directory": f.exe_dir.to_string_lossy(), "FileName": "amd_fidelityfx_dx12.dll",
             "Kind": "loader", "ExistedBefore": true, "OriginalVersion": "1.0.1.41314",
             "OriginalSha256": hash::sha256(f.stored(relative)), "BackupRelative": relative,
             "InstalledSha256": hash::sha256(&runtime)},
            {"Directory": f.exe_dir.to_string_lossy(), "FileName": "amd_fidelityfx_upscaler_dx12.dll",
             "Kind": "upscaler", "ExistedBefore": false, "BackupRelative": "fsr4swap/bin_x64/amd_fidelityfx_upscaler_dx12.dll",
             "InstalledSha256": hash::sha256(&new)}
        ]
    });
    let root = f.service.store().backup_root(&f.env.game_dir);
    fs::write(
        root.join(MANIFEST_FILE_NAME),
        serde_json::to_string_pretty(&record).unwrap(),
    )
    .unwrap();

    assert!(f.service.is_active(&f.env.game));
    assert_eq!(
        standing_of(f.service.current(&f.env.game).as_ref()),
        SwapStanding::Intact
    );
    f.service.revert(&f.env.game, false).unwrap();
    assert_eq!(fs::read(&runtime).unwrap(), original);
    assert!(!new.exists());
    assert!(!f.service.is_active(&f.env.game));
}

#[test]
fn what_this_app_writes_uses_the_csharp_field_names() {
    let f = Fsr4Env::new();
    f.monolith();
    let (plan, sources) = f.prepare(true, true);
    f.service.apply(&f.env.game, &plan, &sources).unwrap();
    let text = fs::read_to_string(
        f.service
            .store()
            .backup_root(&f.env.game_dir)
            .join(MANIFEST_FILE_NAME),
    )
    .unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    for key in [
        "ManifestVersion",
        "GameName",
        "BuildLabel",
        "BuildVersion",
        "LosesFrameGeneration",
        "AppliedAtUtc",
        "Files",
    ] {
        assert!(value.get(key).is_some(), "missing {key}");
    }
    for key in [
        "Directory",
        "FileName",
        "Kind",
        "ExistedBefore",
        "BackupRelative",
        "InstalledSha256",
    ] {
        assert!(value["Files"][0].get(key).is_some(), "missing {key}");
    }
}

#[test]
fn a_plan_that_writes_outside_the_game_folder_is_refused() {
    let f = Fsr4Env::new();
    f.monolith();
    let outside = f.env.tmp.path().join("elsewhere");
    let victim = put(
        &outside,
        "amd_fidelityfx_dx12.dll",
        build_pe(TEST_AMD64, Some("1.0.1.1"), false),
    );
    let before = fs::read(&victim).unwrap();
    let (mut plan, sources) = f.prepare(true, true);
    plan.steps[0].directory = outside.clone();

    let err = f.service.apply(&f.env.game, &plan, &sources).unwrap_err();
    assert!(matches!(err, SwapError::Refused(_)), "{err}");
    assert_eq!(fs::read(&victim).unwrap(), before);
    assert!(!f.service.is_active(&f.env.game));

    // A file name that climbs out is refused too.
    let (mut plan, sources) = f.prepare(true, true);
    plan.steps[0].file_name = "../escape.dll".into();
    assert!(f.service.apply(&f.env.game, &plan, &sources).is_err());
    assert!(!f.env.game_dir.join("escape.dll").exists());
}

#[test]
fn a_record_naming_a_directory_outside_the_game_is_not_undone() {
    let f = Fsr4Env::new();
    let outside = f.env.tmp.path().join("elsewhere");
    let victim = put(
        &outside,
        "amd_fidelityfx_dx12.dll",
        build_pe(TEST_AMD64, Some("1.0.1.1"), false),
    );
    let before = fs::read(&victim).unwrap();
    let manifest = Fsr4SwapManifest {
        files: vec![Fsr4SwapFile {
            directory: outside.to_string_lossy().into_owned(),
            file_name: "amd_fidelityfx_dx12.dll".into(),
            existed_before: false,
            ..Fsr4SwapFile::default()
        }],
        ..Fsr4SwapManifest::default()
    };
    let root = f.service.store().backup_root(&f.env.game_dir);
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join(MANIFEST_FILE_NAME),
        json::to_string(&manifest).unwrap(),
    )
    .unwrap();

    assert!(matches!(
        f.service.revert(&f.env.game, true),
        Err(SwapError::Refused(_))
    ));
    assert!(f.service.revert_what_remains(&f.env.game).is_err());
    assert_eq!(fs::read(&victim).unwrap(), before);
}

#[test]
fn roles_are_read_from_what_is_in_the_game() {
    let f = Fsr4Env::new();
    let files = [fidelityfx_files::identify(&f.monolith()).unwrap()];
    assert_eq!(files[0].role, FidelityFxRole::Monolith);
}
