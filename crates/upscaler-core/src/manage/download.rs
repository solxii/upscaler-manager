// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The download half of Services/ComponentManagementService.cs: fetching a component's
//! release into the cache and unpacking it. Every function here is the one the install
//! service calls to get a folder (or file) it can copy from; all of them are idempotent -
//! a version already in the cache is returned as it is.
//!
//! Progress is a percentage (0 to 100) through an optional callback; a [`CancelToken`]
//! stops a download between chunks and between retries. A download is tried up to four
//! times (waits of 2, 5 and 10 seconds), and what was written is only kept when it is
//! whole: a partial file never stays under its real name.

use super::error::{ManageError, Result};
use super::extract::{
    ARCHIVE_LISTING_NAME, extract_archive, extract_extras_release, is_valid_x64_dll,
    optiscaler_cache_has_main_dll,
};
use super::fsr4_overrides::{
    Fsr4Release, ReleaseAsset, extract_override, override_problem, parse_releases, pick_for_gpu,
};
use super::listing::RawRelease;
use super::releases::cached_asset_url;
use super::service::{ComponentManager, ManualComponentRequest, NUKEM_FG_DLL, Progress};
use crate::archive::ScratchDir;
use crate::components::fsr4::int8_build;
use crate::components::fsr4_shader_overrides::{self as overrides, FasterFsr4Kind};
use crate::log;
use crate::models::RepositoryConfig;
use crate::net::download::{DownloadOptions, Transfer, download_to_file};
use crate::net::github::Asset;
use crate::net::github::package_url;
use crate::net::{CancelToken, NetError, VersionUnavailable};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// OptiScaler versions being downloaded right now, process-wide: a second request for the
/// same version is refused rather than racing the first into the same folder.
static ACTIVE_OPTI_DOWNLOADS: Mutex<Option<HashSet<String>>> = Mutex::new(None);

struct ActiveGuard(String);

impl ActiveGuard {
    fn take(version: &str) -> Option<Self> {
        let mut g = ACTIVE_OPTI_DOWNLOADS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let set = g.get_or_insert_with(HashSet::new);
        set.insert(version.to_lowercase())
            .then(|| Self(version.to_lowercase()))
    }
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        let mut g = ACTIVE_OPTI_DOWNLOADS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(set) = g.as_mut() {
            set.remove(&self.0);
        }
    }
}

/// Moves an unpacked release to its place in the cache, over an unusable one.
fn put_in_cache(unpacked: &Path, place: &Path) -> Result<()> {
    if place.is_dir() {
        fs::remove_dir_all(place)?;
    }
    if let Some(parent) = place.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::rename(unpacked, place)?;
    Ok(())
}

/// Marks `version` as downloading, as `ensure_optiscaler` does, until the guard is dropped.
#[cfg(test)]
pub(super) fn hold_for_test(version: &str) -> impl Drop {
    ActiveGuard::take(version).expect("not already held")
}

/// Where one download comes from, and what GitHub published about the file.
struct Source {
    url: String,
    sha256: Option<String>,
    size: Option<u64>,
}

impl Source {
    /// An address alone: a source archive, or a list kept from earlier.
    fn unchecked(url: &str) -> Self {
        Self {
            url: url.to_string(),
            sha256: None,
            size: None,
        }
    }

    fn of(asset: &Asset) -> Self {
        Self {
            url: asset.browser_download_url.clone(),
            sha256: asset.sha256(),
            size: asset.size.filter(|n| *n > 0),
        }
    }
}

fn is_archive_asset(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.ends_with(".zip") || l.ends_with(".7z")
}

fn is_asi_asset(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".asi")
}

fn sleep_cancellable(total: Duration, cancel: &CancelToken) -> Result<()> {
    let mut left = total;
    let step = Duration::from_millis(50);
    while !left.is_zero() {
        if cancel.is_cancelled() {
            return Err(NetError::Cancelled.into());
        }
        let now = left.min(step);
        std::thread::sleep(now);
        left -= now;
    }
    Ok(())
}

