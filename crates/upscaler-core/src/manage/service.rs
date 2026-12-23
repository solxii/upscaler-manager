// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! [`ComponentManager`]: the state half of Services/ComponentManagementService.cs - the
//! release lists and their caches, the update check with its cooldown, the cache folders
//! and what is already downloaded. The downloads are in `download.rs`.

use super::error::Result;
use super::extract::{ARCHIVE_LISTING_NAME, optiscaler_cache_has_main_dll};
use super::listing::{
    RawRelease, extras_entries, fakenvapi_entries, optipatcher_entries, parse_release_list,
};
use super::releases::{
    self, EXTRAS_CACHE_FILE, FAKENVAPI_CACHE_FILE, OPTIPATCHER_CACHE_FILE, OPTISCALER_CACHE_FILE,
    OptiScalerLists, cached_asset_url,
};
use crate::components::fsr4::int8_build;
use crate::config;
use crate::log;
use crate::models::version_order::is_newer;
use crate::models::{
    AppConfiguration, ComponentVersions, ExtrasReleaseEntry, ExtrasReleasesCache,
    FakenvapiReleasesCache, IsoDateTime, OptiPatcherReleasesCache, OptiScalerReleasesCache,
    RepositoryConfig, json, version_order,
};
use crate::net::download::Transfer;
use crate::net::{CancelToken, GitHubClient, HttpClient, NetError};
use crate::paths;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

/// How long after a check the next one waits (GitHub allows 60 unauthenticated calls an
/// hour, and a check makes about eight).
pub const COOLDOWN_MINUTES: i64 = 15;
/// The cooldown when the player asked for the check: still enough to keep a run of clicks
/// from spending the hourly allowance.
pub const FORCED_COOLDOWN_MINUTES: i64 = 1;

pub const VERSIONS_FILE: &str = "versions.json";
pub const LAST_CHECK_FILE: &str = "last_check.txt";

/// Reports a download's progress: bytes done and the length the server declared.
pub type Progress<'a> = Option<&'a mut dyn FnMut(Transfer)>;

/// A version list and the newest of it, for a single-stream component.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamLists {
    /// Newest first.
    pub versions: Vec<String>,
    pub latest: Option<String>,
}

/// The last check time to measure the cooldown from: the one saved by an earlier run
/// (unix seconds) when it is newer than this session's own, except that a source with
/// nothing listed yet - as the nightlies are right after an update that adds them - waits
/// only for this session's cooldown, since the saved one would hide it for up to 15 minutes.
pub fn effective_last_check(
    stored: Option<i64>,
    session: Option<i64>,
    nightlies_never_listed: bool,
) -> Option<i64> {
    match (stored, session) {
        (Some(s), sess) if sess.is_none_or(|x| s > x) && !nightlies_never_listed => Some(s),
        (_, sess) => sess,
    }
}

/// Whether the releases are listed again now: always when nothing is known yet, else once
/// the cooldown has passed (15 minutes, or 1 when `force`).
pub fn due_for_check(now: i64, last_check: Option<i64>, have_versions: bool, force: bool) -> bool {
    if !have_versions {
        return true;
    }
    let minutes = if force {
        FORCED_COOLDOWN_MINUTES
    } else {
        COOLDOWN_MINUTES
    };
    match last_check {
        None => true,
        Some(last) => now - last > minutes * 60,
    }
}

/// Every request of one release check is over within this; what is on disk is then used.
const CHECK_LIMIT: Duration = Duration::from_secs(20);

/// After a listing got no answer, how long before one is made again unasked.
const UNREACHABLE_PAUSE_SECS: i64 = 60;

/// True when `remote` is known and is a later build than `local` (or there is no `local`).
pub fn is_update_available(local: Option<&str>, remote: Option<&str>) -> bool {
    match (
        local.filter(|l| !l.is_empty()),
        remote.filter(|r| !r.is_empty()),
    ) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(l), Some(r)) => is_newer(Some(r), Some(l)),
    }
}

