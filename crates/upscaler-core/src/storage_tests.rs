// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Ports of tests/UpscalerManager.Core.Tests/StorageInventoryTests.cs, and the storage
//! checks in DllSwapTests.cs. The tiers decide whether a delete button appears, so
//! getting them wrong either hides reclaimable space or strands a game.

use super::*;
use crate::backup::compute_game_slug;
use crate::models::InstallationManifest;
use crate::swap::fixtures::Env;
use tempfile::TempDir;

struct Fake {
    _tmp: TempDir,
    root: PathBuf,
    games: PathBuf,
}

impl Fake {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("UpscalerManager");
        let games = tmp.path().join("games");
        fs::create_dir_all(&games).unwrap();
        Self {
            root,
            games,
            _tmp: tmp,
        }
    }

    fn inventory(&self) -> StorageInventory {
        StorageInventory::with_root(self.root.clone(), Vec::new())
    }

    fn game_dir(&self, name: &str) -> PathBuf {
        let dir = self.games.join(name);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn add_backup(&self, game_dir: &Path) -> PathBuf {
        let dir = self.root.join("Backups").join(compute_game_slug(game_dir));
        fs::create_dir_all(dir.join("files")).unwrap();
        fs::write(dir.join("files/original.dll"), "original bytes").unwrap();
        let manifest = InstallationManifest {
            operation_status: "committed".into(),
            installed_game_directory: Some(game_dir.to_string_lossy().into_owned()),
            ..InstallationManifest::default()
        };
        fs::write(
            dir.join("manifest.json"),
            json::to_string(&manifest).unwrap(),
        )
        .unwrap();
        dir
    }

    fn add_cache_version(&self, component: &str, version: &str, bytes: usize) {
        let dir = self.root.join("Cache").join(component).join(version);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("payload.bin"), vec![0u8; bytes]).unwrap();
    }

    fn add_cache_file(&self, folder: &str, name: &str, bytes: usize) {
        let dir = self.root.join("Cache").join(folder);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(name), vec![0u8; bytes]).unwrap();
    }
}

fn tier_of_backup_for(items: &[StorageItem], game_dir: &Path) -> StorageTier {
    let want = game_dir.to_string_lossy();
    items
        .iter()
        .find(|i| i.game_directory.as_deref() == Some(&*want))
        .unwrap()
        .tier
}

#[test]
fn formats_sizes_for_humans() {
    for (bytes, expected) in [
        (0, "0 B"),
        (512, "512 B"),
        (1024, "1 KB"),
        (1536, "1.5 KB"),
        (104_857_600, "100 MB"),
        (1_610_612_736, "1.5 GB"),
    ] {
        assert_eq!(format_size(bytes), expected);
    }
}

#[test]
fn a_live_backup_is_not_deletable_and_everything_else_is() {
    let item = |tier| StorageItem::new(tier, "g", "l", PathBuf::from("/tmp/x"), 10);
    assert!(!item(StorageTier::LiveBackup).can_delete());
    for tier in [
        StorageTier::Downloaded,
        StorageTier::UserImport,
        StorageTier::SpentBackup,
    ] {
        assert!(item(tier).can_delete());
    }
}

#[test]
fn delete_refuses_a_live_backup_even_if_asked_directly() {
    let f = Fake::new();
    let dir = f.root.join("Backups/x");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("keep.txt"), "original").unwrap();
    let item = StorageItem::new(StorageTier::LiveBackup, "Backups", "game", dir.clone(), 8);
    assert!(!f.inventory().delete(&item));
    assert!(dir.is_dir());
}

#[test]
fn delete_refuses_anything_outside_the_app_data_folder() {
    let f = Fake::new();
    let precious = f.game_dir("Precious");
    fs::write(precious.join("save.dat"), "x").unwrap();
    let item = StorageItem::new(StorageTier::Downloaded, "g", "l", precious.clone(), 1);
    assert!(!f.inventory().delete(&item));
    assert!(precious.join("save.dat").is_file());

    // Nor the cache folder itself, nor a path that climbs out of it.
    fs::create_dir_all(f.root.join("Cache")).unwrap();
    let cache = StorageItem::new(StorageTier::Downloaded, "g", "l", f.root.join("Cache"), 0);
    assert!(!f.inventory().delete(&cache));
    let climb = StorageItem::new(
        StorageTier::Downloaded,
        "g",
        "l",
        f.root.join("Cache/../../games/Precious"),
        0,
    );
    assert!(!f.inventory().delete(&climb));
    assert!(precious.join("save.dat").is_file());
}

#[test]
fn delete_removes_a_downloaded_version() {
    let f = Fake::new();
    f.add_cache_version("OptiScaler", "0.9.3", 100);
    let items = f.inventory().scan();
    let item = items.iter().find(|i| i.label == "0.9.3").unwrap();
    assert!(f.inventory().delete(item));
    assert!(!item.path.exists());
}

