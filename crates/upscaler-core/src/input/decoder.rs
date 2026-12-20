// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Raw evdev frames to logical gamepad transitions. Replaces Input/EvdevGamepadDecoder.cs.

use std::collections::BTreeSet;

use super::action::{GamepadAction, GamepadInput, GamepadScroll};

/// Linux evdev constants we care about (see linux/input-event-codes.h).
pub mod evdev {
    pub const EV_KEY: u16 = 0x01;
    pub const EV_ABS: u16 = 0x03;

    // Face buttons, in the kernel's layout-neutral naming.
    pub const BTN_SOUTH: u16 = 0x130; // A / cross
    pub const BTN_EAST: u16 = 0x131; // B / circle
    pub const BTN_TL: u16 = 0x136; // left shoulder
    pub const BTN_TR: u16 = 0x137; // right shoulder
    pub const BTN_NORTH: u16 = 0x133; // Y / triangle
    pub const BTN_WEST: u16 = 0x134; // X / square
    pub const BTN_TL2: u16 = 0x138; // left trigger (digital)
    pub const BTN_TR2: u16 = 0x139; // right trigger (digital)
    pub const BTN_SELECT: u16 = 0x13a;
    pub const BTN_START: u16 = 0x13b;

    pub const ABS_X: u16 = 0x00; // left stick X
    pub const ABS_Y: u16 = 0x01; // left stick Y
    pub const ABS_Z: u16 = 0x02; // trigger, or right stick X on older pads
    pub const ABS_RX: u16 = 0x03; // right stick X
    pub const ABS_RY: u16 = 0x04; // right stick Y
    pub const ABS_RZ: u16 = 0x05; // trigger, or right stick Y on older pads
    pub const ABS_HAT0X: u16 = 0x10; // D-pad X (-1 / 0 / +1)
    pub const ABS_HAT0Y: u16 = 0x11; // D-pad Y (-1 / 0 / +1)

    /// Size of `struct input_event`: a timeval (two longs), u16 type, u16 code, s32 value.
    /// 24 bytes on 64-bit Linux (the C# app only shipped linux-x64), 16 on 32-bit.
    pub const EVENT_SIZE: usize = if cfg!(target_pointer_width = "64") {
        24
    } else {
        16
    };
}

/// Reported range of an absolute axis (from EVIOCGABS, or a sane default).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AxisRange {
    pub min: i32,
    pub max: i32,
}

impl AxisRange {
    pub const fn new(min: i32, max: i32) -> Self {
        Self { min, max }
    }

    /// Maps a raw axis value to -1..+1 around the range's centre, so one deadzone
    /// works whether the pad reports 8-bit or 16-bit axes.
    pub fn normalize(&self, value: i32) -> f64 {
        if self.max <= self.min {
            return 0.0;
        }
        let (min, max) = (f64::from(self.min), f64::from(self.max));
        let centre = (min + max) / 2.0;
        let half_span = (max - min) / 2.0;
        ((f64::from(value) - centre) / half_span).clamp(-1.0, 1.0)
    }
}

impl Default for AxisRange {
    /// The range most gamepads report for a 16-bit stick axis.
    fn default() -> Self {
        Self::new(-32768, 32767)
    }
}

/// Per-device decoder setup. Defaults suit a 16-bit Xbox-style pad.
#[derive(Debug, Clone, Copy)]
pub struct DecoderConfig {
    pub x_range: AxisRange,
    pub y_range: AxisRange,
    /// Range of the axis carrying the scroll stick's X.
    pub rx_range: AxisRange,
    /// Range of the axis carrying the scroll stick's Y.
    pub ry_range: AxisRange,
    /// The (X, Y) axis codes of the scroll stick; see [`EvdevGamepadDecoder::scroll_axes`].
    pub scroll_axes: (u16, u16),
}

