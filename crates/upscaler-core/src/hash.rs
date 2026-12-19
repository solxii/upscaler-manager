// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/FileHash.cs: the app's one file hash.

use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// The file's SHA-256 as uppercase hex, or `None` when it cannot be read.
///
/// `None` rather than an error: every caller records a fact about a file for later
/// comparison, and "could not hash" simply means "cannot compare".
pub fn sha256(path: impl AsRef<Path>) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    Some(hex::encode_upper(hasher.finalize()))
}

/// True when both files exist and have the same contents. A missing file is not equal
/// to anything, including another missing file.
pub fn same_contents(a: impl AsRef<Path>, b: impl AsRef<Path>) -> bool {
    match sha256(a) {
        Some(left) => Some(left) == sha256(b),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_as_uppercase_hex() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.bin");
        std::fs::write(&p, b"abc").unwrap();
        assert_eq!(
            sha256(&p).unwrap(),
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        );
    }

    #[test]
    fn an_unreadable_file_hashes_to_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(sha256(dir.path().join("missing")), None);
        assert_eq!(sha256(dir.path()), None);
    }

    #[test]
    fn same_contents_needs_both_files() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            dir.path().join("a"),
            dir.path().join("b"),
            dir.path().join("c"),
        );
        std::fs::write(&a, b"x").unwrap();
        std::fs::write(&b, b"x").unwrap();
        std::fs::write(&c, b"y").unwrap();
        assert!(same_contents(&a, &b));
        assert!(!same_contents(&a, &c));
        assert!(!same_contents(&a, dir.path().join("missing")));
        assert!(!same_contents(dir.path().join("m1"), dir.path().join("m2")));
    }
}
