// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Components/FidelityFxVersion.cs.
//!
//! The FSR version a FidelityFX runtime library actually provides.
//!
//! why: AMD stamps these with an SDK build number, so the library providing FSR 3.1.2
//! reports itself as 1.0.1.38338 - which reads as a downgrade next to a game's FSR 3. The
//! real version is read out of the binary's provider table rather than by calling into it,
//! because these are Windows PEs and this app runs on Linux. See docs/fidelityfx.md.

use std::fs::File;
use std::io::Read;
use std::path::Path;

/// The files whose version resource needs translating: these two, verified against all
/// sixteen builds the archive holds. The SDK 2 loader is deliberately absent - it may
/// carry the same table, and "may" is not a basis for a version number.
const TRANSLATED: [&str; 2] = ["amd_fidelityfx_dx12.dll", "amd_fidelityfx_vk.dll"];

/// Below this, the number found is not an FSR marketing version.
///
/// The table holds one entry per provider the library carries - the FSR 2 API at 1.1.x,
/// FSR 3 at 2.3.x, FSR 3.1 at 3.1.x - and the FSR version is the highest. A library
/// predating FSR 3.1 tops out in the 2.x range, and reporting "FSR 2.3.2" would be
/// inventing a version that does not exist, so nothing is claimed at all.
const LOWEST_REAL_FSR_MAJOR: u32 = 3;

/// These libraries run to 6.5 MB for an SDK 1 monolith and 29 MB for an SDK 2 upscaler;
/// anything far past that is not one, and is not read.
const LARGEST_WORTH_READING: u64 = 512 << 20;

/// True when this file's version resource is an SDK build number rather than the FSR
/// version, so a bare version is misleading on its own.
pub fn translates(file_name: &str) -> bool {
    TRANSLATED.iter().any(|n| n.eq_ignore_ascii_case(file_name))
}

type Triple = (u32, u32, u32);

fn text(v: Triple) -> String {
    format!("{}.{}.{}", v.0, v.1, v.2)
}

fn major_of(version: &str) -> u32 {
    version
        .split('.')
        .next()
        .and_then(|m| m.parse().ok())
        .unwrap_or(0)
}

/// Reads the FSR version out of a FidelityFX runtime on disk, or `None` when it cannot be
/// established. Never fails: an unreadable file just means the row falls back to showing
/// the build number.
pub fn from_binary(path: &Path) -> Option<String> {
    all_from_binary(path)
        .into_iter()
        .find(|v| major_of(v) >= LOWEST_REAL_FSR_MAJOR)
}

/// Every FSR version a module on disk can provide, newest first, or empty when it cannot
/// be read.
pub fn all_from_binary(path: &Path) -> Vec<String> {
    let read = || -> std::io::Result<Vec<u8>> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        if len > LARGEST_WORTH_READING {
            return Ok(Vec::new());
        }
        let mut bytes = Vec::with_capacity(len as usize);
        file.take(LARGEST_WORTH_READING).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    read()
        .map(|b| all_from_provider_table(&b))
        .unwrap_or_default()
}

/// The FSR version out of a FidelityFX binary's provider table: every standalone ASCII
/// major.minor.patch C string, highest first, at or above the lowest real FSR major.
///
/// why: requiring a NUL on both sides matches only whole short strings, and across all
/// sixteen archived builds the complete set of matches was exactly the three provider
/// versions - nothing else in a 6.5 MB binary qualified.
pub fn from_provider_table(bytes: &[u8]) -> Option<String> {
    all_from_provider_table(bytes)
        .into_iter()
        .find(|v| major_of(v) >= LOWEST_REAL_FSR_MAJOR)
}

