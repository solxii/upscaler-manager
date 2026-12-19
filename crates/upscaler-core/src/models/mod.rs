// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Data models shared by the whole core. Replaces src/UpscalerManager.Core/Models/*.cs,
//! including `OptimizerContext` (the serializer options, see [`json`]).

pub mod app_configuration;
pub mod datetime;
pub mod game;
pub mod installation_manifest;
pub mod json;
pub mod optiscaler_profile;
pub mod scan_exclusion;
pub mod serde_util;
pub mod swap_manifest;
pub mod tech_chip;
pub mod version_label;
pub mod version_order;

pub use app_configuration::*;
pub use datetime::IsoDateTime;
pub use game::{ComponentSource, DetectedComponent, Game, GamePlatform, LaunchInfo, TechRole};
pub use installation_manifest::{InstallationManifest, KeyFileSnapshot, ManifestFileRecord};
pub use optiscaler_profile::OptiScalerProfile;
pub use scan_exclusion::ScanExclusion;
pub use swap_manifest::*;
pub use tech_chip::{TechChip, TechVendor};
