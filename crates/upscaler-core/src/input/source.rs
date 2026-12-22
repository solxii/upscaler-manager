// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Reads game controllers directly from Linux evdev. Replaces Input/EvdevGamepadSource.cs.
//!
//! Without this a controller does nothing unless Steam Input emits keystrokes. Reading
//! evdev ourselves works in desktop mode and Steam Gaming Mode alike, with no external
//! dependency: these are plain file reads.
//!
//! UI consumption: call [`GamepadSource::start`] with an `mpsc::Sender<GamepadEvent>` and
//! drain the receiver from the UI event loop (`try_recv` per tick, or a forwarding
//! thread that posts to the UI). Dropping the source (or [`GamepadSource::stop`]) stops
//! every thread within ~100 ms and joins them.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use super::action::{GamepadEvent, GamepadScroll};
use super::decoder::{DecoderConfig, EvdevGamepadDecoder, evdev};
use super::discovery::{
    JOYSTICK_SUFFIX, default_input_root, discover_candidate_paths, friendly_name,
    looks_like_gamepad,
};
use super::ioctl;

const RESCAN_INTERVAL: Duration = Duration::from_secs(3);
const POLL_TIMEOUT_MS: i32 = 100;

/// What a diagnostic probe of one input node found.
#[derive(Debug, Clone)]
pub struct DeviceProbe {
    /// The device's own name, if it reports one.
    pub name: Option<String>,
    /// Whether it counts as a controller (see [`looks_like_gamepad`]).
    pub is_gamepad: bool,
    /// Declared absolute axes, indexed by code. `None` if unprobeable.
    pub abs_axes: Option<Vec<bool>>,
}

/// Opens `path` read-only and asks it what it is. For the controller diagnostics mode.
/// A `PermissionDenied` error is how the "add yourself to the input group" case shows up.
pub fn probe_device(path: &Path) -> std::io::Result<DeviceProbe> {
    let file = open_device(path)?;
    Ok(DeviceProbe {
        name: ioctl::try_get_name(&file),
        is_gamepad: looks_like_gamepad(ioctl::try_is_gamepad(&file), path),
        abs_axes: ioctl::try_get_abs_axes(&file),
    })
}

fn open_device(path: &Path) -> std::io::Result<File> {
    // Non-blocking so a reader thread can never get stuck in read() past shutdown.
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
}

/// One background reader per controller.
struct DeviceReader {
    name: String,
    target: PathBuf,
    faulted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl DeviceReader {
    /// Opens the device if it is a controller; `Ok(None)` when it isn't.
    fn try_open(
        path: &Path,
        target: PathBuf,
        tx: Sender<GamepadEvent>,
    ) -> std::io::Result<Option<Self>> {
        let file = open_device(path)?;
        if !looks_like_gamepad(ioctl::try_is_gamepad(&file), path) {
            return Ok(None); // a keyboard/mouse/touchpad - leave it alone
        }
        // The device's own name beats parsing a udev symlink, and works for the
        // virtual pads that have no symlink to parse.
        let name = ioctl::try_get_name(&file).unwrap_or_else(|| friendly_name(path));
        // Which axes the right stick lives on varies by pad, so ask this one.
        let scroll_axes =
            EvdevGamepadDecoder::scroll_axes(ioctl::try_get_abs_axes(&file).as_deref());
        let decoder = EvdevGamepadDecoder::with_config(DecoderConfig {
            x_range: ioctl::get_axis_range(&file, evdev::ABS_X),
            y_range: ioctl::get_axis_range(&file, evdev::ABS_Y),
            rx_range: ioctl::get_axis_range(&file, scroll_axes.0),
            ry_range: ioctl::get_axis_range(&file, scroll_axes.1),
            scroll_axes,
        });

        let faulted = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::Builder::new()
            .name(format!("gamepad:{name}"))
            .spawn({
                let (faulted, stop, name) = (faulted.clone(), stop.clone(), name.clone());
                move || {
                    read_loop(file, decoder, &tx, &stop, &name);
                    faulted.store(true, Ordering::Release);
                }
            })?;
        Ok(Some(Self {
            name,
            target,
            faulted,
            stop,
            thread: Some(thread),
        }))
    }

    fn faulted(&self) -> bool {
        self.faulted.load(Ordering::Acquire)
    }
}

impl Drop for DeviceReader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn read_loop(
    mut file: File,
    mut decoder: EvdevGamepadDecoder,
    tx: &Sender<GamepadEvent>,
    stop: &AtomicBool,
    name: &str,
) {
    let mut buffer = [0u8; evdev::EVENT_SIZE * 32];
    let mut last_scroll = decoder.scroll();
    while !stop.load(Ordering::Acquire) {
        let mut pfd = libc::pollfd {
            fd: file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd, count 1.
        let ready = unsafe { libc::poll(&mut pfd, 1, POLL_TIMEOUT_MS) };
        if ready < 0 {
            if std::io::Error::last_os_error().kind() == ErrorKind::Interrupted {
                continue;
            }
            crate::log!("[Gamepad] {name} read stopped: poll failed");
            return;
        }
        if ready == 0 {
            continue;
        }
        let read = match file.read(&mut buffer) {
            Ok(0) => return, // device went away
            Ok(n) => n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                continue;
            }
            Err(e) => {
                if !stop.load(Ordering::Acquire) {
                    crate::log!("[Gamepad] {name} read stopped: {e}");
                }
                return;
            }
        };
        for frame in buffer[..read].as_chunks::<{ evdev::EVENT_SIZE }>().0 {
            for change in decoder.feed_frame(frame) {
                if tx.send(GamepadEvent::Input(change)).is_err() {
                    return; // nobody is listening any more
                }
            }
        }
        // Report the scroll stick once per batch: evdev sends X and Y as separate
        // events, so per-event reporting would jitter diagonals.
        let now: GamepadScroll = decoder.scroll();
        if now != last_scroll {
            last_scroll = now;
            if tx.send(GamepadEvent::Scroll(now)).is_err() {
                return;
            }
        }
    }
}

struct Inner {
    input_root: PathBuf,
    tx: Sender<GamepadEvent>,
    readers: Mutex<HashMap<PathBuf, DeviceReader>>,
    /// Devices that could not be opened, so each is logged once and not every rescan.
    refused: Mutex<HashSet<PathBuf>>,
    permission_denied: AtomicBool,
}

/// Whether udev named this node as a controller. Every other node may be a keyboard or a
/// mouse, which nobody expects this app to read.
fn is_named_joystick(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().ends_with(JOYSTICK_SUFFIX))
}

