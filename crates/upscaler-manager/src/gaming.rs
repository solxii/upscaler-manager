// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! A larger minimum scale on a big screen in Steam's Gaming Mode.
//!
//! gamescope reports a scale of 1 whatever the screen, so on a 4K television 14 px text is
//! unreadable from the sofa. Only there, and only when the compositor did report 1, the
//! scale is raised to what makes the screen 1080 lines tall. An ordinary desktop is never
//! touched, nor is a scale the person set with `SLINT_SCALE_FACTOR`.

use slint::platform::WindowEvent;
use slint::{ComponentHandle, Timer, TimerMode};

use crate::AppWindow;

/// Screens lower than this (in pixels) keep the compositor's scale.
const TALL: u32 = 1440;

/// Whether this is a gamescope session, going by what it puts in the environment.
fn in_gamescope(var: impl Fn(&str) -> Option<String>) -> bool {
    var("GAMESCOPE_WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
        || var("XDG_CURRENT_DESKTOP").is_some_and(|v| v.eq_ignore_ascii_case("gamescope"))
}

/// The scale for a window `height` pixels tall that the compositor put at scale 1.
fn scale_for(height: u32) -> f32 {
    if height < TALL {
        1.0
    } else {
        (height as f32 / 1080.0).min(2.0)
    }
}

/// In gamescope, keeps the scale right for the window's height (it changes when a handheld
/// is docked). The returned timer has to live as long as the window.
pub fn keep_readable(ui: &AppWindow) -> Option<Timer> {
    let var = |name: &str| std::env::var(name).ok();
    if !in_gamescope(var) || var("SLINT_SCALE_FACTOR").is_some() {
        return None;
    }
    let weak = ui.as_weak();
    // The scale last set here; `None` until the compositor's own has been seen to be 1.
    let mut ours: Option<f32> = None;
    let timer = Timer::default();
    timer.start(
        TimerMode::Repeated,
        std::time::Duration::from_millis(500),
        move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let window = ui.window();
            let size = window.size();
            if !window.is_visible() || size.height == 0 {
                return;
            }
            let now = window.scale_factor();
            // Anything but 1 or our own is the compositor's word, and it stands.
            if now != 1.0 && Some(now) != ours {
                return;
            }
            let want = scale_for(size.height);
            if want == now {
                return;
            }
            ours = Some(want);
            window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: want });
            window.dispatch_event(WindowEvent::Resized {
                size: size.to_logical(want),
            });
        },
    );
    Some(timer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_gamescope_counts_as_gaming_mode() {
        let env = |name: &'static str, value: &'static str| {
            move |asked: &str| (asked == name).then(|| value.to_string())
        };
        assert!(in_gamescope(env(
            "GAMESCOPE_WAYLAND_DISPLAY",
            "gamescope-0"
        )));
        assert!(in_gamescope(env("XDG_CURRENT_DESKTOP", "gamescope")));
        assert!(!in_gamescope(env("XDG_CURRENT_DESKTOP", "KDE")));
        assert!(!in_gamescope(env("SteamDeck", "1")));
        assert!(!in_gamescope(|_| None));
    }

    #[test]
    fn only_tall_screens_are_scaled_up() {
        for h in [720, 800, 1080, 1200] {
            assert_eq!(scale_for(h), 1.0, "{h}");
        }
        assert_eq!(scale_for(2160), 2.0);
        assert!((scale_for(1440) - 4.0 / 3.0).abs() < 1e-6);
        assert_eq!(scale_for(4320), 2.0);
    }
}
