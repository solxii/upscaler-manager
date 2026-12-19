// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Components/ComponentDefinition.cs.

use crate::ini::IniKeyChange;

/// Stable identifiers for the components the Manager can install.
pub struct ComponentIds;

impl ComponentIds {
    pub const OPTISCALER: &'static str = "optiscaler";
    pub const FAKENVAPI: &'static str = "fakenvapi";
    pub const NUKEM_FG: &'static str = "nukem-fg";
    pub const OPTI_PATCHER: &'static str = "optipatcher";
    /// FSR 4.x INT8 community upscaler build from the OptiScaler "Extras" repo.
    pub const FSR4_EXTRAS: &'static str = "fsr4-extras";
    /// User-supplied custom DLLs overlaid on top of the OptiScaler install.
    pub const CUSTOM_MERGED: &'static str = "custom-merged";
    /// Faster FSR 4.1.1 builds from the FSR 4 shader overrides project.
    pub const FSR4_SHADER_OVERRIDES: &'static str = "fsr4-shader-overrides";
    /// The omniloader: several FSR upscaler builds behind one, switchable in-game.
    pub const OMNILOADER: &'static str = "omniloader";
}

/// The file name in a target list that stands for the chosen injection DLL.
pub const INJECTION_PLACEHOLDER: &str = "{injection}";

/// `(section, key, value)` of an ini key, as a static table row.
pub type IniKeySpec = (&'static str, &'static str, &'static str);

/// Declarative description of an installable component: the mutual-exclusion rules and
/// the "what will happen" preview are both derived from these records rather than from
/// per-screen conditionals.
#[derive(Debug)]
pub struct ComponentDefinition {
    /// Stable id (see [`ComponentIds`]).
    pub id: &'static str,
    /// Short human-readable name shown in the UI.
    pub display_name: &'static str,
    /// One-line explanation used for tooltips and the preview.
    pub description: &'static str,
    /// Files written next to the game executable when this component installs. Two
    /// components that list the same file are mutually exclusive - that is how the
    /// registry derives the FSR4-INT8-vs-custom-SDK conflict without any per-screen glue.
    pub target_files: &'static [&'static str],
    /// OptiScaler.ini keys this component sets on install.
    pub ini_keys: &'static [IniKeySpec],
    /// Component ids that must already be present for this one to work.
    pub requires: &'static [&'static str],
    /// Component ids explicitly incompatible with this one, beyond any implied by shared
    /// `target_files`.
    pub conflicts: &'static [&'static str],
    /// True for components the user must supply from a local file they already possess
    /// (never downloaded or bundled).
    pub is_bring_your_own: bool,
}

impl ComponentDefinition {
    /// The ini keys as the [`IniKeyChange`]s the preview and install work with.
    pub fn ini_key_changes(&self) -> Vec<IniKeyChange> {
        self.ini_keys
            .iter()
            .map(|(s, k, v)| IniKeyChange::new(s, k, v))
            .collect()
    }
}
