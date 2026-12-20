// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The failures component management reports. User-facing messages are plain and short.

use crate::archive::ArchiveError;
use crate::net::{NetError, VersionUnavailable};
use std::io;

#[derive(Debug, thiserror::Error)]
pub enum ManageError {
    #[error(transparent)]
    Net(#[from] NetError),
    /// A version that cannot be installed: no package known for it, or GitHub cannot be
    /// reached and nothing is cached.
    #[error(transparent)]
    Unavailable(#[from] VersionUnavailable),
    #[error(transparent)]
    Archive(#[from] ArchiveError),
    #[error(transparent)]
    Io(#[from] io::Error),
    /// A file or request the user can fix (`InvalidOperationException` / `InvalidDataException`).
    #[error("{0}")]
    Invalid(String),
    /// A source the user named does not exist.
    #[error("Source not found: {0}")]
    NotFound(String),
}

impl ManageError {
    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }

    /// True when the operation was cancelled by the caller.
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Net(NetError::Cancelled))
    }

    /// True when GitHub's hourly allowance is spent, which the UI shows as a warning.
    pub fn is_rate_limited(&self) -> bool {
        matches!(self, Self::Net(NetError::RateLimited { .. }))
    }
}

pub type Result<T> = std::result::Result<T, ManageError>;
