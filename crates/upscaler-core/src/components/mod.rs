// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The component catalogue: what can be installed, what each file next to a game is,
//! and the FSR 4 / FidelityFX rules. Replaces src/UpscalerManager.Core/Components/*.cs
//! (all but DllRepository, IniKeyChange and the I/O of Fsr4Swap),
//! Services/FidelityFxFiles.cs and the pure parts of Services/Fsr4ShaderOverrides.cs.
//!
//! Everything here is data tables plus small pure functions. Nothing touches the network;
//! the few functions that read disk (`fidelityfx_files`, `provider_scanner`) read PE
//! headers or one library's provider table, never whole-file hashes.

pub mod amd_driver_files;
pub mod catalog;
pub mod channels;
pub mod definition;
pub mod detected;
pub mod extras_builds;
pub mod fidelityfx_files;
pub mod fidelityfx_layout;
pub mod fidelityfx_version;
pub mod fsr4;
pub mod fsr4_shader_overrides;
pub mod fsr4_swap;
pub mod omniloader;
pub mod preview;
pub mod provider_scanner;
pub mod registry;
pub mod spoof;
pub mod swappable;
pub mod upscaler_choice;
pub mod version_gate;
pub(crate) mod walk;

pub use amd_driver_files::AmdDriverApi;
pub use catalog::TechDefinition;
pub use definition::{ComponentDefinition, ComponentIds};
pub use detected::DetectedComponentExt;
pub use fidelityfx_layout::FidelityFxRole;
pub use fsr4::{Fsr4Backend, Fsr4ForceKey, Fsr4IniSchema, Fsr4ModelChoice, Fsr4Options};
pub use fsr4_shader_overrides::FasterFsr4Kind;
pub use preview::{InstallPreview, PreviewComponent};
pub use spoof::SpoofMethod;
pub use upscaler_choice::{UpscalerApi, UpscalerCodes, UpscalerSelection};
