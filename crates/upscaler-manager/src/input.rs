// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Connects the core's controller reader to the window.
//!
//! The reader runs on its own threads and blocks until a button is pressed. A small forwarding
//! thread waits on its channel and hands each event to the UI thread with
//! `invoke_from_event_loop`. No timer polls, so an idle app uses no CPU for input.

use std::sync::mpsc;

use upscaler_core::input::GamepadSource;

use crate::app::with_app;

/// Starts reading controllers. Returns the source so the caller can keep it alive.
pub fn start() -> GamepadSource {
    let (tx, rx) = mpsc::channel();
    let source = GamepadSource::start(tx);
    let spawned = std::thread::Builder::new()
        .name("ui:gamepad-forward".into())
        .spawn(move || {
            // Ends when the source is dropped (the channel closes) or the UI is gone.
            for ev in rx {
                if slint::invoke_from_event_loop(move || {
                    with_app(|a| a.gamepad(ev));
                })
                .is_err()
                {
                    break;
                }
            }
        });
    if spawned.is_err() {
        crate::log_line("[Input] could not start the controller forwarder");
    }
    source
}
