// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/NetworkService.cs: the one HTTP client factory, with the proxy
//! settings applied.
//!
//! Transport: `ureq` 3 with rustls (ring), no OpenSSL, no async runtime. Certificates are
//! checked by the platform verifier, i.e. the operating system's own store (and
//! `SSL_CERT_FILE` on Linux), so a proxy or company CA that the system trusts works.
//! Proxy: the Settings proxy when `use_system_proxy` is off, otherwise `ALL_PROXY` /
//! `HTTPS_PROXY` / `HTTP_PROXY` from the environment.
//!
//! The User-Agent is `UpscalerManager/<version>` and nothing else: GitHub rejects requests
//! without one, and nothing about the user or machine goes in it.

use super::{NetError, Result};
use crate::log;
use crate::models::NetworkConfig;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The User-Agent every request carries.
pub fn user_agent() -> String {
    format!("UpscalerManager/{}", super::app_update::current_version())
}

/// A flag a caller raises to abandon a transfer.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// How hard to try before giving up on a transient network error.
#[derive(Debug, Clone)]
pub struct RetryPolicy {
    pub max_retries: u32,
    pub backoff: Vec<Duration>,
    pub attempt_timeout: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 3,
            backoff: vec![
                Duration::from_secs(1),
                Duration::from_secs(3),
                Duration::from_secs(7),
            ],
            attempt_timeout: Duration::from_secs(30),
        }
    }
}

impl RetryPolicy {
    /// For lists the app asks for on its own, which someone may be waiting on: GitHub's
    /// releases and the archive's index. Short, so an address that accepts and never
    /// answers is given up on within seconds. File downloads do not use it.
    pub fn listing() -> Self {
        Self {
            max_retries: 1,
            backoff: vec![Duration::from_secs(1)],
            attempt_timeout: Duration::from_secs(8),
        }
    }
}

/// A whole answer to a listing request.
pub(crate) struct Listing {
    pub status: u16,
    pub headers: ureq::http::HeaderMap,
    pub body: String,
}

/// The response type handed back to callers.
pub type Response = ureq::http::Response<ureq::Body>;

/// Shared HTTP client. Cheap to clone.
#[derive(Clone)]
pub struct HttpClient {
    /// 30 second deadline per request: right for API calls.
    api: ureq::Agent,
    /// No overall deadline, for transfers of tens of megabytes. Callers enforce an idle
    /// timeout themselves (see `download`).
    large: ureq::Agent,
    retry: RetryPolicy,
    listing: RetryPolicy,
    /// Hosts that may be sent the GitHub token.
    token: Option<(String, Vec<String>)>,
}

impl std::fmt::Debug for HttpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpClient").finish_non_exhaustive()
    }
}

// ring has no post-quantum key exchange; that is fine for GitHub, Steam and the archive
// host, and keeps the build free of a C toolchain (aws-lc).
#[allow(deprecated)]
fn tls_config() -> ureq::tls::TlsConfig {
    ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build()
}

/// The proxy URL the Settings describe, or `None` for the system/env proxy.
pub fn proxy_url(config: &NetworkConfig) -> Option<String> {
    let host = config
        .proxy_host
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())?;
    let port = config.proxy_port.filter(|p| (1..=65535).contains(p))?;
    if config.use_system_proxy {
        return None;
    }
    let scheme = if config.proxy_type.eq_ignore_ascii_case("SOCKS5") {
        "socks5"
    } else {
        "http"
    };
    let auth = match config.proxy_username.as_deref() {
        Some(user) if config.proxy_requires_auth && !user.is_empty() => format!(
            "{}:{}@",
            percent_encode(user),
            percent_encode(config.proxy_password.as_deref().unwrap_or(""))
        ),
        _ => String::new(),
    };
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    Some(format!("{scheme}://{auth}{host}:{port}"))
}

fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn build_agent(config: Option<&NetworkConfig>, large: bool) -> ureq::Agent {
    let mut builder = ureq::Agent::config_builder()
        .user_agent(user_agent())
        .http_status_as_error(false)
        .tls_config(tls_config())
        .timeout_connect(Some(Duration::from_secs(30)));
    builder = if large {
        builder
            .timeout_global(None)
            .timeout_recv_response(Some(Duration::from_secs(60)))
    } else {
        builder.timeout_global(Some(Duration::from_secs(30)))
    };
    if let Some(url) = config.and_then(proxy_url) {
        match ureq::Proxy::new(&url) {
            Ok(proxy) => builder = builder.proxy(Some(proxy)),
            // Invalid proxy settings: fall back to the system proxy silently, as before.
            Err(e) => log!("[Network] Ignoring invalid proxy settings: {e}"),
        }
    }
    builder.build().into()
}

