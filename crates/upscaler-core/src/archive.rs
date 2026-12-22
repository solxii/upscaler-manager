// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Generic archive helpers shared by the component, library and AMD-driver code.
//! Replaces the extract helpers in Services/ComponentManagementService.cs
//! (`SafeDestinationPath`, `ArchiveEntryName`, `ExtractArchive`), the archive half of
//! Services/AmdDriverLibrary.cs (`ExtractDriverFiles`, `FindSevenZip`) and the zip
//! reading in Services/DllRepositoryService.cs / DllLibraryService.cs.
//!
//! Formats: zip (`zip` crate), 7z (`sevenz-rust2`, pure Rust) and RAR. There is no
//! pure-Rust RAR decoder, so RAR is unpacked by `unrar`, `7z`/`7zz` or `bsdtar` when one
//! is on PATH; otherwise the error says what to install. AMD's driver installer is a
//! program with a 7z archive appended, found by its signature.
//!
//! Safety: entry names are checked lexically (no `..` out of the target, no drive
//! letters), existing symlinks inside the target are never written through, and symlink
//! entries in an archive are skipped, never created.

use crate::log;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

/// Why an archive could not be read or unpacked.
#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("{0}")]
    Unsafe(String),
    #[error("{0} is not an archive this app can open.")]
    Unsupported(String),
    #[error(
        "RAR archives need unrar, 7z or bsdtar installed. Install one, or unpack the archive yourself."
    )]
    RarToolMissing,
    #[error("Could not unpack the RAR archive: {0}")]
    RarFailed(String),
    #[error("The archive does not contain {name}.{listing} Nothing was added.")]
    NotFound { name: String, listing: String },
    #[error("{0}")]
    Format(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// One archive entry, as the archive stores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryMeta {
    /// The stored name, with whatever separator the archive was built with.
    pub key: String,
    pub is_dir: bool,
    pub size: u64,
    pub is_symlink: bool,
    /// Unix permission bits, when the archive stored them.
    pub mode: Option<u32>,
}

/// The container formats recognised by their first bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    SevenZip,
    Rar,
}

const SEVEN_ZIP_SIGNATURE: [u8; 6] = [b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C];

impl ArchiveKind {
    /// The format named by the leading bytes, if any.
    pub fn sniff(head: &[u8]) -> Option<Self> {
        if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
            Some(Self::Zip)
        } else if head.starts_with(&SEVEN_ZIP_SIGNATURE) {
            Some(Self::SevenZip)
        } else if head.starts_with(b"Rar!\x1a\x07") {
            Some(Self::Rar)
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Names and paths
// ---------------------------------------------------------------------------

/// An archive entry's own file name, without the folders above it. Entry keys keep the
/// separator the archive was built with, and these archives are built on Windows, so a
/// backslash is a separator on every OS.
pub fn entry_name(key: &str) -> String {
    key.replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_string()
}

/// Where an entry lands under `dest`, or an error when it would leave it. Pure: the file
/// system is not touched. Backslashes are separators (a Windows-built archive must become
/// real subfolders on Linux) and leading separators are dropped.
pub fn safe_destination_path(dest: &Path, entry: &str) -> Result<PathBuf, ArchiveError> {
    if entry.is_empty() {
        return Err(ArchiveError::Unsafe(
            "Archive entry has an empty path.".into(),
        ));
    }
    let relative = entry.replace('\\', "/");
    let relative = relative.trim_start_matches('/');
    let mut parts: Vec<&str> = Vec::new();
    for (i, part) in relative.split('/').enumerate() {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(outside(entry));
                }
            }
            p => {
                let drive = i == 0
                    && p.len() >= 2
                    && p.as_bytes()[0].is_ascii_alphabetic()
                    && p.as_bytes()[1] == b':';
                if drive || p.contains('\0') {
                    return Err(outside(entry));
                }
                parts.push(p);
            }
        }
    }
    if parts.is_empty() {
        return Err(ArchiveError::Unsafe(format!(
            "Archive entry '{entry}' has no file name."
        )));
    }
    let mut out = dest.to_path_buf();
    out.extend(parts);
    Ok(out)
}

fn outside(entry: &str) -> ArchiveError {
    ArchiveError::Unsafe(format!(
        "Archive entry '{entry}' would extract outside destination directory."
    ))
}