impl ComponentManager {
    /// Streams `source` to `dest` with retries, checking it against what was published.
    /// `dest` is replaced only by a whole file: what was there stays through failures.
    fn download(
        &self,
        source: &Source,
        dest: &Path,
        mut progress: Progress<'_>,
        cancel: &CancelToken,
    ) -> Result<()> {
        let url = source.url.as_str();
        let retries = self.download_backoff.len();
        let name = url.rsplit('/').next().unwrap_or(url).to_string();
        let mut attempt = 0;
        loop {
            if attempt > 0 {
                log!("[Download] Retry {attempt}/{retries} for {name}");
            }
            let result = {
                let mut adapter = |t: Transfer| {
                    if let Some(p) = progress.as_mut() {
                        p(t);
                    }
                };
                download_to_file(
                    &self.http,
                    url,
                    dest,
                    DownloadOptions {
                        progress: Some(&mut adapter),
                        cancel: cancel.clone(),
                        sha256: source.sha256.clone(),
                        expected_size: source.size,
                        ..Default::default()
                    },
                )
            };
            match result {
                Ok(n) => {
                    if let Some(p) = progress.as_mut() {
                        p(Transfer { done: n, total: n });
                    }
                    return Ok(());
                }
                Err(NetError::Cancelled) => return Err(NetError::Cancelled.into()),
                Err(e) if attempt >= retries => return Err(e.into()),
                Err(e) => {
                    log!(
                        "[Download] Attempt {}/{} failed: {e}",
                        attempt + 1,
                        retries + 1
                    );
                    sleep_cancellable(self.download_backoff[attempt], cancel)?;
                    attempt += 1;
                }
            }
        }
    }

    /// Asks GitHub which file to download for one release, when the cached list does not
    /// already say. `wants` picks the right file by name (a .asi, a .zip, a .7z).
    ///
    /// Tags are written both ways across these repos ("v0.9.3" and "0.9.3"), so both are
    /// tried. A repo that attaches no assets at all can still be served by its source
    /// archive, which `fall_back_to_zipball` allows.
    fn resolve_release_asset_url(
        &self,
        repo: &RepositoryConfig,
        version: &str,
        label: &str,
        wants: &dyn Fn(&str) -> bool,
        fall_back_to_zipball: bool,
        cancel: &CancelToken,
    ) -> Result<Option<Source>> {
        for prefix in ["v", ""] {
            let path = format!(
                "/repos/{}/{}/releases/tags/{prefix}{version}",
                repo.repo_owner, repo.repo_name
            );
            let text = match self.github.get_text(&path, cancel) {
                Ok(t) => t,
                Err(NetError::Cancelled) => return Err(NetError::Cancelled.into()),
                Err(e @ NetError::Transport(_)) => {
                    log!("[{label}] GitHub did not answer: {e}");
                    break;
                }
                Err(e) => {
                    log!("[{label}] API lookup attempt failed: {e}");
                    continue;
                }
            };
            let Ok(release) = serde_json::from_str::<RawRelease>(&text) else {
                continue;
            };
            for asset in &release.assets {
                if asset.browser_download_url.is_empty() {
                    continue;
                }
                // Match on the asset's name, falling back to the URL, which ends with the
                // same file name for anything GitHub hosts.
                let key = if asset.name.is_empty() {
                    &asset.browser_download_url
                } else {
                    &asset.name
                };
                if wants(key) {
                    return Ok(Some(Source::of(asset)));
                }
            }
            if fall_back_to_zipball && let Some(z) = release.zipball_url.filter(|z| !z.is_empty()) {
                return Ok(Some(Source::unchecked(&z)));
            }
        }
        Ok(None)
    }

    /// The file to download: as GitHub describes it now, so that its digest and size can
    /// be checked, else the address kept from the release list.
    #[allow(clippy::too_many_arguments)]
    fn release_source(
        &self,
        kept: Option<String>,
        repo: &RepositoryConfig,
        version: &str,
        label: &str,
        wants: &dyn Fn(&str) -> bool,
        fall_back_to_zipball: bool,
        cancel: &CancelToken,
    ) -> Result<Option<Source>> {
        let kept = kept.filter(|u| !u.is_empty());
        // With a kept address the zipball is never the better choice.
        let fresh = self.resolve_release_asset_url(
            repo,
            version,
            label,
            wants,
            fall_back_to_zipball && kept.is_none(),
            cancel,
        )?;
        Ok(fresh.or_else(|| kept.map(|u| Source::unchecked(&u))))
    }

