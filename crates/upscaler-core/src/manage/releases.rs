// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The release caches of Services/ComponentManagementService.cs: what versions of each
//! component exist, kept on disk so the lists work offline and survive a rate limit.
//!
//! Files (in the app-data root, same names and shape as the C# app writes):
//! `optiscaler_releases_cache.json`, `extras_cache.json`, `optipatcher_cache.json`,
//! `fakenvapi_cache.json`. A cache never forgets a version: a refresh adds new entries and
//! updates the flags of known ones. A corrupt cache is logged and ignored, never fatal.

use crate::log;
use crate::models::version_order;
use crate::models::{
    ExtrasReleaseEntry, FakenvapiReleaseEntry, IsoDateTime, OptiPatcherReleaseEntry,
    OptiScalerReleaseEntry, OptiScalerReleasesCache, ReleaseEntry, ReleasesCacheFile, json,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::HashSet;
use std::path::Path;

pub const OPTISCALER_CACHE_FILE: &str = "optiscaler_releases_cache.json";
pub const EXTRAS_CACHE_FILE: &str = "extras_cache.json";
pub const OPTIPATCHER_CACHE_FILE: &str = "optipatcher_cache.json";
pub const FAKENVAPI_CACHE_FILE: &str = "fakenvapi_cache.json";

/// Reads a release cache file, or `None` when it is missing or unreadable.
pub fn read_cache<T: DeserializeOwned + ReleasesCacheFile>(
    dir: &Path,
    file_name: &str,
    label: &str,
) -> Option<T> {
    let file = dir.join(file_name);
    if !file.is_file() {
        return None;
    }
    let loaded = std::fs::read(&file)
        .map_err(|e| e.to_string())
        .and_then(|b| json::from_slice::<Option<T>>(&b).map_err(|e| e.to_string()));
    match loaded {
        Ok(Some(cache)) => {
            log!(
                "[{label}] Loaded {} entries from local cache.",
                cache.release_count()
            );
            Some(cache)
        }
        Ok(None) => None,
        Err(e) => {
            log!("[{label}] Failed to load: {e}");
            None
        }
    }
}

/// Writes a release cache back. Failing to save is not fatal either.
pub fn write_cache<T: Serialize + ReleasesCacheFile>(
    dir: &Path,
    file_name: &str,
    label: &str,
    cache: &T,
) {
    let result = std::fs::create_dir_all(dir)
        .map_err(|e| e.to_string())
        .and_then(|()| json::to_string(cache).map_err(|e| e.to_string()))
        .and_then(|text| {
            crate::fsutil::write_atomic(&dir.join(file_name), text.as_bytes())
                .map_err(|e| e.to_string())
        });
    match result {
        Ok(()) => log!("[{label}] Saved {} entries.", cache.release_count()),
        Err(e) => log!("[{label}] Failed to save: {e}"),
    }
}

/// OptiScaler's rolling "nightly" release on its main repository, which has carried no build
/// since the nightlies moved to their own repository. Listed, it failed to install.
pub fn is_retired_nightly_tag(entry: &OptiScalerReleaseEntry) -> bool {
    !entry.is_nightly
        && entry.download_url.as_deref().is_none_or(str::is_empty)
        && entry.version.eq_ignore_ascii_case("nightly")
}

fn find_ci<'a, T>(
    items: &'a mut [T],
    version: &str,
    get: impl Fn(&T) -> &str,
) -> Option<&'a mut T> {
    items
        .iter_mut()
        .find(|r| get(r).eq_ignore_ascii_case(version))
}

