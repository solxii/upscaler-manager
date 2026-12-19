// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Everything that talks to the network. Replaces Services/NetworkService.cs,
//! LargeFileDownload.cs, GitHubRateLimitException.cs, VersionUnavailableException.cs,
//! AppRepository.cs, AppUpdateService.cs, DllRepositoryService.cs, Components/DllRepository.cs,
//! CoverArtService.cs and NativeExec.cs (the exec step is a trait the app implements).
//!
//! All connections go through [`HttpClient`]; every host it may reach is listed in
//! [`connections`] and in docs/network.md. Nothing here runs by itself: the app calls
//! these functions, and each automatic one has a config flag the caller checks.

pub mod app_repository;
pub mod app_update;
pub mod client;
pub mod connections;
pub mod cover_art;
pub mod dll_repository;
pub mod download;
pub mod github;
pub mod steam_art;

#[cfg(test)]
pub(crate) mod test_server;

pub use app_repository::AppRepository;
pub use client::{CancelToken, HttpClient};
pub use connections::{Connection, connections};
pub use github::GitHubClient;

use std::io;

/// What can go wrong talking to a server or saving what it sent.
#[derive(Debug, thiserror::Error)]
pub enum NetError {
    /// GitHub answered 403 (or 429): the hourly allowance is spent.
    #[error("GitHub API rate limit exceeded (HTTP {status}).")]
    RateLimited {
        status: u16,
        /// Unix time the allowance resets, when GitHub said.
        reset_at: Option<u64>,
    },
    #[error("The server answered HTTP {status} for {url}.")]
    Status { status: u16, url: String },
    #[error("Could not reach the server: {0}")]
    Transport(String),
    #[error("The download stopped after {got} of {expected} bytes. Nothing was added.")]
    Incomplete { got: u64, expected: u64 },
    #[error("No data arrived for {0} seconds. The download was given up on.")]
    Stalled(u64),
    #[error("{0}")]
    HashMismatch(String),
    #[error("Cancelled.")]
    Cancelled,
    #[error("Could not read the server's answer: {0}")]
    Json(String),
    #[error("Network access to this host is switched off.")]
    Disabled,
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Archive(#[from] crate::archive::ArchiveError),
    #[error("{0}")]
    Other(String),
}

/// Thrown when an OptiScaler version cannot be installed because it is not available
/// for download (GitHub rate-limited or unreachable, and no cached URL for it).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Cannot install OptiScaler v{version}: {reason}")]
pub struct VersionUnavailable {
    pub version: String,
    pub reason: String,
}

impl VersionUnavailable {
    pub fn new(version: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            reason: reason.into(),
        }
    }
}

pub type Result<T> = std::result::Result<T, NetError>;
