// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Connects the core's controller reader to the window.
//!
//! The reader runs on its own threads and blocks until a button is pressed. A small forwarding
//! thread waits on its channel and hands each event to the UI thread with
//! `invoke_from_event_loop`. No timer polls, so an idle app uses no CPU for input.

use std::sync::mpsc;

use slint::ComponentHandle;
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use upscaler_core::input::GamepadSource;

use crate::AppWindow;
use crate::app::with_app;

/// Tells the app when the window gains or loses the focus, so a controller used in a game
/// does not also drive the app behind it.
pub fn watch_focus(ui: &AppWindow) {
    ui.window().on_winit_window_event(|_, event| {
        if let winit::event::WindowEvent::Focused(focused) = event {
            let focused = *focused;
            // Queued: the app may be busy while the window system reports.
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| a.window_focus(focused));
            });
        }
        EventResult::Propagate
    });
}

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