/// Every provider version in the binary's table, newest first - the order
/// `[FSR] UpscalerIndex` indexes into. See docs/fidelityfx.md.
///
/// why: no floor here, unlike [`from_provider_table`]. Every entry is a real choice, and a
/// game that misbehaves on FSR 4 can be pinned to the FSR 3.1 provider in the same module.
/// The floor is only for labelling a file, where an SDK-era 2.3.x shown as an FSR version
/// would invent something that does not exist.
pub fn all_from_provider_table(bytes: &[u8]) -> Vec<String> {
    let mut found: Vec<Triple> = Vec::new();
    let mut i = 1;
    while i + 1 < bytes.len() {
        if bytes[i - 1] != 0 {
            i += 1;
            continue; // must start a C string
        }
        let mut end = i;
        while end < bytes.len() && bytes[end] != 0 {
            end += 1;
        }
        if end >= bytes.len() {
            break; // unterminated: end of data
        }
        let length = end - i;
        if (5..=8).contains(&length)
            && let Some(parsed) = parse(&bytes[i..end])
            && !found.contains(&parsed)
        {
            found.push(parsed);
        }
        i = end + 1;
    }
    found.sort_by(|a, b| b.cmp(a)); // newest first, as AMD reports them
    found.into_iter().map(text).collect()
}

/// A `major.minor.patch` of plain ASCII digits, or `None` for anything else. Deliberately
/// strict: three parts, digits only, no leading plus or minus, no fourth part - a
/// four-part number is a file version, not one of these.
fn parse(ascii: &[u8]) -> Option<Triple> {
    let mut parts = [0u32; 3];
    let mut part = 0;
    let mut digits = 0;
    for &b in ascii {
        if b == b'.' {
            if digits == 0 || part == 2 {
                return None; // ".." or a fourth part
            }
            part += 1;
            digits = 0;
            continue;
        }
        if !b.is_ascii_digit() {
            return None;
        }
        digits += 1;
        if digits > 3 {
            return None;
        }
        parts[part] = parts[part] * 10 + u32::from(b - b'0');
    }
    (part == 2 && digits > 0).then_some((parts[0], parts[1], parts[2]))
}

