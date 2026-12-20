// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Ports of the service tests in tests/UpscalerManager.Core.Tests/DllSwapTests.cs, plus
//! tests for swaps recorded the C# way, rollback, and paths outside the game folder.

use crate::components::fidelityfx_layout::FidelityFxRole;
use crate::hash;
use crate::models::{InstallationManifest, SwapManifest, SwappedCopy, SwappedFile};
use crate::pe::test_data::{TEST_AMD64, build_pe};
use crate::swap::dll::*;
use crate::swap::fixtures::*;
use serde_json::json;
use std::fs;
use std::path::Path;

fn two_copies(env: &mut Env, name: &str, root_v: &str, nested_v: &str, sub: &str) {
    env.game_dll(name, root_v);
    let nested = env.nested(name, nested_v, sub);
    env.game.detected_components = vec![env.component(name, root_v), nested];
}

fn stored(svc: &DllSwapService, env: &Env, relative: &str) -> std::path::PathBuf {
    svc.store().files_dir(&env.game_dir).join(relative)
}

#[test]
fn every_copy_of_a_dll_in_a_game_is_one_slot() {
    let mut env = Env::new();
    two_copies(
        &mut env,
        "nvngx_dlss.dll",
        "310.1.0.0",
        "310.1.0.0",
        "Engine/Binaries",
    );
    let svc = env.service();
    let slot = env.slot(&svc, "nvngx_dlss.dll");
    assert_eq!(slot.copy_count(), 2);
    // Shallowest first.
    assert_eq!(slot.copies[0].directory, env.game_dir.to_string_lossy());
}

#[test]
fn the_same_directory_reached_twice_is_one_copy() {
    let mut env = Env::new();
    env.game_dll("nvngx_dlss.dll", "310.1.0.0");
    env.game.detected_components = vec![
        env.component("nvngx_dlss.dll", "310.1.0.0"),
        env.component("nvngx_dlss.dll", "310.1.0.0"),
    ];
    let svc = env.service();
    assert_eq!(env.slot(&svc, "nvngx_dlss.dll").copy_count(), 1);
}

#[test]
fn only_files_actually_present_get_a_swap_row() {
    let mut env = Env::new();
    env.game.detected_components = vec![env.component("nvngx_dlss.dll", "310.1.0.0")];
    assert!(env.service().slots(&env.game).is_empty());
}

#[test]
fn copies_at_different_versions_are_flagged() {
    let mut env = Env::new();
    two_copies(
        &mut env,
        "nvngx_dlss.dll",
        "310.1.0.0",
        "300.0.0.0",
        "Binaries",
    );
    let svc = env.service();
    assert!(env.slot(&svc, "nvngx_dlss.dll").versions_differ());
}

#[test]
fn swapping_writes_to_every_copy() {
    let mut env = Env::new();
    two_copies(
        &mut env,
        "nvngx_dlss.dll",
        "310.1.0.0",
        "310.1.0.0",
        "Engine/Binaries",
    );
    let svc = env.service();
    let build = env.build("nvngx_dlss.dll", "310.3.0.0");
    let swapped = svc
        .swap(&env.game, &env.slot(&svc, "nvngx_dlss.dll"), &build)
        .unwrap();

    assert_eq!(swapped.copies.len(), 2);
    let expected = fs::read(&build.path).unwrap();
    for copy in &swapped.copies {
        assert_eq!(
            fs::read(Path::new(&copy.directory).join("nvngx_dlss.dll")).unwrap(),
            expected
        );
    }
}

#[test]
fn each_copys_original_is_stored_separately() {
    let mut env = Env::new();
    two_copies(
        &mut env,
        "nvngx_dlss.dll",
        "310.1.0.0",
        "300.0.0.0",
        "Engine/Binaries",
    );
    let svc = env.service();
    let swapped = svc
        .swap(
            &env.game,
            &env.slot(&svc, "nvngx_dlss.dll"),
            &env.build("nvngx_dlss.dll", "310.3.0.0"),
        )
        .unwrap();

    let paths: std::collections::HashSet<String> = swapped
        .copies
        .iter()
        .map(|c| c.backup_relative.to_lowercase())
        .collect();
    assert_eq!(paths.len(), 2);
    for copy in &swapped.copies {
        assert!(stored(&svc, &env, &copy.backup_relative).is_file());
    }
    assert!(
        swapped
            .copies
            .iter()
            .any(|c| c.original_version.as_deref() == Some("310.1.0.0"))
    );
    assert!(
        swapped
            .copies
            .iter()
            .any(|c| c.original_version.as_deref() == Some("300.0.0.0"))
    );
}

