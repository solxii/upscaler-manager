// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! GitHub REST access: rate-limit detection, `ETag` caching, the optional token, and the
//! release listing the component service builds its caches from. Replaces the GitHub
//! parts of Services/ComponentManagementService.cs (`GetWithRetryAsync`,
//! `CheckComponentUpdateAsync`, `FetchAllReleasesWithUrlAsync`) and
//! Services/GitHubRateLimitException.cs.
//!
//! The C# app sends no token and no `ETag`; both are additions. The token comes only from
//! the `UPSCALER_MANAGER_GITHUB_TOKEN` environment variable, is sent to api.github.com
//! only, and is never written anywhere.

use super::client::{CancelToken, HttpClient};
use super::{NetError, Result};
use crate::log;
use crate::models::{OptiScalerReleaseEntry, RepositoryConfig};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const API_BASE: &str = "https://api.github.com";

/// A release asset, as GitHub lists it.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    pub size: Option<u64>,
    /// `"sha256:<hex>"`, which GitHub fills in for assets uploaded since mid 2025.
    pub digest: Option<String>,
}

impl Asset {
    /// The SHA-256 GitHub recorded for the asset, lowercase hex.
    pub fn sha256(&self) -> Option<String> {
        let digest = self.digest.as_deref()?;
        let hex = digest.strip_prefix("sha256:")?;
        (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| hex.to_ascii_lowercase())
    }
}

/// One release, reduced to what the app reads.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Release {
    pub tag_name: Option<String>,
    pub prerelease: bool,
    /// Unpublished; GitHub only shows these to people who can push.
    pub draft: bool,
    pub assets: Vec<Asset>,
}

/// The tag without its conventional "v" ("v0.7.1" is "0.7.1").
pub fn strip_v(tag: &str) -> &str {
    tag.strip_prefix(['v', 'V']).unwrap_or(tag)
}

/// The first `.zip` or `.7z` asset URL, which is what a component install downloads.
pub fn package_url(assets: &[Asset]) -> Option<&str> {
    assets
        .iter()
        .map(|a| a.browser_download_url.as_str())
        .find(|u| {
            let l = u.to_ascii_lowercase();
            l.ends_with(".zip") || l.ends_with(".7z")
        })
}

#[derive(Debug, Clone)]
pub struct GitHubClient {
    http: HttpClient,
    base: String,
    etag_dir: Option<PathBuf>,
    check: Option<Arc<Check>>,
}

/// What the requests of one release check share: when it has to be over, and whether
/// GitHub stopped answering.
#[derive(Debug)]
struct Check {
    deadline: Instant,
    silent: AtomicBool,
}

impl GitHubClient {
    pub fn new(http: HttpClient) -> Self {
        Self {
            http,
            base: API_BASE.to_string(),
            etag_dir: None,
            check: None,
        }
    }

    /// Points the client at another API root (tests).
    pub fn with_base(mut self, base: &str) -> Self {
        self.base = base.trim_end_matches('/').to_string();
        self
    }

    /// Keeps answers in `dir`, and asks GitHub whether they changed (`If-None-Match`).
    /// A "not modified" answer does not count against the hourly allowance.
    pub fn with_etag_cache(mut self, dir: PathBuf) -> Self {
        self.etag_dir = Some(dir);
        self
    }

    /// A client for the requests of one check, all over within `limit`. After a timeout
    /// or a failed connection the rest of them are not made; an error status or an
    /// unreadable answer says nothing about the others.
    pub fn for_one_check(&self, limit: Duration) -> Self {
        let mut client = self.clone();
        client.check = Some(Arc::new(Check {
            deadline: Instant::now() + limit,
            silent: AtomicBool::new(false),
        }));
        client
    }

    /// Whether a request of this check got no answer.
    pub fn did_not_answer(&self) -> bool {
        self.check
            .as_ref()
            .is_some_and(|c| c.silent.load(Ordering::SeqCst))
    }

