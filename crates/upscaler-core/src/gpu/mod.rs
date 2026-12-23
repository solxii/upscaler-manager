// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! GPU detection. Replaces Services/IGpuDetectionService.cs, GpuModels.cs,
//! LinuxGpuDetectionService.cs and WindowsGpuDetectionService.cs.

mod radeon;
// Used on Windows; built everywhere so that it is tested everywhere.
#[cfg(any(windows, test))]
mod registry;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

pub use radeon::{RadeonGeneration, describe, radeon_generation};

#[cfg(target_os = "linux")]
pub use linux::LinuxGpuDetector;
#[cfg(windows)]
pub use windows::WindowsGpuDetector;

/// GPU vendor types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum GpuVendor {
    #[default]
    Unknown,
    Nvidia,
    Amd,
    Intel,
}

/// Information about a detected GPU.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GpuInfo {
    pub name: String,
    pub vendor: GpuVendor,
    pub driver_version: String,
    /// The PCI device ID (e.g. 0x744C), when the platform reports one.
    pub device_id: Option<u32>,
    pub video_memory_bytes: u64,
}

impl GpuInfo {
    /// VRAM as "8.0 GB".
    pub fn video_memory_gb(&self) -> String {
        format!(
            "{:.1} GB",
            self.video_memory_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
        )
    }
}

/// Anything that can list the machine's GPUs. The selection helpers are shared.
pub trait GpuDetection {
    fn detect_gpus(&self) -> Vec<GpuInfo>;

    fn primary_gpu(&self) -> Option<GpuInfo> {
        self.detect_gpus().into_iter().next()
    }

    fn discrete_gpu(&self) -> Option<GpuInfo> {
        pick_discrete(&self.detect_gpus()).cloned()
    }

    fn has_gpu(&self, vendor: GpuVendor) -> bool {
        self.detect_gpus().iter().any(|g| g.vendor == vendor)
    }

    fn gpu_description(&self) -> String {
        describe_gpus(&self.detect_gpus())
    }
}

/// The detector for the current platform, or `None` where there is none.
pub fn platform_detector() -> Option<Box<dyn GpuDetection>> {
    #[cfg(target_os = "linux")]
    return Some(Box::new(LinuxGpuDetector::default()));
    #[cfg(windows)]
    return Some(Box::new(WindowsGpuDetector));
    #[cfg(not(any(target_os = "linux", windows)))]
    return None;
}

/// Cards with more than 2 GB of VRAM count as discrete.
const DISCRETE_MIN_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// The most powerful discrete GPU: NVIDIA, then AMD, then the first one with enough
/// VRAM; with none of those, the first GPU at all.
pub fn pick_discrete(gpus: &[GpuInfo]) -> Option<&GpuInfo> {
    let discrete: Vec<&GpuInfo> = gpus
        .iter()
        .filter(|g| g.video_memory_bytes > DISCRETE_MIN_BYTES)
        .collect();
    if discrete.is_empty() {
        return gpus.first();
    }
    [GpuVendor::Nvidia, GpuVendor::Amd]
        .into_iter()
        .find_map(|v| discrete.iter().copied().find(|g| g.vendor == v))
        .or_else(|| discrete.first().copied())
}

/// A user-friendly description of the GPU setup.
pub fn describe_gpus(gpus: &[GpuInfo]) -> String {
    match gpus {
        [] => "No GPU detected".to_string(),
        [one] => format!("{} {}", vendor_icon(one.vendor), one.name),
        _ => match pick_discrete(gpus) {
            Some(d) => format!(
                "{} {} (+{} more)",
                vendor_icon(d.vendor),
                d.name,
                gpus.len() - 1
            ),
            None => format!("{} GPUs detected", gpus.len()),
        },
    }
}

fn vendor_icon(vendor: GpuVendor) -> &'static str {
    match vendor {
        GpuVendor::Nvidia => "\u{1F7E2}",
        GpuVendor::Amd => "\u{1F534}",
        GpuVendor::Intel => "\u{1F535}",
        GpuVendor::Unknown => "\u{26AA}",
    }
}