#[test]
fn reverting_puts_every_copy_back() {
    let mut env = Env::new();
    two_copies(
        &mut env,
        "nvngx_dlss.dll",
        "310.1.0.0",
        "300.0.0.0",
        "Engine/Binaries",
    );
    let root = env.game_dir.join("nvngx_dlss.dll");
    let deep = env.game_dir.join("Engine/Binaries/nvngx_dlss.dll");
    let (root_before, deep_before) = (fs::read(&root).unwrap(), fs::read(&deep).unwrap());

    let svc = env.service();
    let swapped = svc
        .swap(
            &env.game,
            &env.slot(&svc, "nvngx_dlss.dll"),
            &env.build("nvngx_dlss.dll", "310.3.0.0"),
        )
        .unwrap();
    svc.revert(&env.game, &swapped, false).unwrap();

    assert_eq!(fs::read(&root).unwrap(), root_before);
    assert_eq!(fs::read(&deep).unwrap(), deep_before);
    assert!(svc.load_manifest(&env.game).unwrap().files.is_empty());
    assert!(!svc.has_swaps(&env.game));
    // The stored originals went with the record.
    assert!(!stored(&svc, &env, &swapped.copies[0].backup_relative).exists());
}

#[test]
fn a_swap_keeps_the_original_byte_for_byte_at_the_legacy_path() {
    let mut env = Env::new();
    let target = env.game_dll("nvngx_dlss.dll", "310.1.0.0");
    let before = fs::read(&target).unwrap();
    env.game.detected_components = vec![env.component("nvngx_dlss.dll", "310.1.0.0")];
    let svc = env.service();
    let swapped = svc
        .swap(
            &env.game,
            &env.slot(&svc, "nvngx_dlss.dll"),
            &env.build("nvngx_dlss.dll", "310.3.0.0"),
        )
        .unwrap();

    assert_eq!(swapped.installed_version, "310.3.0.0");
    assert_eq!(swapped.original_version.as_deref(), Some("310.1.0.0"));
    assert_ne!(fs::read(&target).unwrap(), before);
    // The first copy keeps the pre-multi-copy path so an older build could still revert it.
    let copy = &swapped.copies[0];
    assert_eq!(
        copy.backup_relative.replace('\\', "/"),
        "swaps/nvngx_dlss.dll"
    );
    assert_eq!(copy.directory, swapped.installed_in_directory);
    assert_eq!(copy.original_sha256, swapped.original_sha256);
    assert_eq!(copy.installed_sha256, swapped.installed_sha256);
    assert_eq!(
        fs::read(stored(&svc, &env, "swaps/nvngx_dlss.dll")).unwrap(),
        before
    );
    assert!(svc.has_swaps(&env.game));
}

#[test]
fn a_second_swap_does_not_re_back_up_any_copy() {
    let mut env = Env::new();
    two_copies(
        &mut env,
        "nvngx_dlss.dll",
        "310.1.0.0",
        "310.1.0.0",
        "Binaries",
    );
    let svc = env.service();
    svc.swap(
        &env.game,
        &env.slot(&svc, "nvngx_dlss.dll"),
        &env.build("nvngx_dlss.dll", "310.2.0.0"),
    )
    .unwrap();
    let second = svc
        .swap(
            &env.game,
            &env.slot(&svc, "nvngx_dlss.dll"),
            &env.build("nvngx_dlss.dll", "310.3.0.0"),
        )
        .unwrap();

    assert_eq!(second.copies.len(), 2);
    for copy in &second.copies {
        assert_eq!(copy.original_version.as_deref(), Some("310.1.0.0"));
        assert_eq!(
            file_version(&stored(&svc, &env, &copy.backup_relative)),
            "310.1.0.0"
        );
    }
    let record = svc.load_manifest(&env.game).unwrap();
    assert_eq!(record.files.len(), 1);
    assert_eq!(record.files[0].installed_version, "310.3.0.0");
}

#[test]
fn a_dll_that_was_not_there_before_is_deleted_on_revert() {
    let mut env = Env::new();
    env.game_dll("libxess.dll", "2.0.1.0");
    env.game.detected_components = vec![env.component("libxess.dll", "2.0.1.0")];
    let svc = env.service();
    let mut slot = env.slot(&svc, "libxess.dll");
    // An "add this one too" swap: the slot names a file that is not on disk.
    slot.file_name = "libxess_dx11.dll".into();
    let record = svc
        .swap(&env.game, &slot, &env.build("libxess_dx11.dll", "2.0.1.0"))
        .unwrap();
    let added = env.game_dir.join("libxess_dx11.dll");
    assert!(!record.existed_before);
    assert!(added.is_file());

    svc.revert(&env.game, &record, false).unwrap();
    assert!(!added.exists());
}

