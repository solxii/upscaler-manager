// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Controller input. Replaces Input/*.cs (DirectionRepeater, EvdevGamepadDecoder,
//! EvdevGamepadSource, EvdevIoctl, GamepadAction) and the Steam-Input duplicate detection
//! from App/Services/GamepadNavigator.cs (the UI half of the navigator is not ported here).
//!
//! The decoder, repeater and detector are pure and platform independent. Reading real
//! devices ([`GamepadSource`], [`probe_device`]) is Linux only.

pub mod action;
pub mod decoder;
pub mod discovery;
pub mod external_mapping;
pub mod repeater;

#[cfg(target_os = "linux")]
mod ioctl;
#[cfg(target_os = "linux")]
mod source;

pub use action::{GamepadAction, GamepadEvent, GamepadInput, GamepadScroll};
pub use decoder::{AxisRange, DecoderConfig, EvdevGamepadDecoder, SCROLL_DEADZONE, evdev};
pub use discovery::{
    default_input_root, discover_candidate_paths, discover_device_paths, friendly_name,
    looks_like_gamepad,
};
pub use external_mapping::ExternalMappingDetector;
pub use repeater::DirectionRepeater;

#[cfg(target_os = "linux")]
pub use source::{DeviceProbe, GamepadSource, probe_device};
