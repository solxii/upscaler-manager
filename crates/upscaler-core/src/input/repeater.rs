// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Held-direction auto-repeat. Replaces Input/DirectionRepeater.cs.

use std::time::{Duration, Instant};

use super::action::GamepadAction;

/// Key-style auto-repeat for held directions: hold the stick or D-pad and focus keeps
/// moving. Pure timing logic (the caller supplies "now"). Only directions repeat -
/// Accept/Cancel must be deliberate single presses.
#[derive(Debug)]
pub struct DirectionRepeater {
    initial_delay: Duration,
    interval: Duration,
    // (action, pressed at, last fired at); a Vec keeps firing order deterministic.
    held: Vec<(GamepadAction, Instant, Instant)>,
}

impl Default for DirectionRepeater {
    fn default() -> Self {
        Self::new(Duration::from_millis(400), Duration::from_millis(110))
    }
}

impl DirectionRepeater {
    pub fn new(initial_delay: Duration, interval: Duration) -> Self {
        Self {
            initial_delay,
            interval,
            held: Vec::new(),
        }
    }

    pub fn is_direction(action: GamepadAction) -> bool {
        matches!(
            action,
            GamepadAction::Up | GamepadAction::Down | GamepadAction::Left | GamepadAction::Right
        )
    }

    /// Records a direction going down (the initial press is emitted by the caller).
    pub fn press(&mut self, action: GamepadAction, now: Instant) {
        if !Self::is_direction(action) {
            return;
        }
        self.held.retain(|h| h.0 != action);
        self.held.push((action, now, now));
    }

    pub fn release(&mut self, action: GamepadAction) {
        self.held.retain(|h| h.0 != action);
    }

    pub fn clear(&mut self) {
        self.held.clear();
    }

    /// Returns the held directions that are due to fire another step.
    pub fn tick(&mut self, now: Instant) -> Vec<GamepadAction> {
        let mut due = Vec::new();
        for (action, pressed, last) in &mut self.held {
            if now.duration_since(*pressed) < self.initial_delay {
                continue; // still in the pre-repeat pause
            }
            if now.duration_since(*last) < self.interval {
                continue;
            }
            *last = now;
            due.push(*action);
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rep() -> DirectionRepeater {
        DirectionRepeater::new(Duration::from_millis(400), Duration::from_millis(100))
    }
    fn ms(t0: Instant, n: u64) -> Instant {
        t0 + Duration::from_millis(n)
    }

    #[test]
    fn does_not_repeat_before_the_initial_delay() {
        let t0 = Instant::now();
        let mut r = rep();
        r.press(GamepadAction::Down, t0);
        assert!(r.tick(ms(t0, 399)).is_empty());
    }

    #[test]
    fn repeats_on_interval_after_the_initial_delay() {
        let t0 = Instant::now();
        let mut r = rep();
        r.press(GamepadAction::Down, t0);
        assert_eq!(r.tick(ms(t0, 400)), vec![GamepadAction::Down]);
        assert!(r.tick(ms(t0, 450)).is_empty()); // too soon
        assert_eq!(r.tick(ms(t0, 500)), vec![GamepadAction::Down]);
    }

    #[test]
    fn release_stops_repeating() {
        let t0 = Instant::now();
        let mut r = rep();
        r.press(GamepadAction::Down, t0);
        r.release(GamepadAction::Down);
        assert!(r.tick(ms(t0, 900)).is_empty());
    }

    #[test]
    fn action_buttons_never_repeat_so_a_confirm_is_only_ever_one_press() {
        let t0 = Instant::now();
        let mut r = rep();
        r.press(GamepadAction::Accept, t0);
        assert!(r.tick(ms(t0, 5000)).is_empty());
    }
}