#[test]
fn one_copy_disappearing_is_not_a_stale_swap_but_all_gone_is() {
    let mut env = Env::new();
    two_copies(
        &mut env,
        "nvngx_dlss.dll",
        "310.1.0.0",
        "310.1.0.0",
        "Binaries",
    );
    let svc = env.service();
    svc.swap(
        &env.game,
        &env.slot(&svc, "nvngx_dlss.dll"),
        &env.build("nvngx_dlss.dll", "310.3.0.0"),
    )
    .unwrap();

    fs::remove_file(env.game_dir.join("Binaries/nvngx_dlss.dll")).unwrap();
    assert_eq!(svc.forget_stale_swaps(&env.game).unwrap(), 0);
    fs::remove_file(env.game_dir.join("nvngx_dlss.dll")).unwrap();
    assert_eq!(svc.forget_stale_swaps(&env.game).unwrap(), 1);
    assert!(svc.load_manifest(&env.game).unwrap().files.is_empty());
    // The original may be the only copy left, so it stays.
    assert!(stored(&svc, &env, "swaps/nvngx_dlss.dll").is_file());
}

// ── A record written by the C# app ──────────────────────────────────────────

#[test]
fn a_record_written_before_multi_copy_support_still_reverts() {
    let mut env = Env::new();
    let target = env.game_dll("nvngx_dlss.dll", "310.1.0.0");
    env.game.detected_components = vec![env.component("nvngx_dlss.dll", "310.1.0.0")];
    let original = fs::read(&target).unwrap();

    // Stage the file and backup exactly as the old C# code would have left them.
    let svc = env.service();
    svc.store()
        .backup_file(
            &env.game_dir,
            &env.game_dir,
            "nvngx_dlss.dll",
            Some("swaps/nvngx_dlss.dll"),
        )
        .unwrap();
    fs::write(&target, build_pe(TEST_AMD64, Some("310.3.0.0"), false)).unwrap();
    let record = json!({
        "ManifestVersion": 1,
        "GameName": "Test Game",
        "Files": [{
            "FileName": "nvngx_dlss.dll",
            "InstalledInDirectory": env.game_dir.to_string_lossy(),
            "InstalledVersion": "310.3.0.0",
            "SourceLabel": "imported",
            "InstalledSha256": hash::sha256(&target),
            "OriginalVersion": "310.1.0.0",
            "OriginalSha256": hash::sha256(stored(&svc, &env, "swaps/nvngx_dlss.dll")),
            "ExistedBefore": true,
            "SwappedAtUtc": "2025-01-02T03:04:05.1234567Z"
        }]
    });
    let root = svc.store().backup_root(&env.game_dir);
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("swaps.json"),
        serde_json::to_string_pretty(&record).unwrap(),
    )
    .unwrap();

    let loaded = svc.load_manifest(&env.game).unwrap();
    let file = &loaded.files[0];
    assert_eq!(file.copies.len(), 1);
    assert_eq!(
        file.copies[0].backup_relative.replace('\\', "/"),
        "swaps/nvngx_dlss.dll"
    );
    assert_eq!(standing_of(Some(file)), SwapStanding::Intact);

    svc.revert(&env.game, file, false).unwrap();
    assert_eq!(fs::read(&target).unwrap(), original);
}

#[test]
fn a_multi_copy_swap_laid_out_the_csharp_way_is_undone() {
    let mut env = Env::new();
    two_copies(
        &mut env,
        "nvngx_dlss.dll",
        "310.1.0.0",
        "300.0.0.0",
        "Engine/Binaries",
    );
    let root_file = env.game_dir.join("nvngx_dlss.dll");
    let deep_dir = env.game_dir.join("Engine/Binaries");
    let deep_file = deep_dir.join("nvngx_dlss.dll");
    let (root_before, deep_before) = (fs::read(&root_file).unwrap(), fs::read(&deep_file).unwrap());

    let svc = env.service();
    // C# layout: first copy at swaps/<file>, the second at swaps/<slug>/<file>.
    let deep_rel = "swaps/Engine_Binaries/nvngx_dlss.dll";
    svc.store()
        .backup_file(
            &env.game_dir,
            &env.game_dir,
            "nvngx_dlss.dll",
            Some("swaps/nvngx_dlss.dll"),
        )
        .unwrap();
    svc.store()
        .backup_file(&env.game_dir, &deep_dir, "nvngx_dlss.dll", Some(deep_rel))
        .unwrap();
    let new = build_pe(TEST_AMD64, Some("310.3.0.0"), false);
    fs::write(&root_file, &new).unwrap();
    fs::write(&deep_file, &new).unwrap();
    let installed = hash::sha256(&root_file);
    let record = json!({
        "ManifestVersion": 1, "GameName": "Test Game",
        "Files": [{
            "FileName": "nvngx_dlss.dll", "InstalledInDirectory": env.game_dir.to_string_lossy(),
            "InstalledVersion": "310.3.0.0", "SourceLabel": "from Other Game",
            "InstalledSha256": installed, "OriginalVersion": "310.1.0.0", "ExistedBefore": true,
            "SwappedAtUtc": "2025-01-02T03:04:05.1234567Z",
            "Copies": [
                {"Directory": env.game_dir.to_string_lossy(), "InstalledSha256": installed,
                 "OriginalVersion": "310.1.0.0", "ExistedBefore": true, "BackupRelative": "swaps/nvngx_dlss.dll"},
                {"Directory": deep_dir.to_string_lossy(), "InstalledSha256": installed,
                 "OriginalVersion": "300.0.0.0", "ExistedBefore": true, "BackupRelative": deep_rel}
            ]
        }]
    });
    let dir = svc.store().backup_root(&env.game_dir);
    fs::write(
        dir.join("swaps.json"),
        serde_json::to_string_pretty(&record).unwrap(),
    )
    .unwrap();

    let loaded = svc.load_manifest(&env.game).unwrap();
    assert_eq!(loaded.files[0].copies.len(), 2);
    svc.revert(&env.game, &loaded.files[0], false).unwrap();
    assert_eq!(fs::read(&root_file).unwrap(), root_before);
    assert_eq!(fs::read(&deep_file).unwrap(), deep_before);
    assert!(svc.load_manifest(&env.game).unwrap().files.is_empty());
}