impl Inner {
    fn rescan(&self) {
        let found = discover_candidate_paths(&self.input_root);
        let Ok(mut readers) = self.readers.lock() else {
            return;
        };
        let mut changed = false;
        let Ok(mut refused) = self.refused.lock() else {
            return;
        };
        refused.retain(|p| found.contains(p));

        // Drop readers whose device disappeared or died.
        let gone: Vec<PathBuf> = readers
            .iter()
            .filter(|(k, r)| !found.contains(k) || r.faulted())
            .map(|(k, _)| k.clone())
            .collect();
        for key in gone {
            readers.remove(&key); // Drop stops and joins the thread
            changed = true;
        }

        for path in found {
            if readers.contains_key(&path) {
                continue;
            }
            // Two symlinks (by-id and by-path) can point at one device; read it once.
            let target = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if readers.values().any(|r| r.target == target) {
                continue;
            }
            match DeviceReader::try_open(&path, target, self.tx.clone()) {
                Ok(None) => {
                    refused.remove(&path);
                }
                Ok(Some(reader)) => {
                    refused.remove(&path);
                    crate::log!(
                        "[Gamepad] Reading controller: {} ({})",
                        reader.name,
                        path.display()
                    );
                    readers.insert(path, reader);
                    changed = true;
                }
                Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                    if refused.insert(path.clone()) && is_named_joystick(&path) {
                        crate::log!(
                            "[Gamepad] No permission to read {} (add your user to the 'input' group).",
                            path.display()
                        );
                    }
                }
                Err(e) => {
                    if refused.insert(path.clone()) {
                        crate::log!("[Gamepad] Could not open {}: {e}", path.display());
                    }
                }
            }
        }
        self.permission_denied.store(
            refused.iter().any(|p| is_named_joystick(p)),
            Ordering::Release,
        );
        drop(refused);
        drop(readers);

        if changed {
            let _ = self.tx.send(GamepadEvent::DevicesChanged);
        }
    }
}

/// Reads every connected controller on background threads and watches for ones plugged
/// in later. Events arrive on the channel given to [`start`](Self::start).
pub struct GamepadSource {
    inner: Arc<Inner>,
    // Dropping this wakes the hotplug thread, which exits.
    stop_hotplug: Option<Sender<()>>,
    hotplug: Option<JoinHandle<()>>,
}

impl GamepadSource {
    /// True on platforms where evdev exists.
    pub const IS_SUPPORTED: bool = true;

    /// Starts reading from the default input root (`OSM_INPUT_ROOT` or `/dev/input`).
    pub fn start(tx: Sender<GamepadEvent>) -> Self {
        Self::start_at(default_input_root(), tx)
    }

