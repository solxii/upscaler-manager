// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The few evdev ioctls we need to identify a controller. Replaces Input/EvdevIoctl.cs.
//!
//! Asking the device what it *is* beats trusting udev's naming: virtual pads (the kind
//! Steam creates when it takes over a controller in Gaming Mode) often have no
//! `/dev/input/by-id` symlink at all, so a name-based scan misses them entirely.
//!
//! Done directly with `libc` (three read-only ioctls) rather than an evdev crate: the
//! crates wrap far more than we use and none exposes "probe without grabbing" this simply.

use std::fs::File;
use std::os::fd::AsRawFd;

use super::decoder::{AxisRange, evdev};

/// `_IOC(_IOC_READ, 'E', nr, size)`.
const fn ior(nr: u32, size: u32) -> libc::c_ulong {
    ((2u32 << 30) | (size << 16) | ((b'E' as u32) << 8) | nr) as libc::c_ulong
}

fn ioctl_read(file: &File, request: libc::c_ulong, buf: *mut libc::c_void) -> i32 {
    // SAFETY: `buf` points to writable memory at least as large as the size encoded
    // in `request`; every caller below sizes its buffer to match. The fd is valid for
    // the lifetime of `file`.
    unsafe { libc::ioctl(file.as_raw_fd(), request as _, buf) }
}

/// The device's self-reported name (EVIOCGNAME), or `None` if unavailable.
pub fn try_get_name(file: &File) -> Option<String> {
    let mut buf = [0u8; 256];
    let len = ioctl_read(file, ior(0x06, 256), buf.as_mut_ptr().cast());
    if len <= 0 {
        return None;
    }
    let bytes = &buf[..(len as usize).min(buf.len())];
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let name = String::from_utf8_lossy(&bytes[..end]).trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// Whether the device reports gamepad buttons (BTN_SOUTH, the "A"/cross every pad has).
/// `None` when the device can't be probed at all, so callers can fall back to a name
/// heuristic instead of silently discarding it.
pub fn try_is_gamepad(file: &File) -> Option<bool> {
    // KEY_MAX is 0x2ff, so 96 bytes covers every key/button bit.
    let mut bits = [0u8; 96];
    let req = ior(0x20 + u32::from(evdev::EV_KEY), bits.len() as u32);
    if ioctl_read(file, req, bits.as_mut_ptr().cast()) < 0 {
        return None;
    }
    let btn = usize::from(evdev::BTN_SOUTH);
    Some(bits[btn / 8] & (1 << (btn % 8)) != 0)
}

/// Which absolute axes the device declares (EVIOCGBIT(EV_ABS)), indexed by axis code.
/// `None` when the device can't be probed, so callers keep their defaults.
pub fn try_get_abs_axes(file: &File) -> Option<Vec<bool>> {
    // ABS_MAX is 0x3f, so 8 bytes covers every axis bit.
    let mut bits = [0u8; 8];
    let req = ior(0x20 + u32::from(evdev::EV_ABS), bits.len() as u32);
    if ioctl_read(file, req, bits.as_mut_ptr().cast()) < 0 {
        return None;
    }
    Some(
        (0..bits.len() * 8)
            .map(|i| bits[i / 8] & (1 << (i % 8)) != 0)
            .collect(),
    )
}

/// Reads an axis' real range (EVIOCGABS), falling back to the common 16-bit range.
pub fn get_axis_range(file: &File, axis: u16) -> AxisRange {
    let mut info = libc::input_absinfo {
        value: 0,
        minimum: 0,
        maximum: 0,
        fuzz: 0,
        flat: 0,
        resolution: 0,
    };
    let size = std::mem::size_of::<libc::input_absinfo>() as u32;
    let req = ior(0x40 + u32::from(axis), size);
    if ioctl_read(file, req, (&raw mut info).cast()) == 0 && info.maximum > info.minimum {
        return AxisRange::new(info.minimum, info.maximum);
    }
    AxisRange::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_numbers_match_the_kernel_headers() {
        // EVIOCGNAME(256) = 0x81004506, EVIOCGABS(ABS_X) = 0x80184540 on Linux.
        assert_eq!(ior(0x06, 256), 0x8100_4506);
        assert_eq!(
            ior(0x40, std::mem::size_of::<libc::input_absinfo>() as u32),
            0x8018_4540
        );
    }

    #[test]
    fn a_regular_file_cannot_be_probed() {
        let f = tempfile::tempfile().unwrap();
        assert_eq!(try_is_gamepad(&f), None);
        assert_eq!(try_get_abs_axes(&f), None);
        assert_eq!(try_get_name(&f), None);
        assert_eq!(get_axis_range(&f, evdev::ABS_X), AxisRange::default());
    }
}