impl Default for DecoderConfig {
    fn default() -> Self {
        Self {
            x_range: AxisRange::default(),
            y_range: AxisRange::default(),
            rx_range: AxisRange::default(),
            ry_range: AxisRange::default(),
            scroll_axes: (evdev::ABS_RX, evdev::ABS_RY),
        }
    }
}

// Push past this to engage a direction, fall below the lower one to release it.
// The gap is hysteresis: it stops a stick resting near the edge from chattering.
const ENGAGE_THRESHOLD: f64 = 0.5;
const RELEASE_THRESHOLD: f64 = 0.35;

/// Right-stick play ignored before scrolling starts. Larger than the navigation
/// thresholds because a worn stick resting slightly off-centre would otherwise
/// scroll the page on its own, forever.
pub const SCROLL_DEADZONE: f64 = 0.2;

/// Turns raw evdev frames into logical [`GamepadInput`] transitions. Pure and
/// deterministic (no I/O), so the whole mapping is testable without a controller.
///
/// The D-pad and the left stick are independent sources for the same directions, so
/// the decoder keeps each source's state and reports the union: a direction stays
/// pressed while any source holds it. The right stick stays analog and drives
/// scrolling (see [`scroll`](Self::scroll)); it never moves focus.
#[derive(Debug)]
pub struct EvdevGamepadDecoder {
    cfg: DecoderConfig,
    hat_x: Option<GamepadAction>,
    hat_y: Option<GamepadAction>,
    stick_x: Option<GamepadAction>,
    stick_y: Option<GamepadAction>,
    buttons: BTreeSet<GamepadAction>,
    reported: BTreeSet<GamepadAction>,
    scroll: GamepadScroll,
}

impl Default for EvdevGamepadDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl EvdevGamepadDecoder {
    pub fn new() -> Self {
        Self::with_config(DecoderConfig::default())
    }

    pub fn with_config(cfg: DecoderConfig) -> Self {
        Self {
            cfg,
            hat_x: None,
            hat_y: None,
            stick_x: None,
            stick_y: None,
            buttons: BTreeSet::new(),
            reported: BTreeSet::new(),
            scroll: GamepadScroll::default(),
        }
    }

    /// Current right-stick deflection. Analog, and zero while centred.
    pub fn scroll(&self) -> GamepadScroll {
        self.scroll
    }

    /// Which axes carry the right stick, given the axes a device declares.
    ///
    /// Xbox-style pads put it on ABS_RX/ABS_RY and keep ABS_Z/ABS_RZ for the analog
    /// triggers; older DirectInput-style pads have no RX/RY and use Z/RZ for the stick.
    /// Listening to both is not an option (squeezing a trigger would scroll the page),
    /// so we ask the device which it has and prefer RX/RY, which is also what a
    /// controller presented by Steam Input reports.
    pub fn scroll_axes(declared: Option<&[bool]>) -> (u16, u16) {
        use evdev::*;
        let Some(declared) = declared else {
            return (ABS_RX, ABS_RY);
        };
        let has = |axis: u16| declared.get(usize::from(axis)).copied().unwrap_or(false);
        if has(ABS_RX) && has(ABS_RY) {
            (ABS_RX, ABS_RY)
        } else if has(ABS_Z) && has(ABS_RZ) {
            (ABS_Z, ABS_RZ)
        } else {
            (ABS_RX, ABS_RY)
        }
    }

    /// Turns a normalized axis into a scroll rate: nothing inside the deadzone, then
    /// squared so small pushes creep and large ones move.
    pub fn scroll_axis(normalized: f64) -> f64 {
        let magnitude = normalized.abs();
        if magnitude <= SCROLL_DEADZONE {
            return 0.0;
        }
        let scaled = (magnitude - SCROLL_DEADZONE) / (1.0 - SCROLL_DEADZONE);
        normalized.signum() * scaled * scaled
    }

