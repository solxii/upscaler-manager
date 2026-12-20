// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! What each component's GitHub release list turns into: the Extras, fakenvapi and
//! OptiPatcher streams of `FetchExtrasReleasesAsync`, `FetchFakenvapiReleasesAsync` and
//! `FetchOptiPatcherReleasesAsync`. (OptiScaler's own list is
//! [`crate::net::github::opti_scaler_entries`].) Pure: the caller does the fetching.

use crate::log;
use crate::models::{ExtrasReleaseEntry, FakenvapiReleaseEntry, OptiPatcherReleaseEntry};
use crate::net::github::{Asset, package_url, strip_v};
use serde::Deserialize;

/// A release as GitHub lists it, with the fields these components read.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct RawRelease {
    pub tag_name: Option<String>,
    pub prerelease: bool,
    pub draft: bool,
    pub zipball_url: Option<String>,
    pub assets: Vec<Asset>,
}

/// Parses a `/releases` answer. Anything that is not a list gives nothing, as the C#
/// "Expected JSON array" guard does.
pub fn parse_release_list(label: &str, json: &str) -> Vec<RawRelease> {
    match serde_json::from_str::<Vec<RawRelease>>(json) {
        Ok(list) => list,
        Err(e) => {
            log!("[{label}] ERROR: Expected a JSON array of releases: {e}");
            Vec::new()
        }
    }
}

fn tag_of(release: &RawRelease) -> Option<String> {
    release
        .tag_name
        .as_deref()
        .filter(|t| !t.is_empty())
        .map(|t| strip_v(t).to_string())
}

fn first_asset_url_where(release: &RawRelease, wants: impl Fn(&str) -> bool) -> Option<String> {
    release
        .assets
        .iter()
        .find(|a| !a.browser_download_url.is_empty() && wants(&a.name))
        .map(|a| a.browser_download_url.clone())
}

fn is_archive(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.ends_with(".zip") || l.ends_with(".7z")
}

/// The OptiScaler-Extras (FSR 4 INT8) releases: the first package of each (none is
/// allowed), the newest marked latest, pre-releases flagged.
pub fn extras_entries(releases: &[RawRelease]) -> Vec<ExtrasReleaseEntry> {
    let mut out: Vec<ExtrasReleaseEntry> = Vec::new();
    for r in releases {
        let Some(version) = tag_of(r) else {
            log!("[ExtrasVersions] Skipping release: no tag_name");
            continue;
        };
        out.push(ExtrasReleaseEntry {
            version,
            download_url: package_url(&r.assets).map(str::to_string),
            is_latest: out.is_empty(),
            is_pre_release: r.prerelease,
        });
    }
    out
}

/// fakenvapi releases: the first .zip/.7z asset, else GitHub's source zip.
pub fn fakenvapi_entries(releases: &[RawRelease]) -> Vec<FakenvapiReleaseEntry> {
    let mut out: Vec<FakenvapiReleaseEntry> = Vec::new();
    for r in releases {
        let Some(version) = tag_of(r) else { continue };
        let url = first_asset_url_where(r, is_archive).or_else(|| r.zipball_url.clone());
        out.push(FakenvapiReleaseEntry {
            version,
            download_url: url,
            is_latest: out.is_empty(),
        });
    }
    out
}

/// OptiPatcher releases: the `.asi` asset.
pub fn optipatcher_entries(releases: &[RawRelease]) -> Vec<OptiPatcherReleaseEntry> {
    let mut out: Vec<OptiPatcherReleaseEntry> = Vec::new();
    for r in releases {
        let Some(version) = tag_of(r) else { continue };
        out.push(OptiPatcherReleaseEntry {
            version,
            download_url: first_asset_url_where(r, |n| n.to_ascii_lowercase().ends_with(".asi")),
            is_latest: out.is_empty(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = r#"[
      {"tag_name":"v2.0","prerelease":true,"zipball_url":"https://z/2",
       "assets":[{"name":"n.txt","browser_download_url":"https://x/n.txt"},
                 {"name":"b.7Z","browser_download_url":"https://x/b.7Z"},
                 {"name":"OptiPatcher.asi","browser_download_url":"https://x/OptiPatcher.asi"}]},
      {"tag_name":"1.0","prerelease":false,"zipball_url":"https://z/1","assets":[]},
      {"tag_name":"","assets":[]},
      {"prerelease":false}
    ]"#;

    #[test]
    fn extras_marks_the_first_latest_and_keeps_releases_without_a_package() {
        let e = extras_entries(&parse_release_list("T", JSON));
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].version, "2.0");
        assert_eq!(e[0].download_url.as_deref(), Some("https://x/b.7Z"));
        assert!(e[0].is_latest && e[0].is_pre_release);
        assert_eq!(e[1].download_url, None);
        assert!(!e[1].is_latest && !e[1].is_pre_release);
    }

    #[test]
    fn fakenvapi_falls_back_to_the_source_zip() {
        let e = fakenvapi_entries(&parse_release_list("T", JSON));
        assert_eq!(e[0].download_url.as_deref(), Some("https://x/b.7Z"));
        assert_eq!(e[1].download_url.as_deref(), Some("https://z/1"));
    }

    #[test]
    fn optipatcher_wants_the_asi() {
        let e = optipatcher_entries(&parse_release_list("T", JSON));
        assert_eq!(
            e[0].download_url.as_deref(),
            Some("https://x/OptiPatcher.asi")
        );
        assert_eq!(e[1].download_url, None);
        assert!(e[0].is_latest);
    }

    #[test]
    fn something_that_is_not_a_list_gives_nothing() {
        assert!(parse_release_list("T", r#"{"message":"Not Found"}"#).is_empty());
        assert!(parse_release_list("T", "").is_empty());
    }
}