#[test]
fn what_this_app_writes_reads_back_with_the_csharp_field_names() {
    let mut env = Env::new();
    env.game_dll("nvngx_dlss.dll", "310.1.0.0");
    env.game.detected_components = vec![env.component("nvngx_dlss.dll", "310.1.0.0")];
    let svc = env.service();
    svc.swap(
        &env.game,
        &env.slot(&svc, "nvngx_dlss.dll"),
        &env.build("nvngx_dlss.dll", "310.3.0.0"),
    )
    .unwrap();
    let text =
        fs::read_to_string(svc.store().backup_root(&env.game_dir).join("swaps.json")).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let file = &value["Files"][0];
    for key in [
        "FileName",
        "InstalledInDirectory",
        "InstalledVersion",
        "SourceLabel",
        "InstalledSha256",
        "OriginalSha256",
        "ExistedBefore",
        "SwappedAtUtc",
        "Copies",
    ] {
        assert!(file.get(key).is_some(), "missing {key}");
    }
    assert!(file["Copies"][0].get("BackupRelative").is_some());
}

// ── Refusals ────────────────────────────────────────────────────────────────

#[test]
fn reverting_is_refused_when_any_copy_is_no_longer_ours() {
    let mut env = Env::new();
    two_copies(
        &mut env,
        "nvngx_dlss.dll",
        "310.1.0.0",
        "310.1.0.0",
        "Binaries",
    );
    let svc = env.service();
    let swapped = svc
        .swap(
            &env.game,
            &env.slot(&svc, "nvngx_dlss.dll"),
            &env.build("nvngx_dlss.dll", "310.3.0.0"),
        )
        .unwrap();
    let patched = env.game_dir.join("Binaries/nvngx_dlss.dll");
    fs::write(&patched, build_pe(TEST_AMD64, Some("320.0.0.0"), false)).unwrap();

    let err = svc
        .revert(&env.game, &swapped, false)
        .unwrap_err()
        .to_string();
    assert!(err.contains("Binaries") && err.contains("no longer the build this app installed"));
    // Nothing was touched, so the root copy is still ours.
    assert_eq!(
        file_version(&env.game_dir.join("nvngx_dlss.dll")),
        "310.3.0.0"
    );

    svc.revert(&env.game, &swapped, true).unwrap();
    assert_eq!(
        file_version(&env.game_dir.join("nvngx_dlss.dll")),
        "310.1.0.0"
    );
}

