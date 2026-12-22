// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Release lists, update checks and what is already downloaded.

use super::types::*;
use super::{CancelToken, Result, Session, SessionError};
use crate::components::channels;
use crate::net::dll_repository::DllRepositoryService;

impl Session {
    pub(super) fn repository(&self) -> DllRepositoryService {
        let mut service =
            DllRepositoryService::new(self.http.clone(), self.settings().swap_repository_downloads);
        if let Some(url) = &self.repository_manifest_url {
            service = service.with_manifest_url(url);
        }
        service
    }

    /// What the release lists and local versions say now. No network.
    pub fn component_updates(&self) -> ComponentUpdates {
        let c = self.components();
        ComponentUpdates {
            listed_from_network: c.config().check_component_releases,
            rate_limited: false,
            error: None,
            latest_stable: c.latest_stable_version().map(str::to_string),
            latest_beta: c.latest_beta_version().map(str::to_string),
            latest_nightly: c.latest_nightly_version().map(str::to_string),
            optiscaler_installed: c.optiscaler_version().map(str::to_string),
            optiscaler_update_available: c.is_optiscaler_update_available(),
            fakenvapi_installed: c.fakenvapi_version().map(str::to_string),
            fakenvapi_latest: c.latest_fakenvapi_version().map(str::to_string),
            fakenvapi_update_available: c.is_fakenvapi_update_available(),
            nukem_fg_installed: c.nukem_fg_version().map(str::to_string),
            nukem_fg_latest: c.latest_nukem_fg_version().map(str::to_string),
            nukem_fg_update_available: c.is_nukem_fg_update_available(),
            extras_latest: c.latest_extras_version().map(str::to_string),
            optipatcher_latest: c.latest_optipatcher_version().map(str::to_string),
        }
    }

    /// Refreshes what every source lists (OptiScaler's stable, beta and nightly releases,
    /// the extras, fakenvapi, OptiPatcher, Nukem's releases and the DLL index) and returns
    /// what that says. Nothing is downloaded or installed.
    ///
    /// With `check_component_releases` off in Settings nothing is listed unless `force`
    /// (the person asked); the answer then comes from the caches. A spent GitHub allowance
    /// is a result (`rate_limited`), not an error; only a cancel is.
    pub fn check_for_updates(&self, force: bool, cancel: &CancelToken) -> Result<ComponentUpdates> {
        let settings = self.settings();
        let warm = (settings.swap_repository_downloads
            && (settings.check_component_releases || force))
            .then(|| self.repository());
        // The archive's index is another host: fetched beside the lists, so that a silent
        // one does not add its wait to theirs.
        let outcome = std::thread::scope(|scope| {
            if let Some(repository) = &warm {
                scope.spawn(|| repository.warm(cancel));
            }
            self.components().check_for_updates(force, cancel)
        });
        let (rate_limited, error) = match outcome {
            Ok(()) => (false, self.components().last_error().map(str::to_string)),
            Err(e) if e.is_cancelled() => return Err(SessionError::Cancelled),
            Err(e) => (e.is_rate_limited(), Some(e.to_string())),
        };
        Self::check_cancel(cancel)?;
        let mut updates = self.component_updates();
        updates.rate_limited = rate_limited;
        updates.error = error;
        Ok(updates)
    }

    /// Reads the Extras list at once: the person just switched that source on. Best effort.
    pub fn refresh_extras(&self, cancel: &CancelToken) {
        if let Err(e) = self.components().list_extras(cancel) {
            crate::log!("[ExtrasVersions] Could not read the list: {e}");
        }
    }

    /// OptiScaler releases selectable at install, newest first within each channel (stable,
    /// then beta, then nightly): the listed ones merged with those already downloaded, or
    /// just the downloaded ones offline. Fills an empty list once, best effort.
    pub fn optiscaler_versions(&self, channel: Option<Channel>) -> Vec<VersionEntry> {
        if self.components().optiscaler_available_versions().is_empty() {
            let _ = self
                .components()
                .check_for_updates(false, &CancelToken::new());
        }
        let c = self.components();
        let downloaded = c.downloaded_optiscaler_versions();
        let (stable, beta, nightly) = (
            c.latest_stable_version().map(str::to_lowercase),
            c.latest_beta_version().map(str::to_lowercase),
            c.latest_nightly_version().map(str::to_lowercase),
        );
        c.optiscaler_available_versions()
            .into_iter()
            .map(|version| {
                let kind = if c.is_nightly(&version) {
                    Channel::Nightly
                } else if c.is_beta(&version) {
                    Channel::Beta
                } else {
                    Channel::Stable
                };
                let lower = version.to_lowercase();
                let latest_of = match kind {
                    Channel::Stable => &stable,
                    Channel::Beta => &beta,
                    Channel::Nightly => &nightly,
                };
                VersionEntry {
                    channel: kind,
                    latest: latest_of.as_deref() == Some(lower.as_str()),
                    downloaded: downloaded.iter().any(|d| d.eq_ignore_ascii_case(&version))
                        && c.is_optiscaler_cache_complete(&version),
                    label: channels::describe(&version),
                    version,
                }
            })
            .filter(|e| channel.is_none_or(|ch| e.channel == ch))
            .collect()
    }

    /// FSR 4 INT8 community builds, newest first, with whether upstream marks them
    /// pre-release. Falls back to what is downloaded when none are listed.
    pub fn int8_releases(&self) -> Vec<(String, bool)> {
        if self.components().extras_available_versions().is_empty() {
            let _ = self
                .components()
                .check_for_updates(false, &CancelToken::new());
        }
        let c = self.components();
        let listed = c.extras_available_versions().to_vec();
        if listed.is_empty() {
            return c
                .downloaded_extras_versions()
                .into_iter()
                .map(|v| (v, false))
                .collect();
        }
        listed
            .into_iter()
            .map(|v| {
                let pre = c
                    .extras_available_releases()
                    .iter()
                    .any(|r| r.version.eq_ignore_ascii_case(&v) && r.is_pre_release);
                (v, pre)
            })
            .collect()
    }

    /// Whether Nukem's DLL is in the cache (it cannot be downloaded), and its version.
    pub fn nukem_fg_cached(&self) -> bool {
        self.components().is_nukem_fg_installed()
    }
}
