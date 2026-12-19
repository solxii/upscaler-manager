// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The names a Windows DLL exports. Replaces Services/PeExports.cs.

use std::fs::File;
use std::io::{Cursor, Read, Seek};
use std::path::Path;

use super::layout::{Coff, Section, len_of, read_up_to, u32_at};

const MAX_NAMES: u32 = 65536;
const MAX_NAME_LEN: usize = 512;

/// Every exported name, or an empty list when the file is not a PE, has no export
/// directory, or cannot be read.
pub fn read(path: &Path) -> Vec<String> {
    match File::open(path) {
        Ok(mut f) => read_reader(&mut f),
        Err(_) => Vec::new(),
    }
}

/// As [`read`], over bytes already in memory.
pub fn read_bytes(bytes: &[u8]) -> Vec<String> {
    read_reader(&mut Cursor::new(bytes))
}

fn read_reader<R: Read + Seek>(r: &mut R) -> Vec<String> {
    read_names(r).unwrap_or_default()
}

fn read_names<R: Read + Seek>(r: &mut R) -> Option<Vec<String>> {
    let len = len_of(r)?;
    let coff = Coff::parse(r, len)?;
    // Data directory 0 is the export table.
    let dir_pos = coff.data_directory(r, 0)?;
    let export_rva = u64::from(u32_at(r, dir_pos)?);
    if export_rva == 0 {
        return None;
    }

    let mut sections: Vec<Section> = Vec::new();
    for i in 0..coff.section_count {
        sections.push(coff.section(r, i)?);
    }
    let offset = |rva: u64| -> Option<u64> {
        sections
            .iter()
            .find(|s| s.contains(rva))
            .map(|s| s.raw + (rva - s.va))
    };

    let dir = offset(export_rva)?;
    if dir + 40 > len {
        return None;
    }
    let name_count = u32_at(r, dir + 24)?;
    let names_rva = u64::from(u32_at(r, dir + 32)?);
    let names = offset(names_rva)?;
    if name_count > MAX_NAMES {
        return None;
    }

    let mut result = Vec::with_capacity(name_count as usize);
    let mut buf = [0u8; MAX_NAME_LEN];
    for i in 0..u64::from(name_count) {
        let Some(at) = offset(u64::from(u32_at(r, names + 4 * i)?)) else {
            continue;
        };
        let n = read_up_to(r, at, &mut buf)?;
        let end = buf[..n].iter().position(|&b| b == 0).unwrap_or(n);
        // Encoding.ASCII: anything above 0x7F becomes '?'.
        result.push(
            buf[..end]
                .iter()
                .map(|&b| if b < 0x80 { b as char } else { '?' })
                .collect(),
        );
    }
    Some(result)
}
