// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/CoverArtService.cs: finds the cover image for a game and keeps it on
//! disk so it is fetched once.
//!
//! Steam publishes library art on its CDN keyed by the app id, which the scanner already
//! records, so Steam games cost nothing to illustrate. Nothing equivalent exists for the
//! other launchers without an API key, so those keep their placeholder.
//!
//! New: art Steam already has on disk is used first (see `steam_art`), so a normal Steam
//! install needs no connection at all. The CDN is only asked when that finds nothing and
//! `DownloadCoverArt` is on.

use super::client::{CancelToken, HttpClient};
use super::steam_art;
use super::{NetError, Result};
use crate::log;
use crate::models::{Game, GamePlatform};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, SystemTime};

/// The CDN root (host in `connections`).
pub const STEAM_CDN_BASE: &str = "https://cdn.cloudflare.steamstatic.com/steam/apps";

/// Portrait art, then the wide header as a fallback: some games only have one.
const STEAM_CANDIDATES: &[&str] = &["library_600x900.jpg", "header.jpg"];

/// How long before art is looked for again. Covers do change, but rarely.
pub const REFRESH_AFTER: Duration = Duration::from_secs(30 * 24 * 60 * 60);

const MAX_IMAGE_BYTES: u64 = 16 * 1024 * 1024;

/// At most four requests in flight, whatever the number of callers.
struct Throttle {
    free: Mutex<usize>,
    cv: Condvar,
}

static THROTTLE: Throttle = Throttle {
    free: Mutex::new(4),
    cv: Condvar::new(),
};

struct Permit;

impl Throttle {
    fn acquire(&self, cancel: &CancelToken) -> Result<Permit> {
        let mut free = self.free.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if cancel.is_cancelled() {
                return Err(NetError::Cancelled);
            }
            if *free > 0 {
                *free -= 1;
                return Ok(Permit);
            }
            let (guard, _) = self
                .cv
                .wait_timeout(free, Duration::from_millis(100))
                .unwrap_or_else(|e| e.into_inner());
            free = guard;
        }
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut free = THROTTLE.free.lock().unwrap_or_else(|e| e.into_inner());
        *free += 1;
        THROTTLE.cv.notify_one();
    }
}

#[derive(Debug, Clone)]
pub struct CoverArtService {
    http: HttpClient,
    cache_dir: PathBuf,
    steam_root: Option<PathBuf>,
    download_enabled: bool,
    cdn_base: String,
}

impl CoverArtService {
    /// `steam_root` is the Steam folder when one was found; `download_enabled` is the
    /// `DownloadCoverArt` setting.
    pub fn new(http: HttpClient, steam_root: Option<PathBuf>, download_enabled: bool) -> Self {
        Self {
            http,
            cache_dir: Self::default_cache_dir(),
            steam_root,
            download_enabled,
            cdn_base: STEAM_CDN_BASE.to_string(),
        }
    }

    pub fn default_cache_dir() -> PathBuf {
        crate::paths::cache().join("Covers")
    }

    pub fn with_cache_dir(mut self, dir: PathBuf) -> Self {
        self.cache_dir = dir;
        self
    }

    pub fn with_cdn_base(mut self, base: &str) -> Self {
        self.cdn_base = base.trim_end_matches('/').to_string();
        self
    }

    /// Where a game's cover would live, whether or not it has been fetched.
    pub fn cache_path_for(&self, game: &Game) -> Option<PathBuf> {
        key_for(game).map(|key| self.cache_dir.join(format!("{key}.jpg")))
    }

    /// The cover for a game, or `None` when there is none to be had. Looks at Steam's own
    /// art on disk first, then the cache, then (if allowed) the CDN. A cancelled call is
    /// the only error: network failures are logged and mean "no cover".
    pub fn get_cover(&self, game: &Game, cancel: &CancelToken) -> Result<Option<PathBuf>> {
        let is_steam = game.platform == GamePlatform::Steam && !game.app_id.is_empty();
        if is_steam
            && let Some(root) = &self.steam_root
            && let Some(local) = steam_art::local_cover(root, &game.app_id)
        {
            return Ok(Some(local));
        }

        let Some(path) = self.cache_path_for(game) else {
            return Ok(None);
        };

        // A zero-length file marks "looked, found nothing", so a game without art is not
        // re-requested on every scan.
        if let Ok(meta) = fs::metadata(&path) {
            let fresh = meta
                .modified()
                .ok()
                .and_then(|t| SystemTime::now().duration_since(t).ok())
                .is_some_and(|age| age < REFRESH_AFTER);
            if fresh {
                return Ok((meta.len() > 0).then_some(path));
            }
        }

        if !is_steam || !self.download_enabled {
            return Ok(non_empty(&path).then_some(path));
        }

        let _permit = THROTTLE.acquire(cancel)?;
        fs::create_dir_all(&self.cache_dir)?;
        for candidate in STEAM_CANDIDATES {
            if cancel.is_cancelled() {
                return Err(NetError::Cancelled);
            }
            let url = format!("{}/{}/{candidate}", self.cdn_base, game.app_id);
            match self.http.get_bytes(&url, MAX_IMAGE_BYTES) {
                Ok(bytes) if !bytes.is_empty() => {
                    write_atomic(&path, &bytes)?;
                    return Ok(Some(path));
                }
                Ok(_) => {}
                Err(NetError::Status { .. }) => {}
                Err(e) => log!("[Covers] {}: {url} failed ({e}).", game.name),
            }
        }
        // Nothing available: leave the marker so we stop asking for a month.
        let _ = fs::write(&path, b"");
        Ok(None)
    }
}

