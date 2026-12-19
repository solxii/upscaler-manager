//! Ambient logging facade. Replaces Logging/Log.cs and Logging/ILog.cs.
//!
//! The host installs a sink once at startup; until then (and in tests) writes are
//! discarded. Logging never panics into the caller.

use std::sync::RwLock;

/// Where log lines go. The app installs one that appends to the log file.
pub trait LogSink: Send + Sync {
    fn write(&self, message: &str);
}

static SINK: RwLock<Option<Box<dyn LogSink>>> = RwLock::new(None);

/// Installs (or clears, with `None`) the active sink.
pub fn set_sink(sink: Option<Box<dyn LogSink>>) {
    if let Ok(mut guard) = SINK.write() {
        *guard = sink;
    }
}

/// True when a sink is installed.
pub fn is_enabled() -> bool {
    SINK.read().map(|g| g.is_some()).unwrap_or(false)
}

/// Writes one line to the active sink, if any.
pub fn write(message: &str) {
    if let Ok(guard) = SINK.read() {
        if let Some(sink) = guard.as_ref() {
            sink.write(message);
        }
    }
}

/// `log!("[Tag] {}", x)` formats only when a sink is installed.
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {
        if $crate::log::is_enabled() {
            $crate::log::write(&format!($($arg)*));
        }
    };
}