/// Creates the parents of `target` under `root`, refusing to pass through a symlink
/// (one the archive's own earlier entry, or the user's folder, could have planted).
fn prepare_target(root: &Path, target: &Path) -> Result<(), ArchiveError> {
    fs::create_dir_all(root)?;
    let rel = target
        .strip_prefix(root)
        .map_err(|_| outside(&target.display().to_string()))?;
    let mut current = root.to_path_buf();
    let count = rel.components().count();
    for (i, comp) in rel.components().enumerate() {
        let Component::Normal(name) = comp else {
            return Err(outside(&target.display().to_string()));
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(ArchiveError::Unsafe(format!(
                    "'{}' is a symbolic link; refusing to write through it.",
                    current.display()
                )));
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if i + 1 < count {
                    fs::create_dir(&current)?;
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Writes one entry's bytes to `dest/<entry>`, safely. Returns the path written.
pub fn write_entry(dest: &Path, key: &str, reader: &mut dyn Read) -> Result<PathBuf, ArchiveError> {
    let target = safe_destination_path(dest, key)?;
    prepare_target(dest, &target)?;
    let mut out = File::create(&target)?;
    io::copy(reader, &mut out)?;
    Ok(target)
}

// ---------------------------------------------------------------------------
// Opening
// ---------------------------------------------------------------------------

/// A read-only view of a file from an offset on, so an archive inside a file reads as a
/// file (AMD's installer).
struct OffsetReader {
    inner: File,
    offset: u64,
}

impl Read for OffsetReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Seek for OffsetReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let abs = match pos {
            SeekFrom::Start(n) => SeekFrom::Start(n + self.offset),
            other => other,
        };
        let at = self.inner.seek(abs)?;
        at.checked_sub(self.offset).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "seek before the archive start")
        })
    }
}

/// Where a 7-Zip archive starts inside `stream`, or `None`. The signature is followed by
/// format version 0.x, which rules out most chance matches in the program in front.
pub fn find_seven_zip(stream: &mut impl Read) -> io::Result<Option<u64>> {
    const CHUNK: usize = 1 << 20;
    let sig = SEVEN_ZIP_SIGNATURE;
    let mut buffer = vec![0u8; CHUNK + sig.len() + 2];
    let mut base: u64 = 0;
    let mut carried = 0usize;
    loop {
        let read = loop {
            match stream.read(&mut buffer[carried..carried + CHUNK]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                other => break other?,
            }
        };
        if read == 0 {
            return Ok(None);
        }
        let available = carried + read;
        let mut i = 0;
        while i + sig.len() + 2 <= available {
            if buffer[i] == b'7' && buffer[i..i + sig.len()] == sig && buffer[i + sig.len()] == 0 {
                return Ok(Some(base + i as u64));
            }
            i += 1;
        }
        let keep = (sig.len() + 1).min(available);
        buffer.copy_within(available - keep..available, 0);
        base += (available - keep) as u64;
        carried = keep;
    }
}

/// What the callback of [`visit`] receives for each entry.
pub type Visitor<'a> = dyn FnMut(&EntryMeta, &mut dyn Read) -> Result<(), ArchiveError> + 'a;

/// Calls `f` for every entry (directories included) in `path`, in archive order. 7z is
/// read in one pass, which matters for solid archives.
pub fn visit(path: &Path, f: &mut Visitor<'_>) -> Result<(), ArchiveError> {
    let mut file = File::open(path)?;
    let mut head = [0u8; 8];
    let n = file.read(&mut head)?;
    file.seek(SeekFrom::Start(0))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match ArchiveKind::sniff(&head[..n]) {
        Some(ArchiveKind::Zip) => visit_zip(file, f),
        Some(ArchiveKind::SevenZip) => visit_seven_zip(file, f),
        Some(ArchiveKind::Rar) => visit_rar(path, f),
        None => {
            // AMD's installer: a program with a 7z archive after it.
            match find_seven_zip(&mut file)? {
                Some(offset) => {
                    let mut inner = file.try_clone()?;
                    inner.seek(SeekFrom::Start(offset))?;
                    visit_seven_zip(OffsetReader { inner, offset }, f)
                }
                None => Err(ArchiveError::Unsupported(name)),
            }
        }
    }
}

fn visit_zip(file: File, f: &mut Visitor<'_>) -> Result<(), ArchiveError> {
    let mut zip = zip::ZipArchive::new(file).map_err(|e| ArchiveError::Format(e.to_string()))?;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| ArchiveError::Format(e.to_string()))?;
        let is_symlink = entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000);
        let meta = EntryMeta {
            key: entry
                .name()
                .map(|n| n.into_owned())
                .unwrap_or_else(|_| String::from_utf8_lossy(entry.name_raw()).into_owned()),
            is_dir: entry.is_dir(),
            size: entry.size(),
            is_symlink,
            mode: entry.unix_mode(),
        };
        f(&meta, &mut entry)?;
    }
    Ok(())
}