#[test]
fn a_swap_is_refused_while_something_runs_in_the_game_folder() {
    if !Path::new("/proc").is_dir() {
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let host = exe.parent().unwrap();
    assert!(running_process_in(host).is_some());

    let env = Env::new();
    let mut game = env.game.clone();
    game.install_path = host.to_string_lossy().into_owned();
    game.detected_components = vec![env.component("nvngx_dlss.dll", "310.1.0.0")];
    let dll = put(host, "nvngx_dlss.dll", "310.1.0.0");
    let svc = env.service();
    let result = {
        let slot = svc.slots(&game).remove(0);
        svc.swap(&game, &slot, &env.build("nvngx_dlss.dll", "310.3.0.0"))
    };
    let _ = fs::remove_file(&dll);
    let err = result.unwrap_err().to_string();
    assert!(err.contains("running"), "{err}");
}

#[test]
fn nothing_runs_out_of_a_missing_or_empty_directory() {
    assert!(running_process_in(Path::new("/nonexistent/game")).is_none());
    assert!(running_process_in(Path::new("")).is_none());
    let env = Env::new();
    assert!(running_process_in(&env.game_dir).is_none());
}

#[test]
fn a_swap_refuses_a_directory_outside_the_game_folder() {
    let mut env = Env::new();
    env.game_dll("nvngx_dlss.dll", "310.1.0.0");
    env.game.detected_components = vec![env.component("nvngx_dlss.dll", "310.1.0.0")];
    let outside = env.tmp.path().join("elsewhere");
    let victim = put(&outside, "nvngx_dlss.dll", "1.0.0.0");
    let before = fs::read(&victim).unwrap();

    let svc = env.service();
    let mut slot = env.slot(&svc, "nvngx_dlss.dll");
    slot.copies.push(crate::swap::dll::SwapCopy {
        directory: outside.to_string_lossy().into_owned(),
        version: Some("1.0.0.0".into()),
        fsr_version: None,
        file_name: "nvngx_dlss.dll".into(),
    });
    let err = svc
        .swap(&env.game, &slot, &env.build("nvngx_dlss.dll", "310.3.0.0"))
        .unwrap_err();
    assert!(matches!(err, SwapError::Refused(_)), "{err}");
    assert_eq!(fs::read(&victim).unwrap(), before);
    // Nothing was written in the game either.
    assert_eq!(
        file_version(&env.game_dir.join("nvngx_dlss.dll")),
        "310.1.0.0"
    );

    // ..and a ".." that climbs out is no better.
    slot.copies.pop();
    slot.copies.push(crate::swap::dll::SwapCopy {
        directory: format!("{}/../elsewhere", env.game_dir.display()),
        version: None,
        fsr_version: None,
        file_name: "nvngx_dlss.dll".into(),
    });
    assert!(
        svc.swap(&env.game, &slot, &env.build("nvngx_dlss.dll", "310.3.0.0"))
            .is_err()
    );
    assert_eq!(fs::read(&victim).unwrap(), before);
}

#[test]
fn a_record_naming_a_directory_outside_the_game_is_not_reverted() {
    let env = Env::new();
    let outside = env.tmp.path().join("elsewhere");
    let victim = put(&outside, "nvngx_dlss.dll", "1.0.0.0");
    let before = fs::read(&victim).unwrap();
    let svc = env.service();
    let record = SwappedFile {
        file_name: "nvngx_dlss.dll".into(),
        copies: vec![SwappedCopy {
            directory: outside.to_string_lossy().into_owned(),
            existed_before: false,
            ..SwappedCopy::default()
        }],
        ..SwappedFile::default()
    };
    let err = svc.revert(&env.game, &record, true).unwrap_err();
    assert!(matches!(err, SwapError::Refused(_)));
    assert_eq!(fs::read(&victim).unwrap(), before);

    // A file name that climbs is refused as well.
    let sneaky = SwappedFile {
        file_name: "../x.dll".into(),
        copies: vec![SwappedCopy {
            directory: env.game_dir.to_string_lossy().into_owned(),
            existed_before: false,
            ..SwappedCopy::default()
        }],
        ..SwappedFile::default()
    };
    assert!(svc.revert(&env.game, &sneaky, true).is_err());
}

#[test]
fn a_swap_that_fails_midway_is_rolled_back() {
    let mut env = Env::new();
    two_copies(
        &mut env,
        "nvngx_dlss.dll",
        "310.1.0.0",
        "310.1.0.0",
        "Binaries",
    );
    let root = env.game_dir.join("nvngx_dlss.dll");
    let before = fs::read(&root).unwrap();
    let svc = env.service();
    let slot = env.slot(&svc, "nvngx_dlss.dll");

    // The second copy cannot be written: a folder has taken the file's name.
    let nested = env.game_dir.join("Binaries/nvngx_dlss.dll");
    fs::remove_file(&nested).unwrap();
    fs::create_dir(&nested).unwrap();

    let err = svc
        .swap(&env.game, &slot, &env.build("nvngx_dlss.dll", "310.3.0.0"))
        .unwrap_err();
    assert!(matches!(err, SwapError::Failed(_)));
    assert!(err.to_string().contains("put back"), "{err}");
    // The copy written first is back to the game's own build, and nothing is recorded.
    assert_eq!(fs::read(&root).unwrap(), before);
    assert!(svc.load_manifest(&env.game).unwrap().files.is_empty());
    assert!(!stored(&svc, &env, "swaps/nvngx_dlss.dll").exists());
    assert!(!svc.has_swaps(&env.game));
    assert!(!env.game_dir.join("nvngx_dlss.dll.um-tmp").exists());
}

#[test]
fn a_stale_stored_original_is_never_replaced() {
    // An earlier swap was forgotten (the backup kept); the game has since been patched.
    // The old original must not be taken for the patched file's backup, nor replaced.
    let mut env = Env::new();
    let target = env.game_dll("nvngx_dlss.dll", "310.1.0.0");
    env.game.detected_components = vec![env.component("nvngx_dlss.dll", "310.1.0.0")];
    let svc = env.service();
    let swapped = svc
        .swap(
            &env.game,
            &env.slot(&svc, "nvngx_dlss.dll"),
            &env.build("nvngx_dlss.dll", "310.3.0.0"),
        )
        .unwrap();
    fs::write(&target, build_pe(TEST_AMD64, Some("310.9.1.0"), false)).unwrap();
    svc.revert_what_remains(&env.game, &swapped).unwrap();
    let kept = fs::read(stored(&svc, &env, "swaps/nvngx_dlss.dll")).unwrap();
    let patched = fs::read(&target).unwrap();

    let err = svc
        .swap(
            &env.game,
            &env.slot(&svc, "nvngx_dlss.dll"),
            &env.build("nvngx_dlss.dll", "310.4.0.0"),
        )
        .unwrap_err();
    assert!(err.to_string().contains("Nothing was changed"));
    assert_eq!(fs::read(&target).unwrap(), patched);
    assert_eq!(
        fs::read(stored(&svc, &env, "swaps/nvngx_dlss.dll")).unwrap(),
        kept
    );
}

#[test]
fn a_swap_with_a_different_name_or_missing_build_is_refused() {
    let mut env = Env::new();
    env.game_dll("nvngx_dlss.dll", "310.1.0.0");
    env.game.detected_components = vec![env.component("nvngx_dlss.dll", "310.1.0.0")];
    let svc = env.service();
    let slot = env.slot(&svc, "nvngx_dlss.dll");

    let wrong = env.build("libxess.dll", "2.0.0.0");
    assert!(
        svc.swap(&env.game, &slot, &wrong)
            .unwrap_err()
            .to_string()
            .contains("keep its own name")
    );

    let mut gone = env.build("nvngx_dlss.dll", "310.3.0.0");
    fs::remove_file(&gone.path).unwrap();
    assert!(matches!(
        svc.swap(&env.game, &slot, &gone).unwrap_err(),
        SwapError::MissingFile(_)
    ));
    gone.file_name = "NVNGX_DLSS.DLL".into();
}

#[test]
fn a_corrupt_swap_record_is_refused_rather_than_treated_as_no_swaps() {
    let env = Env::new();
    let svc = env.service();
    let root = svc.store().backup_root(&env.game_dir);
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("swaps.json"), "{ not json").unwrap();

    assert!(matches!(
        svc.load_manifest(&env.game),
        Err(SwapError::Refused(_))
    ));
    // Describing the game still works, and the backup is treated as needed.
    assert!(svc.slots(&env.game).is_empty());
    assert!(svc.has_swaps(&env.game));
    assert!(svc.has_swaps_for_directory(&env.game_dir));
}

