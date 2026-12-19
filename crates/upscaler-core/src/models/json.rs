// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Models/OptimizerContext.cs: the System.Text.Json options every on-disk
//! file is written with. `WriteIndented`, null properties omitted, PascalCase names,
//! enums as numbers, NaN as the literal "NaN".
//!
//! Differences that do not matter to a reader: non-ASCII text is written as UTF-8
//! rather than `\uXXXX` escapes, and floats like 1200 are written as `1200.0`.

use serde::{Serialize, de::DeserializeOwned};

/// Parses JSON the way `File.ReadAllText` + `JsonSerializer.Deserialize` would: a UTF-8
/// byte-order mark is ignored and unknown properties are skipped.
pub fn from_str<T: DeserializeOwned>(text: &str) -> Result<T, serde_json::Error> {
    serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(text))
}

/// Same as [`from_str`] for raw file bytes.
pub fn from_slice<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, serde_json::Error> {
    serde_json::from_slice(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(bytes))
}

/// Indented JSON, two spaces per level.
pub fn to_string<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(value)
}