#[test]
fn backup_of_a_still_installed_game_is_live_and_one_of_a_reverted_game_is_spent() {
    let f = Fake::new();
    let installed = f.game_dir("StillModded");
    fs::write(installed.join("OptiScaler.dll"), "x").unwrap();
    f.add_backup(&installed);
    let reverted = f.game_dir("Reverted");
    f.add_backup(&reverted);

    let items = f.inventory().scan();
    assert_eq!(
        tier_of_backup_for(&items, &installed),
        StorageTier::LiveBackup
    );
    assert_eq!(
        tier_of_backup_for(&items, &reverted),
        StorageTier::SpentBackup
    );
}

#[test]
fn a_backup_is_named_after_the_game_not_the_build_folder() {
    let f = Fake::new();
    let nested = f.game_dir("Cyberpunk 2077/bin/x64");
    f.add_backup(&nested);
    let items = f.inventory().scan();
    let backup = items.iter().find(|i| i.group == "Backups").unwrap();
    assert_eq!(backup.label, "Cyberpunk 2077");
}

#[test]
fn backup_of_a_missing_game_folder_is_kept_until_confirmed() {
    let f = Fake::new();
    let gone = f.game_dir("Uninstalled");
    f.add_backup(&gone);
    fs::remove_dir_all(&gone).unwrap();
    let items = f.inventory().scan();
    let backup = items.iter().find(|i| i.group == "Backups").unwrap();
    assert_eq!(backup.tier, StorageTier::KeptBackup);
    assert!(backup.note.as_deref().unwrap().contains("SD card"));
    assert_eq!(f.inventory().needed_backups().len(), 1);
}

#[test]
fn a_backup_of_an_unknown_or_unreadable_game_is_kept() {
    let f = Fake::new();
    let unknown = f.root.join("Backups/mystery_00000000");
    fs::create_dir_all(unknown.join("files")).unwrap();
    fs::write(unknown.join("files/original.dll"), "x").unwrap();
    let broken = f.root.join("Backups/broken_00000000");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("manifest.json"), "{ not json").unwrap();
    let empty = f.root.join("Backups/empty_00000000");
    fs::create_dir_all(empty.join("files")).unwrap();

    let items = f.inventory().scan();
    let tier = |label: &str| items.iter().find(|i| i.label == label).unwrap().tier;
    assert_eq!(tier("mystery_00000000"), StorageTier::KeptBackup);
    assert_eq!(tier("broken_00000000"), StorageTier::KeptBackup);
    // Nothing in it, so nothing to lose.
    assert_eq!(tier("empty_00000000"), StorageTier::SpentBackup);
}

#[test]
fn an_unfinished_install_keeps_its_originals() {
    let f = Fake::new();
    let game = f.game_dir("Interrupted");
    let dir = f.add_backup(&game);
    let manifest = InstallationManifest {
        operation_status: "in_progress".into(),
        installed_game_directory: Some(game.to_string_lossy().into_owned()),
        ..InstallationManifest::default()
    };
    fs::write(
        dir.join("manifest.json"),
        json::to_string(&manifest).unwrap(),
    )
    .unwrap();
    let items = f.inventory().scan();
    assert_eq!(tier_of_backup_for(&items, &game), StorageTier::KeptBackup);
}

/// A backup folder as a game with only swapped files leaves it: no install manifest.
fn record_only_backup(f: &Fake, record: &str, text: &str) -> StorageItem {
    let dir = f.root.join("Backups/swapped_00000000");
    fs::create_dir_all(dir.join("files")).unwrap();
    fs::write(dir.join("files/original.dll"), "x").unwrap();
    fs::write(dir.join(record), text).unwrap();
    f.inventory()
        .scan()
        .into_iter()
        .find(|i| i.group == "Backups")
        .unwrap()
}

#[test]
fn a_backup_with_only_a_swap_record_is_live_and_named_after_the_game() {
    let records = [
        (
            "swaps.json",
            r#"{ "GameName": "Alan Wake 2", "Files": [ { "FileName": "nvngx_dlss.dll" } ] }"#,
        ),
        (
            "fsr4swap.json",
            r#"{ "GameName": "Alan Wake 2", "Files": [ { "FileName": "x.dll" } ] }"#,
        ),
    ];
    for (name, text) in records {
        for body in [text, "{ not json"] {
            let f = Fake::new();
            let item = record_only_backup(&f, name, body);
            assert_eq!(item.tier, StorageTier::LiveBackup, "{name} {body}");
            if body == text {
                assert_eq!(item.label, "Alan Wake 2");
            }
            assert!(!f.inventory().delete(&item));
            assert!(item.path.join("files/original.dll").is_file());
        }
    }
}