impl HttpClient {
    /// A client for these proxy settings (`None` means the system proxy).
    pub fn new(config: Option<&NetworkConfig>) -> Self {
        let token = std::env::var("UPSCALER_MANAGER_GITHUB_TOKEN")
            .ok()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .map(|t| (t, vec![super::connections::HOST_GITHUB_API.to_string()]));
        Self {
            api: build_agent(config, false),
            large: build_agent(config, true),
            retry: RetryPolicy::default(),
            listing: RetryPolicy::listing(),
            token,
        }
    }

    /// Replaces the retry policy, listings included (tests use zero back-off).
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.listing = retry.clone();
        self.retry = retry;
        self
    }

    #[cfg(test)]
    pub(crate) fn listing_policy(&self) -> &RetryPolicy {
        &self.listing
    }

    /// Sends `token` as a bearer token to the listed hosts only.
    pub fn with_token(mut self, token: Option<String>, hosts: &[&str]) -> Self {
        self.token = token.map(|t| (t, hosts.iter().map(|h| h.to_string()).collect()));
        self
    }

    fn host_of(url: &str) -> &str {
        let rest = url.split("://").nth(1).unwrap_or(url);
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let authority = authority.rsplit('@').next().unwrap_or(authority);
        match authority.rsplit_once(':') {
            Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
            _ => authority,
        }
    }

    pub(crate) fn authorise(&self, url: &str, headers: &mut Vec<(&str, String)>) {
        if let Some((token, hosts)) = &self.token
            && hosts
                .iter()
                .any(|h| h.eq_ignore_ascii_case(Self::host_of(url)))
        {
            headers.push(("Authorization", format!("Bearer {token}")));
        }
    }

    fn send(
        &self,
        agent: &ureq::Agent,
        url: &str,
        headers: &[(&str, &str)],
    ) -> std::result::Result<Response, ureq::Error> {
        let mut all: Vec<(&str, String)> =
            headers.iter().map(|(k, v)| (*k, v.to_string())).collect();
        self.authorise(url, &mut all);
        let mut req = agent.get(url);
        for (k, v) in &all {
            req = req.header(*k, v.as_str());
        }
        req.call()
    }

    /// One GET with no retries. HTTP error statuses are returned, not raised.
    pub fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Response> {
        self.send(&self.api, url, headers)
            .map_err(|e| NetError::Transport(e.to_string()))
    }

    /// GET with a per-attempt timeout and back-off retries on transient transport errors.
    /// Does not retry on HTTP error statuses (a 404 stays a 404).
    pub fn get_with_retry(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        cancel: &CancelToken,
    ) -> Result<Response> {
        let mut last = String::new();
        for attempt in 0..=self.retry.max_retries {
            if cancel.is_cancelled() {
                return Err(NetError::Cancelled);
            }
            let mut all: Vec<(&str, String)> =
                headers.iter().map(|(k, v)| (*k, v.to_string())).collect();
            self.authorise(url, &mut all);
            let mut req = self
                .api
                .get(url)
                .config()
                .timeout_global(Some(self.retry.attempt_timeout))
                .build();
            for (k, v) in &all {
                req = req.header(*k, v.as_str());
            }
            match req.call() {
                Ok(resp) => return Ok(resp),
                Err(e) => {
                    last = e.to_string();
                    log!(
                        "[HTTP] Attempt {}/{} failed for {url}: {last}",
                        attempt + 1,
                        self.retry.max_retries + 1
                    );
                }
            }
            if attempt < self.retry.max_retries {
                let wait = self
                    .retry
                    .backoff
                    .get(attempt as usize)
                    .or(self.retry.backoff.last())
                    .copied()
                    .unwrap_or_default();
                sleep_cancellable(wait, cancel)?;
            }
        }
        Err(NetError::Transport(last))
    }

    /// GET of a list, whole, under the listing policy and never past `deadline`. Each
    /// attempt runs on its own thread, so a cancel is seen at once even while the server
    /// is silent; the abandoned request ends by its own timeout. Error statuses are
    /// returned, not raised.
    pub(crate) fn get_listing(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        cancel: &CancelToken,
        deadline: Option<Instant>,
    ) -> Result<Listing> {
        let mut last = "it took too long".to_string();
        for attempt in 0..=self.listing.max_retries {
            if cancel.is_cancelled() {
                return Err(NetError::Cancelled);
            }
            let mut limit = self.listing.attempt_timeout;
            if let Some(deadline) = deadline {
                limit = limit.min(deadline.saturating_duration_since(Instant::now()));
            }
            if limit.is_zero() {
                break;
            }
            let mut all: Vec<(&str, String)> =
                headers.iter().map(|(k, v)| (*k, v.to_string())).collect();
            self.authorise(url, &mut all);
            let mut req = self
                .api
                .get(url)
                .config()
                .timeout_global(Some(limit))
                .build();
            for (k, v) in &all {
                req = req.header(*k, v.as_str());
            }
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let answer = req.call().map_err(|e| e.to_string()).and_then(|mut resp| {
                    let status = resp.status().as_u16();
                    let body = match read_text(&mut resp) {
                        Ok(body) => body,
                        // An error page that cannot be read still has its status.
                        Err(_) if !(200..300).contains(&status) => String::new(),
                        Err(e) => return Err(e.to_string()),
                    };
                    Ok(Listing {
                        status,
                        headers: resp.headers().clone(),
                        body,
                    })
                });
                let _ = tx.send(answer);
            });
            let answer = loop {
                if cancel.is_cancelled() {
                    return Err(NetError::Cancelled);
                }
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(answer) => break answer,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        break Err("the request stopped".to_string());
                    }
                }
            };
            match answer {
                Ok(listing) => return Ok(listing),
                Err(e) => {
                    log!(
                        "[HTTP] Attempt {}/{} failed for {url}: {e}",
                        attempt + 1,
                        self.listing.max_retries + 1
                    );
                    last = e;
                }
            }
            if attempt < self.listing.max_retries {
                let mut wait = self.listing.backoff.first().copied().unwrap_or_default();
                if let Some(deadline) = deadline {
                    wait = wait.min(deadline.saturating_duration_since(Instant::now()));
                }
                sleep_cancellable(wait, cancel)?;
            }
        }
        Err(NetError::Transport(last))
    }

    /// The body as text; an error status is an error.
    pub fn get_text(&self, url: &str, headers: &[(&str, &str)]) -> Result<String> {
        let mut resp = self.get(url, headers)?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(NetError::Status {
                status,
                url: url.to_string(),
            });
        }
        read_text(&mut resp)
    }

    /// The body as bytes (cover art); an error status is an error.
    pub fn get_bytes(&self, url: &str, limit: u64) -> Result<Vec<u8>> {
        let mut resp = self.get(url, &[])?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(NetError::Status {
                status,
                url: url.to_string(),
            });
        }
        resp.body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(|e| NetError::Transport(e.to_string()))
    }

    pub(crate) fn get_large(&self, url: &str) -> Result<Response> {
        self.send(&self.large, url, &[])
            .map_err(|e| NetError::Transport(e.to_string()))
    }
}

