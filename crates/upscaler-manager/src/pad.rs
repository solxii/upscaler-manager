// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Which controller presses reach the window.
//!
//! The reader sees the pad whether or not the window is in front, so presses meant for a
//! running game arrive here too. They are dropped while the window is not active.

use std::collections::HashSet;

use upscaler_core::input::GamepadAction;

#[derive(Default)]
pub struct PadGate {
    /// Buttons down now, seen whether or not they were acted on.
    held: HashSet<GamepadAction>,
    /// Buttons that were already down when the window came back: ignored until released.
    blocked: HashSet<GamepadAction>,
    /// The platform has reported focus at least once. A platform that never does (some
    /// Gaming Mode sessions) must not be left without a controller.
    reports: bool,
    away: bool,
}

impl PadGate {
    pub fn window_focus(&mut self, focused: bool) {
        if focused {
            if self.away {
                self.blocked = self.held.clone();
            }
            self.reports = true;
            self.away = false;
        } else {
            self.away = self.reports;
        }
    }

    /// Records a press or release; true when the press is to be acted on.
    pub fn take(&mut self, action: GamepadAction, pressed: bool) -> bool {
        if !pressed {
            self.held.remove(&action);
            self.blocked.remove(&action);
            return false;
        }
        self.held.insert(action);
        !self.away && !self.blocked.contains(&action)
    }

    /// A controller came or went: what it held is forgotten.
    pub fn devices_changed(&mut self) {
        self.held.clear();
        self.blocked.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use GamepadAction::{Accept, Down, West};

    #[test]
    fn presses_count_only_while_the_window_is_active() {
        let mut g = PadGate::default();
        g.window_focus(true);
        assert!(g.take(West, true));
        g.take(West, false);
        g.window_focus(false);
        assert!(!g.take(Accept, true));
        assert!(!g.take(Down, true));
        // Still held on the way back, repeats included, until let go.
        g.window_focus(true);
        assert!(!g.take(Down, true));
        assert!(!g.take(Accept, true));
        g.take(Down, false);
        g.take(Accept, false);
        assert!(g.take(Down, true));
        assert!(g.take(Accept, true));
    }

    #[test]
    fn a_platform_that_never_reports_focus_keeps_its_controller() {
        let mut g = PadGate::default();
        assert!(g.take(Accept, true));
        g.take(Accept, false);
        g.window_focus(false);
        assert!(g.take(Accept, true));
    }
}
