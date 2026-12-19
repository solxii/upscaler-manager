// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! New in the Rust app: cover art Steam already keeps on this computer, read before any
//! network request is made.
//!
//! Two places, relative to the Steam folder:
//! - `userdata/<user>/config/grid/` holds art the user chose themselves (Steam's "set
//!   custom artwork", SteamGridDB tools): `<appid>p.<ext>` portrait, `<appid>.<ext>` wide.
//! - `appcache/librarycache/` holds what Steam's own client downloaded: older clients
//!   use flat files (`<appid>_library_600x900.jpg`, `<appid>_header.jpg`), newer ones a
//!   folder per app (`<appid>/library_600x900.jpg`, or one more level down, in a hash
//!   folder).
//!
//! The user's own art always wins over Steam's. Portrait is preferred over wide, as the
//! game list shows portrait cards. Nothing is copied: the path of Steam's file is
//! returned, and an empty file counts as missing. Finding the Steam folder itself is the
//! scanner's job.

use std::fs;
use std::path::{Path, PathBuf};

const EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp"];

fn non_empty(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && m.len() > 0)
        .unwrap_or(false)
}

/// An app id is digits only; anything else would let a name walk out of the folders.
fn valid_app_id(app_id: &str) -> bool {
    !app_id.is_empty() && app_id.len() <= 20 && app_id.bytes().all(|b| b.is_ascii_digit())
}

fn sorted_children(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| e.path()).collect(),
        Err(_) => Vec::new(),
    };
    v.sort();
    v
}

