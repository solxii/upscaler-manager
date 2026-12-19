// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Components/AmdDriverFiles.cs.
//!
//! The two files AMD's driver carries FSR 4 in. Since driver 26.10.1 (FSR 4.1.2) they hold
//! every model: FP8 for RX 9000, INT8 for RX 7000, an INT8 model for RX 6000, and a small
//! INT8 Lite model for integrated graphics. The driver picks the one for the GPU.
//!
//! AMD distributes them only inside its driver package, so this app never downloads them:
//! they are imported from a driver the player already has.

/// Which graphics API an AMD driver file serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AmdDriverApi {
    /// `amdxcffx64.dll`: FSR 4 for DirectX 12 games.
    Dx12,
    /// `amdvkffx64.dll`: FSR 4 for Vulkan games.
    Vulkan,
}

pub const DX12_NAME: &str = "amdxcffx64.dll";
pub const VULKAN_NAME: &str = "amdvkffx64.dll";

/// The function a driver file hands FSR 4 out through, instead of the FidelityFX API.
pub const PROVIDER_EXPORT: &str = "UpdateFfxApiProvider";

pub const NAMES: [&str; 2] = [DX12_NAME, VULKAN_NAME];

/// The API a file serves, by its name, or `None` when it is not one of the two.
pub fn api_of(file_name: &str) -> Option<AmdDriverApi> {
    if file_name.eq_ignore_ascii_case(DX12_NAME) {
        Some(AmdDriverApi::Dx12)
    } else if file_name.eq_ignore_ascii_case(VULKAN_NAME) {
        Some(AmdDriverApi::Vulkan)
    } else {
        None
    }
}

pub fn name_for(api: AmdDriverApi) -> &'static str {
    match api {
        AmdDriverApi::Dx12 => DX12_NAME,
        AmdDriverApi::Vulkan => VULKAN_NAME,
    }
}

pub fn describe(api: AmdDriverApi) -> &'static str {
    match api {
        AmdDriverApi::Dx12 => "DirectX 12",
        AmdDriverApi::Vulkan => "Vulkan",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_told_apart_by_name() {
        assert_eq!(api_of("AMDXCFFX64.DLL"), Some(AmdDriverApi::Dx12));
        assert_eq!(api_of("amdvkffx64.dll"), Some(AmdDriverApi::Vulkan));
        assert_eq!(api_of("nvngx_dlss.dll"), None);
        assert_eq!(name_for(AmdDriverApi::Vulkan), VULKAN_NAME);
        assert_eq!(describe(AmdDriverApi::Dx12), "DirectX 12");
    }
}
