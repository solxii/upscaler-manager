// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The computed members of Models/DetectedComponent.cs, which the foundation models leave
//! out of the stored shape: `VersionText` and `FidelityFxRole`. They are derived from the
//! stored fields every time, so the JSON stays what the C# app reads and writes.

use super::fidelityfx_layout::{self, FidelityFxRole};
use crate::models::DetectedComponent;

/// The computed members of a [`DetectedComponent`].
pub trait DetectedComponentExt {
    /// The version as it should be shown, labelled by what the file actually is - an SDK 2
    /// loader's 2.3.0 is an SDK version, not an FSR version, and the two sit side by side
    /// in the same game.
    fn version_text(&self) -> String;

    /// Which part of AMD's FidelityFX runtime this is, if any.
    fn fidelity_fx_role(&self) -> FidelityFxRole;
}

impl DetectedComponentExt for DetectedComponent {
    fn version_text(&self) -> String {
        fidelityfx_layout::describe(
            &self.file_name,
            self.version.as_deref(),
            self.fsr_version.as_deref(),
        )
    }

    fn fidelity_fx_role(&self) -> FidelityFxRole {
        fidelityfx_layout::identify(
            &self.file_name,
            self.version.as_deref(),
            self.fsr_version.as_deref(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn component(file: &str, version: Option<&str>, fsr: Option<&str>) -> DetectedComponent {
        DetectedComponent {
            file_name: file.into(),
            version: version.map(Into::into),
            fsr_version: fsr.map(Into::into),
            ..Default::default()
        }
    }

    #[test]
    fn a_monolith_reads_as_its_fsr_version() {
        let c = component(
            "amd_fidelityfx_dx12.dll",
            Some("1.0.1.38338"),
            Some("3.1.2"),
        );
        assert_eq!(c.version_text(), "FSR 3.1.2  (1.0.1.38338)");
        assert_eq!(c.fidelity_fx_role(), FidelityFxRole::Monolith);
    }

    #[test]
    fn other_files_read_as_their_plain_version() {
        let c = component("nvngx_dlss.dll", Some("310.2.1.0"), None);
        assert_eq!(c.version_text(), "310.2.1.0");
        assert_eq!(c.fidelity_fx_role(), FidelityFxRole::NotFidelityFx);
    }
}