#[test]
fn a_backup_with_an_install_and_a_swap_record_is_live_wherever_the_game_is() {
    for record in ["swaps.json", "fsr4swap.json"] {
        let f = Fake::new();
        let game = f.game_dir("Mixed");
        let dir = f.add_backup(&game);
        fs::write(
            dir.join(record),
            r#"{ "GameName": "Mixed", "Files": [ { "FileName": "x.dll" } ] }"#,
        )
        .unwrap();
        // OptiScaler already gone from the game, then the drive unplugged.
        for gone in [false, true] {
            if gone {
                fs::remove_dir_all(&game).unwrap();
            }
            let items = f.inventory().scan();
            assert_eq!(tier_of_backup_for(&items, &game), StorageTier::LiveBackup);
        }
    }
}

#[test]
fn downloaded_versions_are_separated_from_imported_ones() {
    let f = Fake::new();
    f.add_cache_version("OptiScaler", "0.9.3", 100);
    f.add_cache_version("OptiScaler", "my-build", 100);
    f.add_cache_version("Fakenvapi", "1.2.0", 50);
    let items = StorageInventory::with_root(f.root.clone(), vec!["my-build".into()]).scan();

    let tier = |label: &str| items.iter().find(|i| i.label == label).unwrap().tier;
    assert_eq!(tier("0.9.3"), StorageTier::Downloaded);
    assert_eq!(tier("1.2.0"), StorageTier::Downloaded);
    // Imported by hand: we hold the only copy, so it is not "downloaded".
    assert_eq!(tier("my-build"), StorageTier::UserImport);
}

#[test]
fn shared_optiscaler_folders_are_not_listed_as_versions() {
    let f = Fake::new();
    for name in ["Licenses", "DlssOverrides", "D3D12_Optiscaler", "0.9.3"] {
        f.add_cache_version("OptiScaler", name, 10);
    }
    let labels: Vec<String> = f
        .inventory()
        .scan()
        .into_iter()
        .filter(|i| i.group == "OptiScaler")
        .map(|i| i.label)
        .collect();
    assert_eq!(labels, vec!["0.9.3"]);
}

#[test]
fn cover_images_are_listed_as_one_reclaimable_group() {
    let f = Fake::new();
    f.add_cache_file("Covers", "steam_1091500.jpg", 40_000);
    f.add_cache_file("Covers", "steam_292030.jpg", 35_000);
    let items = f.inventory().scan();
    let item = items.iter().find(|i| i.group == "Cover images").unwrap();
    assert_eq!(item.tier, StorageTier::Downloaded);
    assert_eq!(item.label, "2 covers");
    assert_eq!(item.bytes, 75_000);
    assert!(item.can_delete());
}

#[test]
fn no_cover_group_appears_when_none_have_been_fetched() {
    let f = Fake::new();
    f.add_cache_version("OptiScaler", "0.9.3", 10);
    assert!(
        f.inventory()
            .scan()
            .iter()
            .all(|i| i.group != "Cover images")
    );
}

#[test]
fn imported_dlls_are_listed_and_sized() {
    let f = Fake::new();
    f.add_cache_file("CustomDlls", "amdxcffx64.dll", 2048);
    f.add_cache_file("CustomDlls", "notes.txt", 5);
    let items = f.inventory().scan();
    let custom: Vec<_> = items.iter().filter(|i| i.group == "Custom DLLs").collect();
    assert_eq!(custom.len(), 1);
    assert_eq!(custom[0].tier, StorageTier::UserImport);
    assert_eq!(custom[0].bytes, 2048);
}

#[test]
fn the_archive_index_and_fsr_imports_are_listed() {
    let f = Fake::new();
    f.add_cache_file("DllRepository", "manifest.json", 500);
    f.add_cache_version("CustomFsr4", "my-fsr4", 64);
    f.add_cache_version("CustomFsrSdk", "sdk-pack", 32);
    let items = f.inventory().scan();
    let index = items
        .iter()
        .find(|i| i.group == "DLL archive index")
        .unwrap();
    assert_eq!((index.tier, index.bytes), (StorageTier::Downloaded, 500));
    assert_eq!(
        items
            .iter()
            .find(|i| i.group == "Imported FSR 4 DLLs")
            .unwrap()
            .tier,
        StorageTier::UserImport
    );
    assert_eq!(
        items
            .iter()
            .find(|i| i.group == "Imported FSR SDK packages")
            .unwrap()
            .bytes,
        32
    );
}

