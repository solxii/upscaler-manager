// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Models/OptiScalerProfile.cs.
//!
//! `IniSettings` uses ordered maps (sorted keys); the C# dictionary keeps insertion
//! order, which JSON readers do not depend on.

use super::datetime::IsoDateTime;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct OptiScalerProfile {
    pub name: String,
    pub description: String,
    pub is_built_in: bool,
    pub created_by: String,
    /// `DateTime.Now` in C#; written here as UTC (no local-offset lookup in std).
    pub created_date: IsoDateTime,
    pub ini_settings: BTreeMap<String, BTreeMap<String, String>>,
}

impl OptiScalerProfile {
    pub const BUILT_IN_DEFAULT_NAME: &'static str = "OptiScaler Standard";

    /// The built-in default profile.
    pub fn create_default() -> Self {
        Self {
            name: Self::BUILT_IN_DEFAULT_NAME.to_string(),
            description: "Uses OptiScaler's standard configuration (no custom INI)".to_string(),
            is_built_in: true,
            created_by: "System".to_string(),
            created_date: IsoDateTime::utc_now(),
            ini_settings: BTreeMap::new(),
        }
    }
}

impl Default for OptiScalerProfile {
    fn default() -> Self {
        Self {
            name: Self::BUILT_IN_DEFAULT_NAME.to_string(),
            description: String::new(),
            is_built_in: false,
            created_by: "User".to_string(),
            created_date: IsoDateTime::utc_now(),
            ini_settings: BTreeMap::new(),
        }
    }
}