// ── FidelityFX generations ──────────────────────────────────────────────────

#[test]
fn a_fidelityfx_runtime_gets_a_swap_row_and_one_sdk1_runtime_replaces_another() {
    let mut env = Env::new();
    let name = "amd_fidelityfx_dx12.dll";
    let target = env.game_dll(name, "1.0.1.38338");
    env.game.detected_components = vec![env.component(name, "1.0.1.38338")];
    let svc = env.service();
    let slot = env.slot(&svc, name);
    assert!(slot.verdict.allowed && !slot.is_retired());

    let build = env.build(name, "1.0.1.41314");
    assert!(cross_generation_reason_for_path(&slot, &build.path).is_none());
    svc.swap(&env.game, &slot, &build).unwrap();
    assert_eq!(fs::read(&target).unwrap(), fs::read(&build.path).unwrap());
}

#[test]
fn an_sdk1_runtime_cannot_land_on_a_game_running_the_sdk2_loader_and_vice_versa() {
    let mut env = Env::new();
    let name = "amd_fidelityfx_dx12.dll";
    let target = env.game_dll(name, "2.3.0.2740");
    env.game.detected_components = vec![env.component(name, "2.3.0.2740")];
    let svc = env.service();
    let slot = env.slot(&svc, name);
    assert_eq!(current_role(&slot), FidelityFxRole::Loader);

    let build = env.build(name, "1.0.1.41314");
    let why = cross_generation_reason_for_path(&slot, &build.path).unwrap();
    assert!(why.contains("SDK 2 loader"));
    let before = fs::read(&target).unwrap();
    let err = svc.swap(&env.game, &slot, &build).unwrap_err().to_string();
    assert!(err.contains("SDK 2.0.0"));
    assert_eq!(fs::read(&target).unwrap(), before);

    // The other way round.
    fs::write(&target, build_pe(TEST_AMD64, Some("1.0.1.38338"), false)).unwrap();
    env.game.detected_components = vec![env.component(name, "1.0.1.38338")];
    let slot = env.slot(&svc, name);
    let loader = env.build(name, "2.3.0.2740");
    assert!(cross_generation_reason_for_path(&slot, &loader.path).is_some());
}

#[test]
fn the_guard_leaves_every_other_file_alone() {
    let mut env = Env::new();
    env.game_dll("nvngx_dlss.dll", "310.1.0.0");
    env.game.detected_components = vec![env.component("nvngx_dlss.dll", "310.1.0.0")];
    let svc = env.service();
    let build = env.build("nvngx_dlss.dll", "310.3.0.0");
    assert!(
        cross_generation_reason_for_path(&env.slot(&svc, "nvngx_dlss.dll"), &build.path).is_none()
    );
}

