// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The list of every internet connection the app can make, as data. The settings page
//! renders it, and docs/network.md and the README must say the same (a test checks). Each
//! host here is a const used by the code that connects, so a new host cannot be added
//! without it showing up in the list.

/// One kind of connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Connection {
    /// Host names that may be contacted.
    pub hosts: &'static [&'static str],
    /// Why the app talks to it.
    pub purpose: &'static str,
    /// When it happens.
    pub when: &'static str,
    /// The `AppConfiguration` field (JSON name) that switches it off. `None` for
    /// connections that only happen when the user asks for them.
    pub setting: Option<&'static str>,
}

pub const HOST_GITHUB_API: &str = "api.github.com";
pub const HOST_GITHUB: &str = "github.com";
pub const HOST_GITHUB_OBJECTS: &str = "objects.githubusercontent.com";
pub const HOST_GITHUB_RELEASE_ASSETS: &str = "release-assets.githubusercontent.com";
pub const HOST_DLSS_SWAPPER_INDEX: &str = "beeradmoore.github.io";
pub const HOST_DLSS_SWAPPER_FILES: &str = "dlss-swapper-downloads.beeradmoore.com";
pub const HOST_STEAM_CDN: &str = "cdn.cloudflare.steamstatic.com";

static CONNECTIONS: &[Connection] = &[
    Connection {
        hosts: &[HOST_GITHUB_API],
        purpose: "Check this app's own repository for a newer release",
        when: "At startup and every 6 hours. The Testing update channel also looks at testing builds",
        setting: Some("CheckAppUpdates"),
    },
    Connection {
        hosts: &[HOST_GITHUB_API],
        purpose: "List the releases of OptiScaler, fakenvapi, OptiPatcher and the other components",
        when: "At startup, and when a list is needed, at most every 15 minutes",
        setting: Some("CheckComponentReleases"),
    },
    Connection {
        hosts: &[HOST_GITHUB, HOST_GITHUB_OBJECTS, HOST_GITHUB_RELEASE_ASSETS],
        purpose: "Download a component or an app update you chose to install",
        when: "Only when you press install or update",
        setting: None,
    },
    Connection {
        hosts: &[HOST_DLSS_SWAPPER_INDEX, HOST_DLSS_SWAPPER_FILES],
        purpose: "List and download archived DLSS, XeSS and FidelityFX DLLs from the DLSS Swapper archive",
        when: "At startup and when you open a game (index), and when you press download (files)",
        setting: Some("SwapRepositoryDownloads"),
    },
    Connection {
        hosts: &[HOST_GITHUB_API, HOST_GITHUB, HOST_GITHUB_RELEASE_ASSETS],
        purpose: "Offer community FSR 4 builds from OptiScaler-Extras (Agustinm28/OptiScaler-Extras)",
        when: "With the component release lists (list), and when you install one (file)",
        setting: Some("SourceOptiScalerExtras"),
    },
    Connection {
        hosts: &[HOST_GITHUB_API, HOST_GITHUB, HOST_GITHUB_RELEASE_ASSETS],
        purpose: "Offer community FSR 4 builds from the FSR 4 shader overrides (zgauthier2000)",
        when: "When you open a game (list), and when you install one (file)",
        setting: Some("SourceFsr4ShaderOverrides"),
    },
    Connection {
        hosts: &[HOST_STEAM_CDN],
        purpose: "Cover art for Steam games that Steam has not already stored on this computer",
        when: "While the game list loads, once per game, then again after 30 days",
        setting: Some("DownloadCoverArt"),
    },
];

/// Every connection the app can make.
pub fn connections() -> &'static [Connection] {
    CONNECTIONS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_hosts() -> Vec<&'static str> {
        connections()
            .iter()
            .flat_map(|c| c.hosts.iter().copied())
            .collect()
    }

    /// Every host and switch in the table is in docs/network.md and in the README's Privacy
    /// section, and every host-looking cell in their tables is in the table.
    #[test]
    fn the_table_and_the_docs_say_the_same() {
        let doc = read_doc("docs/network.md");
        assert_says_the_same("docs/network.md", &doc);
        let readme = read_doc("README.md");
        let privacy = readme
            .split("\n## Privacy\n")
            .nth(1)
            .and_then(|rest| rest.split("\n## ").next())
            .expect("README.md has a Privacy section");
        assert_says_the_same("README.md (Privacy)", privacy);
    }

    fn read_doc(file: &str) -> String {
        let path = format!("{}/../../{file}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(path)
            .expect(file)
            .replace("\r\n", "\n")
    }

    fn assert_says_the_same(name: &str, doc: &str) {
        for host in all_hosts() {
            assert!(doc.contains(host), "{host} is missing from {name}");
        }
        for c in connections() {
            if let Some(flag) = c.setting {
                assert!(doc.contains(flag), "setting {flag} is missing from {name}");
            }
        }
        // The other direction: dotted names in the doc's table rows must be known hosts.
        let known = all_hosts();
        for line in doc.lines().filter(|l| l.starts_with('|')) {
            for word in line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-')) {
                let looks_like_host = word.matches('.').count() >= 1
                    && word.len() > 4
                    && word.chars().any(|c| c.is_ascii_alphabetic())
                    && !word.ends_with('.')
                    && !word.starts_with('.');
                if looks_like_host {
                    assert!(
                        known.contains(&word),
                        "{name} lists {word}, which is not in connections()"
                    );
                }
            }
        }
    }

    #[test]
    fn every_setting_named_exists_in_the_config() {
        let json = serde_json::to_value(crate::models::AppConfiguration {
            // New flags are only written while off, so switch them off to see their names.
            check_app_updates: false,
            check_component_releases: false,
            download_cover_art: false,
            ..Default::default()
        })
        .unwrap();
        for c in connections() {
            if let Some(flag) = c.setting {
                assert!(
                    json.get(flag).is_some(),
                    "{flag} is not an AppConfiguration field"
                );
            }
        }
    }

    #[test]
    fn the_automatic_connection_flags_default_to_on_and_stay_out_of_old_files() {
        use crate::models::AppConfiguration;
        let old: AppConfiguration = serde_json::from_str(r#"{"Language":"it"}"#).unwrap();
        assert!(old.check_app_updates && old.check_component_releases && old.download_cover_art);
        let written = serde_json::to_value(&old).unwrap();
        assert!(
            written.get("CheckAppUpdates").is_none() && written.get("DownloadCoverArt").is_none()
        );
        let off: AppConfiguration =
            serde_json::from_str(r#"{"CheckAppUpdates":false,"DownloadCoverArt":false}"#).unwrap();
        assert!(!off.check_app_updates && off.check_component_releases && !off.download_cover_art);
        assert_eq!(
            serde_json::to_value(&off).unwrap()["CheckAppUpdates"],
            false
        );
    }

    #[test]
    fn hosts_used_by_the_code_are_in_the_table() {
        let urls = [
            crate::net::dll_repository::MANIFEST_URL,
            crate::net::github::API_BASE,
            crate::net::cover_art::STEAM_CDN_BASE,
            crate::net::dll_repository::PROJECT_URL,
        ];
        for url in urls {
            let host = url.split("://").nth(1).unwrap().split('/').next().unwrap();
            // The project page is only ever shown, never fetched.
            if url == crate::net::dll_repository::PROJECT_URL {
                continue;
            }
            assert!(
                all_hosts().contains(&host),
                "{host} (from {url}) is not in connections()"
            );
        }
    }

    #[test]
    fn the_hosts_the_user_agent_policy_cannot_leak_to_are_not_empty() {
        assert!(connections().iter().all(|c| !c.hosts.is_empty()));
    }
}
