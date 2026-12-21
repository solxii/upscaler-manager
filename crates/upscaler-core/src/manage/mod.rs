// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Component management. Replaces Services/ComponentManagementService.cs (and its
//! `.Fsr4Overrides.cs` part), Services/DllLibraryService.cs and
//! Services/AmdDriverLibrary.cs.
//!
//! # What lives here
//!
//! | Rust | C# | What |
//! |---|---|---|
//! | [`ComponentManager`] (`service.rs`, `download.rs`) | ComponentManagementService | release lists + caches, the update check and its cooldown, downloads into the cache |
//! | [`load_configuration`] (`config_load.rs`) | `LoadConfiguration` | which config the app starts with |
//! | [`releases`], [`listing`] | the `*ReleasesCache` code | cache files and merge rules |
//! | [`extract`] | `ExtractArchive`, `ExtractExtrasRelease`, ... | unpacking into the cache |
//! | [`fsr4_overrides`] | ComponentManagementService.Fsr4Overrides | faster FSR 4.1.1 builds |
//! | [`DllLibrary`] (`dll_library.rs`) | DllLibraryService | the swap library (harvested / imported DLLs) |
//! | [`CustomDllStore`] (`custom_dlls.rs`) | the custom-DLL part of ComponentManagementService | imported DLLs overlaid on installs, the FSR SDK scan |
//! | [`AmdDriverLibrary`] (`amd_driver_library.rs`) | AmdDriverLibrary | AMD driver files, import only |
//!
//! # The API the install service and the UI call
//!
//! ```ignore
//! let config = manage::load_default_configuration();
//! let http = HttpClient::new(Some(&config.network));
//! let mut components = ComponentManager::new(config, http);
//! let cancel = CancelToken::new();
//!
//! // Lists. Honours `check_component_releases`; `force` is "the player asked".
//! components.check_for_updates(false, &cancel)?;
//! let versions = components.optiscaler_available_versions();
//!
//! // Downloads. Each returns what the install copies from, already unpacked; a version
//! // already cached is returned without any network use.
//! let folder = components.ensure_optiscaler("0.9.4", Some(&mut |pct| ui.set(pct)), &cancel)?;
//! let int8   = components.ensure_extras_dll("4.0.2d", None, &cancel)?;   // the INT8 DLL
//! let fake   = components.ensure_fakenvapi("1.3.4", None, &cancel)?;     // folder
//! let asi    = components.ensure_optipatcher("rolling", None, &cancel)?; // OptiPatcher.asi
//! ```
//!
//! * Progress is bytes done and bytes expected (`Transfer`, with `percent()`), through
//!   `Option<&mut dyn FnMut(Transfer)>`.
//! * Cancelling a [`CancelToken`] stops a listing or download between chunks and between
//!   retries; the error answers [`ManageError::is_cancelled`]. A GitHub rate limit answers
//!   [`ManageError::is_rate_limited`] and is the one listing failure `check_for_updates`
//!   returns (so the UI can warn); other listing failures keep the cached lists and are in
//!   `last_error()`.
//! * A version nobody can supply is a [`crate::net::VersionUnavailable`].
//! * Bring-your-own files go through [`DllLibrary`], [`CustomDllStore`] and
//!   [`AmdDriverLibrary`]; they take plain paths and return structured results.
//!
//! # Network and the switches
//!
//! GitHub is the only host used here (api.github.com for lists and tag lookups, the
//! release asset hosts it points to for the files); it is listed in `docs/network.md`.
//! The listing calls - OptiScaler, fakenvapi, Extras, OptiPatcher, NukemFG and the FSR 4
//! overrides - are skipped when `check_component_releases` is off, and the lists are served
//! from the caches (`optiscaler_releases_cache.json`, `extras_cache.json`,
//! `optipatcher_cache.json`, `fakenvapi_cache.json`, `fsr4_overrides_releases.json`) until
//! the player asks (`force`). Downloads are always something the player asked for. AMD's
//! driver files (amdxcffx64.dll, amdvkffx64.dll) are never downloaded: they are imported
//! from files the player provides.
//!
//! # Differences from the C# service
//!
//! * No process-wide shared config or caches: the owner of the [`ComponentManager`] keeps
//!   them, and wraps it in a lock if several threads need it. `ensure_*` take `&mut self`.
//! * The check's listing calls run one after the other, and a failed stable/beta listing
//!   ends the check there instead of firing the rest and discarding them.
//! * The cooldown time is stored as UTC (`2026-...Z`); a value written by the C# app in local
//!   time without an offset is read as UTC, which can shift the cooldown by the time-zone
//!   offset once.
//! * Version sets (`is_beta`, `is_nightly`) are matched case-insensitively.
//! * A failed NukemFG lookup keeps the last known version instead of clearing it.
//! * AMD driver files are stored under their canonical lower-case names.

pub mod amd_driver_library;
pub mod config_load;
pub mod custom_dlls;
pub mod dll_library;
pub mod download;
pub mod error;
pub mod extract;
pub mod fsr4_overrides;
pub mod listing;
pub mod releases;
pub mod service;

pub use amd_driver_library::{AmdDriverFile, AmdDriverImport, AmdDriverLibrary};
pub use config_load::{
    default_template_candidates, load_configuration, load_default_configuration,
};
pub use custom_dlls::{
    CUSTOM_FSR_SDK_DLL_NAME, CUSTOM_FSR4_DLL_NAME, CustomDllStore, FSR_SDK_DLL_NAMES, FsrSdkScan,
};
pub use dll_library::{DllLibrary, DllOrigin, HarvestableDll, LibraryDll};
pub use error::{ManageError, Result};
pub use fsr4_overrides::{Fsr4Release, ReleaseAsset};
pub use service::{
    ComponentManager, ManualComponentProvider, ManualComponentRequest, NullManualProvider, Progress,
};

#[cfg(test)]
mod tests;