    // -- OptiScaler -----------------------------------------------------------------------

    /// Makes sure OptiScaler `version` is in the cache and returns its folder
    /// (`Cache/OptiScaler/<version>`, the extracted release).
    ///
    /// A cache without OptiScaler.dll (an interrupted download) is discarded and fetched
    /// again. The download URL comes from GitHub (stable repo, then betas, then nightlies;
    /// each with and without a "v" on the tag) and falls back to the one in the release
    /// cache when GitHub cannot be reached. Fails with [`VersionUnavailable`] when neither
    /// knows one, and with [`ManageError::Invalid`] when the package turns out to have no
    /// OptiScaler.dll. On any failure the half-extracted folder is removed.
    pub fn ensure_optiscaler(
        &mut self,
        version: &str,
        progress: Progress<'_>,
        cancel: &CancelToken,
    ) -> Result<PathBuf> {
        if version.is_empty() {
            return Err(ManageError::invalid("Version cannot be empty"));
        }
        let extract_path = self.optiscaler_cache_path(version);
        if extract_path.is_dir() {
            // The same test the callers use, so the two cannot disagree.
            if optiscaler_cache_has_main_dll(&extract_path) {
                log!(
                    "[Download] OptiScaler v{version} already cached at {}",
                    extract_path.display()
                );
                return Ok(extract_path);
            }
            log!(
                "[Download] Cached OptiScaler v{version} has no main DLL - discarding it and downloading again"
            );
            if let Err(e) = fs::remove_dir_all(&extract_path) {
                log!("[Download] Could not clear the bad cache: {e}");
            }
        }

        let Some(_guard) = ActiveGuard::take(version) else {
            return Err(VersionUnavailable::new(
                version,
                "Download already in progress for this version.",
            )
            .into());
        };
        log!("[Download] Starting download of OptiScaler v{version}");
        log!("[Download] Cache path: {}", extract_path.display());

        let result = self.download_optiscaler(version, &extract_path, progress, cancel);
        match result {
            Ok(()) => {
                self.local_versions.opti_scaler_version = Some(version.to_string());
                self.save_local_versions();
                log!(
                    "[Download] OptiScaler v{version} download and extraction completed successfully"
                );
                Ok(extract_path)
            }
            Err(e) => {
                log!("[Download] ERROR: {e}");
                // Never a complete one: another copy of the app may have just put it there.
                if extract_path.is_dir() && !optiscaler_cache_has_main_dll(&extract_path) {
                    let _ = fs::remove_dir_all(&extract_path);
                    log!(
                        "[Download] Cleaned up cache directory due to error: {}",
                        extract_path.display()
                    );
                }
                Err(e)
            }
        }
    }