#[test]
fn the_swap_library_shows_up_as_reclaimable_storage_that_nothing_can_refetch() {
    let f = Fake::new();
    f.add_cache_file("SwapLibrary/nvngx_dlss.dll/310.3.0.0", "nvngx_dlss.dll", 10);
    let items = f.inventory().scan();
    let item = items
        .iter()
        .find(|i| i.group == "Swappable DLL builds")
        .unwrap();
    assert_eq!(item.tier, StorageTier::UserImport);
    assert!(item.can_delete());
    assert!(item.label.contains("nvngx_dlss.dll") && item.label.contains("310.3.0.0"));
}

// ── Swaps keep their backups live ───────────────────────────────────────────

fn committed_backup_manifest(env: &Env) {
    let svc = env.service();
    let manifest = InstallationManifest {
        operation_status: "committed".into(),
        installed_game_directory: Some(env.game_dir.to_string_lossy().into_owned()),
        ..InstallationManifest::default()
    };
    svc.store().save_manifest(&env.game_dir, &manifest).unwrap();
}

fn backups(env: &Env) -> Vec<StorageItem> {
    StorageInventory::with_root(env._app.root().to_path_buf(), Vec::new())
        .scan()
        .into_iter()
        .filter(|i| i.group == "Backups")
        .collect()
}

#[test]
fn a_swap_only_backup_is_live_and_cannot_be_deleted() {
    // No OptiScaler here, so the old live/spent test called this "already reverted" and
    // offered a Remove button, which would have deleted the only copy of the game's DLL.
    let mut env = Env::new();
    env.game_dll("nvngx_dlss.dll", "310.1.0.0");
    env.game.detected_components = vec![env.component("nvngx_dlss.dll", "310.1.0.0")];
    committed_backup_manifest(&env);
    let svc = env.service();
    svc.swap(
        &env.game,
        &env.slot(&svc, "nvngx_dlss.dll"),
        &env.build("nvngx_dlss.dll", "310.3.0.0"),
    )
    .unwrap();

    let items = backups(&env);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].tier, StorageTier::LiveBackup);
    assert!(!items[0].can_delete());
    assert!(items[0].swaps_only);

    let inventory = StorageInventory::with_root(env._app.root().to_path_buf(), Vec::new());
    assert!(!inventory.delete(&items[0]));
    assert!(items[0].path.is_dir());
}

#[test]
fn once_reverted_the_backup_becomes_removable() {
    let mut env = Env::new();
    env.game_dll("nvngx_dlss.dll", "310.1.0.0");
    env.game.detected_components = vec![env.component("nvngx_dlss.dll", "310.1.0.0")];
    committed_backup_manifest(&env);
    let svc = env.service();
    let swapped = svc
        .swap(
            &env.game,
            &env.slot(&svc, "nvngx_dlss.dll"),
            &env.build("nvngx_dlss.dll", "310.3.0.0"),
        )
        .unwrap();
    svc.revert(&env.game, &swapped, false).unwrap();

    let items = backups(&env);
    assert_eq!(items[0].tier, StorageTier::SpentBackup);
    assert!(items[0].can_delete());
}

#[test]
fn a_stale_spent_listing_cannot_delete_a_backup_that_is_live_now() {
    let mut env = Env::new();
    env.game_dll("nvngx_dlss.dll", "310.1.0.0");
    env.game.detected_components = vec![env.component("nvngx_dlss.dll", "310.1.0.0")];
    committed_backup_manifest(&env);
    let svc = env.service();
    // Listed while nothing was swapped...
    let stale = backups(&env).remove(0);
    assert_eq!(stale.tier, StorageTier::SpentBackup);
    // ...then a swap is made.
    svc.swap(
        &env.game,
        &env.slot(&svc, "nvngx_dlss.dll"),
        &env.build("nvngx_dlss.dll", "310.3.0.0"),
    )
    .unwrap();

    let inventory = StorageInventory::with_root(env._app.root().to_path_buf(), Vec::new());
    assert!(!inventory.delete(&stale));
    assert!(stale.path.is_dir());
    let original = svc
        .store()
        .files_dir(&env.game_dir)
        .join("swaps/nvngx_dlss.dll");
    assert!(original.is_file());
}

#[test]
fn a_fidelityfx_backup_is_still_counted_as_live_while_the_swap_stands() {
    let env = Env::new();
    let svc = env.service();
    let root = svc.store().backup_root(&env.game_dir);
    fs::create_dir_all(&root).unwrap();
    let manifest = crate::models::SwapManifest {
        files: vec![crate::models::SwappedFile {
            file_name: "amdxcffx64.dll".into(),
            installed_in_directory: env.game_dir.to_string_lossy().into_owned(),
            ..crate::models::SwappedFile::default()
        }],
        ..crate::models::SwapManifest::default()
    };
    fs::write(root.join("swaps.json"), json::to_string(&manifest).unwrap()).unwrap();
    assert!(svc.has_swaps_for_directory(&env.game_dir));
}
