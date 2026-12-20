// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The log file sink. Replaces src/UpscalerManager.App/Infrastructure/UiLog.cs.
//!
//! Every diagnostic goes to `<app data>/Logs/upscaler-manager.log` (and to stderr when
//! asked), because the app is normally started from a launcher or Steam's Gaming Mode,
//! where stdout is invisible. The file is rotated at 2 MB, keeping one previous file
//! (`upscaler-manager.log.1`). Nothing is ever sent anywhere.
//!
//! ```ignore
//! upscaler_core::logfile::install(false);          // GUI: file only
//! upscaler_core::logfile::install(true);           // CLI --verbose: file and stderr
//! ```
//!
//! Lines are stamped with local time where the platform can say what it is (Linux), and
//! UTC elsewhere, marked with a `Z`.

use crate::log::{self, LogSink};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Rotated at this size, keeping one previous file. A session writes a few kilobytes, so
/// this holds a long history while never growing without bound on a machine where the app
/// is left running.
pub const MAX_BYTES: u64 = 2 * 1024 * 1024;

const FILE_NAME: &str = "upscaler-manager.log";

/// Where the log lives, so Settings can point at it.
pub fn log_directory() -> PathBuf {
    crate::paths::root().join("Logs")
}

/// The log file, whether or not it exists yet.
pub fn log_file() -> PathBuf {
    log_directory().join(FILE_NAME)
}

/// The sink: appends to the file, optionally echoes to stderr. Writes come from worker
/// threads, so they are serialised and lines never interleave.
pub struct FileLog {
    path: Option<PathBuf>,
    file: Mutex<Option<File>>,
    echo: bool,
}

impl FileLog {
    /// Opens (and rotates) the log in the app's log directory and writes the session header.
    /// Failing to open the file is a degraded state, not an error: the sink still echoes.
    pub fn open(echo: bool) -> Self {
        Self::open_at(&log_file(), echo)
    }

    /// The same for a given file (tests).
    pub fn open_at(path: &Path, echo: bool) -> Self {
        let opened = (|| -> std::io::Result<File> {
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir)?;
            }
            rotate(path, MAX_BYTES);
            let mut file = OpenOptions::new().create(true).append(true).open(path)?;
            writeln!(
                file,
                "\n=== {} \u{2014} Upscaler Manager {} on {} ===",
                timestamp(true),
                crate::net::app_update::current_version(),
                os_description()
            )?;
            Ok(file)
        })();
        let (path, file) = match opened {
            Ok(f) => (Some(path.to_path_buf()), Some(f)),
            Err(e) => {
                eprintln!("[Log] Could not open a log file: {e}");
                (None, None)
            }
        };
        Self {
            path,
            file: Mutex::new(file),
            echo,
        }
    }

    /// The file being written, or `None` when it could not be opened.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
}

impl LogSink for FileLog {
    fn write(&self, message: &str) {
        let line = format!("[{}] {message}", timestamp(false));
        if self.echo {
            eprintln!("{line}");
        }
        let mut guard = self.file.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(file) = guard.as_mut() {
            // Logging must never throw into the caller.
            let _ = writeln!(file, "{line}");
        }
    }
}

/// Installs a [`FileLog`] as the process-wide sink and returns the file it writes.
pub fn install(echo: bool) -> Option<PathBuf> {
    let sink = FileLog::open(echo);
    let path = sink.path().map(Path::to_path_buf);
    log::set_sink(Some(Box::new(sink)));
    path
}

/// Moves `path` to `path.1` when it has reached `max_bytes`, replacing the previous
/// rotation. Housekeeping: a failure leaves the file to grow, which beats losing it.
pub fn rotate(path: &Path, max_bytes: u64) {
    let Ok(meta) = fs::metadata(path) else { return };
    if meta.len() < max_bytes {
        return;
    }
    let mut previous = path.as_os_str().to_owned();
    previous.push(".1");
    let previous = PathBuf::from(previous);
    let _ = fs::remove_file(&previous);
    let _ = fs::rename(path, &previous);
}