/// Services the host provides for components that cannot be downloaded automatically
/// (currently only Nukem's DLSSG-to-FSR3 mod).
pub trait ManualComponentProvider {
    /// Asks the user for the file and puts it in `request.target_cache_path`. Returns
    /// whether it was provided.
    fn provide(&self, request: &ManualComponentRequest) -> bool;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualComponentRequest {
    pub component_name: String,
    pub required_file_name: String,
    pub target_cache_path: PathBuf,
    /// True when the user is updating an existing DLL (vs. first install).
    pub is_update: bool,
}

/// The provider that declines every request, so headless and test runs never block.
pub struct NullManualProvider;

impl ManualComponentProvider for NullManualProvider {
    fn provide(&self, _request: &ManualComponentRequest) -> bool {
        false
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

/// Component management: release lists, caches, downloads. See the module docs of
/// [`crate::manage`] for the API the install service calls.
pub struct ComponentManager {
    pub(super) root: PathBuf,
    pub(super) cache: PathBuf,
    pub(super) config: AppConfiguration,
    pub(super) config_file: PathBuf,
    /// The settings as last read from or written to `config_file`.
    saved: AppConfiguration,
    pub(super) local_versions: ComponentVersions,
    pub(super) remote_versions: ComponentVersions,
    pub(super) http: HttpClient,
    pub(super) github: GitHubClient,
    pub(super) opti_cache: OptiScalerReleasesCache,
    pub(super) extras_cache: ExtrasReleasesCache,
    pub(super) optipatcher_cache: OptiPatcherReleasesCache,
    pub(super) fakenvapi_cache: FakenvapiReleasesCache,
    pub(super) opti: OptiScalerLists,
    pub(super) extras: StreamLists,
    pub(super) optipatcher: StreamLists,
    pub(super) fakenvapi: StreamLists,
    cached_fakenvapi_version: Option<String>,
    latest_nukem_fg: Option<String>,
    last_api_check: Option<i64>,
    last_error: Option<String>,
    pub(super) opti_update: bool,
    pub(super) fakenvapi_update: bool,
    pub(super) nukem_update: bool,
    /// Waits between download attempts (2, 5 and 10 seconds in the app).
    pub(super) download_backoff: Vec<Duration>,
    /// Pause between the listing calls of one check, so GitHub's burst detection is not
    /// triggered (150 ms in the app).
    stagger: Duration,
    /// How long one automatic check of the release lists may take in all.
    pub(super) check_limit: Duration,
    /// When a listing last got no answer (clock seconds, 0 for never).
    unreachable_at: AtomicI64,
    clock: fn() -> i64,
    on_status_changed: Option<Box<dyn Fn() + Send + Sync>>,
    manual: Box<dyn ManualComponentProvider + Send + Sync>,
}

impl ComponentManager {
    /// A manager over the app's own data folder. `config` is what
    /// [`super::load_configuration`] returned; `http` is built from its `Network` settings.
    pub fn new(config: AppConfiguration, http: HttpClient) -> Self {
        let github =
            GitHubClient::new(http.clone()).with_etag_cache(GitHubClient::default_etag_dir());
        Self::with_parts(paths::root(), paths::cache(), config, http, github)
    }

    /// A manager over given folders and GitHub client (tests, or a host with its own).
    pub fn with_parts(
        root: PathBuf,
        cache: PathBuf,
        config: AppConfiguration,
        http: HttpClient,
        github: GitHubClient,
    ) -> Self {
        let _ = fs::create_dir_all(&cache);
        let config_file = root.join("config.json");
        let local_versions = fs::read(root.join(VERSIONS_FILE))
            .ok()
            .and_then(|b| {
                json::from_slice::<Option<ComponentVersions>>(&b)
                    .map_err(|e| log!("[Config] Corrupt versions file: {e}"))
                    .ok()
                    .flatten()
            })
            .unwrap_or_default();
        let mut m = Self {
            root,
            cache,
            saved: config.clone(),
            config,
            config_file,
            local_versions,
            remote_versions: ComponentVersions::default(),
            http,
            github,
            opti_cache: Default::default(),
            extras_cache: Default::default(),
            optipatcher_cache: Default::default(),
            fakenvapi_cache: Default::default(),
            opti: Default::default(),
            extras: Default::default(),
            optipatcher: Default::default(),
            fakenvapi: Default::default(),
            cached_fakenvapi_version: None,
            latest_nukem_fg: None,
            last_api_check: None,
            last_error: None,
            opti_update: false,
            fakenvapi_update: false,
            nukem_update: false,
            download_backoff: vec![
                Duration::from_secs(2),
                Duration::from_secs(5),
                Duration::from_secs(10),
            ],
            check_limit: CHECK_LIMIT,
            unreachable_at: AtomicI64::new(0),
            stagger: Duration::from_millis(150),
            clock: now_secs,
            on_status_changed: None,
            manual: Box::new(NullManualProvider),
        };
        m.load_caches();
        m
    }

    /// Replaces the clock (unix seconds), the pauses and the retry waits. For tests.
    pub fn with_timing(
        mut self,
        clock: fn() -> i64,
        stagger: Duration,
        download_backoff: Vec<Duration>,
    ) -> Self {
        self.clock = clock;
        self.stagger = stagger;
        self.download_backoff = download_backoff;
        self
    }

    pub fn with_manual_provider(
        mut self,
        provider: Box<dyn ManualComponentProvider + Send + Sync>,
    ) -> Self {
        self.manual = provider;
        self
    }

    /// Called after every update check and after a manual provision.
    pub fn on_status_changed(&mut self, f: impl Fn() + Send + Sync + 'static) {
        self.on_status_changed = Some(Box::new(f));
    }

    pub(super) fn manual_provider(&self) -> &(dyn ManualComponentProvider + Send + Sync) {
        self.manual.as_ref()
    }

    pub(super) fn notify(&self) {
        if let Some(f) = &self.on_status_changed {
            f();
        }
    }

    fn load_caches(&mut self) {
        if let Some(mut c) = releases::read_cache::<OptiScalerReleasesCache>(
            &self.root,
            OPTISCALER_CACHE_FILE,
            "ReleasesCache",
        ) {
            // Older caches can hold it, and the cache never forgets a version.
            c.releases.retain(|e| !releases::is_retired_nightly_tag(e));
            self.opti_cache = c;
            releases::rebuild_optiscaler(&self.opti_cache, &mut self.opti);
        }
        if let Some(c) = releases::read_cache(&self.root, EXTRAS_CACHE_FILE, "ExtrasCache") {
            self.extras_cache = c;
            self.rebuild_extras();
        }
        if let Some(c) =
            releases::read_cache(&self.root, OPTIPATCHER_CACHE_FILE, "OptiPatcherCache")
        {
            self.optipatcher_cache = c;
            self.rebuild_optipatcher();
        }
        if let Some(c) = releases::read_cache(&self.root, FAKENVAPI_CACHE_FILE, "FakenvapiCache") {
            self.fakenvapi_cache = c;
            self.rebuild_fakenvapi();
        }
    }

    fn rebuild_extras(&mut self) {
        rebuild_stream(&self.extras_cache.releases, "ExtrasCache", &mut self.extras);
    }
    fn rebuild_optipatcher(&mut self) {
        rebuild_stream(
            &self.optipatcher_cache.releases,
            "OptiPatcherCache",
            &mut self.optipatcher,
        );
    }
    fn rebuild_fakenvapi(&mut self) {
        rebuild_stream(
            &self.fakenvapi_cache.releases,
            "FakenvapiCache",
            &mut self.fakenvapi,
        );
    }

    // -- Configuration and versions ---------------------------------------------

    pub fn config(&self) -> &AppConfiguration {
        &self.config
    }

    pub fn config_mut(&mut self) -> &mut AppConfiguration {
        &mut self.config
    }

    /// Re-reads config.json, applies `change` to it and writes it back, all under the
    /// config lock: what another process saved meanwhile is kept, as are settings changed
    /// here and not yet written. Failing to save is logged, never fatal.
    pub fn update_configuration<R>(
        &mut self,
        change: impl FnOnce(&mut AppConfiguration) -> R,
    ) -> R {
        let _lock = config::lock(&self.config_file)
            .inspect_err(|e| log!("[Config] Could not lock the settings: {e}"))
            .ok();
        let writable = match config::read_current(&self.config_file) {
            Ok((Some(stored), _)) => {
                match config::merge(&self.saved, &self.config, &stored) {
                    Ok(mut merged) => {
                        config::fill_default_sources(&mut merged);
                        self.config = merged;
                    }
                    Err(e) => log!("[Config] Could not merge the settings: {e}"),
                }
                true
            }
            Ok((None, _)) => true,
            Err(e) => {
                log!("[Config] Not saving over settings that cannot be read: {e}");
                false
            }
        };
        let result = change(&mut self.config);
        if writable {
            match config::save(&self.config_file, &self.config) {
                Ok(()) => self.saved = self.config.clone(),
                Err(e) => log!("[Config] Save error: {e}"),
            }
        }
        result
    }

    /// Writes config.json.
    pub fn save_configuration(&mut self) {
        self.update_configuration(|_| ());
    }

    pub(super) fn save_local_versions(&self) {
        let result = json::to_string(&self.local_versions)
            .map_err(|e| e.to_string())
            .and_then(|t| {
                fs::create_dir_all(&self.root)
                    .and_then(|()| {
                        crate::fsutil::write_atomic(&self.root.join(VERSIONS_FILE), t.as_bytes())
                    })
                    .map_err(|e| e.to_string())
            });
        if let Err(e) = result {
            log!("[Config] Failed to save local versions: {e}");
        }
    }

    pub(super) fn save_opti_cache(&self) {
        releases::write_cache(
            &self.root,
            OPTISCALER_CACHE_FILE,
            "ReleasesCache",
            &self.opti_cache,
        );
    }

    /// The error the last check ended with, if it did.
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn optiscaler_version(&self) -> Option<&str> {
        self.local_versions.opti_scaler_version.as_deref()
    }
    pub fn fakenvapi_version(&self) -> Option<&str> {
        self.local_versions.fakenvapi_version.as_deref()
    }
    pub fn nukem_fg_version(&self) -> Option<&str> {
        self.local_versions.nukem_fg_version.as_deref()
    }
    pub fn latest_nukem_fg_version(&self) -> Option<&str> {
        self.latest_nukem_fg.as_deref()
    }
    pub fn is_optiscaler_update_available(&self) -> bool {
        self.opti_update
    }
    pub fn is_fakenvapi_update_available(&self) -> bool {
        self.fakenvapi_update
    }
    pub fn is_nukem_fg_update_available(&self) -> bool {
        self.nukem_update
    }

    // -- Lists ---------------------------------------------------------------------

    /// Stable versions, then betas, then nightlies (each newest first) from the cache, or
    /// the downloaded ones when nothing is cached; the user's custom versions are added.
    pub fn optiscaler_available_versions(&self) -> Vec<String> {
        let mut list = self
            .opti
            .versions
            .clone()
            .unwrap_or_else(|| self.downloaded_optiscaler_versions());
        for cv in &self.config.custom_opti_scaler_versions {
            if !list.iter().any(|v| v.eq_ignore_ascii_case(cv)) {
                list.push(cv.clone());
            }
        }
        list
    }

    pub fn is_beta(&self, version: &str) -> bool {
        self.opti.betas.contains(&version.to_lowercase())
    }
    pub fn is_nightly(&self, version: &str) -> bool {
        self.opti.nightlies.contains(&version.to_lowercase())
    }
    pub fn latest_stable_version(&self) -> Option<&str> {
        self.opti.latest_stable.as_deref()
    }
    pub fn latest_beta_version(&self) -> Option<&str> {
        self.opti.latest_beta.as_deref()
    }
    pub fn latest_nightly_version(&self) -> Option<&str> {
        self.opti.latest_nightly.as_deref()
    }

    /// OptiScaler-Extras (FSR 4 INT8) versions, newest first.
    pub fn extras_available_versions(&self) -> &[String] {
        &self.extras.versions
    }
    pub fn latest_extras_version(&self) -> Option<&str> {
        self.extras.latest.as_deref()
    }
    /// Extras releases with their upstream pre-release flag, so the UI can mark builds
    /// their author has not declared stable.
    pub fn extras_available_releases(&self) -> &[ExtrasReleaseEntry] {
        &self.extras_cache.releases
    }
    pub fn optipatcher_available_versions(&self) -> &[String] {
        &self.optipatcher.versions
    }
    pub fn latest_optipatcher_version(&self) -> Option<&str> {
        self.optipatcher.latest.as_deref()
    }
    pub fn fakenvapi_available_versions(&self) -> &[String] {
        &self.fakenvapi.versions
    }
    pub fn latest_fakenvapi_version(&self) -> Option<&str> {
        self.fakenvapi.latest.as_deref()
    }

    /// Labels of the custom OptiScaler versions the user imported.
    pub fn custom_versions(&self) -> Vec<String> {
        self.config.custom_opti_scaler_versions.clone()
    }

    // -- Cache folders -----------------------------------------------------------------

    pub fn cache_dir(&self) -> &Path {
        &self.cache
    }
    pub fn optiscaler_cache_path(&self, version: &str) -> PathBuf {
        self.cache.join("OptiScaler").join(version)
    }
    /// The cache folder of the version last installed ("latest" before any).
    pub fn current_optiscaler_cache_path(&self) -> PathBuf {
        self.optiscaler_cache_path(self.optiscaler_version().unwrap_or("latest"))
    }
    pub fn is_optiscaler_cache_complete(&self, version: &str) -> bool {
        optiscaler_cache_has_main_dll(&self.optiscaler_cache_path(version))
    }
    pub fn extras_cache_path(&self, version: &str) -> PathBuf {
        self.cache.join("Extras").join(version)
    }
    pub fn fakenvapi_cache_root(&self) -> PathBuf {
        self.cache.join("Fakenvapi")
    }
    pub fn fakenvapi_cache_path(&self, version: &str) -> PathBuf {
        self.fakenvapi_cache_root().join(version)
    }
    pub fn optipatcher_cache_path(&self, version: &str) -> PathBuf {
        self.cache.join("OptiPatcher").join(version)
    }
    /// The legacy flat NukemFG folder.
    pub fn nukem_fg_cache_path(&self) -> PathBuf {
        self.cache.join("NukemFG")
    }
    pub fn nukem_fg_version_cache_path(&self, version: &str) -> PathBuf {
        self.nukem_fg_cache_path().join(version)
    }
    pub fn nukem_fg_dll_path(&self) -> PathBuf {
        self.nukem_fg_cache_path().join(NUKEM_FG_DLL)
    }
    pub fn nukem_fg_version_dll_path(&self, version: &str) -> PathBuf {
        self.nukem_fg_version_cache_path(version).join(NUKEM_FG_DLL)
    }
    /// True if the NukemFG DLL is present in the local cache.
    pub fn is_nukem_fg_installed(&self) -> bool {
        self.nukem_fg_dll_path().is_file()
    }

    // -- What is already downloaded ------------------------------------------------------

    pub fn downloaded_optiscaler_versions(&self) -> Vec<String> {
        let root = self.cache.join("OptiScaler");
        let mut versions = Vec::new();
        for dir in subdirs(&root) {
            let name = file_name(&dir);
            if ["D3D12_Optiscaler", "DlssOverrides", "Licenses"]
                .iter()
                .any(|n| name.eq_ignore_ascii_case(n))
            {
                continue;
            }
            if name.chars().any(|c| c.is_ascii_digit() || c.is_numeric())
                || name.eq_ignore_ascii_case("latest")
                || self
                    .config
                    .custom_opti_scaler_versions
                    .iter()
                    .any(|c| c.eq_ignore_ascii_case(&name))
            {
                versions.push(name);
            }
        }
        version_order::newest(versions)
    }

    /// Extras versions whose INT8 upscaler is in the cache.
    pub fn downloaded_extras_versions(&self) -> Vec<String> {
        let versions: Vec<String> = subdirs(&self.cache.join("Extras"))
            .into_iter()
            .filter(|d| d.join("amd_fidelityfx_upscaler_dx12.dll").is_file())
            .map(|d| file_name(&d))
            .collect();
        version_order::newest(versions)
    }

    pub fn downloaded_optipatcher_versions(&self) -> Vec<String> {
        let versions: Vec<String> = subdirs(&self.cache.join("OptiPatcher"))
            .into_iter()
            .filter(|d| d.join("OptiPatcher.asi").is_file())
            .map(|d| file_name(&d))
            .collect();
        version_order::newest(versions)
    }

    pub fn is_fakenvapi_cached(&self, version: &str) -> bool {
        any_file(&self.fakenvapi_cache_path(version))
    }

    /// Locally cached fakenvapi versions. Also migrates the legacy flat cache layout (an
    /// nvapi64.dll straight in `Fakenvapi/`) into a `default` version folder.
    pub fn downloaded_fakenvapi_versions(&self) -> Vec<String> {
        let root = self.fakenvapi_cache_root();
        if !root.is_dir() {
            return Vec::new();
        }
        if root.join("nvapi64.dll").is_file() {
            let default = root.join("default");
            let moved = fs::create_dir_all(&default).and_then(|()| {
                for e in fs::read_dir(&root)?.flatten() {
                    if e.file_type()?.is_file() {
                        fs::rename(e.path(), default.join(e.file_name()))?;
                    }
                }
                Ok(())
            });
            match moved {
                Ok(()) => {
                    log!("[Fakenvapi] Migrated legacy flat cache to versioned layout (default).")
                }
                Err(e) => log!("[Fakenvapi] Could not migrate the legacy cache: {e}"),
            }
        }
        let versions: Vec<String> = subdirs(&root)
            .into_iter()
            .filter(|d| any_file(d))
            .map(|d| file_name(&d))
            .collect();
        version_order::newest(versions)
    }

    /// The INT8 build of an Extras release, when unpacked.
    pub fn extras_int8_dll(&self, version: &str) -> Option<PathBuf> {
        int8_build::find_in(&self.extras_cache_path(version))
    }

    pub(super) fn extras_is_unpacked(&self, version: &str) -> bool {
        let dir = self.extras_cache_path(version);
        int8_build::find_in(&dir).is_some() && dir.join(ARCHIVE_LISTING_NAME).is_file()
    }

    // -- Update check ------------------------------------------------------------------------

    /// Lists the releases of every component and refreshes the caches.
    ///
    /// Nothing is listed when `check_component_releases` is off in the config, unless
    /// `force` (the player asked): the lists then come from the caches. Otherwise it waits
    /// out the cooldown - 15 minutes since the last check, kept across restarts in
    /// `LastApiCheckTime`, or 1 minute when `force` - except that an empty list is always
    /// filled. A failed listing keeps whatever the caches hold; only a spent rate limit (or
    /// a cancel) is returned as an error, so the UI can warn about it. Other failures are
    /// in [`Self::last_error`].
    pub fn check_for_updates(&mut self, force: bool, cancel: &CancelToken) -> Result<()> {
        self.last_error = None;
        let result = self.check_inner(force, cancel);
        if let Err(e) = &result {
            self.last_error = Some(e.to_string());
        }
        result
    }

    fn check_inner(&mut self, force: bool, cancel: &CancelToken) -> Result<()> {
        let now = (self.clock)();
        let stored = self.stored_last_check();
        let never = config::nightlies_never_listed(&self.config, self.opti.nightlies.len());
        let last = effective_last_check(stored, self.last_api_check, never);
        let have = self.opti.versions.as_ref().is_some_and(|v| !v.is_empty());
        let allowed = self.config.check_component_releases || force;

        if !allowed {
            log!("[ComponentCheck] Release listing is switched off; using the local caches");
        } else if !force && self.recently_unreachable() {
            log!("[ComponentCheck] GitHub did not answer a moment ago; using the local caches");
            self.last_error = Some(
                "GitHub did not answer, so the lists kept from before are shown. Check the connection and try again shortly."
                    .to_string(),
            );
        } else if due_for_check(now, last, have, force) {
            log!(
                "[ComponentCheck] Fetching updates from GitHub API (last check: {}s ago)",
                last.map_or(-1, |l| now - l)
            );
            // Record the attempt time BEFORE making any calls so the cooldown persists
            // even when all requests fail with 403.
            self.last_api_check = Some(now);
            self.store_last_check(now);

            let usual = self.github.clone();
            self.github = usual.for_one_check(self.check_limit);
            let fetched = self.fetch_and_merge(cancel);
            self.note_reachability(&self.github);
            self.github = usual;
            if let Err(e) = fetched {
                // API failed - keep using whatever is already in the cache.
                log!("[ComponentCheck] GitHub API call failed (will use local cache): {e}");
                self.last_error = Some(e.to_string());
                releases::rebuild_optiscaler(&self.opti_cache, &mut self.opti);
                self.rebuild_extras();
                self.rebuild_optipatcher();
                self.rebuild_fakenvapi();
                // A rate limit must reach the UI so it can warn; so must a cancel.
                if e.is_rate_limited() || e.is_cancelled() {
                    return Err(e);
                }
            }
        }

        // Default to latest stable version from GitHub.
        self.remote_versions.opti_scaler_version = self
            .opti
            .latest_stable
            .clone()
            .or_else(|| self.optiscaler_available_versions().into_iter().next());
        self.remote_versions.fakenvapi_version = self.cached_fakenvapi_version.clone();
        self.remote_versions.nukem_fg_version = self.latest_nukem_fg.clone();

        self.opti_update = is_update_available(
            self.local_versions.opti_scaler_version.as_deref(),
            self.remote_versions.opti_scaler_version.as_deref(),
        );
        self.fakenvapi_update = is_update_available(
            self.local_versions.fakenvapi_version.as_deref(),
            self.remote_versions.fakenvapi_version.as_deref(),
        );
        self.nukem_update = is_update_available(
            self.local_versions.nukem_fg_version.as_deref(),
            self.remote_versions.nukem_fg_version.as_deref(),
        );
        log!(
            "[ComponentUpdate] Status: Opti={} (Local={:?}, Remote={:?})",
            self.opti_update,
            self.local_versions.opti_scaler_version,
            self.remote_versions.opti_scaler_version
        );
        self.notify();
        Ok(())
    }

    /// Whether a listing got no answer so recently that another is not worth waiting for.
    pub(super) fn recently_unreachable(&self) -> bool {
        let at = self.unreachable_at.load(Ordering::SeqCst);
        at != 0 && (self.clock)() - at < UNREACHABLE_PAUSE_SECS
    }

    /// Remembers whether the listings made through `github` were answered.
    pub(super) fn note_reachability(&self, github: &GitHubClient) {
        let at = if github.did_not_answer() {
            (self.clock)()
        } else {
            0
        };
        self.unreachable_at.store(at, Ordering::SeqCst);
    }

    /// When releases were last listed. Kept in its own file, so that looking at versions
    /// never writes the settings; earlier versions kept it in config.json.
    pub(crate) fn stored_last_check(&self) -> Option<i64> {
        let own = fs::read_to_string(self.root.join(LAST_CHECK_FILE))
            .ok()
            .and_then(|t| IsoDateTime::from_text(t.trim()).unix_secs());
        own.or_else(|| {
            self.config
                .last_api_check_time
                .as_ref()
                .and_then(IsoDateTime::unix_secs)
        })
    }

    fn store_last_check(&self, now: i64) {
        let written = fs::create_dir_all(&self.root).and_then(|()| {
            fs::write(
                self.root.join(LAST_CHECK_FILE),
                IsoDateTime::from_unix(now, 0).as_str(),
            )
        });
        if let Err(e) = written {
            log!("[ComponentCheck] Could not record the check time: {e}");
        }
    }

    fn pause(&self, cancel: &CancelToken) -> Result<()> {
        let mut left = self.stagger;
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

    /// One listing of a single-stream component. Failures are logged and give nothing -
    /// the rest of the check continues - except a cancel.
    fn list_stream(
        &self,
        repo: &RepositoryConfig,
        label: &str,
        cancel: &CancelToken,
    ) -> Result<Vec<RawRelease>> {
        let name = format!("{}/{}", repo.repo_owner, repo.repo_name);
        if repo.is_blank() {
            log!("[{label}] Skipping {name}: empty config");
            return Ok(Vec::new());
        }
        let path = format!(
            "/repos/{}/{}/releases?per_page=30",
            repo.repo_owner, repo.repo_name
        );
        match self.github.get_text(&path, cancel) {
            Ok(text) => {
                let list = parse_release_list(label, &text);
                log!("[{label}] {name} -> {} release(s)", list.len());
                Ok(list)
            }
            Err(NetError::Cancelled) => Err(NetError::Cancelled.into()),
            Err(e) => {
                log!("[{label}] {name} -> ERROR: {e}");
                Ok(Vec::new())
            }
        }
    }

    fn fetch_and_merge(&mut self, cancel: &CancelToken) -> Result<()> {
        // Requests are staggered so GitHub's burst detection is not triggered. They run one
        // after the other; once GitHub stops answering, the rest are not made.
        let cfg = self.config.clone();
        // A failed stable list is reported at the end, after the others have been merged.
        let mut failed = None;
        let stable = match self
            .github
            .opti_scaler_releases(&cfg.opti_scaler, false, false, cancel)
        {
            Ok(v) => v,
            Err(e @ (NetError::Cancelled | NetError::RateLimited { .. })) => {
                return Err(e.into());
            }
            Err(e) => {
                failed = Some(e);
                Vec::new()
            }
        };
        self.pause(cancel)?;
        // The beta and nightly lists, or nothing: another project's repository that is gone
        // or cannot be reached must not take the stable list with it.
        let betas =
            match self
                .github
                .opti_scaler_releases(&cfg.opti_scaler_betas, true, false, cancel)
            {
                Ok(v) => v,
                Err(NetError::Cancelled) => return Err(NetError::Cancelled.into()),
                Err(e) => {
                    log!("[ComponentCheck] The beta list failed: {e}");
                    Vec::new()
                }
            };
        self.pause(cancel)?;
        let nightly =
            match self
                .github
                .opti_scaler_releases(&cfg.opti_scaler_nightly, false, true, cancel)
            {
                Ok(v) => v,
                Err(NetError::Cancelled) => return Err(NetError::Cancelled.into()),
                Err(_) => Vec::new(),
            };
        self.pause(cancel)?;
        let fake =
            fakenvapi_entries(&self.list_stream(&cfg.fakenvapi, "FakenvapiVersions", cancel)?);
        self.pause(cancel)?;
        // Switched off means not contacted at all.
        let extras = if cfg.source_opti_scaler_extras {
            let list = self.list_stream(&cfg.opti_scaler_extras, "ExtrasVersions", cancel)?;
            self.pause(cancel)?;
            extras_entries(&list)
        } else {
            Vec::new()
        };
        let patcher = optipatcher_entries(&self.list_stream(
            &cfg.opti_patcher,
            "OptiPatcherVersions",
            cancel,
        )?);
        self.pause(cancel)?;

        // Nukem's mod is bring-your-own (imported by hand), but its repo publishes
        // versioned releases - so we can still tell the user when the copy they imported
        // is behind the latest. A failed lookup keeps what was known.
        if !cfg.nukem_fg.is_blank() {
            match self.github.latest_version("NukemFG", &cfg.nukem_fg, cancel) {
                Ok(Some(v)) => self.latest_nukem_fg = Some(v),
                Ok(None) => {}
                Err(NetError::Cancelled) => return Err(NetError::Cancelled.into()),
                Err(e) => log!("[ComponentCheck] NukemFG failed: {e}"),
            }
        }

        let mut all: Vec<_> = stable;
        all.extend(betas);
        all.extend(nightly);
        if !all.is_empty() {
            releases::merge_into_releases_cache(&mut self.opti_cache, all);
            self.save_opti_cache();
            releases::rebuild_optiscaler(&self.opti_cache, &mut self.opti);
        }
        if !extras.is_empty() {
            releases::merge_stream(&mut self.extras_cache.releases, extras);
            self.extras_cache.last_updated = IsoDateTime::utc_now();
            releases::write_cache(
                &self.root,
                EXTRAS_CACHE_FILE,
                "ExtrasCache",
                &self.extras_cache,
            );
            self.rebuild_extras();
        }
        if !fake.is_empty() {
            releases::merge_stream(&mut self.fakenvapi_cache.releases, fake);
            self.fakenvapi_cache.last_updated = IsoDateTime::utc_now();
            releases::write_cache(
                &self.root,
                FAKENVAPI_CACHE_FILE,
                "FakenvapiCache",
                &self.fakenvapi_cache,
            );
            self.rebuild_fakenvapi();
        }
        self.cached_fakenvapi_version = self
            .fakenvapi
            .latest
            .clone()
            .or(self.cached_fakenvapi_version.take());
        if !patcher.is_empty() {
            releases::merge_stream(&mut self.optipatcher_cache.releases, patcher);
            self.optipatcher_cache.last_updated = IsoDateTime::utc_now();
            releases::write_cache(
                &self.root,
                OPTIPATCHER_CACHE_FILE,
                "OptiPatcherCache",
                &self.optipatcher_cache,
            );
            self.rebuild_optipatcher();
        }
        match failed {
            Some(e) => Err(e.into()),
            None => Ok(()),
        }
    }

    /// Records a custom OptiScaler version the user imported (a folder under
    /// `Cache/OptiScaler/`), and saves the config.
    pub fn add_custom_version(&mut self, label: &str) {
        let known = |c: &AppConfiguration| {
            c.custom_opti_scaler_versions
                .iter()
                .any(|v| v.eq_ignore_ascii_case(label))
        };
        if !known(&self.config) {
            self.update_configuration(|c| {
                if !known(c) {
                    c.custom_opti_scaler_versions.push(label.to_string());
                }
            });
        }
    }

    pub(super) fn extras_url(&self, version: &str) -> Option<String> {
        cached_asset_url(&self.extras_cache.releases, version).map(str::to_string)
    }
}

pub const NUKEM_FG_DLL: &str = "dlssg_to_fsr3_amd_is_better.dll";

fn rebuild_stream<T: crate::models::ReleaseEntry>(
    releases: &[T],
    label: &str,
    out: &mut StreamLists,
) {
    match releases::summarise(releases, label) {
        Some((latest, versions)) => {
            out.latest = Some(latest);
            out.versions = versions;
        }
        None => out.versions = Vec::new(),
    }
}

fn subdirs(path: &Path) -> Vec<PathBuf> {
    fs::read_dir(path)
        .map(|rd| {
            let mut v: Vec<PathBuf> = rd
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path())
                .collect();
            v.sort();
            v
        })
        .unwrap_or_default()
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// True when the folder holds any file at any depth.
fn any_file(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|rd| {
        rd.flatten().any(|e| match e.file_type() {
            Ok(t) if t.is_dir() => any_file(&e.path()),
            Ok(t) => t.is_file(),
            Err(_) => false,
        })
    })
}

#[cfg(test)]
mod pure_tests {
    use super::*;

    #[test]
    fn the_cooldown_is_15_minutes_or_1_when_asked() {
        let t0 = 1_000_000;
        assert!(!due_for_check(t0 + 15 * 60, Some(t0), true, false));
        assert!(due_for_check(t0 + 15 * 60 + 1, Some(t0), true, false));
        assert!(!due_for_check(t0 + 60, Some(t0), true, true));
        assert!(due_for_check(t0 + 61, Some(t0), true, true));
        // Nothing known yet: always.
        assert!(due_for_check(t0 + 1, Some(t0), false, false));
        assert!(due_for_check(t0, None, true, false));
    }

    #[test]
    fn a_saved_check_counts_except_when_nightlies_were_never_listed() {
        assert_eq!(effective_last_check(Some(100), Some(50), false), Some(100));
        assert_eq!(effective_last_check(Some(100), None, false), Some(100));
        assert_eq!(effective_last_check(Some(100), Some(150), false), Some(150));
        assert_eq!(effective_last_check(Some(100), Some(50), true), Some(50));
        assert_eq!(effective_last_check(Some(100), None, true), None);
        assert_eq!(effective_last_check(None, Some(7), false), Some(7));
    }

    #[test]
    fn update_availability() {
        assert!(!is_update_available(Some("1"), None));
        assert!(!is_update_available(None, Some("")));
        assert!(is_update_available(None, Some("1")));
        assert!(is_update_available(Some("1"), Some("2")));
        assert!(!is_update_available(Some("2"), Some("2")));
        // A different build is not an update when it is older.
        assert!(!is_update_available(Some("2"), Some("1")));
        assert!(!is_update_available(Some("0.9.1"), Some("0.9.0")));
    }
}
