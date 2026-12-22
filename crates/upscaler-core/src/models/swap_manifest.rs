// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Models/SwapManifest.cs: DLL-swap and FSR 4 swap records, and the library
//! entry metadata.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Where one held library build came from. Written beside the DLL.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct LibraryEntryMeta {
    pub version: String,
    pub origin: String,
    pub source_label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    pub added_utc: String,
}

/// One place a swapped DLL was written, and what it takes to put that one back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct SwappedCopy {
    /// The directory this copy lives in.
    pub directory: String,
    /// Hash of the file as installed here, checked before reverting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_sha256: Option<String>,
    /// While a write is under way or after one stopped: the builds this app may have left
    /// here. Anything else there is not this app's.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pending_sha256: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_sha256: Option<String>,
    /// False when there was no file here before; reverting then deletes.
    pub existed_before: bool,
    /// Where this copy's original sits in the per-game backup store.
    pub backup_relative: String,
}

impl Default for SwappedCopy {
    fn default() -> Self {
        Self {
            directory: String::new(),
            installed_sha256: None,
            pending_sha256: Vec::new(),
            original_version: None,
            original_sha256: None,
            existed_before: true,
            backup_relative: String::new(),
        }
    }
}

/// One DLL this app replaced in a game, and what it takes to put it back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct SwappedFile {
    /// The DLL's name: its path relative to the directory it lives in.
    pub file_name: String,
    /// The directory it was installed into (not always the game's root).
    pub installed_in_directory: String,
    pub installed_version: String,
    /// Where the installed build came from, e.g. "from Cyberpunk 2077".
    pub source_label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_sha256: Option<String>,
    pub existed_before: bool,
    pub swapped_at_utc: String,
    /// Every place this DLL was written. The single-directory fields above predate
    /// this and are still read and written (see `normalize` / `mirror_first_copy`).
    pub copies: Vec<SwappedCopy>,
}

impl Default for SwappedFile {
    fn default() -> Self {
        Self {
            file_name: String::new(),
            installed_in_directory: String::new(),
            installed_version: String::new(),
            source_label: String::new(),
            installed_sha256: None,
            original_version: None,
            original_sha256: None,
            existed_before: true,
            swapped_at_utc: String::new(),
            copies: Vec::new(),
        }
    }
}

impl SwappedFile {
    /// The pre-multi-copy backup path: `swaps/<filename>` (platform separator, like
    /// `Path.Combine`; a rooted file name wins). Where an existing user's original
    /// DLL is stored, so it must not drift.
    pub fn legacy_backup_relative(&self) -> String {
        if Path::new(&self.file_name).is_absolute() {
            return self.file_name.clone();
        }
        Path::new("swaps")
            .join(&self.file_name)
            .to_string_lossy()
            .into_owned()
    }

    /// Fills `copies` from the single-directory fields when a record predates them.
    pub fn normalize(&mut self) {
        if !self.copies.is_empty() || self.installed_in_directory.is_empty() {
            return;
        }
        let copy = SwappedCopy {
            directory: self.installed_in_directory.clone(),
            installed_sha256: self.installed_sha256.clone(),
            pending_sha256: Vec::new(),
            original_version: self.original_version.clone(),
            original_sha256: self.original_sha256.clone(),
            existed_before: self.existed_before,
            backup_relative: self.legacy_backup_relative(),
        };
        self.copies.push(copy);
    }

    /// Mirrors the first copy back onto the single-directory fields, so a version that
    /// predates `copies` can still revert.
    pub fn mirror_first_copy(&mut self) {
        let Some(first) = self.copies.first() else {
            return;
        };
        self.installed_in_directory = first.directory.clone();
        self.installed_sha256 = first.installed_sha256.clone();
        self.original_version = first.original_version.clone();
        self.original_sha256 = first.original_sha256.clone();
        self.existed_before = first.existed_before;
    }
}

/// What this app has swapped in one game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct SwapManifest {
    pub manifest_version: i32,
    pub game_name: String,
    pub files: Vec<SwappedFile>,
}

impl Default for SwapManifest {
    fn default() -> Self {
        Self {
            manifest_version: 1,
            game_name: String::new(),
            files: Vec::new(),
        }
    }
}

/// One file the FSR 4 set wrote into a game, and what it takes to put it back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Fsr4SwapFile {
    pub directory: String,
    /// The name it was written under, which is the name the game loads.
    pub file_name: String,
    /// "loader", "upscaler" or "frame generation".
    pub kind: String,
    pub existed_before: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_sha256: Option<String>,
    pub backup_relative: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_sha256: Option<String>,
}

impl Default for Fsr4SwapFile {
    fn default() -> Self {
        Self {
            directory: String::new(),
            file_name: String::new(),
            kind: String::new(),
            existed_before: true,
            original_version: None,
            original_sha256: None,
            backup_relative: String::new(),
            installed_sha256: None,
        }
    }
}

/// The FSR 4 set this app wrote into one game, recorded and reverted as one unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Fsr4SwapManifest {
    pub manifest_version: i32,
    pub game_name: String,
    pub build_label: String,
    /// The upscaler's version, e.g. "4.1.1.2740".
    pub build_version: String,
    /// True when the game's own frame generation was left without a module to run on.
    pub loses_frame_generation: bool,
    pub applied_at_utc: String,
    pub files: Vec<Fsr4SwapFile>,
}

impl Default for Fsr4SwapManifest {
    fn default() -> Self {
        Self {
            manifest_version: 1,
            game_name: String::new(),
            build_label: String::new(),
            build_version: String::new(),
            loses_frame_generation: false,
            applied_at_utc: String::new(),
            files: Vec::new(),
        }
    }
}
