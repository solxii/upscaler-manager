// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Work off the UI thread. Session calls can wait on the disk and the network, so each runs
//! on a short-lived thread and sends its result back to the window with
//! `slint::invoke_from_event_loop`. Nothing polls: the window hears about a result once,
//! when it arrives.

use std::sync::Arc;

use upscaler_core::session::Session;

use crate::app::{App, with_app};

/// Runs `job` on its own thread with the session.
pub fn spawn<F>(session: &Arc<Session>, job: F)
where
    F: FnOnce(&Session) + Send + 'static,
{
    let session = session.clone();
    let started = std::thread::Builder::new()
        .name("ui:job".into())
        .spawn(move || job(&session));
    if let Err(e) = started {
        crate::log_line(&format!("[UI] Could not start a worker thread: {e}"));
    }
}

/// Hands `f` to the UI thread, where it runs on the app. Called from any thread.
pub fn post<F>(f: F)
where
    F: FnOnce(&mut App) + Send + 'static,
{
    // An error only means the event loop is already gone (the window closed).
    let _ = slint::invoke_from_event_loop(move || {
        with_app(f);
    });
}