#[test]
fn an_existing_swap_of_a_retired_file_keeps_its_row_so_it_can_be_undone() {
    let mut env = Env::new();
    let target = env.game_dll("amdxcffx64.dll", "1.0.1.38338");
    env.game.detected_components = vec![env.component("amdxcffx64.dll", "1.0.1.38338")];
    let original = fs::read(&target).unwrap();

    let svc = env.service();
    svc.store()
        .backup_file(
            &env.game_dir,
            &env.game_dir,
            "amdxcffx64.dll",
            Some("swaps/amdxcffx64.dll"),
        )
        .unwrap();
    fs::write(&target, build_pe(TEST_AMD64, Some("1.0.1.41314"), false)).unwrap();
    let record = SwappedFile {
        file_name: "amdxcffx64.dll".into(),
        installed_in_directory: env.game_dir.to_string_lossy().into_owned(),
        installed_version: "1.0.1.41314".into(),
        source_label: "from the DLSS Swapper archive".into(),
        installed_sha256: hash::sha256(&target),
        original_version: Some("1.0.1.38338".into()),
        ..SwappedFile::default()
    };
    let root = svc.store().backup_root(&env.game_dir);
    fs::create_dir_all(&root).unwrap();
    let manifest = SwapManifest {
        game_name: "Test Game".into(),
        files: vec![record],
        ..SwapManifest::default()
    };
    fs::write(
        root.join("swaps.json"),
        crate::models::json::to_string(&manifest).unwrap(),
    )
    .unwrap();

    let slots = svc.slots(&env.game);
    let slot = &slots[0];
    assert!(slot.is_retired() && slot.is_ours());
    assert!(!slot.verdict.allowed);
    assert!(slot.verdict.reason.contains("does not swap"));
    assert!(svc.has_swaps_for_directory(&env.game_dir));

    svc.revert(&env.game, slot.swapped.as_ref().unwrap(), false)
        .unwrap();
    assert_eq!(fs::read(&target).unwrap(), original);
    assert!(svc.load_manifest(&env.game).unwrap().files.is_empty());
}

// ── When a game patches a swapped file ──────────────────────────────────────

#[test]
fn an_intact_swap_reads_as_intact() {
    let mut env = Env::new();
    env.game_dll("nvngx_dlss.dll", "310.1.0.0");
    env.game.detected_components = vec![env.component("nvngx_dlss.dll", "310.1.0.0")];
    let svc = env.service();
    let swapped = svc
        .swap(
            &env.game,
            &env.slot(&svc, "nvngx_dlss.dll"),
            &env.build("nvngx_dlss.dll", "310.3.0.0"),
        )
        .unwrap();
    assert_eq!(standing_of(Some(&swapped)), SwapStanding::Intact);
    assert_eq!(replaced_copies(&swapped), 0);
    assert_eq!(standing_of(None), SwapStanding::NotOurs);
}

#[test]
fn a_game_patching_the_file_is_not_a_dead_end() {
    let mut env = Env::new();
    let target = env.game_dll("nvngx_dlss.dll", "310.1.0.0");
    env.game.detected_components = vec![env.component("nvngx_dlss.dll", "310.1.0.0")];
    let svc = env.service();
    let swapped = svc
        .swap(
            &env.game,
            &env.slot(&svc, "nvngx_dlss.dll"),
            &env.build("nvngx_dlss.dll", "310.3.0.0"),
        )
        .unwrap();
    fs::write(&target, build_pe(TEST_AMD64, Some("310.9.1.0"), false)).unwrap();
    let patched = fs::read(&target).unwrap();

    assert_eq!(standing_of(Some(&swapped)), SwapStanding::Replaced);
    let refused = svc
        .revert(&env.game, &swapped, false)
        .unwrap_err()
        .to_string();
    assert!(refused.contains("no longer the build this app installed"));

    let left = svc.revert_what_remains(&env.game, &swapped).unwrap();
    assert_eq!(left, vec![env.game_dir.to_string_lossy().into_owned()]);
    assert_eq!(fs::read(&target).unwrap(), patched);
    assert!(svc.load_manifest(&env.game).unwrap().files.is_empty());
    assert!(!svc.has_swaps(&env.game));
    assert!(!svc.has_swaps_for_directory(&env.game_dir));
    // The original is kept, not deleted.
    assert!(stored(&svc, &env, &swapped.copies[0].backup_relative).is_file());
}

#[test]
fn a_partly_patched_swap_puts_back_what_is_still_ours() {
    let mut env = Env::new();
    two_copies(
        &mut env,
        "nvngx_dlss.dll",
        "310.1.0.0",
        "310.1.0.0",
        "Engine/Binaries",
    );
    let root = env.game_dir.join("nvngx_dlss.dll");
    let deep = env.game_dir.join("Engine/Binaries/nvngx_dlss.dll");
    let deep_before = fs::read(&deep).unwrap();
    let svc = env.service();
    let swapped = svc
        .swap(
            &env.game,
            &env.slot(&svc, "nvngx_dlss.dll"),
            &env.build("nvngx_dlss.dll", "310.3.0.0"),
        )
        .unwrap();
    fs::write(&root, build_pe(TEST_AMD64, Some("310.9.1.0"), false)).unwrap();
    let patched = fs::read(&root).unwrap();

    assert_eq!(standing_of(Some(&swapped)), SwapStanding::PartlyReplaced);
    assert_eq!(replaced_copies(&swapped), 1);
    let left = svc.revert_what_remains(&env.game, &swapped).unwrap();
    assert_eq!(left, vec![env.game_dir.to_string_lossy().into_owned()]);
    assert_eq!(fs::read(&root).unwrap(), patched);
    assert_eq!(fs::read(&deep).unwrap(), deep_before);
    assert!(svc.load_manifest(&env.game).unwrap().files.is_empty());
}