    /// Maps a button keycode to its action (`None` when we don't use it).
    pub fn button_action(code: u16) -> Option<GamepadAction> {
        use evdev::*;
        match code {
            BTN_SOUTH => Some(GamepadAction::Accept),
            BTN_EAST => Some(GamepadAction::Cancel),
            BTN_SELECT => Some(GamepadAction::View),
            BTN_START => Some(GamepadAction::Menu),
            BTN_TR => Some(GamepadAction::NextSection),
            BTN_TL => Some(GamepadAction::PrevSection),
            BTN_WEST => Some(GamepadAction::West),
            BTN_NORTH => Some(GamepadAction::North),
            BTN_TL2 => Some(GamepadAction::PrevFilter),
            BTN_TR2 => Some(GamepadAction::NextFilter),
            _ => None,
        }
    }

    /// Decodes one raw `struct input_event`, returning any resulting transitions.
    /// Frames shorter than [`evdev::EVENT_SIZE`] yield nothing.
    pub fn feed_frame(&mut self, frame: &[u8]) -> Vec<GamepadInput> {
        if frame.len() < evdev::EVENT_SIZE {
            return Vec::new();
        }
        // type, code, value are the last 8 bytes of the event, in native byte order.
        let tail = &frame[evdev::EVENT_SIZE - 8..evdev::EVENT_SIZE];
        let ty = u16::from_ne_bytes([tail[0], tail[1]]);
        let code = u16::from_ne_bytes([tail[2], tail[3]]);
        let value = i32::from_ne_bytes([tail[4], tail[5], tail[6], tail[7]]);
        self.feed(ty, code, value)
    }