fn non_empty(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.len() > 0).unwrap_or(false)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".part");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)
}

/// A stable file name for a game. Steam art is shared by app id; everything else is keyed
/// by its install path, so two copies of a game do not collide.
fn key_for(game: &Game) -> Option<String> {
    if game.platform == GamePlatform::Steam && !game.app_id.is_empty() {
        return Some(format!("steam_{}", sanitise(&game.app_id)));
    }
    if game.install_path.is_empty() {
        return None;
    }
    let hash = Sha256::digest(game.install_path.to_lowercase().as_bytes());
    Some(format!("path_{}", &hex::encode(hash)[..12]))
}

fn sanitise(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::test_server::{Reply, TestServer};

    fn steam_game(id: &str) -> Game {
        Game {
            name: "G".into(),
            platform: GamePlatform::Steam,
            app_id: id.into(),
            ..Default::default()
        }
    }

    fn service(server: &TestServer, cache: &Path, enabled: bool) -> CoverArtService {
        CoverArtService::new(HttpClient::new(None), None, enabled)
            .with_cache_dir(cache.to_path_buf())
            .with_cdn_base(&server.url("/steam/apps"))
    }

    #[test]
    fn the_portrait_is_fetched_cached_and_not_fetched_again() {
        let server = TestServer::start(|_| Reply::ok("jpgdata"));
        let dir = tempfile::tempdir().unwrap();
        let svc = service(&server, dir.path(), true);
        let g = steam_game("730");
        let path = svc.get_cover(&g, &CancelToken::new()).unwrap().unwrap();
        assert_eq!(path, dir.path().join("steam_730.jpg"));
        assert_eq!(fs::read(&path).unwrap(), b"jpgdata");
        assert_eq!(
            server.requests()[0].target,
            "/steam/apps/730/library_600x900.jpg"
        );
        svc.get_cover(&g, &CancelToken::new()).unwrap();
        assert_eq!(server.requests().len(), 1);
    }

    #[test]
    fn the_header_is_the_fallback_when_there_is_no_portrait() {
        let server = TestServer::start(|req| {
            if req.target.ends_with("header.jpg") {
                Reply::ok("hdr")
            } else {
                Reply::status(404)
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let path = service(&server, dir.path(), true)
            .get_cover(&steam_game("5"), &CancelToken::new())
            .unwrap()
            .unwrap();
        assert_eq!(fs::read(path).unwrap(), b"hdr");
        assert_eq!(server.requests().len(), 2);
    }

    #[test]
    fn a_game_with_no_art_leaves_a_marker_so_it_is_not_asked_for_again() {
        let server = TestServer::start(|_| Reply::status(404));
        let dir = tempfile::tempdir().unwrap();
        let svc = service(&server, dir.path(), true);
        let g = steam_game("9");
        assert_eq!(svc.get_cover(&g, &CancelToken::new()).unwrap(), None);
        assert_eq!(
            fs::metadata(dir.path().join("steam_9.jpg")).unwrap().len(),
            0
        );
        let before = server.requests().len();
        assert_eq!(svc.get_cover(&g, &CancelToken::new()).unwrap(), None);
        assert_eq!(server.requests().len(), before);
    }

    #[test]
    fn an_old_marker_is_looked_at_again() {
        let server = TestServer::start(|_| Reply::ok("now there is art"));
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("steam_9.jpg");
        fs::write(&marker, b"").unwrap();
        let old = SystemTime::now() - Duration::from_secs(31 * 24 * 3600);
        fs::File::options()
            .write(true)
            .open(&marker)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let got = service(&server, dir.path(), true)
            .get_cover(&steam_game("9"), &CancelToken::new())
            .unwrap();
        assert!(got.is_some());
    }

    #[test]
    fn switched_off_nothing_is_requested_but_the_cache_still_serves() {
        let server = TestServer::start(|_| Reply::ok("x"));
        let dir = tempfile::tempdir().unwrap();
        let svc = service(&server, dir.path(), false);
        assert_eq!(
            svc.get_cover(&steam_game("1"), &CancelToken::new())
                .unwrap(),
            None
        );
        assert!(server.requests().is_empty());
        assert!(
            !dir.path().join("steam_1.jpg").exists(),
            "no marker is written either"
        );
        fs::write(dir.path().join("steam_1.jpg"), b"cached").unwrap();
        assert!(
            svc.get_cover(&steam_game("1"), &CancelToken::new())
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn steams_own_art_is_used_before_any_request() {
        let server = TestServer::start(|_| Reply::ok("cdn"));
        let steam = tempfile::tempdir().unwrap();
        let art = steam
            .path()
            .join("appcache/librarycache/730/library_600x900.jpg");
        fs::create_dir_all(art.parent().unwrap()).unwrap();
        fs::write(&art, b"local").unwrap();
        let cache = tempfile::tempdir().unwrap();
        let svc = CoverArtService::new(
            HttpClient::new(None),
            Some(steam.path().to_path_buf()),
            true,
        )
        .with_cache_dir(cache.path().to_path_buf())
        .with_cdn_base(&server.url(""));
        assert_eq!(
            svc.get_cover(&steam_game("730"), &CancelToken::new())
                .unwrap(),
            Some(art)
        );
        assert!(server.requests().is_empty());
        assert!(
            fs::read_dir(cache.path())
                .map(|mut d| d.next().is_none())
                .unwrap_or(true)
        );
    }

    #[test]
    fn the_cdn_is_used_when_steam_has_nothing_for_that_app() {
        let server = TestServer::start(|_| Reply::ok("cdn"));
        let steam = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let svc = CoverArtService::new(
            HttpClient::new(None),
            Some(steam.path().to_path_buf()),
            true,
        )
        .with_cache_dir(cache.path().to_path_buf())
        .with_cdn_base(&server.url(""));
        assert!(
            svc.get_cover(&steam_game("730"), &CancelToken::new())
                .unwrap()
                .is_some()
        );
        assert_eq!(server.requests().len(), 1);
    }

    #[test]
    fn other_launchers_get_no_request_only_what_is_cached() {
        let server = TestServer::start(|_| Reply::ok("x"));
        let dir = tempfile::tempdir().unwrap();
        let svc = service(&server, dir.path(), true);
        let g = Game {
            name: "E".into(),
            platform: GamePlatform::Epic,
            install_path: "/games/E".into(),
            ..Default::default()
        };
        assert_eq!(svc.get_cover(&g, &CancelToken::new()).unwrap(), None);
        assert!(server.requests().is_empty());
        let path = svc.cache_path_for(&g).unwrap();
        fs::write(&path, b"art").unwrap();
        assert_eq!(svc.get_cover(&g, &CancelToken::new()).unwrap(), Some(path));
    }

    #[test]
    fn cache_keys_are_stable_and_safe() {
        assert_eq!(key_for(&steam_game("730")).as_deref(), Some("steam_730"));
        assert_eq!(
            key_for(&steam_game("7/../3 x")).as_deref(),
            Some("steam_73x")
        );
        let a = Game {
            platform: GamePlatform::Epic,
            install_path: "/Games/X".into(),
            ..Default::default()
        };
        let b = Game {
            platform: GamePlatform::GOG,
            install_path: "/games/x".into(),
            ..Default::default()
        };
        let c = Game {
            platform: GamePlatform::Epic,
            install_path: "/games/y".into(),
            ..Default::default()
        };
        let (ka, kb, kc) = (
            key_for(&a).unwrap(),
            key_for(&b).unwrap(),
            key_for(&c).unwrap(),
        );
        assert_eq!(ka, kb);
        assert_ne!(ka, kc);
        assert!(ka.starts_with("path_") && ka.len() == 5 + 12);
        assert_eq!(
            key_for(&Game {
                platform: GamePlatform::Epic,
                ..Default::default()
            }),
            None
        );
    }

    #[test]
    fn a_cancelled_request_is_the_only_error() {
        let server = TestServer::start(|_| Reply::ok("x"));
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();
        let r = service(&server, dir.path(), true).get_cover(&steam_game("2"), &cancel);
        assert!(matches!(r, Err(NetError::Cancelled)));
    }
}