/// Merges newly fetched OptiScaler entries into the cache: adds versions not already
/// present, updates the flags and a missing URL of known ones, never removes. A channel
/// with no new entry (its list failed) keeps its "latest" mark.
pub fn merge_into_releases_cache(
    cache: &mut OptiScalerReleasesCache,
    new_entries: Vec<OptiScalerReleaseEntry>,
) {
    let mut known: HashSet<String> = cache
        .releases
        .iter()
        .map(|r| r.version.to_lowercase())
        .collect();
    let stable = new_entries.iter().any(|e| !e.is_beta && !e.is_nightly);
    let beta = new_entries.iter().any(|e| e.is_beta);
    let nightly = new_entries.iter().any(|e| e.is_nightly);
    for existing in &mut cache.releases {
        existing.is_latest_stable &= !stable;
        existing.is_latest_beta &= !beta;
        existing.is_latest_nightly &= !nightly;
    }
    for entry in new_entries {
        if known.insert(entry.version.to_lowercase()) {
            cache.releases.push(entry);
        } else if let Some(existing) = find_ci(&mut cache.releases, &entry.version, |r| &r.version)
        {
            if existing.download_url.as_deref().is_none_or(str::is_empty) {
                existing.download_url = entry.download_url;
            }
            existing.is_latest_stable = entry.is_latest_stable;
            existing.is_latest_beta = entry.is_latest_beta;
            existing.is_latest_nightly = entry.is_latest_nightly;
            existing.is_beta = entry.is_beta;
            existing.is_nightly = entry.is_nightly;
        }
    }
    cache.last_updated = IsoDateTime::utc_now();
}

/// What a single-stream component's cache needs for a merge.
pub trait StreamEntry: ReleaseEntry {
    fn set_latest(&mut self, latest: bool);
    fn fill_url(&mut self, url: Option<String>);
    /// A release's own description; only some streams keep one.
    fn fill_note(&mut self, _note: Option<String>) {}
    fn note(&self) -> Option<&str> {
        None
    }
}

macro_rules! stream_entry {
    ($($t:ty),+) => {$(
        impl StreamEntry for $t {
            fn set_latest(&mut self, latest: bool) { self.is_latest = latest; }
            fn fill_url(&mut self, url: Option<String>) {
                if self.download_url.as_deref().is_none_or(str::is_empty) {
                    self.download_url = url;
                }
            }
        }
    )+};
}
impl StreamEntry for ExtrasReleaseEntry {
    fn set_latest(&mut self, latest: bool) {
        self.is_latest = latest;
    }
    fn fill_url(&mut self, url: Option<String>) {
        if self.download_url.as_deref().is_none_or(str::is_empty) {
            self.download_url = url;
        }
    }
    fn fill_note(&mut self, note: Option<String>) {
        if note.is_some() {
            self.note = note;
        }
    }
    fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }
}

stream_entry!(FakenvapiReleaseEntry, OptiPatcherReleaseEntry);

/// Merge for Extras, fakenvapi and OptiPatcher: add new versions, never remove old ones,
/// reset the latest flag then take it from the fresh list, fill in a missing URL.
pub fn merge_stream<T: StreamEntry>(releases: &mut Vec<T>, new_entries: Vec<T>) {
    let mut known: HashSet<String> = releases
        .iter()
        .map(|r| r.version().to_lowercase())
        .collect();
    for e in releases.iter_mut() {
        e.set_latest(false);
    }
    for entry in new_entries {
        if known.insert(entry.version().to_lowercase()) {
            releases.push(entry);
        } else if let Some(existing) = releases
            .iter_mut()
            .find(|r| r.version().eq_ignore_ascii_case(entry.version()))
        {
            existing.fill_url(entry.download_url().map(str::to_string));
            existing.fill_note(entry.note().map(str::to_string));
            existing.set_latest(entry.is_latest());
        }
    }
}

/// The two things the UI wants from a single-stream component's release list: which
/// version is newest, and every version it could offer, newest first. `None` for an empty
/// list so callers leave the last known "latest" alone.
pub fn summarise<T: ReleaseEntry>(releases: &[T], label: &str) -> Option<(String, Vec<String>)> {
    let first = releases.first()?;
    let latest = releases
        .iter()
        .find(|r| r.is_latest())
        .unwrap_or(first)
        .version()
        .to_string();
    let versions = version_order::newest(releases.iter().map(|r| r.version()));
    log!(
        "[{label}] Rebuilt in-memory: {} version(s), latest={latest}",
        versions.len()
    );
    Some((latest, versions))
}

/// The version lists derived from the OptiScaler cache.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OptiScalerLists {
    /// Stable, then beta, then nightly, each newest first. `None` until there is a list.
    pub versions: Option<Vec<String>>,
    pub betas: HashSet<String>,
    pub nightlies: HashSet<String>,
    pub latest_stable: Option<String>,
    pub latest_beta: Option<String>,
    pub latest_nightly: Option<String>,
}