    fn download_optiscaler(
        &mut self,
        version: &str,
        extract_path: &Path,
        progress: Progress<'_>,
        cancel: &CancelToken,
    ) -> Result<()> {
        // 1. The URL from the local releases cache.
        let cached_url = self
            .opti_cache
            .releases
            .iter()
            .find(|r| r.version.eq_ignore_ascii_case(version))
            .and_then(|r| r.download_url.clone());

        // 2. The release from GitHub: stable repo, then beta repo, then nightly repo.
        let cfg = &self.config;
        let mut lookups: Vec<(String, &str)> = Vec::new();
        for (repo, src) in [
            (&cfg.opti_scaler, ""),
            (&cfg.opti_scaler_betas, " (beta repo)"),
        ] {
            if repo.is_blank() {
                continue;
            }
            for tag in [format!("v{version}"), version.to_string()] {
                lookups.push((
                    format!(
                        "/repos/{}/{}/releases/tags/{tag}",
                        repo.repo_owner, repo.repo_name
                    ),
                    src,
                ));
            }
        }
        if !cfg.opti_scaler_nightly.repo_owner.is_empty() {
            // Nightly tags are the version itself (nightly-YYYYMMDD).
            lookups.push((
                format!(
                    "/repos/{}/{}/releases/tags/{version}",
                    cfg.opti_scaler_nightly.repo_owner, cfg.opti_scaler_nightly.repo_name
                ),
                " (nightly repo)",
            ));
        }
        let mut api_available = true;
        let mut found: Option<(String, &str)> = None;
        for (path, src) in &lookups {
            log!("[Download] Trying {path}");
            match self.github.get_text(path, cancel) {
                Ok(text) => {
                    found = Some((text, src));
                    break;
                }
                Err(NetError::Status { .. }) => {}
                Err(NetError::Cancelled) => return Err(NetError::Cancelled.into()),
                Err(e) => {
                    api_available = false;
                    log!("[Download] GitHub API unreachable: {e}");
                    break;
                }
            }
        }

        // 3. The URL from the API answer.
        let mut source: Option<Source> = None;
        if let Some((text, src)) = found {
            log!("[Download] Release found{src} for OptiScaler v{version}");
            if let Ok(release) = serde_json::from_str::<RawRelease>(&text)
                && let Some(url) = package_url(&release.assets)
            {
                log!(
                    "[Download] Found download asset: {}",
                    url.rsplit('/').next().unwrap_or(url)
                );
                if let Some(entry) = self
                    .opti_cache
                    .releases
                    .iter_mut()
                    .find(|r| r.version.eq_ignore_ascii_case(version))
                    && entry.download_url.as_deref().is_none_or(str::is_empty)
                {
                    entry.download_url = Some(url.to_string());
                    self.save_opti_cache();
                }
                source = release
                    .assets
                    .iter()
                    .find(|a| a.browser_download_url == url)
                    .map(Source::of);
            }
        }

        // 4. Fall back to the cached URL if the API did not yield one.
        if source.is_none()
            && let Some(url) = cached_url.filter(|u| !u.is_empty())
        {
            log!("[Download] Using cached download URL for v{version}: {url}");
            source = Some(Source::unchecked(&url));
        }

        // 5. Nothing to download from.
        let Some(source) = source else {
            let reason = if api_available {
                "No downloadable asset found for the specified OptiScaler version."
            } else {
                "GitHub is unreachable and no cached URL is available for this version."
            };
            return Err(VersionUnavailable::new(version, reason).into());
        };

        let tmp = ScratchDir::new("OptiScaler_dl_")?;
        let archive = tmp.path().join(format!("OptiScaler_{version}.zip"));
        self.download(&source, &archive, progress, cancel)?;

        log!(
            "[Extract] Starting extraction of {} to {}",
            archive.display(),
            extract_path.display()
        );
        let started = std::time::Instant::now();
        let unpacking = self.unpacking_dir()?;
        let count = extract_archive(&archive, unpacking.path())?;
        log!(
            "[Extract] Extraction completed: {count} files in {:.1}s",
            started.elapsed().as_secs_f64()
        );

        // Guard against a truncated/partial archive that extracts most files but silently
        // omits the main DLL - persisting that would fail every install until the user
        // manually cleared the cache.
        if !optiscaler_cache_has_main_dll(unpacking.path()) {
            return Err(ManageError::invalid(
                "The downloaded OptiScaler package was incomplete (no OptiScaler.dll after \
                 extraction) - usually an interrupted download. The partial cache has been \
                 discarded; please try again.",
            ));
        }
        put_in_cache(unpacking.path(), extract_path)?;
        Ok(())
    }

