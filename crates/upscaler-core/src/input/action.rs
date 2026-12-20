// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Logical gamepad actions. Replaces Input/GamepadAction.cs.

/// A logical, device-independent controller action. The evdev layer decodes raw
/// hardware events into these; the UI layer turns them into navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GamepadAction {
    Up,
    Down,
    Left,
    Right,
    /// Confirm / activate the focused control (A / cross).
    Accept,
    /// Back out / close the dialog (B / circle).
    Cancel,
    /// Focus the next control in tab order (right shoulder).
    NextSection,
    /// Focus the previous control in tab order (left shoulder).
    PrevSection,
    /// Left face button (X on Xbox and Steam Deck, square on PlayStation).
    West,
    /// Top face button (Y on Xbox and Steam Deck, triangle on PlayStation).
    North,
    /// Left trigger, when the pad reports it as a button.
    PrevFilter,
    /// Right trigger, when the pad reports it as a button.
    NextFilter,
    /// The View / Select / Share button (two squares on Steam Deck and Xbox).
    View,
    /// The Menu / Start / Options button (three lines on Steam Deck and Xbox).
    Menu,
}

/// A press or release of a logical action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GamepadInput {
    pub action: GamepadAction,
    /// True on press, false on release.
    pub pressed: bool,
}

/// How far the scroll stick is pushed, per axis, as -1..+1 with the deadzone already
/// removed. Positive Y is downward, matching both evdev and scroll offsets.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GamepadScroll {
    pub x: f64,
    pub y: f64,
}

impl GamepadScroll {
    /// Stick centred - nothing to scroll.
    pub fn is_idle(&self) -> bool {
        self.x == 0.0 && self.y == 0.0
    }
}

/// Everything the background reader reports, in one channel-friendly enum.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GamepadEvent {
    /// A logical press or release.
    Input(GamepadInput),
    /// The scroll stick's deflection changed.
    Scroll(GamepadScroll),
    /// The set of connected controllers changed.
    DevicesChanged,
}