/// Rebuilds the OptiScaler lists from the cache. An empty cache leaves `lists` alone.
pub fn rebuild_optiscaler(cache: &OptiScalerReleasesCache, lists: &mut OptiScalerLists) {
    let all = &cache.releases;
    if all.is_empty() {
        return;
    }
    let sorted = |keep: &dyn Fn(&OptiScalerReleaseEntry) -> bool| -> Vec<&OptiScalerReleaseEntry> {
        let mut v: Vec<_> = all.iter().filter(|r| keep(r)).collect();
        v.sort_by(|a, b| version_order::compare_descending(&a.version, &b.version));
        v
    };
    let stables = sorted(&|r| !r.is_beta && !r.is_nightly);
    let nightlies = sorted(&|r| r.is_nightly);
    let betas = sorted(&|r| r.is_beta);

    lists.nightlies = nightlies.iter().map(|r| r.version.to_lowercase()).collect();
    lists.latest_nightly = all
        .iter()
        .find(|r| r.is_latest_nightly)
        .or(nightlies.first().copied())
        .map(|r| r.version.clone());
    lists.betas = betas.iter().map(|r| r.version.to_lowercase()).collect();
    lists.latest_beta = all
        .iter()
        .find(|r| r.is_latest_beta)
        .or(betas.first().copied())
        .map(|r| r.version.clone());
    lists.latest_stable = all
        .iter()
        .find(|r| r.is_latest_stable)
        .or(stables.first().copied())
        .map(|r| r.version.clone());

    let mut merged: Vec<String> = Vec::new();
    for r in stables.iter().chain(&betas).chain(&nightlies) {
        if !merged.contains(&r.version) {
            merged.push(r.version.clone());
        }
    }
    if !merged.is_empty() {
        lists.versions = Some(merged);
    }
    log!(
        "[ReleasesCache] Rebuilt in-memory cache: {} stable + {} beta + {} nightly versions",
        stables.len(),
        betas.len(),
        nightlies.len()
    );
}