fn visit_seven_zip<R: Read + Seek>(source: R, f: &mut Visitor<'_>) -> Result<(), ArchiveError> {
    let mut reader = sevenz_rust2::ArchiveReader::new(source, sevenz_rust2::Password::empty())
        .map_err(|e| ArchiveError::Format(e.to_string()))?;
    let mut failure: Option<ArchiveError> = None;
    let result = reader.for_each_entries(|entry, data| {
        let meta = EntryMeta {
            key: entry.name().to_string(),
            is_dir: entry.is_directory(),
            size: entry.size(),
            // FILE_ATTRIBUTE_REPARSE_POINT, or a unix S_IFLNK mode stored by p7zip.
            is_symlink: entry.windows_attributes() & 0x400 != 0
                || (entry.windows_attributes() & 0x8000 != 0
                    && (entry.windows_attributes() >> 16) & 0o170000 == 0o120000),
            mode: (entry.windows_attributes() & 0x8000 != 0)
                .then(|| entry.windows_attributes() >> 16),
        };
        match f(&meta, data) {
            Ok(()) => Ok(true),
            Err(e) => {
                failure = Some(e);
                Ok(false)
            }
        }
    });
    if let Some(e) = failure {
        return Err(e);
    }
    result.map_err(|e| ArchiveError::Format(e.to_string()))
}

// --- RAR through an external tool ------------------------------------------

static SCRATCH_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A temporary directory removed on drop.
pub struct ScratchDir(PathBuf);

impl ScratchDir {
    /// A new, empty directory under the system temp folder.
    pub fn new(prefix: &str) -> io::Result<Self> {
        Self::new_in(&std::env::temp_dir(), prefix)
    }

    /// A new, empty directory in `parent`.
    pub fn new_in(parent: &Path, prefix: &str) -> io::Result<Self> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let n = SCRATCH_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = parent.join(format!("{prefix}{}_{nanos:x}_{n}", std::process::id()));
        fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn on_path(tool: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| {
        let plain = dir.join(tool);
        plain.is_file() || dir.join(format!("{tool}.exe")).is_file()
    })
}

/// The command line that unpacks `archive` into `out`, for the first tool found on PATH.
fn rar_command(archive: &Path, out: &Path) -> Option<Command> {
    let mut dest = out.as_os_str().to_owned();
    dest.push(std::path::MAIN_SEPARATOR_STR);
    if on_path("unrar") {
        let mut c = Command::new("unrar");
        c.args(["x", "-idq", "-o+", "-y", "--"])
            .arg(archive)
            .arg(dest);
        return Some(c);
    }
    for tool in ["7zz", "7z", "7za"] {
        if on_path(tool) {
            let mut c = Command::new(tool);
            let mut o = std::ffi::OsString::from("-o");
            o.push(out);
            c.args(["x", "-y", "-bd"]).arg(o).arg("--").arg(archive);
            return Some(c);
        }
    }
    if on_path("bsdtar") {
        let mut c = Command::new("bsdtar");
        c.arg("-xf").arg(archive).arg("-C").arg(out);
        return Some(c);
    }
    None
}

fn visit_rar(path: &Path, f: &mut Visitor<'_>) -> Result<(), ArchiveError> {
    let scratch = ScratchDir::new("um_rar_")?;
    let mut cmd = rar_command(path, scratch.path()).ok_or(ArchiveError::RarToolMissing)?;
    let output = cmd.output()?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(if output.stderr.is_empty() {
            &output.stdout
        } else {
            &output.stderr
        })
        .trim()
        .to_string();
        return Err(ArchiveError::RarFailed(text));
    }
    visit_dir(scratch.path(), scratch.path(), f)
}

#[cfg(unix)]
fn unix_mode_of(file: &File) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    file.metadata().ok().map(|m| m.permissions().mode())
}

#[cfg(not(unix))]
fn unix_mode_of(_file: &File) -> Option<u32> {
    None
}

/// Keeps the permission bits an archive stored (an executable stays executable).
/// Only the rwx bits, never setuid/setgid; the owner can always read and write.
#[cfg(unix)]
fn apply_mode(path: &Path, mode: Option<u32>) {
    use std::os::unix::fs::PermissionsExt;
    if let Some(mode) = mode.filter(|m| m & 0o777 != 0) {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode((mode & 0o777) | 0o600));
    }
}

#[cfg(not(unix))]
fn apply_mode(_path: &Path, _mode: Option<u32>) {}