    /// The default ETag folder, under the app's cache.
    pub fn default_etag_dir() -> PathBuf {
        crate::paths::cache().join("GitHub")
    }

    pub fn http(&self) -> &HttpClient {
        &self.http
    }

    fn cache_files(&self, url: &str) -> Option<(PathBuf, PathBuf)> {
        let dir = self.etag_dir.as_ref()?;
        let key = hex::encode(Sha256::digest(url.as_bytes()));
        Some((
            dir.join(format!("{}.etag", &key[..32])),
            dir.join(format!("{}.json", &key[..32])),
        ))
    }

    /// GETs `path` (such as `/repos/o/n/releases?per_page=30`) and returns the body.
    /// 429, or a 403 saying the allowance is spent (`x-ratelimit-remaining: 0` or a
    /// "rate limit" message), is a rate limit. Any other error status, including a 403
    /// from a proxy or for a private repository, is a plain status error.
    pub fn get_text(&self, path: &str, cancel: &CancelToken) -> Result<String> {
        let url = format!("{}{path}", self.base);
        let cached = self.cache_files(&url).and_then(|(etag, body)| {
            Some((
                fs::read_to_string(etag).ok()?,
                fs::read_to_string(body).ok()?,
            ))
        });
        let mut headers = vec![("Accept", "application/vnd.github+json")];
        if let Some((etag, _)) = &cached {
            headers.push(("If-None-Match", etag.trim()));
        }
        if self.did_not_answer() {
            return Err(NetError::Transport(
                "GitHub did not answer; not asked again in this check".to_string(),
            ));
        }
        let deadline = self.check.as_ref().map(|c| c.deadline);
        let resp = self
            .http
            .get_listing(&url, &headers, cancel, deadline)
            .inspect_err(|e| {
                if let (NetError::Transport(_), Some(check)) = (e, &self.check) {
                    check.silent.store(true, Ordering::SeqCst);
                }
            })?;
        let status = resp.status;
        log!("[GitHub] {url} -> HTTP {status}");
        let limited = status == 429
            || (status == 403
                && (resp
                    .headers
                    .get("x-ratelimit-remaining")
                    .and_then(|v| v.to_str().ok())
                    == Some("0")
                    || resp.body.to_ascii_lowercase().contains("rate limit")));
        match status {
            _ if limited => {
                let reset_at = resp
                    .headers
                    .get("x-ratelimit-reset")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse().ok());
                Err(NetError::RateLimited { status, reset_at })
            }
            304 => cached
                .map(|(_, body)| body)
                .ok_or(NetError::Status { status, url }),
            200..=299 => {
                let etag = resp
                    .headers
                    .get("etag")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                let body = resp.body;
                if let (Some(etag), Some((etag_file, body_file))) = (etag, self.cache_files(&url)) {
                    if let Some(dir) = etag_file.parent() {
                        let _ = fs::create_dir_all(dir);
                    }
                    // Body first: an etag without its body would turn into a useless 304.
                    if fs::write(&body_file, &body).is_ok() {
                        let _ = fs::write(&etag_file, etag);
                    }
                }
                Ok(body)
            }
            _ => Err(NetError::Status { status, url }),
        }
    }

    /// `releases/latest` of a repository.
    pub fn latest_release(&self, repo: &RepositoryConfig, cancel: &CancelToken) -> Result<Release> {
        let text = self.get_text(
            &format!(
                "/repos/{}/{}/releases/latest",
                repo.repo_owner, repo.repo_name
            ),
            cancel,
        )?;
        serde_json::from_str(&text).map_err(|e| NetError::Json(e.to_string()))
    }

    /// The newest 30 releases of a repository, newest first.
    pub fn releases(&self, repo: &RepositoryConfig, cancel: &CancelToken) -> Result<Vec<Release>> {
        let text = self.get_text(
            &format!(
                "/repos/{}/{}/releases?per_page=30",
                repo.repo_owner, repo.repo_name
            ),
            cancel,
        )?;
        serde_json::from_str(&text).map_err(|e| NetError::Json(e.to_string()))
    }

    /// The latest tag without its "v" (`CheckComponentUpdateAsync`). `None` on any
    /// failure except a rate limit, which the caller must see.
    pub fn latest_version(
        &self,
        name: &str,
        repo: &RepositoryConfig,
        cancel: &CancelToken,
    ) -> Result<Option<String>> {
        match self.latest_release(repo, cancel) {
            Ok(release) => {
                log!("[ComponentCheck] {name} Raw Tag: {:?}", release.tag_name);
                Ok(release.tag_name.as_deref().map(strip_v).map(str::to_string))
            }
            Err(e @ NetError::RateLimited { .. }) => Err(e),
            Err(e) => {
                log!("[ComponentCheck] {name} failed: {e}");
                Ok(None)
            }
        }
    }

    /// The OptiScaler release list (`FetchAllReleasesWithUrlAsync`): stable, beta or
    /// nightly entries with the first package URL of each release. Releases with no
    /// package attached are skipped. Errors propagate so the caller can fall back to its
    /// cache.
    pub fn opti_scaler_releases(
        &self,
        repo: &RepositoryConfig,
        is_beta: bool,
        is_nightly: bool,
        cancel: &CancelToken,
    ) -> Result<Vec<OptiScalerReleaseEntry>> {
        let label = format!("{}/{}", repo.repo_owner, repo.repo_name);
        if repo.is_blank() {
            log!("[FetchVersions] Skipping {label}: empty config");
            return Ok(Vec::new());
        }
        let releases = self.releases(repo, cancel).inspect_err(|e| {
            log!("[FetchVersions] {label} -> ERROR: {e}");
        })?;
        Ok(opti_scaler_entries(&label, &releases, is_beta, is_nightly))
    }
}