/// Detects the vendor from a GPU's display name (the Windows path; also used for tests).
pub fn vendor_from_name(name: &str) -> GpuVendor {
    let n = name.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if any(&["nvidia", "geforce", "quadro", "tesla", "rtx", "gtx"]) {
        GpuVendor::Nvidia
    } else if any(&["amd", "radeon", "rx ", "vega", "navi"]) {
        GpuVendor::Amd
    } else if any(&["intel", "iris", "uhd graphics", "hd graphics", "arc"]) {
        GpuVendor::Intel
    } else {
        GpuVendor::Unknown
    }
}

/// Pulls the PCI device ID out of a Windows PNP id like `PCI\VEN_1002&DEV_744C&...`.
pub fn device_id_from_pnp(pnp: &str) -> Option<u32> {
    let at = pnp.find("DEV_")?;
    let hex = pnp.get(at + 4..at + 8)?;
    u32::from_str_radix(hex, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu(name: &str, vendor: GpuVendor, gb: u64) -> GpuInfo {
        GpuInfo {
            name: name.into(),
            vendor,
            video_memory_bytes: gb * 1024 * 1024 * 1024,
            ..Default::default()
        }
    }

    #[test]
    fn discrete_prefers_nvidia_then_amd_and_ignores_small_cards() {
        let igpu = gpu("iGPU", GpuVendor::Intel, 1);
        let amd = gpu("AMD", GpuVendor::Amd, 16);
        let nv = gpu("NV", GpuVendor::Nvidia, 8);
        let all = [igpu.clone(), amd.clone(), nv.clone()];
        assert_eq!(pick_discrete(&all), Some(&nv));
        assert_eq!(pick_discrete(&[igpu.clone(), amd.clone()]), Some(&amd));
        // Nothing over 2 GB: the first GPU.
        assert_eq!(pick_discrete(std::slice::from_ref(&igpu)), Some(&igpu));
        assert_eq!(pick_discrete(&[]), None);
        // Exactly 2 GB is not discrete.
        let two = gpu("two", GpuVendor::Nvidia, 2);
        let intel = gpu("i", GpuVendor::Intel, 4);
        assert_eq!(pick_discrete(&[two, intel.clone()]), Some(&intel));
    }

    #[test]
    fn description_matches_the_old_wording() {
        assert_eq!(describe_gpus(&[]), "No GPU detected");
        let amd = gpu("Radeon", GpuVendor::Amd, 16);
        assert_eq!(
            describe_gpus(std::slice::from_ref(&amd)),
            "\u{1F534} Radeon"
        );
        let igpu = gpu("iGPU", GpuVendor::Intel, 1);
        assert_eq!(describe_gpus(&[igpu, amd]), "\u{1F534} Radeon (+1 more)");
    }

    #[test]
    fn video_memory_formats_in_gb() {
        assert_eq!(gpu("x", GpuVendor::Amd, 8).video_memory_gb(), "8.0 GB");
    }

    #[test]
    fn vendor_from_windows_names() {
        assert_eq!(
            vendor_from_name("NVIDIA GeForce RTX 4070"),
            GpuVendor::Nvidia
        );
        assert_eq!(vendor_from_name("AMD Radeon RX 7800 XT"), GpuVendor::Amd);
        assert_eq!(vendor_from_name("Intel(R) Arc(TM) A770"), GpuVendor::Intel);
        assert_eq!(
            vendor_from_name("Microsoft Basic Display"),
            GpuVendor::Unknown
        );
        assert_eq!(vendor_from_name(""), GpuVendor::Unknown);
    }

    #[test]
    fn device_id_from_pnp_string() {
        assert_eq!(
            device_id_from_pnp("PCI\\VEN_1002&DEV_744C&SUBSYS_1"),
            Some(0x744C)
        );
        assert_eq!(device_id_from_pnp("ROOT\\BASIC"), None);
        assert_eq!(device_id_from_pnp("PCI\\DEV_ZZZZ"), None);
    }
}