    /// Decodes an already-split evdev triple, returning any resulting transitions.
    pub fn feed(&mut self, ty: u16, code: u16, value: i32) -> Vec<GamepadInput> {
        use GamepadAction::*;
        use evdev::*;
        match ty {
            EV_KEY => {
                if let Some(action) = Self::button_action(code) {
                    // value 2 is the kernel's own auto-repeat; we do our own.
                    if value == 1 {
                        self.buttons.insert(action);
                    } else if value == 0 {
                        self.buttons.remove(&action);
                    }
                }
            }
            EV_ABS => {
                // The scroll axes are resolved per device, so they can't be match arms.
                if code == self.cfg.scroll_axes.0 {
                    self.scroll.x = Self::scroll_axis(self.cfg.rx_range.normalize(value));
                } else if code == self.cfg.scroll_axes.1 {
                    self.scroll.y = Self::scroll_axis(self.cfg.ry_range.normalize(value));
                } else {
                    match code {
                        ABS_HAT0X => self.hat_x = sign_to(value, Left, Right),
                        // evdev Y grows downward.
                        ABS_HAT0Y => self.hat_y = sign_to(value, Up, Down),
                        ABS_X => {
                            let n = self.cfg.x_range.normalize(value);
                            self.stick_x = deflect(n, self.stick_x, Left, Right);
                        }
                        ABS_Y => {
                            let n = self.cfg.y_range.normalize(value);
                            self.stick_y = deflect(n, self.stick_y, Up, Down);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        self.diff()
    }

    fn diff(&mut self) -> Vec<GamepadInput> {
        let mut active = self.buttons.clone();
        active.extend(
            [self.hat_x, self.hat_y, self.stick_x, self.stick_y]
                .into_iter()
                .flatten(),
        );

        let mut changes: Vec<GamepadInput> = active
            .difference(&self.reported)
            .map(|&action| GamepadInput {
                action,
                pressed: true,
            })
            .collect();
        changes.extend(
            self.reported
                .difference(&active)
                .map(|&action| GamepadInput {
                    action,
                    pressed: false,
                }),
        );

        if !changes.is_empty() {
            self.reported = active;
        }
        changes
    }
}

fn sign_to(value: i32, negative: GamepadAction, positive: GamepadAction) -> Option<GamepadAction> {
    match value {
        v if v < 0 => Some(negative),
        v if v > 0 => Some(positive),
        _ => None,
    }
}

/// Applies the engage/release thresholds, keeping the current direction sticky in between.
fn deflect(
    normalized: f64,
    current: Option<GamepadAction>,
    negative: GamepadAction,
    positive: GamepadAction,
) -> Option<GamepadAction> {
    let magnitude = normalized.abs();
    let direction = if normalized < 0.0 { negative } else { positive };
    if current.is_none() {
        return (magnitude >= ENGAGE_THRESHOLD).then_some(direction);
    }
    // Already deflected: hold until it falls back inside the release threshold,
    // and allow a straight flip to the opposite direction.
    (magnitude >= RELEASE_THRESHOLD).then_some(direction)
}

#[cfg(test)]
mod tests {
    use super::evdev::*;
    use super::*;

    fn press(action: GamepadAction) -> GamepadInput {
        GamepadInput {
            action,
            pressed: true,
        }
    }
    fn release(action: GamepadAction) -> GamepadInput {
        GamepadInput {
            action,
            pressed: false,
        }
    }

    /// Builds a real struct input_event as the kernel writes it.
    fn frame(ty: u16, code: u16, value: i32) -> Vec<u8> {
        let mut buf = vec![0u8; EVENT_SIZE];
        let half = (EVENT_SIZE - 8) / 2;
        buf[..half].copy_from_slice(&1_700_000_000u64.to_ne_bytes()[..half]); // tv_sec
        let t = EVENT_SIZE - 8;
        buf[t..t + 2].copy_from_slice(&ty.to_ne_bytes());
        buf[t + 2..t + 4].copy_from_slice(&code.to_ne_bytes());
        buf[t + 4..t + 8].copy_from_slice(&value.to_ne_bytes());
        buf
    }

    fn axes(present: &[u16]) -> Vec<bool> {
        let mut a = vec![false; 64];
        for &p in present {
            a[usize::from(p)] = true;
        }
        a
    }

    #[test]
    fn parses_raw_frame_from_the_wire() {
        let mut d = EvdevGamepadDecoder::new();
        let changes = d.feed_frame(&frame(EV_KEY, BTN_SOUTH, 1));
        assert_eq!(changes, vec![press(GamepadAction::Accept)]);
    }

    #[test]
    fn maps_face_and_shoulder_buttons() {
        use GamepadAction::*;
        for (code, expected) in [
            (BTN_SOUTH, Accept),
            (BTN_EAST, Cancel),
            (BTN_START, Menu),
            (BTN_SELECT, View),
            (BTN_TR, NextSection),
            (BTN_TL, PrevSection),
            (BTN_WEST, West),
            (BTN_NORTH, North),
            (BTN_TL2, PrevFilter),
            (BTN_TR2, NextFilter),
        ] {
            assert_eq!(EvdevGamepadDecoder::button_action(code), Some(expected));
        }
    }

    #[test]
    fn ignores_buttons_we_do_not_use() {
        assert_eq!(EvdevGamepadDecoder::button_action(0x13c), None); // BTN_MODE (guide)
    }

    #[test]
    fn button_press_then_release_emits_both_transitions() {
        let mut d = EvdevGamepadDecoder::new();
        assert_eq!(
            d.feed(EV_KEY, BTN_SOUTH, 1),
            vec![press(GamepadAction::Accept)]
        );
        assert_eq!(
            d.feed(EV_KEY, BTN_SOUTH, 0),
            vec![release(GamepadAction::Accept)]
        );
    }

    #[test]
    fn kernel_auto_repeat_is_ignored() {
        let mut d = EvdevGamepadDecoder::new();
        d.feed(EV_KEY, BTN_SOUTH, 1);
        assert!(d.feed(EV_KEY, BTN_SOUTH, 2).is_empty());
    }

    #[test]
    fn dpad_maps_to_directions() {
        use GamepadAction::*;
        for (code, value, expected) in [
            (ABS_HAT0Y, -1, Up),
            (ABS_HAT0Y, 1, Down),
            (ABS_HAT0X, -1, Left),
            (ABS_HAT0X, 1, Right),
        ] {
            let mut d = EvdevGamepadDecoder::new();
            assert_eq!(d.feed(EV_ABS, code, value), vec![press(expected)]);
            assert_eq!(d.feed(EV_ABS, code, 0), vec![release(expected)]);
        }
    }

    #[test]
    fn stick_engages_past_deadzone_and_releases_when_centred() {
        let mut d = EvdevGamepadDecoder::new();
        assert!(d.feed(EV_ABS, ABS_Y, -3000).is_empty());
        assert_eq!(
            d.feed(EV_ABS, ABS_Y, -30000),
            vec![press(GamepadAction::Up)]
        );
        assert_eq!(d.feed(EV_ABS, ABS_Y, 0), vec![release(GamepadAction::Up)]);
    }

    #[test]
    fn stick_hysteresis_does_not_chatter_near_the_threshold() {
        let mut d = EvdevGamepadDecoder::new();
        d.feed(EV_ABS, ABS_X, 30000); // engaged Right
        assert!(d.feed(EV_ABS, ABS_X, 15000).is_empty());
        assert_eq!(
            d.feed(EV_ABS, ABS_X, 5000),
            vec![release(GamepadAction::Right)]
        );
    }

    #[test]
    fn stick_honours_device_reported_range_for_non_16_bit_pads() {
        let r = AxisRange::new(0, 255);
        let mut d = EvdevGamepadDecoder::with_config(DecoderConfig {
            x_range: r,
            y_range: r,
            ..Default::default()
        });
        assert!(d.feed(EV_ABS, ABS_X, 130).is_empty());
        assert_eq!(
            d.feed(EV_ABS, ABS_X, 250),
            vec![press(GamepadAction::Right)]
        );
    }

    #[test]
    fn dpad_and_stick_are_unioned() {
        let mut d = EvdevGamepadDecoder::new();
        assert_eq!(
            d.feed(EV_ABS, ABS_HAT0Y, -1),
            vec![press(GamepadAction::Up)]
        );
        assert!(d.feed(EV_ABS, ABS_Y, -30000).is_empty());
        assert!(d.feed(EV_ABS, ABS_HAT0Y, 0).is_empty());
        assert_eq!(d.feed(EV_ABS, ABS_Y, 0), vec![release(GamepadAction::Up)]);
    }

    #[test]
    fn diagonal_hold_reports_both_axes_independently() {
        let mut d = EvdevGamepadDecoder::new();
        assert_eq!(
            d.feed(EV_ABS, ABS_HAT0Y, -1),
            vec![press(GamepadAction::Up)]
        );
        assert_eq!(
            d.feed(EV_ABS, ABS_HAT0X, 1),
            vec![press(GamepadAction::Right)]
        );
    }

    #[test]
    fn stick_can_flip_straight_to_the_opposite_direction() {
        let mut d = EvdevGamepadDecoder::new();
        d.feed(EV_ABS, ABS_X, 30000);
        let c = d.feed(EV_ABS, ABS_X, -30000);
        assert_eq!(
            c,
            vec![press(GamepadAction::Left), release(GamepadAction::Right)]
        );
    }

    #[test]
    fn short_frame_is_ignored_rather_than_panicking() {
        assert!(EvdevGamepadDecoder::new().feed_frame(&[0; 8]).is_empty());
    }

    #[test]
    fn right_stick_scrolls_without_moving_focus() {
        let mut d = EvdevGamepadDecoder::new();
        assert!(d.feed_frame(&frame(EV_ABS, ABS_RY, 32767)).is_empty());
        assert!(d.feed_frame(&frame(EV_ABS, ABS_RX, -32768)).is_empty());
        assert!(d.scroll().y > 0.0, "pushing down must scroll down");
        assert!(d.scroll().x < 0.0, "pushing left must scroll left");
    }

    #[test]
    fn right_stick_centred_is_idle() {
        let mut d = EvdevGamepadDecoder::new();
        d.feed_frame(&frame(EV_ABS, ABS_RY, 32767));
        assert!(!d.scroll().is_idle());
        d.feed_frame(&frame(EV_ABS, ABS_RY, 0));
        assert!(d.scroll().is_idle());
    }

    #[test]
    fn right_stick_resting_off_centre_does_not_drift() {
        let mut d = EvdevGamepadDecoder::new();
        d.feed_frame(&frame(EV_ABS, ABS_RY, (32767.0 * 0.15) as i32));
        assert!(d.scroll().is_idle());
    }

    #[test]
    fn right_stick_honours_the_device_axis_range() {
        let r = AxisRange::new(0, 255);
        let mut d = EvdevGamepadDecoder::with_config(DecoderConfig {
            rx_range: r,
            ry_range: r,
            ..Default::default()
        });
        d.feed_frame(&frame(EV_ABS, ABS_RY, 255));
        assert!((d.scroll().y - 1.0).abs() < 1e-3);
    }

    #[test]
    fn scroll_curve_is_flat_inside_the_deadzone_and_full_at_the_edge() {
        for (input, expected) in [
            (0.0, 0.0),
            (0.2, 0.0),
            (-0.1, 0.0),
            (1.0, 1.0),
            (-1.0, -1.0),
        ] {
            assert!((EvdevGamepadDecoder::scroll_axis(input) - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn scroll_curve_ramps_up_gently() {
        let half = EvdevGamepadDecoder::scroll_axis(0.6);
        assert!((0.01..=0.45).contains(&half));
        assert!(EvdevGamepadDecoder::scroll_axis(0.9) > half);
    }

    #[test]
    fn scroll_axes_prefer_right_stick_over_triggers() {
        let a = axes(&[ABS_X, ABS_Y, ABS_Z, ABS_RX, ABS_RY, ABS_RZ]);
        assert_eq!(EvdevGamepadDecoder::scroll_axes(Some(&a)), (ABS_RX, ABS_RY));
    }

    #[test]
    fn scroll_axes_fall_back_to_z_when_the_pad_has_no_rx_ry() {
        let a = axes(&[ABS_X, ABS_Y, ABS_Z, ABS_RZ]);
        assert_eq!(EvdevGamepadDecoder::scroll_axes(Some(&a)), (ABS_Z, ABS_RZ));
    }

    #[test]
    fn scroll_axes_unprobeable_device_keeps_the_common_mapping() {
        assert_eq!(EvdevGamepadDecoder::scroll_axes(None), (ABS_RX, ABS_RY));
    }

    #[test]
    fn scroll_axes_pad_with_neither_pair_keeps_the_common_mapping() {
        let a = axes(&[ABS_X, ABS_Y]);
        assert_eq!(EvdevGamepadDecoder::scroll_axes(Some(&a)), (ABS_RX, ABS_RY));
    }

    #[test]
    fn scrolls_from_z_when_the_device_reports_the_right_stick_there() {
        let mut d = EvdevGamepadDecoder::with_config(DecoderConfig {
            scroll_axes: (ABS_Z, ABS_RZ),
            ..Default::default()
        });
        assert!(d.feed_frame(&frame(EV_ABS, ABS_RZ, 32767)).is_empty());
        assert!(d.scroll().y > 0.0);
        d.feed_frame(&frame(EV_ABS, ABS_RY, 32767));
        assert_eq!(d.scroll().x, 0.0);
    }

    #[test]
    fn triggers_do_not_scroll_on_an_xbox_style_pad() {
        let mut d = EvdevGamepadDecoder::new();
        d.feed_frame(&frame(EV_ABS, ABS_Z, 1023));
        d.feed_frame(&frame(EV_ABS, ABS_RZ, 1023));
        assert!(d.scroll().is_idle());
    }

    #[test]
    fn left_stick_does_not_scroll() {
        let mut d = EvdevGamepadDecoder::new();
        d.feed_frame(&frame(EV_ABS, ABS_Y, 32767));
        assert!(d.scroll().is_idle());
    }
}