fn visit_dir(root: &Path, dir: &Path, f: &mut Visitor<'_>) -> Result<(), ArchiveError> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let ty = entry.file_type()?;
        let key = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if ty.is_symlink() {
            let meta = EntryMeta {
                key,
                is_dir: false,
                size: 0,
                is_symlink: true,
                mode: None,
            };
            f(&meta, &mut io::empty())?;
        } else if ty.is_dir() {
            let meta = EntryMeta {
                key,
                is_dir: true,
                size: 0,
                is_symlink: false,
                mode: None,
            };
            f(&meta, &mut io::empty())?;
            visit_dir(root, &path, f)?;
        } else {
            let mut file = File::open(&path)?;
            let meta = EntryMeta {
                key,
                is_dir: false,
                size: file.metadata().map(|m| m.len()).unwrap_or(0),
                is_symlink: false,
                mode: unix_mode_of(&file),
            };
            f(&meta, &mut file)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Extraction helpers
// ---------------------------------------------------------------------------

/// Every entry's key, files only. Symlink entries are left out.
pub fn list_files(path: &Path) -> Result<Vec<EntryMeta>, ArchiveError> {
    let mut out = Vec::new();
    visit(path, &mut |meta, _| {
        if !meta.is_dir && !meta.is_symlink {
            out.push(meta.clone());
        }
        Ok(())
    })?;
    Ok(out)
}

/// Unpacks every file under `dest`, keeping the folders inside it, and returns how many
/// files were written. An unsafe entry fails the whole extraction.
pub fn extract_all(path: &Path, dest: &Path) -> Result<usize, ArchiveError> {
    let mut written = 0;
    visit(path, &mut |meta, data| {
        if meta.is_dir {
            return Ok(());
        }
        if meta.is_symlink {
            log!("[Archive] Skipping symbolic link entry {}", meta.key);
            return Ok(());
        }
        let target = write_entry(dest, &meta.key, data)?;
        apply_mode(&target, meta.mode);
        written += 1;
        Ok(())
    })?;
    Ok(written)
}

/// Writes the entries accepted by `wanted` (given each entry's base name) flat into
/// `dest`, named by their base name, and returns the names written. The destination name
/// is the base name only, never the entry's own path.
pub fn extract_flat(
    path: &Path,
    dest: &Path,
    wanted: &mut dyn FnMut(&str) -> bool,
) -> Result<Vec<String>, ArchiveError> {
    let mut written = Vec::new();
    visit(path, &mut |meta, data| {
        if meta.is_dir || meta.is_symlink {
            return Ok(());
        }
        let name = entry_name(&meta.key);
        if name.is_empty() || !wanted(&name) {
            return Ok(());
        }
        write_entry(dest, &name, data)?;
        written.push(name);
        Ok(())
    })?;
    Ok(written)
}

/// Pulls one named file out of an archive into `destination`. Matched on the entry's
/// base name, case-insensitively, because the layout inside is not guaranteed; the
/// destination is a path the caller chose, so an entry called `../../x` cannot write
/// outside it.
pub fn extract_named(path: &Path, file_name: &str, destination: &Path) -> Result<(), ArchiveError> {
    let mut found = false;
    let mut names: Vec<String> = Vec::new();
    let result = visit(path, &mut |meta, data| {
        if meta.is_dir || meta.is_symlink {
            return Ok(());
        }
        let name = entry_name(&meta.key);
        if name.eq_ignore_ascii_case(file_name) {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(destination)?;
            io::copy(data, &mut out)?;
            found = true;
            return Ok(());
        }
        if !name.is_empty() && names.len() < 6 {
            names.push(name);
        }
        Ok(())
    });
    result?;
    if found {
        return Ok(());
    }
    let listing = if names.is_empty() {
        String::new()
    } else {
        format!(" It holds {}.", names.join(", "))
    };
    Err(ArchiveError::NotFound {
        name: file_name.to_string(),
        listing,
    })
}

/// Writes the files accepted by `wanted` (by base name) under `dir`, each copy in its own
/// numbered folder - a driver package holds the same file once per hardware family and
/// the copies can differ. Replaces `AmdDriverLibrary.ExtractDriverFiles`; also reads
/// AMD's installer.
pub fn extract_driver_files(
    path: &Path,
    dir: &Path,
    wanted: &mut dyn FnMut(&str) -> bool,
) -> Result<Vec<PathBuf>, ArchiveError> {
    let mut written = Vec::new();
    let mut counter = 0u32;
    let result = visit(path, &mut |meta, data| {
        if meta.is_dir || meta.is_symlink {
            return Ok(());
        }
        let name = entry_name(&meta.key);
        if name.is_empty() || !wanted(&name) {
            return Ok(());
        }
        let folder = dir.join(counter.to_string());
        counter += 1;
        written.push(write_entry(&folder, &name, data)?);
        Ok(())
    });
    match result {
        // A file that is not an archive at all holds no driver files.
        Err(ArchiveError::Unsupported(_)) => Ok(Vec::new()),
        other => other.map(|()| written),
    }
}

#[cfg(test)]
mod tests;