/// How a FidelityFX runtime's version is written for a player: the FSR version leads, with
/// the build number kept in brackets.
///
/// Both halves are shown because both are needed. The FSR version is the one that means
/// something; the build number is the one the app reads off the file, so it is what
/// appears in a log and what distinguishes two builds of the same FSR version - 1.0.1.38338
/// and 1.0.2.38022 are both FSR 3.1.2.
pub fn describe(fsr_version: Option<&str>, file_version: Option<&str>) -> String {
    match (
        fsr_version.filter(|v| !v.is_empty()),
        file_version.filter(|v| !v.is_empty()),
    ) {
        (Some(fsr), Some(file)) => format!("FSR {fsr}  ({file})"),
        (Some(fsr), None) => format!("FSR {fsr}"),
        (None, Some(file)) => file.to_string(),
        (None, None) => "unknown version".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL_TABLE_BASE64: &str = "ADAqAIABAAAAMS4xLjMAAAAlAHMAJQBkAAAAAAAAAIA/eFVkgAEAAADAOgCAAQAAAKBBAIABAAAAwEEAgAEAAAD\
        QQQCAAQAAAOBBAIABAAAAUEQAgAEAAAAARQCAAQAAAIBFAIABAAAAEEcAgAEAAAAyLjMuMwAAAPhVZIABAAAAwD\
        oAgAEAAACgQQCAAQAAAOBSAIABAAAA8FIAgAEAAAAAUwCAAQAAAGBXAIABAAAAMFgAgAEAAADwWACAAQAAAKBaAI\
        ABAAAAMy4xLjQAAAB4VmSAAQAA";

    fn base64(s: &str) -> Vec<u8> {
        let val = |c: u8| match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            _ => 63,
        };
        let mut out = Vec::new();
        let (mut acc, mut bits) = (0u32, 0);
        for c in s.bytes().filter(|c| *c != b'=') {
            acc = (acc << 6) | u32::from(val(c));
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
                acc &= (1 << bits) - 1;
            }
        }
        out
    }

    fn table(strings: &[&str]) -> Vec<u8> {
        let mut b = vec![0u8];
        for s in strings {
            b.extend_from_slice(s.as_bytes());
            b.push(0);
            b.extend_from_slice(&[0x11, 0x22, 0x33, 0x00]); // a pointer block
        }
        b
    }

    fn fp(strings: &[&str]) -> Option<String> {
        from_provider_table(&table(strings))
    }

    #[test]
    fn the_fsr_version_is_read_out_of_a_real_provider_table() {
        assert_eq!(
            from_provider_table(&base64(REAL_TABLE_BASE64)).as_deref(),
            Some("3.1.4")
        );
    }

    #[test]
    fn the_highest_provider_wins_rather_than_the_first_one_found() {
        assert_eq!(fp(&["1.1.3", "2.3.3", "3.1.4"]).as_deref(), Some("3.1.4"));
        assert_eq!(fp(&["3.1.4", "2.3.3", "1.1.3"]).as_deref(), Some("3.1.4"));
    }

    #[test]
    fn versions_are_compared_numerically_not_as_text() {
        assert_eq!(fp(&["3.1.9", "3.1.10"]).as_deref(), Some("3.1.10"));
        assert_eq!(fp(&["3.9.9", "3.10.0"]).as_deref(), Some("3.10.0"));
        assert_eq!(fp(&["3.1.4", "4.0.1"]).as_deref(), Some("4.0.1"));
    }

    #[test]
    fn a_library_older_than_fsr31_claims_nothing() {
        assert_eq!(fp(&["1.1.0", "2.3.2"]), None);
        assert_eq!(
            all_from_provider_table(&table(&["1.1.0", "2.3.2"])),
            ["2.3.2", "1.1.0"]
        );
    }

    #[test]
    fn nothing_is_found_in_a_file_with_no_such_table() {
        assert_eq!(from_provider_table(&[]), None);
        assert_eq!(from_provider_table(&[0, 0, 0, 0]), None);
        assert_eq!(from_provider_table(b"no versions here"), None);
    }

    #[test]
    fn a_four_part_file_version_is_not_mistaken_for_a_provider_version() {
        assert_eq!(fp(&["1.0.1.41314"]), None);
        assert_eq!(fp(&["1.0.1.41314", "3.1.4"]).as_deref(), Some("3.1.4"));
    }

    #[test]
    fn malformed_numbers_are_ignored() {
        for junk in [
            "3..1", "3.1.", ".3.1", "3.1.4a", "-3.1.4", "3.1.4444", "31.4",
        ] {
            assert_eq!(fp(&[junk]), None, "{junk}");
        }
    }

    #[test]
    fn a_string_that_is_not_its_own_c_string_does_not_count() {
        assert_eq!(from_provider_table(b"\0build-3.1.4-internal\0"), None);
    }

    #[test]
    fn an_unterminated_string_at_the_end_of_the_data_is_not_read() {
        assert_eq!(from_provider_table(b"\x003.1.4"), None);
    }

    #[test]
    fn only_the_two_runtimes_verified_against_real_builds_are_translated() {
        for yes in [
            "amd_fidelityfx_dx12.dll",
            "amd_fidelityfx_vk.dll",
            "AMD_FidelityFX_DX12.DLL",
        ] {
            assert!(translates(yes));
        }
        for no in [
            "nvngx_dlss.dll",
            "libxess.dll",
            "amd_fidelityfx_upscaler_dx12.dll",
            "amdxcffx64.dll",
        ] {
            assert!(!translates(no));
        }
    }

    #[test]
    fn both_numbers_are_shown_because_both_are_needed() {
        assert_eq!(
            describe(Some("3.1.2"), Some("1.0.1.38338")),
            "FSR 3.1.2  (1.0.1.38338)"
        );
        assert_eq!(
            describe(Some("3.1.2"), Some("1.0.2.38022")),
            "FSR 3.1.2  (1.0.2.38022)"
        );
    }

    #[test]
    fn whatever_is_known_is_shown_and_nothing_is_invented() {
        assert_eq!(describe(Some("3.1.4"), None), "FSR 3.1.4");
        assert_eq!(describe(None, Some("310.9.1.0")), "310.9.1.0");
        assert_eq!(describe(None, None), "unknown version");
        assert_eq!(describe(Some(""), Some("")), "unknown version");
    }

    #[test]
    fn reading_a_file_that_is_not_there_is_not_an_error() {
        assert_eq!(
            from_binary(Path::new("/nonexistent/amd_fidelityfx_dx12.dll")),
            None
        );
        assert_eq!(from_binary(&std::env::temp_dir()), None);
    }

    #[test]
    fn the_real_table_survives_a_round_trip_through_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ffx.dll");
        std::fs::write(&path, base64(REAL_TABLE_BASE64)).unwrap();
        assert_eq!(from_binary(&path).as_deref(), Some("3.1.4"));
    }
}
