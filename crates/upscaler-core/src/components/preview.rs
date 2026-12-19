// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Components/InstallPreview.cs.

use super::definition::ComponentDefinition;
use crate::ini::IniKeyChange;

/// One component's contribution to an install preview.
#[derive(Debug, Clone)]
pub struct PreviewComponent {
    /// The component definition.
    pub component: &'static ComponentDefinition,
    /// The concrete file names it will write (injection DLL resolved).
    pub files: Vec<String>,
}

/// The transparent "what will happen" account shown before any install: every file that
/// will be written and every OptiScaler.ini key that will change, so a user can verify or
/// reproduce the change by hand. Nothing here is a black box.
#[derive(Debug, Clone, Default)]
pub struct InstallPreview {
    /// Per-component breakdown.
    pub components: Vec<PreviewComponent>,
    /// All distinct files that will be written, next to the game exe.
    pub files: Vec<String>,
    /// All distinct OptiScaler.ini keys that will be set.
    pub ini_keys: Vec<IniKeyChange>,
    /// Human-readable warnings for any mutually-exclusive components requested together
    /// (empty in the normal case).
    pub conflicts: Vec<String>,
}
