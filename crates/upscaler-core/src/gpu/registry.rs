// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! What the Windows registry says about the display adapters, turned into [`GpuInfo`].
//! Reading the registry is in `windows.rs`; everything that interprets it is here, so it
//! is tested on every platform.

use super::{GpuInfo, GpuVendor, device_id_from_pnp, vendor_from_name};

/// The device class key of display adapters, under `HKLM`.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) const DISPLAY_CLASS_KEY: &str =
    r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

/// The values read from one subkey of the display class key.
#[derive(Debug, Clone, Default)]
pub(super) struct Adapter {
    pub driver_desc: Option<String>,
    pub matching_device_id: Option<String>,
    pub driver_version: Option<String>,
    /// `HardwareInformation.qwMemorySize`, as stored.
    pub qw_memory_size: Option<Vec<u8>>,
    /// `HardwareInformation.MemorySize`: the only size some integrated parts have.
    pub memory_size: Option<Vec<u8>>,
}

/// Adapters are the subkeys named with four digits; the others ("Properties",
/// "Configuration") are not adapters.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn is_adapter_key(name: &str) -> bool {
    name.len() == 4 && name.bytes().all(|b| b.is_ascii_digit())
}

/// A little-endian number of up to eight bytes (REG_QWORD, REG_DWORD or REG_BINARY).
fn number(bytes: &[u8]) -> Option<u64> {
    if bytes.is_empty() || bytes.len() > 8 {
        return None;
    }
    let mut wide = [0u8; 8];
    wide[..bytes.len()].copy_from_slice(bytes);
    Some(u64::from_le_bytes(wide))
}

/// The graphics cards among `adapters`. Only PCI devices count, which leaves out the
/// software adapters of remote desktop and virtual displays. A card listed twice (as
/// after a driver reinstall) is given once, with the larger memory size.
pub(super) fn gpus(adapters: &[Adapter]) -> Vec<GpuInfo> {
    let mut found: Vec<GpuInfo> = Vec::new();
    for adapter in adapters {
        let Some(name) = adapter.driver_desc.as_deref().map(str::trim) else {
            continue;
        };
        let id = adapter
            .matching_device_id
            .as_deref()
            .unwrap_or_default()
            .to_ascii_uppercase();
        if name.is_empty() || !id.starts_with("PCI\\") {
            continue;
        }
        let vendor = match id.split_once("VEN_").and_then(|(_, rest)| rest.get(..4)) {
            Some("10DE") => GpuVendor::Nvidia,
            Some("1002" | "1022") => GpuVendor::Amd,
            Some("8086") => GpuVendor::Intel,
            _ => vendor_from_name(name),
        };
        let memory = [&adapter.qw_memory_size, &adapter.memory_size]
            .into_iter()
            .find_map(|v| v.as_deref().and_then(number).filter(|n| *n > 0))
            .unwrap_or(0);
        let gpu = GpuInfo {
            name: name.to_string(),
            vendor,
            driver_version: adapter.driver_version.clone().unwrap_or_default(),
            device_id: device_id_from_pnp(&id),
            video_memory_bytes: memory,
        };
        match found
            .iter_mut()
            .find(|g| g.name == gpu.name && g.device_id == gpu.device_id)
        {
            Some(same) if same.video_memory_bytes < gpu.video_memory_bytes => *same = gpu,
            Some(_) => {}
            None => found.push(gpu),
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::{RadeonGeneration, pick_discrete, radeon_generation};

    fn adapter(desc: &str, id: &str, qw: Option<u64>) -> Adapter {
        Adapter {
            driver_desc: Some(desc.into()),
            matching_device_id: Some(id.into()),
            driver_version: Some("32.0.21001.9024".into()),
            qw_memory_size: qw.map(|n| n.to_le_bytes().to_vec()),
            memory_size: None,
        }
    }

    #[test]
    fn a_radeon_beside_an_integrated_part_is_found_with_its_generation() {
        let mut integrated = adapter(
            "AMD Radeon(TM) Graphics",
            r"PCI\VEN_1002&DEV_164E&SUBSYS_7E261462&REV_C6",
            None,
        );
        integrated.memory_size = Some(0x2000_0000u32.to_le_bytes().to_vec());
        let card = adapter(
            "AMD Radeon RX 7900 XTX",
            r"pci\ven_1002&dev_744c&rev_c8",
            Some(24 << 30),
        );
        let found = gpus(&[integrated, card]);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].video_memory_bytes, 0x2000_0000);
        let main = pick_discrete(&found).unwrap();
        assert_eq!(main.name, "AMD Radeon RX 7900 XTX");
        assert_eq!(main.vendor, GpuVendor::Amd);
        assert_eq!(main.device_id, Some(0x744C));
        assert_eq!(main.video_memory_bytes, 24 << 30);
        assert_eq!(main.driver_version, "32.0.21001.9024");
        assert_eq!(radeon_generation(Some(main)), RadeonGeneration::Rdna3);
    }

    #[test]
    fn virtual_adapters_broken_entries_and_repeats_are_left_out() {
        let nvidia = r"PCI\VEN_10DE&DEV_2782";
        let found = gpus(&[
            adapter(
                "Microsoft Remote Display Adapter",
                r"SWD\RemoteDisplay",
                None,
            ),
            adapter("Some Virtual Display", r"ROOT\DISPLAY", None),
            Adapter::default(),
            adapter("", nvidia, None),
            adapter("NVIDIA GeForce RTX 4070 Ti", nvidia, None),
            adapter("NVIDIA GeForce RTX 4070 Ti", nvidia, Some(12 << 30)),
        ]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].vendor, GpuVendor::Nvidia);
        assert_eq!(found[0].video_memory_bytes, 12 << 30);
        assert!(gpus(&[]).is_empty());
    }

    #[test]
    fn only_four_digit_subkeys_are_adapters_and_odd_sizes_are_ignored() {
        assert!(is_adapter_key("0000"));
        assert!(!is_adapter_key("Properties"));
        assert!(!is_adapter_key("Configuration"));
        assert_eq!(number(&[]), None);
        assert_eq!(number(&[1; 9]), None);
        assert_eq!(number(&[0, 0, 0, 0x80]), Some(0x8000_0000));
    }
}