/// The user's own art for the app, `suffix` being "p" for portrait and "" for wide.
fn custom_art(steam_root: &Path, app_id: &str, suffix: &str) -> Option<PathBuf> {
    for user in sorted_children(&steam_root.join("userdata")) {
        let grid = user.join("config").join("grid");
        for ext in EXTENSIONS {
            let candidate = grid.join(format!("{app_id}{suffix}.{ext}"));
            if non_empty(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Steam's own cached art: `stem` is "library_600x900" or "header".
fn library_cache_art(steam_root: &Path, app_id: &str, stem: &str) -> Option<PathBuf> {
    let cache = steam_root.join("appcache").join("librarycache");
    for ext in EXTENSIONS {
        let flat = cache.join(format!("{app_id}_{stem}.{ext}"));
        if non_empty(&flat) {
            return Some(flat);
        }
    }
    let folder = cache.join(app_id);
    for ext in EXTENSIONS {
        let direct = folder.join(format!("{stem}.{ext}"));
        if non_empty(&direct) {
            return Some(direct);
        }
    }
    for sub in sorted_children(&folder) {
        if !sub.is_dir() {
            continue;
        }
        for ext in EXTENSIONS {
            let nested = sub.join(format!("{stem}.{ext}"));
            if non_empty(&nested) {
                return Some(nested);
            }
        }
    }
    None
}

/// The best local cover for a Steam app, or `None` when Steam holds nothing usable.
/// Order: custom portrait, Steam's portrait, custom wide, Steam's header.
pub fn local_cover(steam_root: &Path, app_id: &str) -> Option<PathBuf> {
    if !valid_app_id(app_id) {
        return None;
    }
    custom_art(steam_root, app_id, "p")
        .or_else(|| library_cache_art(steam_root, app_id, "library_600x900"))
        .or_else(|| custom_art(steam_root, app_id, ""))
        .or_else(|| library_cache_art(steam_root, app_id, "header"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, rel: &str, data: &[u8]) -> PathBuf {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, data).unwrap();
        p
    }

    #[test]
    fn nothing_there_is_none() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(local_cover(d.path(), "730"), None);
        assert_eq!(local_cover(&d.path().join("missing"), "730"), None);
    }

    #[test]
    fn the_flat_library_cache_of_older_clients_is_read() {
        let d = tempfile::tempdir().unwrap();
        let p = put(
            d.path(),
            "appcache/librarycache/730_library_600x900.jpg",
            b"jpg",
        );
        assert_eq!(local_cover(d.path(), "730"), Some(p));
    }

    #[test]
    fn the_folder_per_app_layout_is_read() {
        let d = tempfile::tempdir().unwrap();
        let p = put(
            d.path(),
            "appcache/librarycache/730/library_600x900.jpg",
            b"jpg",
        );
        assert_eq!(local_cover(d.path(), "730"), Some(p));
    }

    #[test]
    fn the_hash_subfolder_layout_is_read() {
        let d = tempfile::tempdir().unwrap();
        put(d.path(), "appcache/librarycache/730/aaaa/logo.png", b"png");
        let p = put(
            d.path(),
            "appcache/librarycache/730/bbbb/library_600x900.jpg",
            b"jpg",
        );
        assert_eq!(local_cover(d.path(), "730"), Some(p));
    }

    #[test]
    fn the_users_own_portrait_beats_steams() {
        let d = tempfile::tempdir().unwrap();
        put(
            d.path(),
            "appcache/librarycache/730/library_600x900.jpg",
            b"steam",
        );
        let mine = put(d.path(), "userdata/12345/config/grid/730p.png", b"mine");
        assert_eq!(local_cover(d.path(), "730"), Some(mine));
    }

    #[test]
    fn portrait_beats_wide_and_steams_portrait_beats_a_custom_wide_one() {
        let d = tempfile::tempdir().unwrap();
        put(d.path(), "userdata/1/config/grid/730.png", b"wide");
        put(d.path(), "appcache/librarycache/730/header.jpg", b"header");
        let portrait = put(
            d.path(),
            "appcache/librarycache/730/library_600x900.jpg",
            b"portrait",
        );
        assert_eq!(local_cover(d.path(), "730"), Some(portrait));
    }

    #[test]
    fn without_a_portrait_the_custom_wide_art_beats_steams_header() {
        let d = tempfile::tempdir().unwrap();
        put(d.path(), "appcache/librarycache/730_header.jpg", b"header");
        let wide = put(d.path(), "userdata/1/config/grid/730.jpg", b"wide");
        assert_eq!(local_cover(d.path(), "730"), Some(wide));
    }

    #[test]
    fn the_header_is_the_last_resort() {
        let d = tempfile::tempdir().unwrap();
        let h = put(d.path(), "appcache/librarycache/730/header.jpg", b"header");
        assert_eq!(local_cover(d.path(), "730"), Some(h));
    }

    #[test]
    fn any_steam_user_may_hold_the_art() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("userdata/1/config/grid")).unwrap();
        let p = put(d.path(), "userdata/2/config/grid/730p.webp", b"x");
        assert_eq!(local_cover(d.path(), "730"), Some(p));
    }

    #[test]
    fn an_empty_file_is_not_art() {
        let d = tempfile::tempdir().unwrap();
        put(d.path(), "userdata/1/config/grid/730p.png", b"");
        let real = put(
            d.path(),
            "appcache/librarycache/730/library_600x900.jpg",
            b"jpg",
        );
        assert_eq!(local_cover(d.path(), "730"), Some(real));
    }

    #[test]
    fn another_apps_art_is_not_mistaken_for_this_ones() {
        let d = tempfile::tempdir().unwrap();
        put(d.path(), "userdata/1/config/grid/7300p.png", b"x");
        put(
            d.path(),
            "appcache/librarycache/1730_library_600x900.jpg",
            b"x",
        );
        assert_eq!(local_cover(d.path(), "730"), None);
    }

    #[test]
    fn an_app_id_that_is_not_digits_never_touches_the_disk() {
        let d = tempfile::tempdir().unwrap();
        put(d.path(), "secret.png", b"x");
        for id in ["", "../..", "73 0", "730/", "7x"] {
            assert_eq!(local_cover(d.path(), id), None, "{id:?}");
        }
    }
}
