// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Windows GPU detection: the display adapters as the registry lists them. Replaces
//! Services/WindowsGpuDetectionService.cs, which asked WMI. `registry.rs` says what the
//! values mean.

use super::registry::{Adapter, DISPLAY_CLASS_KEY, gpus, is_adapter_key};
use super::{GpuDetection, GpuInfo};
use winreg::RegKey;
use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ};

/// Reads the display class key. Any failure means no GPU is reported.
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsGpuDetector;

impl GpuDetection for WindowsGpuDetector {
    fn detect_gpus(&self) -> Vec<GpuInfo> {
        match adapters() {
            Ok(found) => {
                let found = gpus(&found);
                if found.is_empty() {
                    crate::log!("[GPU] Graphics card not detected: the registry lists none");
                }
                found
            }
            Err(e) => {
                crate::log!("[GPU] Graphics card not detected: {e}");
                Vec::new()
            }
        }
    }
}

fn adapters() -> std::io::Result<Vec<Adapter>> {
    let class =
        RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(DISPLAY_CLASS_KEY, KEY_READ)?;
    Ok(class
        .enum_keys()
        .flatten()
        .filter(|name| is_adapter_key(name))
        .filter_map(|name| {
            let key = class.open_subkey_with_flags(&name, KEY_READ).ok()?;
            let text = |value: &str| key.get_value::<String, _>(value).ok();
            let bytes = |value: &str| key.get_raw_value(value).ok().map(|v| v.bytes.to_vec());
            Some(Adapter {
                driver_desc: text("DriverDesc"),
                matching_device_id: text("MatchingDeviceId"),
                driver_version: text("DriverVersion"),
                qw_memory_size: bytes("HardwareInformation.qwMemorySize"),
                memory_size: bytes("HardwareInformation.MemorySize"),
            })
        })
        .collect())
}