#[test]
fn forgetting_an_intact_swap_is_just_a_revert() {
    let mut env = Env::new();
    let target = env.game_dll("libxess.dll", "2.0.0.0");
    env.game.detected_components = vec![env.component("libxess.dll", "2.0.0.0")];
    let original = fs::read(&target).unwrap();
    let svc = env.service();
    let swapped = svc
        .swap(
            &env.game,
            &env.slot(&svc, "libxess.dll"),
            &env.build("libxess.dll", "2.0.2.0"),
        )
        .unwrap();
    assert!(
        svc.revert_what_remains(&env.game, &swapped)
            .unwrap()
            .is_empty()
    );
    assert_eq!(fs::read(&target).unwrap(), original);
}

// ── Living alongside OptiScaler ─────────────────────────────────────────────

fn optiscaler_manifest(env: &Env, svc: &DllSwapService, files: &[&str]) {
    let manifest = InstallationManifest {
        operation_status: "committed".into(),
        installed_game_directory: Some(env.game_dir.to_string_lossy().into_owned()),
        installed_files: files.iter().map(|s| s.to_string()).collect(),
        ..InstallationManifest::default()
    };
    svc.store().save_manifest(&env.game_dir, &manifest).unwrap();
}

#[test]
fn swapping_a_file_optiscaler_installed_is_refused() {
    let mut env = Env::new();
    env.game_dll("libxess.dll", "2.0.1.0");
    env.game.detected_components = vec![env.component("libxess.dll", "2.0.1.0")];
    let svc = env.service();
    optiscaler_manifest(&env, &svc, &["OptiScaler.dll", "libxess.dll"]);

    let slot = env.slot(&svc, "libxess.dll");
    assert!(!slot.verdict.allowed);
    assert!(
        slot.verdict
            .reason
            .contains("OptiScaler installed this copy")
    );
    let err = svc
        .swap(&env.game, &slot, &env.build("libxess.dll", "2.1.0.0"))
        .unwrap_err();
    assert!(err.to_string().contains("OptiScaler"));
}

#[test]
fn dlss_is_swappable_even_with_optiscaler_installed() {
    let mut env = Env::new();
    env.game_dll("nvngx_dlss.dll", "310.1.0.0");
    env.game.detected_components = vec![env.component("nvngx_dlss.dll", "310.1.0.0")];
    let svc = env.service();
    optiscaler_manifest(&env, &svc, &["OptiScaler.dll", "OptiScaler.ini"]);
    assert!(env.slot(&svc, "nvngx_dlss.dll").verdict.allowed);
}

#[test]
fn installing_optiscaler_reports_which_swaps_it_would_overwrite() {
    let mut env = Env::new();
    env.game_dll("libxess.dll", "2.0.1.0");
    env.game_dll("nvngx_dlss.dll", "310.1.0.0");
    env.game.detected_components = vec![
        env.component("libxess.dll", "2.0.1.0"),
        env.component("nvngx_dlss.dll", "310.1.0.0"),
    ];
    let svc = env.service();
    svc.swap(
        &env.game,
        &env.slot(&svc, "libxess.dll"),
        &env.build("libxess.dll", "2.1.0.0"),
    )
    .unwrap();
    svc.swap(
        &env.game,
        &env.slot(&svc, "nvngx_dlss.dll"),
        &env.build("nvngx_dlss.dll", "310.3.0.0"),
    )
    .unwrap();
    assert_eq!(
        svc.swaps_optiscaler_would_overwrite(&env.game),
        vec!["libxess.dll"]
    );
}

#[test]
fn backup_paths_are_distinct_per_directory_and_safe() {
    let a = backup_relative_for("/g", "/g", "x.dll", "swaps");
    let b = backup_relative_for("/g", "/g/Engine/Binaries", "x.dll", "swaps");
    let c = backup_relative_for("/g", "/g/Engine_Binaries", "x.dll", "swaps");
    assert_eq!(a.replace('\\', "/"), "swaps/root/x.dll");
    assert_eq!(b.replace('\\', "/"), "swaps/Engine_Binaries/x.dll");
    assert_eq!(b, c); // same slug is the C# behaviour; first-come directories are told apart by the record
    assert!(!backup_relative_for("/g", "/elsewhere/../..", "x.dll", "swaps").contains(".."));
}