/// The URL already known for a version, from a cached release list.
pub fn cached_asset_url<'a, T: ReleaseEntry>(releases: &'a [T], version: &str) -> Option<&'a str> {
    releases
        .iter()
        .find(|r| r.version().eq_ignore_ascii_case(version))
        .and_then(|r| r.download_url())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(v: &str, beta: bool, nightly: bool) -> OptiScalerReleaseEntry {
        OptiScalerReleaseEntry {
            version: v.into(),
            download_url: Some(format!("https://x/{v}.7z")),
            is_beta: beta,
            is_nightly: nightly,
            ..Default::default()
        }
    }

    #[test]
    fn the_retired_rolling_nightly_tag_is_dropped_only_when_it_has_no_build() {
        let rolling = OptiScalerReleaseEntry {
            version: "Nightly".into(),
            ..Default::default()
        };
        assert!(is_retired_nightly_tag(&rolling));
        assert!(!is_retired_nightly_tag(&entry("nightly", false, false)));
        assert!(!is_retired_nightly_tag(&OptiScalerReleaseEntry {
            is_nightly: true,
            ..rolling.clone()
        }));
        assert!(!is_retired_nightly_tag(&entry("0.9.4", false, false)));
    }

    #[test]
    fn a_merge_adds_and_updates_but_never_removes() {
        let mut cache = OptiScalerReleasesCache {
            releases: vec![
                OptiScalerReleaseEntry {
                    version: "0.9.3".into(),
                    is_latest_stable: true,
                    ..Default::default()
                },
                entry("0.9.2", false, false),
            ],
            ..Default::default()
        };
        let mut fresh = entry("0.9.4", false, false);
        fresh.is_latest_stable = true;
        let mut again = entry("0.9.3", true, false);
        again.download_url = Some("https://x/new".into());
        merge_into_releases_cache(&mut cache, vec![fresh, again]);

        assert_eq!(cache.releases.len(), 3);
        let old = &cache.releases[0];
        assert_eq!(old.download_url.as_deref(), Some("https://x/new"));
        assert!(old.is_beta && !old.is_latest_stable);
        assert!(cache.releases[2].is_latest_stable);
        assert_ne!(cache.last_updated, IsoDateTime::default());
    }

    #[test]
    fn lists_put_stable_before_beta_before_nightly_newest_first() {
        let cache = OptiScalerReleasesCache {
            releases: vec![
                entry("0.9.3", false, false),
                entry("0.9.4", false, false),
                entry("0.9.5-pre1", true, false),
                entry("nightly-20260101", false, true),
                entry("nightly-20260102", false, true),
            ],
            ..Default::default()
        };
        let mut lists = OptiScalerLists::default();
        rebuild_optiscaler(&cache, &mut lists);
        assert_eq!(
            lists.versions.as_deref().unwrap(),
            [
                "0.9.4",
                "0.9.3",
                "0.9.5-pre1",
                "nightly-20260102",
                "nightly-20260101"
            ]
        );
        assert_eq!(lists.latest_stable.as_deref(), Some("0.9.4"));
        assert_eq!(lists.latest_beta.as_deref(), Some("0.9.5-pre1"));
        assert_eq!(lists.latest_nightly.as_deref(), Some("nightly-20260102"));
        assert!(lists.nightlies.contains("nightly-20260101"));
    }

    #[test]
    fn an_empty_cache_keeps_what_was_known() {
        let mut lists = OptiScalerLists {
            latest_stable: Some("1.0".into()),
            ..Default::default()
        };
        rebuild_optiscaler(&OptiScalerReleasesCache::default(), &mut lists);
        assert_eq!(lists.latest_stable.as_deref(), Some("1.0"));
    }

    #[test]
    fn single_stream_merge_and_summary() {
        let mut have = vec![ExtrasReleaseEntry {
            version: "4.0".into(),
            is_latest: true,
            ..Default::default()
        }];
        let fresh = vec![
            ExtrasReleaseEntry {
                version: "4.1".into(),
                download_url: Some("u".into()),
                is_latest: true,
                ..Default::default()
            },
            ExtrasReleaseEntry {
                version: "4.0".into(),
                download_url: Some("old".into()),
                ..Default::default()
            },
        ];
        merge_stream(&mut have, fresh);
        assert_eq!(have.len(), 2);
        assert_eq!(have[0].download_url.as_deref(), Some("old"));
        assert!(!have[0].is_latest && have[1].is_latest);
        let (latest, versions) = summarise(&have, "T").unwrap();
        assert_eq!(latest, "4.1");
        assert_eq!(versions, ["4.1", "4.0"]);
        assert!(summarise::<ExtrasReleaseEntry>(&[], "T").is_none());
        assert_eq!(cached_asset_url(&have, "4.1"), Some("u"));
    }

    #[test]
    fn a_cache_file_written_the_c_sharp_way_loads_and_a_corrupt_one_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let text = "\u{feff}{\"LastUpdated\":\"2026-01-02T03:04:05.1234567Z\",\"Releases\":[{\"Version\":\"0.9.4\",\"DownloadUrl\":\"https://x/a.7z\",\"IsBeta\":false,\"IsLatestStable\":true,\"IsLatestBeta\":false,\"IsNightly\":false,\"IsLatestNightly\":false}]}";
        std::fs::write(dir.path().join(OPTISCALER_CACHE_FILE), text).unwrap();
        let cache: OptiScalerReleasesCache =
            read_cache(dir.path(), OPTISCALER_CACHE_FILE, "T").unwrap();
        assert_eq!(cache.releases[0].version, "0.9.4");
        assert_eq!(cache.last_updated.as_str(), "2026-01-02T03:04:05.1234567Z");

        write_cache(dir.path(), "out.json", "T", &cache);
        let back: OptiScalerReleasesCache = read_cache(dir.path(), "out.json", "T").unwrap();
        assert_eq!(back, cache);

        std::fs::write(dir.path().join("bad.json"), "{nope").unwrap();
        assert!(read_cache::<OptiScalerReleasesCache>(dir.path(), "bad.json", "T").is_none());
        assert!(read_cache::<OptiScalerReleasesCache>(dir.path(), "missing.json", "T").is_none());
    }
}
