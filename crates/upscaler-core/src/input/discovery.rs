// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Finding input device nodes. Part of Input/EvdevGamepadSource.cs (static helpers).

use std::path::{Path, PathBuf};

pub(super) const JOYSTICK_SUFFIX: &str = "-event-joystick";

/// Where input devices live. `OSM_INPUT_ROOT` overrides it (diagnostics/tests).
pub fn default_input_root() -> PathBuf {
    match std::env::var_os("OSM_INPUT_ROOT") {
        Some(r) if !r.is_empty() => PathBuf::from(r),
        _ => PathBuf::from("/dev/input"),
    }
}

/// Every input node worth probing: the raw `event*` devices plus udev's
/// `*-event-joystick` symlinks. The raw nodes matter because virtual pads - including
/// the one Steam presents when it takes over a controller in Gaming Mode - often have
/// no by-id/by-path symlink at all.
pub fn discover_candidate_paths(input_root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in read_dir_sorted(input_root) {
        let starts = entry
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("event"));
        if starts {
            out.push(entry);
        }
    }
    for sub in ["by-id", "by-path"] {
        for entry in read_dir_sorted(&input_root.join(sub)) {
            let joystick = entry.to_str().is_some_and(|p| p.ends_with(JOYSTICK_SUFFIX));
            if joystick {
                out.push(entry);
            }
        }
    }
    out
}

/// Only udev's joystick symlinks.
pub fn discover_device_paths(input_root: &Path) -> Vec<PathBuf> {
    discover_candidate_paths(input_root)
        .into_iter()
        .filter(|p| p.to_str().is_some_and(|s| s.ends_with(JOYSTICK_SUFFIX)))
        .collect()
}

/// Decides from a probe result whether a device is a controller. When the device
/// can't be probed (`None`: a test fixture, an odd node) we fall back to udev's
/// naming so nothing that used to work stops working.
pub fn looks_like_gamepad(probe: Option<bool>, path: &Path) -> bool {
    probe.unwrap_or_else(|| path.to_str().is_some_and(|p| p.ends_with(JOYSTICK_SUFFIX)))
}

/// Turns "usb-Microsoft_X-Box_360_pad-event-joystick" into something readable.
pub fn friendly_name(device_path: &Path) -> String {
    let file = device_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let mut name = file.strip_suffix(JOYSTICK_SUFFIX).unwrap_or(file);
    for prefix in ["usb-", "bluetooth-", "pci-"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            name = rest;
            break;
        }
    }
    let name = name.replace('_', " ");
    let name = name.trim();
    if name.is_empty() {
        "Controller".to_string()
    } else {
        name.to_string()
    }
}

fn read_dir_sorted(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn finds_only_joystick_event_nodes() {
        let root = tempfile::tempdir().unwrap();
        let by_id = root.path().join("by-id");
        fs::create_dir_all(&by_id).unwrap();
        for n in [
            "usb-Microsoft_X-Box_360_pad-event-joystick",
            "usb-Some_Keyboard-event-kbd",
            "usb-Some_Mouse-event-mouse",
            "usb-Microsoft_X-Box_360_pad-joystick", // legacy js node
        ] {
            fs::write(by_id.join(n), "").unwrap();
        }
        let found = discover_device_paths(root.path());
        assert_eq!(found.len(), 1);
        assert!(
            found[0]
                .to_str()
                .unwrap()
                .ends_with("usb-Microsoft_X-Box_360_pad-event-joystick")
        );
    }

    #[test]
    fn missing_input_root_yields_nothing() {
        assert!(discover_device_paths(Path::new("/definitely/not/here")).is_empty());
        assert!(discover_candidate_paths(Path::new("/definitely/not/here")).is_empty());
    }

    #[test]
    fn candidate_scan_includes_raw_event_nodes_not_just_udev_symlinks() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("by-id")).unwrap();
        for n in ["event0", "event12", "mice"] {
            fs::write(root.path().join(n), "").unwrap();
        }
        fs::write(root.path().join("by-id").join("usb-Pad-event-joystick"), "").unwrap();

        let names: Vec<String> = discover_candidate_paths(root.path())
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert!(names.contains(&"event0".to_string()));
        assert!(names.contains(&"event12".to_string()));
        assert!(names.contains(&"usb-Pad-event-joystick".to_string()));
        assert!(!names.contains(&"mice".to_string()));
    }

    #[test]
    fn derives_readable_device_names() {
        for (file, expected) in [
            (
                "usb-Microsoft_X-Box_360_pad-event-joystick",
                "Microsoft X-Box 360 pad",
            ),
            (
                "usb-Valve_Software_Steam_Controller-event-joystick",
                "Valve Software Steam Controller",
            ),
            ("bluetooth-8BitDo_Pro_2-event-joystick", "8BitDo Pro 2"),
        ] {
            let p = Path::new("/dev/input/by-id").join(file);
            assert_eq!(friendly_name(&p), expected);
        }
        assert_eq!(
            friendly_name(Path::new("/dev/input/usb--event-joystick")),
            "Controller"
        );
    }

    #[test]
    fn probe_failure_falls_back_to_udev_naming() {
        assert!(looks_like_gamepad(
            None,
            Path::new("/x/usb-Pad-event-joystick")
        ));
        assert!(!looks_like_gamepad(None, Path::new("/dev/input/event3")));
        assert!(!looks_like_gamepad(
            Some(false),
            Path::new("/x/a-event-joystick")
        ));
        assert!(looks_like_gamepad(
            Some(true),
            Path::new("/dev/input/event3")
        ));
    }
}
