// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/LargeFileDownload.cs (and the plain streaming download in
//! AppUpdateService): one large file to disk.
//!
//! why an idle timeout and not a deadline: a total deadline short enough for a dead
//! connection fails a 60 MB download on a slow one, so the clock restarts whenever bytes
//! arrive. And a transfer cut off part way still starts with a valid PE header, so every
//! check downstream passes; comparing the bytes written with Content-Length catches it.
//!
//! The file is written to `<dest>.part` and renamed over `dest` only when it is complete
//! and (when asked) its SHA-256 matches, so a failed download never leaves a half file
//! under the real name. There is no resume: the files are tens of megabytes.

use super::client::{CancelToken, HttpClient};
use super::{NetError, Result};
use crate::log;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long the transfer may go without a byte before it is given up on.
pub const STALL_TIMEOUT: Duration = Duration::from_secs(60);

/// How far a download has got: bytes written and the length the server declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transfer {
    pub done: u64,
    pub total: u64,
}

impl Transfer {
    /// 0.0 to 1.0.
    pub fn fraction(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            (self.done as f64 / self.total as f64).min(1.0)
        }
    }

    /// 0.0 to 100.0.
    pub fn percent(&self) -> f64 {
        self.fraction() * 100.0
    }
}

/// What to check and report while downloading.
pub struct DownloadOptions<'a> {
    /// Called as bytes arrive, when the server declares a length.
    pub progress: Option<&'a mut dyn FnMut(Transfer)>,
    pub cancel: CancelToken,
    pub stall: Duration,
    /// Lowercase hex SHA-256 the finished file must have.
    pub sha256: Option<String>,
    /// Size the finished file must have.
    pub expected_size: Option<u64>,
}

impl Default for DownloadOptions<'_> {
    fn default() -> Self {
        Self {
            progress: None,
            cancel: CancelToken::new(),
            stall: STALL_TIMEOUT,
            sha256: None,
            expected_size: None,
        }
    }
}

fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

/// Removes the half-written file unless it was moved into place.
struct PartGuard(PathBuf, bool);

impl Drop for PartGuard {
    fn drop(&mut self) {
        if !self.1 {
            let _ = fs::remove_file(&self.0);
        }
    }
}