/// Pure half of [`GitHubClient::opti_scaler_releases`], for tests.
pub fn opti_scaler_entries(
    label: &str,
    releases: &[Release],
    is_beta: bool,
    is_nightly: bool,
) -> Vec<OptiScalerReleaseEntry> {
    let mut entries: Vec<OptiScalerReleaseEntry> = Vec::new();
    let (mut latest_stable_marked, mut latest_beta_marked) = (false, false);
    for release in releases {
        let Some(tag) = release.tag_name.as_deref().filter(|t| !t.is_empty()) else {
            continue;
        };
        let version = strip_v(tag).to_string();
        // Nothing to install: OptiScaler's own rolling "nightly" release carries only
        // GitHub's source archives since the builds moved to their own repository.
        let Some(url) = package_url(&release.assets) else {
            log!("[FetchVersions] {label} -> skipping {version}: no package attached");
            continue;
        };
        let mut entry = OptiScalerReleaseEntry {
            version,
            download_url: Some(url.to_string()),
            // Beta = from the dedicated betas repo OR marked prerelease on the main repo.
            is_beta: !is_nightly && (is_beta || release.prerelease),
            is_nightly,
            ..Default::default()
        };
        // GitHub lists releases newest first; every nightly is a pre-release.
        if is_nightly {
            entry.is_latest_nightly = entries.is_empty();
        } else if is_beta {
            if !latest_beta_marked {
                entry.is_latest_beta = true;
                latest_beta_marked = true;
            }
        } else if !latest_stable_marked && !release.prerelease {
            entry.is_latest_stable = true;
            latest_stable_marked = true;
        }
        entries.push(entry);
    }
    log!(
        "[FetchVersions] {label} -> {} release(s) fetched",
        entries.len()
    );
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::client::RetryPolicy;
    use crate::net::test_server::{Reply, TestServer};
    use std::time::Duration;

    fn client(server: &TestServer) -> GitHubClient {
        let http = HttpClient::new(None).with_retry(RetryPolicy {
            max_retries: 0,
            backoff: vec![Duration::ZERO],
            attempt_timeout: Duration::from_secs(5),
        });
        GitHubClient::new(http).with_base(&server.url(""))
    }

    const RELEASES: &str = r#"[
      {"tag_name":"v0.9.0-pre1","prerelease":true,"assets":[{"name":"a.7z","browser_download_url":"https://x/a-pre.7z"}]},
      {"tag_name":"v0.8.0","prerelease":false,"assets":[
          {"name":"src","browser_download_url":"https://x/source.tar.gz"},
          {"name":"b.7Z","browser_download_url":"https://x/b.7Z"}]},
      {"tag_name":"v0.7.0","prerelease":false,"assets":[{"name":"c.zip","browser_download_url":"https://x/c.zip"}]},
      {"tag_name":"rolling","prerelease":false,"assets":[{"name":"s","browser_download_url":"https://x/s.tar.gz"}]},
      {"prerelease":false,"assets":[]}
    ]"#;

    #[test]
    fn stable_list_marks_the_latest_non_prerelease_and_skips_unpackaged_ones() {
        let releases: Vec<Release> = serde_json::from_str(RELEASES).unwrap();
        let e = opti_scaler_entries("o/r", &releases, false, false);
        assert_eq!(
            e.iter().map(|x| x.version.as_str()).collect::<Vec<_>>(),
            ["0.9.0-pre1", "0.8.0", "0.7.0"]
        );
        assert!(e[0].is_beta && !e[0].is_latest_stable);
        assert!(e[1].is_latest_stable && !e[1].is_beta);
        assert!(!e[2].is_latest_stable);
        assert_eq!(e[1].download_url.as_deref(), Some("https://x/b.7Z"));
    }

    #[test]
    fn beta_repo_marks_the_first_entry_latest_beta() {
        let releases: Vec<Release> = serde_json::from_str(RELEASES).unwrap();
        let e = opti_scaler_entries("o/r", &releases, true, false);
        assert!(e[0].is_latest_beta && e.iter().all(|x| x.is_beta));
        assert_eq!(e.iter().filter(|x| x.is_latest_beta).count(), 1);
    }

    #[test]
    fn nightlies_are_never_beta_and_the_first_is_latest() {
        let releases: Vec<Release> = serde_json::from_str(RELEASES).unwrap();
        let e = opti_scaler_entries("o/r", &releases, false, true);
        assert!(e.iter().all(|x| x.is_nightly && !x.is_beta));
        assert!(e[0].is_latest_nightly && !e[1].is_latest_nightly);
    }

    #[test]
    fn the_release_list_comes_over_http() {
        let server = TestServer::start(|_| Reply::ok(RELEASES));
        let repo = RepositoryConfig::new("optiscaler", "OptiScaler");
        let entries = client(&server)
            .opti_scaler_releases(&repo, false, false, &CancelToken::new())
            .unwrap();
        assert_eq!(entries.len(), 3);
        let req = &server.requests()[0];
        assert_eq!(
            req.target,
            "/repos/optiscaler/OptiScaler/releases?per_page=30"
        );
        assert_eq!(req.header("accept").unwrap(), "application/vnd.github+json");
    }

    #[test]
    fn a_blank_repository_lists_nothing_without_a_request() {
        let server = TestServer::start(|_| Reply::ok("[]"));
        let e = client(&server)
            .opti_scaler_releases(
                &RepositoryConfig::default(),
                false,
                false,
                &CancelToken::new(),
            )
            .unwrap();
        assert!(e.is_empty());
        assert!(server.requests().is_empty());
    }

    #[test]
    fn a_403_is_a_rate_limit_with_its_reset_time() {
        let server = TestServer::start(|_| {
            Reply::status(403)
                .header("x-ratelimit-reset", "1700000000")
                .header("x-ratelimit-remaining", "0")
        });
        let err = client(&server)
            .get_text("/repos/a/b/releases", &CancelToken::new())
            .unwrap_err();
        match err {
            NetError::RateLimited {
                status: 403,
                reset_at: Some(1_700_000_000),
            } => {}
            other => panic!("{other:?}"),
        }
        assert_eq!(err_text(), "GitHub API rate limit exceeded (HTTP 403).");
    }

    fn err_text() -> String {
        NetError::RateLimited {
            status: 403,
            reset_at: None,
        }
        .to_string()
    }

    #[test]
    fn a_403_without_rate_limit_signs_is_a_plain_error() {
        let server = TestServer::start(|_| Reply::status(403));
        let repo = RepositoryConfig {
            repo_owner: "o".into(),
            repo_name: "r".into(),
        };
        assert!(matches!(
            client(&server).latest_release(&repo, &CancelToken::new()),
            Err(NetError::Status { status: 403, .. })
        ));
    }

    #[test]
    fn a_429_is_a_rate_limit_too() {
        let server = TestServer::start(|_| Reply::status(429));
        assert!(matches!(
            client(&server).get_text("/x", &CancelToken::new()),
            Err(NetError::RateLimited { status: 429, .. })
        ));
    }

    #[test]
    fn other_statuses_are_plain_errors() {
        let server = TestServer::start(|_| Reply::status(404));
        assert!(matches!(
            client(&server).get_text("/x", &CancelToken::new()),
            Err(NetError::Status { status: 404, .. })
        ));
    }

    #[test]
    fn latest_version_strips_the_v_and_forgives_failures_but_not_rate_limits() {
        let ok = TestServer::start(|_| Reply::ok(r#"{"tag_name":"v0.7.1"}"#));
        let repo = RepositoryConfig::new("a", "b");
        assert_eq!(
            client(&ok)
                .latest_version("Fake", &repo, &CancelToken::new())
                .unwrap()
                .as_deref(),
            Some("0.7.1")
        );
        let missing = TestServer::start(|_| Reply::status(404));
        assert_eq!(
            client(&missing)
                .latest_version("Fake", &repo, &CancelToken::new())
                .unwrap(),
            None
        );
        let limited = TestServer::start(|_| Reply::status(429));
        assert!(
            client(&limited)
                .latest_version("Fake", &repo, &CancelToken::new())
                .is_err()
        );
    }

    #[test]
    fn etags_are_stored_and_a_304_serves_the_cached_body() {
        let dir = tempfile::tempdir().unwrap();
        let server = TestServer::start(|req| {
            if req.header("if-none-match") == Some("\"abc\"") {
                Reply::status(304)
            } else {
                Reply::ok("[1,2]").header("ETag", "\"abc\"")
            }
        });
        let gh = client(&server).with_etag_cache(dir.path().to_path_buf());
        assert_eq!(gh.get_text("/r", &CancelToken::new()).unwrap(), "[1,2]");
        assert_eq!(gh.get_text("/r", &CancelToken::new()).unwrap(), "[1,2]");
        let reqs = server.requests();
        assert!(reqs[0].header("if-none-match").is_none());
        assert_eq!(reqs[1].header("if-none-match").unwrap(), "\"abc\"");
    }

    #[test]
    fn a_digest_is_read_only_when_it_is_a_sha256() {
        let mut a = Asset {
            digest: Some(format!("sha256:{}", "AB".repeat(32))),
            ..Default::default()
        };
        assert_eq!(a.sha256().unwrap(), "ab".repeat(32));
        a.digest = Some("sha1:abc".into());
        assert!(a.sha256().is_none());
        a.digest = Some("sha256:short".into());
        assert!(a.sha256().is_none());
    }

    #[test]
    fn version_unavailable_reads_like_the_csharp_message() {
        let e = crate::net::VersionUnavailable::new("0.9.1", "GitHub is rate-limited.");
        assert_eq!(
            e.to_string(),
            "Cannot install OptiScaler v0.9.1: GitHub is rate-limited."
        );
    }
}