    /// A folder to unpack into, beside the cache folders it will be renamed to: a release
    /// is in the cache whole or not at all, whenever the app is stopped, and a second copy
    /// of the app never sees half of one. What an earlier stop left is cleared after a day.
    fn unpacking_dir(&self) -> Result<ScratchDir> {
        let root = self.cache.join("Unpacking");
        fs::create_dir_all(&root)?;
        for entry in fs::read_dir(&root)?.flatten() {
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > std::time::Duration::from_secs(24 * 60 * 60));
            if old {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        Ok(ScratchDir::new_in(&root, "")?)
    }

    // -- OptiScaler-Extras (FSR 4 INT8) ---------------------------------------------------------

    /// Fetches one OptiScaler-Extras release and extracts every swappable DLL it carries
    /// into the per-version cache (`Cache/Extras/<version>`), returning that folder.
    ///
    /// why every swappable DLL rather than only the INT8 upscaler: whatever else a release
    /// carries is already downloaded, and keeping it costs nothing. Names are kept exactly
    /// as the release ships them, because the name is what OptiScaler loads; destinations
    /// are checked so an entry called ../../x cannot escape. Anything unpacked that is not
    /// a valid 64-bit DLL is removed again.
    pub fn ensure_extras_release(
        &mut self,
        version: &str,
        progress: Progress<'_>,
        cancel: &CancelToken,
    ) -> Result<PathBuf> {
        let extract_dir = self.extras_cache_path(version);
        // Judged by the INT8 file and the listing this build writes, rather than by the
        // folder existing, so a release unpacked by an older build is fetched once more.
        if self.extras_is_unpacked(version) {
            log!(
                "[ExtrasDownload] Release v{version} already cached at {}",
                extract_dir.display()
            );
            return Ok(extract_dir);
        }
        let source = self.release_source(
            self.extras_url(version),
            &self.config.opti_scaler_extras,
            version,
            "ExtrasDownload",
            &is_archive_asset,
            false,
            cancel,
        )?;
        let Some(source) = source else {
            return Err(VersionUnavailable::new(
                version,
                "No downloadable asset found for this Extras version.",
            )
            .into());
        };
        let tmp = ScratchDir::new("Extras_dl_")?;
        let archive = tmp.path().join(format!("Extras_{version}.zip"));
        log!("[ExtrasDownload] Downloading {}", source.url);
        self.download(&source, &archive, progress, cancel)?;
        log!("[ExtrasDownload] Extracting from {}", archive.display());
        let unpacking = self.unpacking_dir()?;
        extract_extras_release(&archive, unpacking.path(), version)?;

        // A wrong-architecture or truncated file should fail here rather than next to a
        // game's exe.
        if let Ok(rd) = fs::read_dir(unpacking.path()) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll"))
                    && !is_valid_x64_dll(&p)
                {
                    log!(
                        "[ExtrasDownload] Discarding {}: not a valid 64-bit DLL.",
                        e.file_name().to_string_lossy()
                    );
                    let _ = fs::remove_file(&p);
                }
            }
        }
        put_in_cache(unpacking.path(), &extract_dir)?;
        Ok(extract_dir)
    }

    /// The FSR 4 INT8 upscaler out of one Extras release, for the OptiScaler install
    /// route - which needs that one specific file and cannot proceed without it.
    pub fn ensure_extras_dll(
        &mut self,
        version: &str,
        progress: Progress<'_>,
        cancel: &CancelToken,
    ) -> Result<PathBuf> {
        let dir = self.ensure_extras_release(version, progress, cancel)?;
        if let Some(p) = int8_build::find_in(&dir) {
            return Ok(p);
        }
        let held = fs::read_to_string(dir.join(ARCHIVE_LISTING_NAME))
            .map(|t| {
                t.lines()
                    .filter(|l| !l.is_empty())
                    .map(crate::archive::entry_name)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        Err(ManageError::invalid(format!(
            "OptiScaler Client extras {version} has no FSR 4 INT8 DLL in its download \
             (expected {}){}",
            int8_build::KNOWN_DLL_NAMES.join(" or "),
            if held.is_empty() {
                ".".to_string()
            } else {
                format!("; it holds {held}.")
            }
        )))
    }

    // -- fakenvapi --------------------------------------------------------------------------------

    /// Downloads and extracts fakenvapi `version` into `Cache/Fakenvapi/<version>` and
    /// returns that folder.
    pub fn ensure_fakenvapi(
        &mut self,
        version: &str,
        progress: Progress<'_>,
        cancel: &CancelToken,
    ) -> Result<PathBuf> {
        let dir = self.fakenvapi_cache_path(version);
        if self.is_fakenvapi_cached(version) {
            log!(
                "[FakenvapiDownload] v{version} already cached at {}",
                dir.display()
            );
            return Ok(dir);
        }
        let source = self.release_source(
            cached_asset_url(&self.fakenvapi_cache.releases, version).map(str::to_string),
            &self.config.fakenvapi,
            version,
            "FakenvapiDownload",
            &is_archive_asset,
            true,
            cancel,
        )?;
        let Some(source) = source else {
            return Err(VersionUnavailable::new(
                version,
                "No downloadable asset found for Fakenvapi.",
            )
            .into());
        };
        let tmp = ScratchDir::new("Fakenvapi_dl_")?;
        let archive = tmp.path().join("Fakenvapi.zip");
        log!("[FakenvapiDownload] Downloading {}", source.url);
        self.download(&source, &archive, progress, cancel)?;
        let unpacking = self.unpacking_dir()?;
        extract_archive(&archive, unpacking.path())?;
        put_in_cache(unpacking.path(), &dir)?;
        log!(
            "[FakenvapiDownload] Extracted v{version} to {}",
            dir.display()
        );
        Ok(dir)
    }

    // -- OptiPatcher --------------------------------------------------------------------------------

    /// Downloads OptiPatcher.asi `version` into `Cache/OptiPatcher/<version>` and returns
    /// the path of the file.
    ///
    /// A version tag names one immutable build, so the cache stands. "rolling" is the one
    /// tag OptiPatcher rebuilds in place on every push - and its patches are cut against
    /// current game builds, so a months-old cached copy would silently patch nothing; it is
    /// fetched every time.
    pub fn ensure_optipatcher(
        &mut self,
        version: &str,
        progress: Progress<'_>,
        cancel: &CancelToken,
    ) -> Result<PathBuf> {
        let dir = self.optipatcher_cache_path(version);
        let asi = dir.join("OptiPatcher.asi");
        let mutable_tag = version.eq_ignore_ascii_case("rolling");
        if asi.is_file() && !mutable_tag {
            log!(
                "[OptiPatcherDownload] OptiPatcher v{version} already cached at {}",
                asi.display()
            );
            return Ok(asi);
        }
        let source = self.release_source(
            cached_asset_url(&self.optipatcher_cache.releases, version).map(str::to_string),
            &self.config.opti_patcher,
            version,
            "OptiPatcherDownload",
            &is_asi_asset,
            false,
            cancel,
        )?;
        let Some(source) = source else {
            return Err(VersionUnavailable::new(
                version,
                "No OptiPatcher.asi asset found for this version.",
            )
            .into());
        };
        fs::create_dir_all(&dir)?;
        log!("[OptiPatcherDownload] Downloading {}", source.url);
        self.download(&source, &asi, progress, cancel)?;
        if !asi.is_file() {
            return Err(ManageError::invalid(
                "OptiPatcher.asi was not downloaded correctly.",
            ));
        }
        Ok(asi)
    }

    // -- FSR 4 shader overrides ------------------------------------------------------------------

    fn fsr4_overrides_listing_file(&self) -> PathBuf {
        self.root.join("fsr4_overrides_releases.json")
    }

    /// The FSR 4 shader overrides' DLL releases, newest first, or empty when GitHub cannot
    /// be reached. Its other releases (the timing kits) are skipped.
    ///
    /// The answer is kept in `fsr4_overrides_releases.json`. With `check_component_releases`
    /// off in the config, GitHub is asked only when `force` is set (the player asked);
    /// otherwise the kept answer is used.
    pub fn fsr4_overrides_releases(&self, force: bool, cancel: &CancelToken) -> Vec<Fsr4Release> {
        let file = self.fsr4_overrides_listing_file();
        if !self.config.check_component_releases && !force {
            log!("[Fsr4Overrides] Release listing is switched off; using the kept list");
            return fs::read_to_string(&file)
                .map(|t| parse_releases(&t))
                .unwrap_or_default();
        }
        let path = format!(
            "/repos/{}/{}/releases?per_page=30",
            overrides::REPO_OWNER,
            overrides::REPO_NAME
        );
        let kept = || {
            fs::read_to_string(&file)
                .map(|t| parse_releases(&t))
                .unwrap_or_default()
        };
        if !force && self.recently_unreachable() {
            return kept();
        }
        let github = self.github.for_one_check(self.check_limit);
        let answer = github.get_text(&path, cancel);
        self.note_reachability(&github);
        match answer {
            // An answer with no release in it, a sign-in page say, replaces nothing.
            Ok(text) if parse_releases(&text).is_empty() => kept(),
            Ok(text) => {
                let _ = fs::create_dir_all(&self.root);
                let _ = crate::fsutil::write_atomic(&file, text.as_bytes());
                parse_releases(&text)
            }
            Err(e) => {
                log!("[Fsr4Overrides] Could not list releases: {e}");
                // Serve what was kept rather than offering nothing.
                kept()
            }
        }
    }

    /// The listing kept from the last time GitHub was asked; never goes out.
    pub fn fsr4_overrides_kept_releases(&self) -> Vec<Fsr4Release> {
        fs::read_to_string(self.fsr4_overrides_listing_file())
            .map(|t| parse_releases(&t))
            .unwrap_or_default()
    }

    /// Picks the newest release carrying the zip for `asset_name`, downloads it, checks it
    /// and returns the path of the DLL in it. Checked three ways before it is handed on:
    /// against the SHA-256 GitHub publishes for the asset, as a 64-bit Windows DLL, and as
    /// AMD's [`overrides::REQUIRED_BASE_VERSION`]. A build that fails is removed.
    pub fn ensure_fsr4_override(
        &self,
        tag: &str,
        asset: &ReleaseAsset,
        kind: FasterFsr4Kind,
        progress: Progress<'_>,
        cancel: &CancelToken,
    ) -> Result<PathBuf> {
        let stem = Path::new(&asset.name)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let kind_name = kind.id();
        let dir = self
            .cache
            .join("Fsr4ShaderOverrides")
            .join(tag)
            .join(stem)
            .join(kind_name);
        let dll = dir.join(overrides::DLL_NAME);
        if dll.is_file() && override_problem(&dll).is_none() {
            log!(
                "[Fsr4Overrides] {} ({kind_name}) from {tag} already cached",
                asset.name
            );
            return Ok(dll);
        }

        fs::create_dir_all(&dir)?;
        let archive = dir.join(&asset.name);
        let run = || -> Result<()> {
            log!("[Fsr4Overrides] Downloading {}", asset.url);
            self.download(&Source::unchecked(&asset.url), &archive, progress, cancel)?;
            if let Some(expected) = &asset.sha256 {
                let actual = crate::hash::sha256(&archive).unwrap_or_default();
                if !actual.eq_ignore_ascii_case(expected) {
                    return Err(ManageError::invalid(format!(
                        "{} does not match the checksum GitHub publishes for it, so it was not installed.",
                        asset.name
                    )));
                }
            } else {
                log!(
                    "[Fsr4Overrides] GitHub publishes no checksum for {}; checked as a DLL only",
                    asset.name
                );
            }
            extract_override(&archive, kind, &dll)?;
            match override_problem(&dll) {
                Some(problem) => Err(ManageError::invalid(problem)),
                None => Ok(()),
            }
        };
        let result = run();
        let _ = fs::remove_file(&archive);
        match result {
            Ok(()) => Ok(dll),
            Err(e) => {
                let _ = fs::remove_dir_all(&dir);
                Err(e)
            }
        }
    }

    /// The newest release carrying `asset_name`, from [`Self::fsr4_overrides_releases`].
    pub fn pick_fsr4_override(
        releases: &[Fsr4Release],
        generation: crate::gpu::RadeonGeneration,
        kind: FasterFsr4Kind,
    ) -> Option<(&Fsr4Release, &ReleaseAsset)> {
        pick_for_gpu(releases, generation, kind)
    }

    // -- NukemFG (bring your own) --------------------------------------------------------------------

    /// NukemFG cannot be downloaded automatically from GitHub. This asks the host's
    /// [`super::ManualComponentProvider`] to get the DLL from the user into the cache for
    /// future installs, and records the version tag in versions.json.
    pub fn provide_nukem_fg_manually(&mut self, is_update: bool) -> bool {
        let target = self
            .latest_nukem_fg_version()
            .map(str::to_string)
            .unwrap_or_else(|| "manual".to_string());
        let confirmed = self.manual_provider().provide(&ManualComponentRequest {
            component_name: "Nukem's DLSSG-to-FSR3 Mod".to_string(),
            required_file_name: NUKEM_FG_DLL.to_string(),
            target_cache_path: self.nukem_fg_cache_path(),
            is_update,
        });
        if confirmed {
            self.local_versions.nukem_fg_version = Some(target);
            self.nukem_update = false;
            self.save_local_versions();
            self.notify();
        }
        confirmed
    }
}