/// Fetches `url` to `dest`. Returns the number of bytes written.
pub fn download_to_file(
    http: &HttpClient,
    url: &str,
    dest: &Path,
    mut opts: DownloadOptions<'_>,
) -> Result<u64> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let part = part_path(dest);
    let mut guard = PartGuard(part.clone(), false);

    let resp = http.get_large(url)?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(NetError::Status {
            status,
            url: url.to_string(),
        });
    }
    let encoded = resp.headers().contains_key("content-encoding");
    let total = if encoded {
        None
    } else {
        resp.headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|n| *n > 0)
            .or(opts.expected_size)
    };

    // The body is read on its own thread so a connection that goes silent can be
    // abandoned: the socket read itself has no per-read deadline.
    let (tx, rx) = mpsc::sync_channel::<std::io::Result<Vec<u8>>>(8);
    let mut reader = resp.into_body().into_reader();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send(Ok(buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                    break;
                }
            }
        }
    });

    let mut file = File::create(&part)?;
    let mut hasher = opts.sha256.as_ref().map(|_| Sha256::new());
    let mut written: u64 = 0;
    let mut last_data = Instant::now();
    loop {
        if opts.cancel.is_cancelled() {
            return Err(NetError::Cancelled);
        }
        match rx.recv_timeout(Duration::from_millis(100).min(opts.stall)) {
            Ok(Ok(chunk)) => {
                file.write_all(&chunk)?;
                if let Some(h) = hasher.as_mut() {
                    h.update(&chunk);
                }
                written += chunk.len() as u64;
                // Progress means the connection is alive, so the clock starts again.
                last_data = Instant::now();
                if let (Some(total), Some(cb)) = (total, opts.progress.as_mut()) {
                    cb(Transfer {
                        done: written,
                        total,
                    });
                }
            }
            Ok(Err(e)) => return Err(NetError::Transport(e.to_string())),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if last_data.elapsed() >= opts.stall {
                    log!("[Download] Stalled after {written} bytes: {url}");
                    return Err(NetError::Stalled(opts.stall.as_secs()));
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    file.flush()?;
    drop(file);

    if let Some(expected) = opts.expected_size
        && written != expected
    {
        return Err(NetError::Incomplete {
            got: written,
            expected,
        });
    }
    if let Some(total) = total
        && written != total
    {
        return Err(NetError::Incomplete {
            got: written,
            expected: total,
        });
    }
    if let (Some(h), Some(expected)) = (hasher, opts.sha256.as_deref()) {
        let actual = hex::encode(h.finalize());
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(NetError::HashMismatch(format!(
                "The downloaded file does not match what it should be ({actual} rather than {expected}). Nothing was added. Try again; if it happens again, do not use this file."
            )));
        }
    }
    fs::rename(&part, dest)?;
    guard.1 = true;
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::test_server::{Reply, TestServer};

    fn body() -> Vec<u8> {
        (0..200_000u32).map(|i| (i % 251) as u8).collect()
    }

    fn sha(data: &[u8]) -> String {
        hex::encode(Sha256::digest(data))
    }

    #[test]
    fn a_complete_download_lands_under_its_real_name_with_progress() {
        let data = body();
        let d2 = data.clone();
        let server = TestServer::start(move |_| Reply::ok(d2.clone()));
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("sub/f.bin");
        let mut seen = Vec::new();
        let mut cb = |t: Transfer| seen.push(t);
        let n = download_to_file(
            &HttpClient::new(None),
            &server.url("/f"),
            &dest,
            DownloadOptions {
                progress: Some(&mut cb),
                sha256: Some(sha(&data)),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(n, data.len() as u64);
        assert_eq!(fs::read(&dest).unwrap(), data);
        assert!(!part_path(&dest).exists());
        assert!(seen.windows(2).all(|w| w[0].done <= w[1].done));
        let last = seen.last().unwrap();
        assert_eq!(
            (last.done, last.total),
            (data.len() as u64, data.len() as u64)
        );
        assert!((last.fraction() - 1.0).abs() < 1e-9);
        assert!((last.percent() - 100.0).abs() < 1e-9);
    }

    #[test]
    fn a_transfer_cut_short_is_an_error_and_leaves_nothing() {
        let data = body();
        let server = TestServer::start(move |_| {
            let mut r = Reply::ok(data.clone());
            r.cut_after = Some(1000);
            r
        });
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f.bin");
        let err = download_to_file(
            &HttpClient::new(None),
            &server.url("/f"),
            &dest,
            DownloadOptions::default(),
        )
        .unwrap_err();
        // Either ureq notices the short body or the length check does; both are refusals.
        assert!(
            matches!(err, NetError::Incomplete { .. } | NetError::Transport(_)),
            "{err}"
        );
        assert!(!dest.exists());
        assert!(!part_path(&dest).exists());
    }

    #[test]
    fn a_wrong_hash_is_refused_and_leaves_nothing() {
        let server = TestServer::start(|_| Reply::ok("hello"));
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f.bin");
        let err = download_to_file(
            &HttpClient::new(None),
            &server.url("/f"),
            &dest,
            DownloadOptions {
                sha256: Some("00".repeat(32)),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, NetError::HashMismatch(_)));
        assert!(!dest.exists() && !part_path(&dest).exists());
    }

    #[test]
    fn a_size_other_than_the_published_one_is_refused() {
        let server = TestServer::start(|_| Reply::ok("hello"));
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f.bin");
        let err = download_to_file(
            &HttpClient::new(None),
            &server.url("/f"),
            &dest,
            DownloadOptions {
                expected_size: Some(4),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, NetError::Incomplete { .. }), "{err}");
        assert!(!dest.exists() && !part_path(&dest).exists());
    }

    #[test]
    fn a_failed_download_keeps_the_file_that_was_already_there() {
        let server = TestServer::start(|_| Reply::ok("new"));
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f.bin");
        fs::write(&dest, "old").unwrap();
        let _ = download_to_file(
            &HttpClient::new(None),
            &server.url("/f"),
            &dest,
            DownloadOptions {
                sha256: Some("11".repeat(32)),
                ..Default::default()
            },
        );
        assert_eq!(fs::read(&dest).unwrap(), b"old");
    }

    #[test]
    fn an_error_status_is_an_error() {
        let server = TestServer::start(|_| Reply::status(404));
        let dir = tempfile::tempdir().unwrap();
        let err = download_to_file(
            &HttpClient::new(None),
            &server.url("/f"),
            &dir.path().join("f"),
            DownloadOptions::default(),
        )
        .unwrap_err();
        assert!(matches!(err, NetError::Status { status: 404, .. }));
    }

    #[test]
    fn a_silent_connection_is_given_up_on() {
        let server = TestServer::start(|_| {
            let mut r = Reply::ok(vec![7u8; 10_000]);
            r.stall_after = Some(100);
            r
        });
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f");
        let start = Instant::now();
        let err = download_to_file(
            &HttpClient::new(None),
            &server.url("/f"),
            &dest,
            DownloadOptions {
                stall: Duration::from_millis(400),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, NetError::Stalled(_)), "{err}");
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(!part_path(&dest).exists());
    }

    #[test]
    fn cancelling_stops_a_download() {
        let server = TestServer::start(|_| {
            let mut r = Reply::ok(vec![7u8; 10_000]);
            r.stall_after = Some(100);
            r
        });
        let cancel = CancelToken::new();
        let c2 = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            c2.cancel();
        });
        let dir = tempfile::tempdir().unwrap();
        let err = download_to_file(
            &HttpClient::new(None),
            &server.url("/f"),
            &dir.path().join("f"),
            DownloadOptions {
                cancel,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, NetError::Cancelled));
    }

    #[test]
    fn transfer_reports_bytes_and_percent() {
        let t = Transfer { done: 3, total: 12 };
        assert!((t.fraction() - 0.25).abs() < 1e-9);
        assert!((t.percent() - 25.0).abs() < 1e-9);
        assert_eq!(Transfer { done: 5, total: 0 }.fraction(), 0.0);
        let p = crate::session::Progress::transfer("Downloading", t);
        assert_eq!(p.bytes, Some((3, 12)));
        assert_eq!(p.percent, Some(25.0));
    }

    #[test]
    fn cancelling_after_bytes_arrived_leaves_no_file() {
        let server = TestServer::start(|_| {
            let mut r = Reply::ok(vec![7u8; 10_000]);
            r.stall_after = Some(100);
            r
        });
        let cancel = CancelToken::new();
        let c2 = cancel.clone();
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f");
        let mut cb = |_t: Transfer| c2.cancel();
        let err = download_to_file(
            &HttpClient::new(None),
            &server.url("/f"),
            &dest,
            DownloadOptions {
                progress: Some(&mut cb),
                cancel,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, NetError::Cancelled));
        assert!(!dest.exists() && !part_path(&dest).exists());
    }
}