fn os_description() -> String {
    #[cfg(target_os = "linux")]
    {
        if let Ok(text) = fs::read_to_string("/etc/os-release")
            && let Some(name) = text
                .lines()
                .find_map(|l| l.strip_prefix("PRETTY_NAME="))
                .map(|v| v.trim().trim_matches('"').to_string())
            && !name.is_empty()
        {
            return name;
        }
    }
    std::env::consts::OS.to_string()
}

/// `yyyy-MM-dd HH:mm:ss` (`full`) or `HH:mm:ss`.
fn timestamp(full: bool) -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    let (local, parts) = local_parts(secs);
    let (y, mo, d, h, mi, s) = parts;
    let zone = if local { "" } else { "Z" };
    if full {
        format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}{zone}")
    } else {
        format!("{h:02}:{mi:02}:{s:02}{zone}")
    }
}

/// (is local time, (year, month, day, hour, minute, second)).
fn local_parts(secs: i64) -> (bool, (i64, u32, u32, u32, u32, u32)) {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: `tm` is plain data, zeroed before use; localtime_r writes only into it
        // and reads the time value we pass by reference.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        let t = secs as libc::time_t;
        let ok = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
        if ok {
            return (
                true,
                (
                    i64::from(tm.tm_year) + 1900,
                    (tm.tm_mon + 1) as u32,
                    tm.tm_mday as u32,
                    tm.tm_hour as u32,
                    tm.tm_min as u32,
                    tm.tm_sec as u32,
                ),
            );
        }
    }
    (false, utc_parts(secs))
}

/// Civil date from a unix time (Howard Hinnant's algorithm).
fn utc_parts(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400) as u32;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d, rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_come_out_right() {
        assert_eq!(utc_parts(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(utc_parts(951_782_400 + 3_661), (2000, 2, 29, 1, 1, 1));
        assert_eq!(utc_parts(1_800_000_000), (2027, 1, 15, 8, 0, 0));
    }

    #[test]
    fn lines_are_appended_with_a_header_and_a_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Logs").join("a.log");
        let sink = FileLog::open_at(&path, false);
        sink.write("[Test] hello");
        sink.write("[Test] again");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("=== "), "{text}");
        assert!(text.contains("Upscaler Manager"), "{text}");
        let hello = text.lines().find(|l| l.contains("[Test] hello")).unwrap();
        assert!(hello.starts_with('['), "{hello}");
        assert!(hello.find(']').is_some_and(|i| i >= 9), "{hello}");
        assert!(text.lines().last().unwrap().ends_with("[Test] again"));
    }

    #[test]
    fn a_session_appends_to_the_previous_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.log");
        FileLog::open_at(&path, false).write("first");
        FileLog::open_at(&path, false).write("second");
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("=== ").count(), 2); // one header each
        assert!(text.contains("first") && text.contains("second"));
    }

    #[test]
    fn an_oversized_file_is_rotated_and_the_old_rotation_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.log");
        let prev = dir.path().join("a.log.1");
        fs::write(&path, vec![b'x'; 100]).unwrap();
        fs::write(&prev, "older").unwrap();
        rotate(&path, 1000);
        assert_eq!(fs::read_to_string(&prev).unwrap(), "older");
        assert_eq!(fs::read(&path).unwrap().len(), 100);
        rotate(&path, 100);
        assert!(!path.exists());
        assert_eq!(fs::read(&prev).unwrap().len(), 100);
    }

    #[test]
    fn opening_rotates_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.log");
        fs::write(&path, vec![b'x'; MAX_BYTES as usize]).unwrap();
        let sink = FileLog::open_at(&path, false);
        sink.write("fresh");
        assert!(dir.path().join("a.log.1").is_file());
        assert!(fs::read_to_string(&path).unwrap().contains("fresh"));
        assert!(fs::metadata(&path).unwrap().len() < 1000);
    }

    #[test]
    fn an_unwritable_location_is_a_degraded_sink_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("file");
        fs::write(&blocker, "x").unwrap();
        let sink = FileLog::open_at(&blocker.join("sub").join("a.log"), false);
        assert!(sink.path().is_none());
        sink.write("goes nowhere");
    }
}
