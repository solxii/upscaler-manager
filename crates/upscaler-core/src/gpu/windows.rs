// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Windows GPU detection. Replaces Services/WindowsGpuDetectionService.cs.
//!
//! TODO: not ported yet. The C# version queries WMI `Win32_VideoController` (Name,
//! DriverVersion, PNPDeviceID, AdapterRAM) and reads
//! `HKLM\SYSTEM\CurrentControlSet\Control\Video\*\000*\HardwareInformation.qwMemorySize`
//! because AdapterRAM caps at ~4 GB, taking the larger of the two. Doing that needs
//! either a WMI/registry crate or hand-written COM, which is a dependency decision for the
//! coordinator (DXGI `IDXGIAdapter1::GetDesc1` would give name, vendor id, device id and
//! 64-bit VRAM in one call and is the likely replacement). The pure helpers it needs,
//! [`vendor_from_name`](super::vendor_from_name) and
//! [`device_id_from_pnp`](super::device_id_from_pnp), are already in place and tested.

use super::{GpuDetection, GpuInfo};

/// Placeholder until the Windows backend lands; reports no GPUs.
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsGpuDetector;

impl GpuDetection for WindowsGpuDetector {
    fn detect_gpus(&self) -> Vec<GpuInfo> {
        crate::log!("[GPU] Windows GPU detection is not implemented in the Rust port yet");
        Vec::new()
    }
}
