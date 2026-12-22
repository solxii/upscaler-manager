// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The OptiScaler-Extras list on its own, for the moment the person switches the source on:
//! the check that reads every list may have run a minute ago with this one off.

use super::error::Result;
use super::listing::{extras_entries, parse_release_list};
use super::releases::{self, EXTRAS_CACHE_FILE};
use super::service::ComponentManager;
use crate::log;
use crate::models::IsoDateTime;
use crate::net::CancelToken;

impl ComponentManager {
    /// Reads the Extras list now, whatever the cooldown says. A list that cannot be read
    /// leaves the one on disk as it was.
    pub fn list_extras(&mut self, cancel: &CancelToken) -> Result<()> {
        let repo = self.config.opti_scaler_extras.clone();
        if !self.config.source_opti_scaler_extras || repo.is_blank() {
            return Ok(());
        }
        let path = format!(
            "/repos/{}/{}/releases?per_page=30",
            repo.repo_owner, repo.repo_name
        );
        let text = self.github.get_text(&path, cancel)?;
        let listed = extras_entries(&parse_release_list("ExtrasVersions", &text));
        if listed.is_empty() {
            return Ok(());
        }
        log!("[ExtrasVersions] {} release(s) read", listed.len());
        releases::merge_stream(&mut self.extras_cache.releases, listed);
        self.extras_cache.last_updated = IsoDateTime::utc_now();
        releases::write_cache(
            &self.root,
            EXTRAS_CACHE_FILE,
            "ExtrasCache",
            &self.extras_cache,
        );
        if let Some((latest, versions)) =
            releases::summarise(&self.extras_cache.releases, "ExtrasCache")
        {
            self.extras.latest = Some(latest);
            self.extras.versions = versions;
        }
        Ok(())
    }
}
