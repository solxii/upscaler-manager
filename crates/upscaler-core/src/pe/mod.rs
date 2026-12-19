// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Minimal, cross-platform PE header and version-resource reader. Replaces
//! Services/PeFileInspector.cs and Services/PeExports.cs.
//!
//! Pure parsing on `std`: it behaves the same on every OS. Every read is bounds-checked,
//! so truncated or garbage input yields "not a PE" / empty results, never a panic.

pub mod exports;
mod layout;
#[cfg(test)]
pub(crate) mod test_data;
mod version;

use std::fs::File;
use std::io::{self, Cursor, Read, Seek};
use std::path::Path;

pub use version::PeVersionStrings;

use layout::{Coff, len_of, u32_at};

const MACHINE_AMD64: u16 = 0x8664;
const MACHINE_ARM64: u16 = 0xAA64;

/// Result of inspecting a PE (Portable Executable) file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PeFileInfo {
    /// True when the file has valid MZ + PE signatures.
    pub is_valid_pe: bool,
    /// True when the PE machine type is x64 (AMD64) or ARM64.
    pub is_64_bit: bool,
    /// FileVersion from VS_FIXEDFILEINFO ("a.b.c.d"), or `None` when no version resource was found.
    pub file_version: Option<String>,
    /// ProductVersion from VS_FIXEDFILEINFO ("a.b.c.d"), or `None` when none was found.
    pub product_version: Option<String>,
    /// True when the PE security data directory (Authenticode certificate table) is present
    /// and non-empty. Presence only; the signature is NOT cryptographically validated.
    pub has_authenticode_signature: bool,
}

/// Inspects a file. Errors only when the file cannot be opened or read; a file that is
/// not a PE reads as `is_valid_pe == false`.
pub fn inspect(path: &Path) -> io::Result<PeFileInfo> {
    inspect_reader(&mut File::open(path)?)
}

/// As [`inspect`], over bytes already in memory.
pub fn inspect_bytes(bytes: &[u8]) -> PeFileInfo {
    inspect_reader(&mut Cursor::new(bytes)).unwrap_or_default()
}

fn inspect_reader<R: Read + Seek>(r: &mut R) -> io::Result<PeFileInfo> {
    let mut info = PeFileInfo::default();
    let len = len_of(r).ok_or_else(|| io::Error::other("seek failed"))?;
    let Some(coff) = Coff::parse(r, len) else {
        return Ok(info);
    };
    info.is_valid_pe = true;
    info.is_64_bit = coff.machine == MACHINE_AMD64 || coff.machine == MACHINE_ARM64;

    // Security directory (index 4) holds the Authenticode certificate table.
    if coff.optional_size >= 2
        && let Some(pos) = coff.data_directory(r, 4).filter(|p| p + 8 <= len)
        && let (Some(rva), Some(size)) = (u32_at(r, pos), u32_at(r, pos + 4))
    {
        info.has_authenticode_signature = rva != 0 && size != 0;
    }

    // Rather than walking the .rsrc tree, scan for the VS_FIXEDFILEINFO signature.
    (info.file_version, info.product_version) = version::scan_for_fixed_file_info(r)?;
    Ok(info)
}

/// The version resource's name strings, read from the resource section alone so it stays
/// cheap enough to run over every DLL in a game folder. Both are `None` when the file is
/// not a PE, cannot be read, or carries no such string.
pub fn read_version_strings(path: &Path) -> PeVersionStrings {
    match File::open(path) {
        Ok(mut f) => version::read_version_strings(&mut f),
        Err(_) => PeVersionStrings::default(),
    }
}

/// As [`read_version_strings`], over bytes already in memory.
pub fn read_version_strings_bytes(bytes: &[u8]) -> PeVersionStrings {
    version::read_version_strings(&mut Cursor::new(bytes))
}

#[cfg(test)]
mod tests;