    /// Starts reading from `input_root`. Scans once synchronously (so
    /// [`connected_devices`](Self::connected_devices) is already filled in on return),
    /// then rescans every 3 seconds for hotplug.
    pub fn start_at(input_root: PathBuf, tx: Sender<GamepadEvent>) -> Self {
        let inner = Arc::new(Inner {
            input_root,
            tx,
            readers: Mutex::new(HashMap::new()),
            refused: Mutex::new(HashSet::new()),
            permission_denied: AtomicBool::new(false),
        });
        inner.rescan();

        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let worker = inner.clone();
        let hotplug = std::thread::Builder::new()
            .name("gamepad:hotplug".into())
            .spawn(move || {
                while let Err(RecvTimeoutError::Timeout) = stop_rx.recv_timeout(RESCAN_INTERVAL) {
                    worker.rescan();
                }
            })
            .ok();
        Self {
            inner,
            stop_hotplug: Some(stop_tx),
            hotplug,
        }
    }

    /// Friendly names of the controllers currently being read.
    pub fn connected_devices(&self) -> Vec<String> {
        match self.inner.readers.lock() {
            Ok(r) => {
                let mut names: Vec<String> = r.values().map(|d| d.name.clone()).collect();
                names.sort();
                names
            }
            Err(_) => Vec::new(),
        }
    }

    /// True when a controller was found but could not be opened (permissions).
    pub fn permission_denied(&self) -> bool {
        self.inner.permission_denied.load(Ordering::Acquire)
    }

    /// Stops all threads and waits for them. Also happens on drop.
    pub fn stop(&mut self) {
        self.stop_hotplug = None;
        if let Some(h) = self.hotplug.take() {
            let _ = h.join();
        }
        if let Ok(mut readers) = self.inner.readers.lock() {
            readers.clear(); // each reader's Drop stops and joins its thread
        }
    }
}

impl Drop for GamepadSource {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_files_are_not_controllers_and_shutdown_is_clean() {
        let root = tempfile::tempdir().unwrap();
        // Not probeable and not named *-event-joystick: ignored.
        std::fs::write(root.path().join("event0"), "").unwrap();
        let (tx, rx) = mpsc::channel();
        let mut src = GamepadSource::start_at(root.path().to_path_buf(), tx);
        assert!(src.connected_devices().is_empty());
        assert!(!src.permission_denied());
        src.stop();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn fixture_joystick_symlink_is_read_and_removed_on_stop() {
        // A regular file named *-event-joystick falls back to the udev-name heuristic,
        // so it is opened as a pad; it is empty, so the reader hits EOF at once.
        let root = tempfile::tempdir().unwrap();
        let by_id = root.path().join("by-id");
        std::fs::create_dir_all(&by_id).unwrap();
        std::fs::write(by_id.join("usb-Test_Pad-event-joystick"), "").unwrap();
        let (tx, rx) = mpsc::channel();
        let mut src = GamepadSource::start_at(root.path().to_path_buf(), tx);
        assert_eq!(src.connected_devices(), vec!["Test Pad".to_string()]);
        assert_eq!(rx.recv().unwrap(), GamepadEvent::DevicesChanged);
        src.stop();
        assert!(src.connected_devices().is_empty());
    }

    #[test]
    fn events_in_a_fifo_reach_the_channel() {
        // A FIFO named like a udev joystick: write real input_event frames into it.
        use std::io::Write;
        let root = tempfile::tempdir().unwrap();
        let by_id = root.path().join("by-id");
        std::fs::create_dir_all(&by_id).unwrap();
        let fifo = by_id.join("usb-Fifo_Pad-event-joystick");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        // SAFETY: valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        // Hold a writer open so the reader doesn't see EOF.
        let writer = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&fifo)
            .unwrap();

        let (tx, rx) = mpsc::channel();
        let mut src = GamepadSource::start_at(root.path().to_path_buf(), tx);
        assert_eq!(rx.recv().unwrap(), GamepadEvent::DevicesChanged);

        let mut frame = vec![0u8; evdev::EVENT_SIZE];
        let t = evdev::EVENT_SIZE - 8;
        frame[t..t + 2].copy_from_slice(&evdev::EV_KEY.to_ne_bytes());
        frame[t + 2..t + 4].copy_from_slice(&evdev::BTN_SOUTH.to_ne_bytes());
        frame[t + 4..t + 8].copy_from_slice(&1i32.to_ne_bytes());
        (&writer).write_all(&frame).unwrap();

        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            GamepadEvent::Input(i) => {
                assert_eq!(i.action, super::super::GamepadAction::Accept);
                assert!(i.pressed);
            }
            other => panic!("unexpected {other:?}"),
        }
        let started = std::time::Instant::now();
        src.stop();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "shutdown must be prompt"
        );
    }
}