pub(crate) fn read_text(resp: &mut Response) -> Result<String> {
    resp.body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| NetError::Transport(e.to_string()))
}

fn sleep_cancellable(total: Duration, cancel: &CancelToken) -> Result<()> {
    let step = Duration::from_millis(50);
    let mut left = total;
    while !left.is_zero() {
        if cancel.is_cancelled() {
            return Err(NetError::Cancelled);
        }
        let now = left.min(step);
        std::thread::sleep(now);
        left -= now;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::test_server::{Reply, TestServer};

    fn fast() -> RetryPolicy {
        RetryPolicy {
            max_retries: 2,
            backoff: vec![Duration::ZERO],
            attempt_timeout: Duration::from_secs(5),
        }
    }

    #[test]
    fn user_agent_is_the_app_and_its_version_only() {
        let ua = user_agent();
        let version = crate::net::app_update::current_version();
        assert_eq!(ua, format!("UpscalerManager/{version}"));
        assert!(!ua.contains(' '));
    }

    #[test]
    fn the_request_carries_that_user_agent_and_nothing_personal() {
        let server = TestServer::start(|_| Reply::ok("hi"));
        let client = HttpClient::new(None);
        assert_eq!(client.get_text(&server.url("/x"), &[]).unwrap(), "hi");
        let req = server.requests().remove(0);
        assert_eq!(req.header("user-agent").unwrap(), user_agent());
        assert!(req.header("authorization").is_none());
        assert!(req.header("cookie").is_none());
    }

    #[test]
    fn the_token_goes_only_to_listed_hosts() {
        let server = TestServer::start(|_| Reply::ok("hi"));
        let other = HttpClient::new(None).with_token(Some("secret".into()), &["api.github.com"]);
        other.get_text(&server.url("/x"), &[]).unwrap();
        assert!(server.requests()[0].header("authorization").is_none());

        let listed = HttpClient::new(None).with_token(Some("secret".into()), &["127.0.0.1"]);
        listed.get_text(&server.url("/y"), &[]).unwrap();
        assert_eq!(
            server.requests()[1].header("authorization").unwrap(),
            "Bearer secret"
        );
    }

    #[test]
    fn host_parsing_ignores_ports_and_userinfo() {
        assert_eq!(
            HttpClient::host_of("https://api.github.com/a?b"),
            "api.github.com"
        );
        assert_eq!(HttpClient::host_of("http://127.0.0.1:8080/x"), "127.0.0.1");
        assert_eq!(
            HttpClient::host_of("https://api.github.com@evil.example/x"),
            "evil.example"
        );
    }

    #[test]
    fn an_http_error_status_is_returned_not_retried() {
        let server = TestServer::start(|_| Reply::status(404));
        let client = HttpClient::new(None).with_retry(fast());
        let resp = client
            .get_with_retry(&server.url("/"), &[], &CancelToken::new())
            .unwrap();
        assert_eq!(resp.status().as_u16(), 404);
        assert_eq!(server.requests().len(), 1);
    }

    #[test]
    fn a_dead_server_is_retried_then_reported() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let client = HttpClient::new(None).with_retry(fast());
        let err = client
            .get_with_retry(
                &format!("http://127.0.0.1:{port}/"),
                &[],
                &CancelToken::new(),
            )
            .unwrap_err();
        assert!(matches!(err, NetError::Transport(_)), "{err}");
    }

    #[test]
    fn cancelling_stops_the_retry_loop() {
        let cancel = CancelToken::new();
        cancel.cancel();
        let client = HttpClient::new(None).with_retry(fast());
        let err = client
            .get_with_retry("http://127.0.0.1:1/", &[], &cancel)
            .unwrap_err();
        assert!(matches!(err, NetError::Cancelled));
    }

    fn net(host: &str, port: i32, kind: &str) -> NetworkConfig {
        NetworkConfig {
            use_system_proxy: false,
            proxy_type: kind.into(),
            proxy_host: Some(host.into()),
            proxy_port: Some(port),
            ..NetworkConfig::default()
        }
    }

    #[test]
    fn proxy_urls_follow_the_settings() {
        assert_eq!(
            proxy_url(&net("proxy.lan", 3128, "HTTPS")).unwrap(),
            "http://proxy.lan:3128"
        );
        assert_eq!(
            proxy_url(&net("proxy.lan", 1080, "socks5")).unwrap(),
            "socks5://proxy.lan:1080"
        );
        let mut c = net("p", 1, "HTTPS");
        c.proxy_requires_auth = true;
        c.proxy_username = Some("me@x".into());
        c.proxy_password = Some("p:w/d".into());
        assert_eq!(proxy_url(&c).unwrap(), "http://me%40x:p%3Aw%2Fd@p:1");
    }

    #[test]
    fn the_system_proxy_wins_when_asked_for_or_when_settings_are_incomplete() {
        let mut c = net("proxy.lan", 3128, "HTTPS");
        c.use_system_proxy = true;
        assert!(proxy_url(&c).is_none());
        assert!(
            proxy_url(&NetworkConfig {
                use_system_proxy: false,
                ..NetworkConfig::default()
            })
            .is_none()
        );
        assert!(proxy_url(&net("  ", 3128, "HTTPS")).is_none());
        assert!(proxy_url(&net("h", 0, "HTTPS")).is_none());
    }

    #[test]
    fn a_configured_http_proxy_is_used() {
        // The "proxy" is the test server: an HTTP proxy is asked to CONNECT to the
        // target, so the request it sees names example.invalid, not a path.
        let server = TestServer::start(|_| Reply::ok(""));
        let cfg = net("127.0.0.1", server.port() as i32, "HTTPS");
        let client = HttpClient::new(Some(&cfg));
        let _ = client.get_text("http://example.invalid/thing", &[]);
        let req = server.requests().remove(0);
        assert!(
            req.target.contains("example.invalid"),
            "{} {}",
            req.method,
            req.target
        );
    }
}
