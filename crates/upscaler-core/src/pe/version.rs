// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Version-resource reading: the VS_FIXEDFILEINFO scan and the name strings.

use std::io::{self, Read, Seek, SeekFrom};

use super::layout::{Coff, len_of, read_at, u16_at, u32_at};

const VS_FIXED_FILE_INFO_SIGNATURE: u32 = 0xFEEF_04BD;
const CHUNK: usize = 1 << 20;
const OVERLAP: usize = 64;

/// `a.b.c.d` from a high/low DWORD pair.
fn dotted(ms: u32, ls: u32) -> String {
    format!("{}.{}.{}.{}", ms >> 16, ms & 0xFFFF, ls >> 16, ls & 0xFFFF)
}

fn dword(buf: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([buf[at], buf[at + 1], buf[at + 2], buf[at + 3]])
}

/// Scans the whole file for a VS_FIXEDFILEINFO block (DWORD-aligned, struct version 1.0)
/// and returns its (file version, product version).
pub(super) fn scan_for_fixed_file_info<R: Read + Seek>(
    r: &mut R,
) -> io::Result<(Option<String>, Option<String>)> {
    let mut buf = vec![0u8; CHUNK + OVERLAP];
    r.seek(SeekFrom::Start(0))?;
    let mut carried = 0;
    loop {
        // Fill the chunk completely unless the file ends.
        let mut read = 0;
        while read < CHUNK {
            match r.read(&mut buf[carried + read..carried + CHUNK]) {
                Ok(0) => break,
                Ok(n) => read += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        if read == 0 {
            break;
        }
        let available = carried + read;
        let mut i = 0;
        // Signature plus five more DWORDs (dwStrucVersion .. dwProductVersionLS).
        while i + 24 <= available {
            if dword(&buf, i) == VS_FIXED_FILE_INFO_SIGNATURE
                && dword(&buf, i + 4) & 0xFFFF_0000 == 0x0001_0000
            {
                return Ok((
                    Some(dotted(dword(&buf, i + 8), dword(&buf, i + 12))),
                    Some(dotted(dword(&buf, i + 16), dword(&buf, i + 20))),
                ));
            }
            i += 4;
        }
        if read < CHUNK {
            break;
        }
        buf.copy_within(available - OVERLAP..available, 0);
        carried = OVERLAP;
    }
    Ok((None, None))
}

/// The name strings of a version resource.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PeVersionStrings {
    /// The name the DLL was built as, which a rename does not change.
    pub original_filename: Option<String>,
    /// What the DLL says it is.
    pub file_description: Option<String>,
}

pub(super) fn read_version_strings<R: Read + Seek>(r: &mut R) -> PeVersionStrings {
    version_strings(r).unwrap_or_default()
}

fn version_strings<R: Read + Seek>(r: &mut R) -> Option<PeVersionStrings> {
    let len = len_of(r)?;
    let coff = Coff::parse(r, len)?;
    // Data directory 2 is the resource table.
    let dir_pos = coff.data_directory(r, 2)?;
    let resource_rva = u64::from(u32_at(r, dir_pos)?);
    if resource_rva == 0 {
        return None;
    }

    for i in 0..coff.section_count {
        let s = coff.section(r, i)?;
        if !s.contains(resource_rva) {
            continue;
        }
        // Icons make a resource section big, so the version block is found by walking
        // the tree (type 16, first name, first language) rather than reading the section.
        let root = s.raw + (resource_rva - s.va);

        let (type_off, type_is_dir) = first_entry(r, root, 0, Some(16))?;
        if !type_is_dir {
            return None;
        }
        let (name_off, name_is_dir) = first_entry(r, root, type_off, None)?;
        if !name_is_dir {
            return None;
        }
        let (leaf_off, leaf_is_dir) = first_entry(r, root, name_off, None)?;
        if leaf_is_dir {
            return None;
        }

        let data_rva = u64::from(u32_at(r, root + leaf_off)?);
        let size = u64::from(u32_at(r, root + leaf_off + 4)?);
        if data_rva < s.va || size == 0 || size > 1 << 16 {
            return None;
        }
        let mut bytes = vec![0u8; size as usize];
        read_at(r, s.raw + (data_rva - s.va), &mut bytes)?;
        return Some(PeVersionStrings {
            original_filename: string_value(&bytes, "OriginalFilename"),
            file_description: string_value(&bytes, "FileDescription"),
        });
    }
    None
}

/// An entry of a resource directory at `root + directory`: the first one when `id` is
/// `None`, else the ID entry with that key. Returns (target offset, is a subdirectory).
fn first_entry<R: Read + Seek>(
    r: &mut R,
    root: u64,
    directory: u64,
    id: Option<u32>,
) -> Option<(u64, bool)> {
    let named = u64::from(u16_at(r, root + directory + 12)?);
    let ids = u64::from(u16_at(r, root + directory + 14)?);
    let mut n = 0;
    while n < named + ids && n < 64 {
        let at = root + directory + 16 + 8 * n;
        let key = u32_at(r, at)?;
        let target = u32_at(r, at + 4)?;
        let hit = match id {
            None => n == 0,
            Some(want) => n >= named && key == want,
        };
        if hit {
            return Some((u64::from(target & 0x7FFF_FFFF), target & 0x8000_0000 != 0));
        }
        n += 1;
    }
    None
}

/// The value of a version-resource string. Key and value are both UTF-16 with padding
/// between them, which is skipped rather than computed.
fn string_value(resource: &[u8], key: &str) -> Option<String> {
    let needle: Vec<u8> = key.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let at = resource
        .windows(needle.len())
        .position(|w| w == needle.as_slice())?;

    let zero_at = |i: usize| resource[i] == 0 && resource[i + 1] == 0;
    let mut i = at + needle.len();
    while i + 1 < resource.len() && zero_at(i) {
        i += 2;
    }
    let start = i;
    while i + 1 < resource.len() && !zero_at(i) {
        i += 2;
    }
    let units: Vec<u16> = resource[start..i]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let value = String::from_utf16_lossy(&units);
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}
