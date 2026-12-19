// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Models/ScanExclusion.cs.

use serde::{Deserialize, Serialize};

/// One entry in the scan exclusion list. A game is excluded when its name equals
/// `name`, its install path contains `path_segment`, or the path matches `path_regex`
/// (all case-insensitive; an empty field is not used).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct ScanExclusion {
    pub name: String,
    pub path_segment: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path_regex: Option<String>,
}
