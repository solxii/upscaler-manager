// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Builds minimal in-memory PE files for tests (port of PeTestData.cs), so no binary
//! fixtures are shipped. Only the fields the readers use are populated.

pub const TEST_AMD64: u16 = 0x8664;
pub const TEST_I386: u16 = 0x014c;

struct Buf(Vec<u8>);

impl Buf {
    fn pad_to(&mut self, pos: usize) {
        if self.0.len() < pos {
            self.0.resize(pos, 0);
        }
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn bytes(&mut self, v: &[u8]) {
        self.0.extend_from_slice(v);
    }
    fn pos(&self) -> usize {
        self.0.len()
    }
}

/// DOS header + PE signature; returns the buffer positioned just after "PE\0\0".
fn dos_and_signature() -> Buf {
    let mut w = Buf(Vec::new());
    w.bytes(b"MZ");
    w.pad_to(0x3C);
    w.u32(0x80);
    w.pad_to(0x80);
    w.u32(0x0000_4550);
    w
}

/// A minimal PE32+ image. `file_version` ("a.b.c.d") appends a VS_FIXEDFILEINFO block in a
/// `.rsrc` section; `with_security_dir` makes the security data directory non-empty.
pub fn build_pe(machine: u16, file_version: Option<&str>, with_security_dir: bool) -> Vec<u8> {
    const RSRC_RVA: u32 = 0x1000;
    const RSRC_RAW: usize = 0x400;
    const RSRC_SIZE: u32 = 0x200;
    let mut w = dos_and_signature();
    let sections: u16 = u16::from(file_version.is_some_and(|v| !v.is_empty()));

    w.u16(machine);
    w.u16(sections);
    w.u32(0);
    w.u32(0);
    w.u32(0);
    w.u16(240);
    w.u16(0x22);

    let opt = w.pos();
    w.u16(0x20B);
    if sections > 0 {
        w.pad_to(opt + 112 + 2 * 8);
        w.u32(RSRC_RVA);
        w.u32(RSRC_SIZE);
    }
    w.pad_to(opt + 112 + 4 * 8);
    if with_security_dir {
        w.u32(0x1000);
        w.u32(0x200);
    } else {
        w.u32(0);
        w.u32(0);
    }
    w.pad_to(opt + 240);

    if sections > 0 {
        let parts: Vec<u16> = file_version
            .unwrap_or("")
            .split('.')
            .map(|p| p.parse().unwrap_or(0))
            .collect();
        let get = |i: usize| u32::from(parts.get(i).copied().unwrap_or(0));
        let (ms, ls) = ((get(0) << 16) | get(1), (get(2) << 16) | get(3));

        w.bytes(b".rsrc\0\0\0");
        w.u32(RSRC_SIZE);
        w.u32(RSRC_RVA);
        w.u32(RSRC_SIZE);
        w.u32(RSRC_RAW as u32);
        w.u32(0);
        w.u32(0);
        w.u16(0);
        w.u16(0);
        w.u32(0x4000_0040);
        w.pad_to(RSRC_RAW);
        w.u32(0xFEEF_04BD);
        w.u32(0x0001_0000);
        w.u32(ms);
        w.u32(ls);
        w.u32(ms);
        w.u32(ls);
        w.pad_to(RSRC_RAW + RSRC_SIZE as usize);
    }
    w.0
}

fn export_tables(w: &mut Buf, rva: u32, exports: &[&str]) {
    let names = rva + 40;
    let mut strings = names + 4 * exports.len() as u32;
    w.u32(0);
    w.u32(0);
    w.u16(0);
    w.u16(0);
    w.u32(0); // Name
    w.u32(1); // Base
    w.u32(exports.len() as u32);
    w.u32(exports.len() as u32);
    w.u32(0); // AddressOfFunctions
    w.u32(names);
    w.u32(0); // AddressOfNameOrdinals
    for name in exports {
        w.u32(strings);
        strings += name.len() as u32 + 1;
    }
    for name in exports {
        w.bytes(name.as_bytes());
        w.bytes(&[0]);
    }
}

fn section_header(w: &mut Buf, name: &[u8; 8], size: u32, rva: u32, raw: u32) {
    w.bytes(name);
    w.u32(size);
    w.u32(rva);
    w.u32(size);
    w.u32(raw);
    w.u32(0);
    w.u32(0);
    w.u16(0);
    w.u16(0);
    w.u32(0x4000_0040);
}

/// A minimal 64-bit DLL whose export directory names `exports`.
pub fn build_pe_exporting(exports: &[&str]) -> Vec<u8> {
    const RVA: u32 = 0x1000;
    const RAW: u32 = 0x400;
    const SIZE: u32 = 0x400;
    let mut w = dos_and_signature();
    w.u16(0x8664);
    w.u16(1);
    w.u32(0);
    w.u32(0);
    w.u32(0);
    w.u16(240);
    w.u16(0x2022);
    let opt = w.pos();
    w.u16(0x20B);
    w.pad_to(opt + 112);
    w.u32(RVA);
    w.u32(SIZE);
    w.pad_to(opt + 240);
    section_header(&mut w, b".edata\0\0", SIZE, RVA, RAW);
    w.pad_to(RAW as usize);
    export_tables(&mut w, RVA, exports);
    w.pad_to((RAW + SIZE) as usize);
    w.0
}

/// A minimal 64-bit DLL with an export directory and a version resource: the file version
/// and optionally the OriginalFilename and FileDescription strings.
pub fn build_versioned_pe_exporting(
    file_version: &str,
    exports: &[&str],
    original_filename: Option<&str>,
    file_description: Option<&str>,
) -> Vec<u8> {
    const EDATA_RVA: u32 = 0x1000;
    const EDATA_RAW: u32 = 0x400;
    const EDATA_SIZE: u32 = 0x400;
    const RSRC_RVA: u32 = 0x2000;
    const RSRC_RAW: u32 = 0x800;
    const RSRC_SIZE: u32 = 0x400;
    let mut w = dos_and_signature();
    w.u16(0x8664);
    w.u16(2);
    w.u32(0);
    w.u32(0);
    w.u32(0);
    w.u16(240);
    w.u16(0x2022);
    let opt = w.pos();
    w.u16(0x20B);
    w.pad_to(opt + 112);
    w.u32(EDATA_RVA);
    w.u32(EDATA_SIZE);
    w.u32(0);
    w.u32(0);
    w.u32(RSRC_RVA);
    w.u32(RSRC_SIZE);
    w.pad_to(opt + 240);
    section_header(&mut w, b".edata\0\0", EDATA_SIZE, EDATA_RVA, EDATA_RAW);
    section_header(&mut w, b".rsrc\0\0\0", RSRC_SIZE, RSRC_RVA, RSRC_RAW);

    w.pad_to(EDATA_RAW as usize);
    export_tables(&mut w, EDATA_RVA, exports);
    w.pad_to((EDATA_RAW + EDATA_SIZE) as usize);

    let parts: Vec<u32> = file_version
        .split('.')
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    let get = |i: usize| parts.get(i).copied().unwrap_or(0);
    let (ms, ls) = ((get(0) << 16) | get(1), (get(2) << 16) | get(3));

    let mut block = Buf(Vec::new());
    block.u32(0xFEEF_04BD);
    block.u32(0x0001_0000);
    block.u32(ms);
    block.u32(ls);
    block.u32(ms);
    block.u32(ls);
    for (key, value) in [
        ("OriginalFilename", original_filename),
        ("FileDescription", file_description),
    ] {
        let Some(value) = value else { continue };
        for text in [key, value] {
            for unit in text.encode_utf16() {
                block.u16(unit);
            }
            block.u16(0);
            while !block.pos().is_multiple_of(4) {
                block.bytes(&[0]);
            }
        }
    }

    // Resource tree: type 16 (version) -> name 1 -> language 0x409 -> the block.
    const DATA_AT: u32 = 0x58;
    let level = |w: &mut Buf, id: u32, target: u32| {
        w.u32(0);
        w.u32(0);
        w.u32(0);
        w.u16(0);
        w.u16(1);
        w.u32(id);
        w.u32(target);
    };
    level(&mut w, 16, 0x8000_0000 | 0x18);
    level(&mut w, 1, 0x8000_0000 | 0x30);
    level(&mut w, 0x409, 0x48);
    w.u32(RSRC_RVA + DATA_AT);
    w.u32(block.pos() as u32);
    w.u32(0);
    w.u32(0);
    w.bytes(&block.0);
    assert!(
        w.pos() <= (RSRC_RAW + RSRC_SIZE) as usize,
        "resource section too small"
    );
    w.pad_to((RSRC_RAW + RSRC_SIZE) as usize);
    w.0
}
