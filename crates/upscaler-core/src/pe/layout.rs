// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Bounds-checked PE header reading shared by the inspector, version and export readers.
//! Every read returns `None` instead of panicking when the file is too short.

use std::io::{Read, Seek, SeekFrom};

pub(super) const MZ_SIGNATURE: u16 = 0x5A4D;
pub(super) const PE_SIGNATURE: u32 = 0x0000_4550;
pub(super) const MAGIC_PE32_PLUS: u16 = 0x20B;
pub(super) const SECTION_HEADER_SIZE: u64 = 40;

/// Reads exactly `buf.len()` bytes at `offset`.
pub(super) fn read_at<R: Read + Seek>(r: &mut R, offset: u64, buf: &mut [u8]) -> Option<()> {
    r.seek(SeekFrom::Start(offset)).ok()?;
    r.read_exact(buf).ok()
}

/// Reads as many bytes as are available (up to `buf.len()`) at `offset`.
pub(super) fn read_up_to<R: Read + Seek>(r: &mut R, offset: u64, buf: &mut [u8]) -> Option<usize> {
    r.seek(SeekFrom::Start(offset)).ok()?;
    let mut filled = 0;
    while filled < buf.len() {
        match r.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    Some(filled)
}

pub(super) fn u16_at<R: Read + Seek>(r: &mut R, offset: u64) -> Option<u16> {
    let mut b = [0u8; 2];
    read_at(r, offset, &mut b)?;
    Some(u16::from_le_bytes(b))
}

pub(super) fn u32_at<R: Read + Seek>(r: &mut R, offset: u64) -> Option<u32> {
    let mut b = [0u8; 4];
    read_at(r, offset, &mut b)?;
    Some(u32::from_le_bytes(b))
}

pub(super) fn len_of<R: Seek>(r: &mut R) -> Option<u64> {
    r.seek(SeekFrom::End(0)).ok()
}

/// The COFF header fields the readers need.
pub(super) struct Coff {
    pub machine: u16,
    pub section_count: u16,
    pub optional_size: u16,
    /// File offset of the optional header (just after the COFF header).
    pub optional_start: u64,
}

impl Coff {
    /// Validates the MZ and PE signatures and reads the COFF header.
    pub fn parse<R: Read + Seek>(r: &mut R, len: u64) -> Option<Coff> {
        if len < 0x40 || u16_at(r, 0)? != MZ_SIGNATURE {
            return None;
        }
        let pe = u64::from(u32_at(r, 0x3C)?);
        if pe + 24 > len || u32_at(r, pe)? != PE_SIGNATURE {
            return None;
        }
        let mut h = [0u8; 20];
        read_at(r, pe + 4, &mut h)?;
        Some(Coff {
            machine: u16::from_le_bytes([h[0], h[1]]),
            section_count: u16::from_le_bytes([h[2], h[3]]),
            optional_size: u16::from_le_bytes([h[16], h[17]]),
            optional_start: pe + 24,
        })
    }

    /// File offset of data directory `index`, or `None` when the optional header is too
    /// small to hold it (or unreadable). Directories start at 112 (PE32+) or 96 (PE32).
    pub fn data_directory<R: Read + Seek>(&self, r: &mut R, index: u64) -> Option<u64> {
        let magic = u16_at(r, self.optional_start)?;
        let base = if magic == MAGIC_PE32_PLUS { 112 } else { 96 };
        let pos = self.optional_start + base + index * 8;
        (pos + 8 <= self.optional_start + u64::from(self.optional_size)).then_some(pos)
    }

    /// Section `index`, read from the section table after the optional header.
    pub fn section<R: Read + Seek>(&self, r: &mut R, index: u16) -> Option<Section> {
        let at = self.optional_start
            + u64::from(self.optional_size)
            + SECTION_HEADER_SIZE * u64::from(index);
        let mut h = [0u8; 24];
        read_at(r, at, &mut h)?;
        let word = |i: usize| u64::from(u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]));
        Some(Section {
            va: word(12),
            size: word(8).max(word(16)),
            raw: word(20),
        })
    }
}

/// A section: virtual address, the larger of virtual and raw size, raw file offset.
#[derive(Clone, Copy)]
pub(super) struct Section {
    pub va: u64,
    pub size: u64,
    pub raw: u64,
}

impl Section {
    pub fn contains(&self, rva: u64) -> bool {
        rva >= self.va && rva < self.va + self.size
    }
}
