// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The one thread that writes the settings, so they land in the order they were made and
//! none is lost when the window closes.

use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use upscaler_core::session::Session;

/// How long closing or updating waits for the writes still queued.
pub const FLUSH_WAIT: Duration = Duration::from_secs(10);

type Job = Box<dyn FnOnce(&Arc<Session>) + Send>;

#[derive(Clone)]
pub struct Writer {
    tx: Sender<Job>,
}

impl Writer {
    pub fn new(session: &Arc<Session>) -> Self {
        let (tx, rx) = channel::<Job>();
        let session = session.clone();
        let started = std::thread::Builder::new()
            .name("ui:settings".into())
            .spawn(move || {
                for job in rx {
                    job(&session);
                }
            });
        if let Err(e) = started {
            crate::log_line(&format!("[UI] Could not start the settings writer: {e}"));
        }
        Self { tx }
    }

    /// Queues `job`, which runs after every write queued before it.
    pub fn write(&self, job: impl FnOnce(&Arc<Session>) + Send + 'static) {
        // An error only means the writer never started; that is logged above.
        let _ = self.tx.send(Box::new(job));
    }

    /// Waits until everything queued so far is written; false when it took too long.
    pub fn flush(&self) -> bool {
        let (done, wait) = channel();
        self.write(move |_| {
            let _ = done.send(());
        });
        let ok = wait.recv_timeout(FLUSH_WAIT).is_ok();
        if !ok {
            crate::log_line("[UI] Settings were still being written after the wait");
        }
        ok
    }
}
