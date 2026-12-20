// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/DllLibraryService.cs: the collection of swappable DLL builds this app
//! can install into a game.
//!
//! Two ways in and no third: harvested from the user's own installed games, or imported
//! from a file they supply. Nothing is downloaded into it directly - an archived build is
//! fetched by `net::dll_repository` and then imported here.
//!
//! why: a user's own game files are theirs, are already on the disk, and do not stop
//! existing when somebody's hosting bill goes unpaid.
//!
//! Layout (same as the C# app): `Cache/SwapLibrary/<file name lower-case>/<safe version>/`
//! holding the DLL and `origin.json` (provenance).

use super::error::{ManageError, Result};
use crate::archive;
use crate::components::swappable;
use crate::hash;
use crate::log;
use crate::models::{
    ComponentSource, Game, IsoDateTime, LibraryEntryMeta, json, version_order::compare_descending,
};
use crate::paths;
use crate::pe::{self, PeFileInfo};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Where a library entry came from, which is also how much it can be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DllOrigin {
    /// Taken out of one of the user's own installed games.
    Harvested,
    /// A file the user pointed at themselves.
    Imported,
}

impl DllOrigin {
    fn as_str(self) -> &'static str {
        match self {
            Self::Harvested => "Harvested",
            Self::Imported => "Imported",
        }
    }

    /// The recorded origin, defaulting to Imported. Stored as text so a file written by a
    /// future version, or edited by hand, degrades to the conservative answer.
    fn parse(text: Option<&str>) -> Self {
        match text {
            Some(t) if t.eq_ignore_ascii_case("Harvested") => Self::Harvested,
            _ => Self::Imported,
        }
    }
}

/// One build of one swappable DLL, held in the library and ready to install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryDll {
    /// The DLL's name, which is also what it installs as.
    pub file_name: String,
    /// Its file version, read from the binary.
    pub version: String,
    /// Where the copy lives in the library.
    pub path: PathBuf,
    pub origin: DllOrigin,
    /// Human-readable provenance, e.g. the game it came from.
    pub source_label: String,
    /// Hash of the library copy (uppercase hex), recorded when a swap installs it.
    pub sha256: String,
}

/// One build of a swappable DLL that is sitting in a game (or a cached release) but not yet
/// in the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarvestableDll {
    pub file_name: String,
    pub version: String,
    pub path: PathBuf,
    /// The game, or "OptiScaler v0.9.4" / "community build 4.0.2d".
    pub game_name: String,
    /// True when this exact build is already held, so the row can say so.
    pub in_library: bool,
}

/// The build's version, preferring the file version and falling back to the product
/// version. All-zero versions are treated as absent - a DLL with no version resource
/// reports 0.0.0.0 rather than nothing, and "DLSS 0.0.0.0" is not a choice.
pub fn version_of(pe: &PeFileInfo) -> Option<String> {
    [&pe.file_version, &pe.product_version]
        .into_iter()
        .flatten()
        .map(|c| c.trim())
        .filter(|c| !c.is_empty())
        .find(|c| !c.split(['.', ',']).all(|p| matches!(p.trim(), "0" | "")))
        .map(|c| c.replace(',', "."))
}

/// A version turned into a directory name. Versions are dotted numbers in practice, but a
/// malformed resource can carry anything, and this becomes a path.
pub fn safe_version(version: &str) -> String {
    let cleaned: String = version
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(['.', '_', '-']);
    if trimmed.is_empty() {
        "unknown".to_string()
    } else {
        trimmed.to_string()
    }
}

fn safe_directories(path: &Path) -> Vec<PathBuf> {
    fs::read_dir(path)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default()
}

fn dir_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Where a detected component actually sits. `relative_path` is relative to the game's
/// root, but the scan also records absolute paths for files it found outside it, so both
/// forms are handled.
pub fn resolve_component_path(game: &Game, relative_path: &str) -> Option<PathBuf> {
    if relative_path.trim().is_empty() {
        return None;
    }
    let rel = Path::new(relative_path);
    let path = if rel.is_absolute() {
        rel.to_path_buf()
    } else {
        Path::new(&game.install_path).join(rel)
    };
    path.is_file().then_some(path)
}

/// The swap library.
#[derive(Debug, Clone)]
pub struct DllLibrary {
    cache_dir: PathBuf,
    root: PathBuf,
}

impl DllLibrary {
    /// The library under the app's own cache folder.
    pub fn new() -> Self {
        Self::with_cache_dir(paths::cache())
    }

    /// A library under another cache folder (`<cache>/SwapLibrary`).
    pub fn with_cache_dir(cache_dir: PathBuf) -> Self {
        let root = cache_dir.join("SwapLibrary");
        let _ = fs::create_dir_all(&root);
        Self { cache_dir, root }
    }

    /// The library's directory, for the Storage page.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn dir_for(&self, file_name: &str, version: &str) -> PathBuf {
        self.root
            .join(file_name.to_lowercase())
            .join(safe_version(version))
    }

    // -- Reading the library ------------------------------------------------

    /// Every build held, newest first within each DLL. Reads the disk rather than an index:
    /// the library is a directory of files, so there is no index to fall out of step.
    pub fn all(&self) -> Vec<LibraryDll> {
        let mut found = Vec::new();
        for dll_dir in safe_directories(&self.root) {
            let Some(def) = swappable::for_file(&dir_name(&dll_dir)) else {
                continue; // not something we swap (or a stray folder)
            };
            for version_dir in safe_directories(&dll_dir) {
                if let Some(entry) = read_entry(&version_dir, def.file_name) {
                    found.push(entry);
                }
            }
        }
        found.sort_by(|a, b| {
            swappable::display_order(&a.file_name)
                .cmp(&swappable::display_order(&b.file_name))
                .then_with(|| compare_descending(&a.version, &b.version))
        });
        found
    }

    /// Every build held of one DLL, newest first.
    pub fn for_file(&self, file_name: &str) -> Vec<LibraryDll> {
        self.all()
            .into_iter()
            .filter(|e| e.file_name.eq_ignore_ascii_case(file_name))
            .collect()
    }

    pub fn has(&self, file_name: &str, version: &str) -> bool {
        self.dir_for(file_name, version).join(file_name).is_file()
    }

    // -- Filling it -----------------------------------------------------------

    /// Every swappable DLL sitting in the given games that the library does not already
    /// hold a copy of, newest first. Built from the components the scan already detected,
    /// so this costs no extra disk reads.
    pub fn harvestable(&self, games: &[Game], only_file_name: Option<&str>) -> Vec<HarvestableDll> {
        let mut found = Vec::new();
        for game in games {
            for component in &game.detected_components {
                if !swappable::is_swappable(&component.file_name) {
                    continue;
                }
                if only_file_name.is_some_and(|o| !component.file_name.eq_ignore_ascii_case(o)) {
                    continue;
                }
                // A version is what makes a build worth offering.
                let Some(version) = component
                    .version
                    .as_deref()
                    .filter(|v| !v.trim().is_empty())
                else {
                    continue;
                };
                let Some(path) = resolve_component_path(game, &component.relative_path) else {
                    continue;
                };
                // A file this app installed is not the game's own build, and offering it
                // back would launder our own copy into something that looks like
                // provenance from that game.
                if component.source == ComponentSource::Manager {
                    continue;
                }
                let Some(def) = swappable::for_file(&component.file_name) else {
                    continue;
                };
                found.push(HarvestableDll {
                    file_name: def.file_name.to_string(),
                    version: version.to_string(),
                    path,
                    game_name: game.name.clone(),
                    in_library: self.has(&component.file_name, version),
                });
            }
        }
        deduplicate_by_build(found)
    }

    /// Swappable DLLs inside the OptiScaler releases this app has already downloaded. An
    /// OptiScaler release bundles the XeSS and FidelityFX libraries it hooks, so reading
    /// them costs nothing and works offline. Scanned recursively: release layouts have
    /// changed between versions.
    pub fn optiscaler_release_dlls(&self, only_file_name: Option<&str>) -> Vec<HarvestableDll> {
        self.cached_release_dlls("OptiScaler", "OptiScaler", only_file_name)
    }

    /// Swappable DLLs in the FSR 4 INT8 community builds already downloaded for the
    /// OptiScaler route.
    pub fn community_build_dlls(&self, only_file_name: Option<&str>) -> Vec<HarvestableDll> {
        self.cached_release_dlls("Extras", "community build", only_file_name)
    }

    fn cached_release_dlls(
        &self,
        cache_folder: &str,
        label: &str,
        only_file_name: Option<&str>,
    ) -> Vec<HarvestableDll> {
        let root = self.cache_dir.join(cache_folder);
        let mut found = Vec::new();
        for release_dir in safe_directories(&root) {
            let release = format!("{label} {}", dir_name(&release_dir));
            let mut files = Vec::new();
            collect_dlls(&release_dir, &mut files);
            for path in files {
                let name = dir_name(&path);
                let Some(def) = swappable::for_file(&name) else {
                    continue;
                };
                if only_file_name.is_some_and(|o| !def.file_name.eq_ignore_ascii_case(o)) {
                    continue;
                }
                let Some(version) = pe::inspect(&path).ok().as_ref().and_then(version_of) else {
                    continue;
                };
                found.push(HarvestableDll {
                    file_name: def.file_name.to_string(),
                    in_library: self.has(def.file_name, &version),
                    version,
                    path,
                    game_name: release.clone(),
                });
            }
        }
        deduplicate_by_build(found)
    }

    /// Copies a DLL out of a game into the library. Returns the held entry, which may be
    /// one that was already there.
    pub fn harvest(&self, source: &HarvestableDll) -> Result<LibraryDll> {
        self.add(
            &source.path,
            DllOrigin::Harvested,
            &format!("from {}", source.game_name),
            Some(&source.file_name),
        )
    }

    /// Takes a file the user chose into the library. The name has to be one we swap - an
    /// arbitrary DLL renamed to `nvngx_dlss.dll` would install happily and then fail inside
    /// the game, where the cause is far less obvious.
    pub fn import(&self, path: &Path) -> Result<LibraryDll> {
        self.add(path, DllOrigin::Imported, "imported", None)
    }

    /// Imports a file the user picked, whether it is a DLL or a zip holding some. Every
    /// download in this space ships as a zip, so refusing them made the user unpack a file
    /// this app could open itself.
    pub fn import_any(&self, path: &Path) -> Result<Vec<LibraryDll>> {
        let is_zip = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
        if !is_zip {
            return Ok(vec![self.import(path)?]);
        }

        let staging = archive::ScratchDir::new("upscaler-manager-import")?;
        let mut seen: HashSet<String> = HashSet::new();
        let names = archive::extract_flat(path, staging.path(), &mut |name| {
            swappable::is_swappable(name) && seen.insert(name.to_lowercase())
        })?;
        if names.is_empty() {
            return Err(ManageError::invalid(format!(
                "'{}' holds none of the DLLs this app swaps.",
                dir_name(path)
            )));
        }
        names
            .iter()
            .map(|name| self.import(&staging.path().join(name)))
            .collect()
    }

    fn add(
        &self,
        source: &Path,
        origin: DllOrigin,
        source_label: &str,
        expected_name: Option<&str>,
    ) -> Result<LibraryDll> {
        if !source.is_file() {
            return Err(ManageError::invalid("That file no longer exists."));
        }
        let name = dir_name(source);
        let Some(def) = swappable::for_file(&name) else {
            let all: Vec<&str> = swappable::file_names().collect();
            return Err(ManageError::invalid(format!(
                "'{name}' is not a DLL this app knows how to swap. It has to be one of: {}.",
                all.join(", ")
            )));
        };
        if let Some(expected) = expected_name
            && !def.file_name.eq_ignore_ascii_case(expected)
        {
            return Err(ManageError::invalid(format!(
                "Expected {expected} but the file is named {name}."
            )));
        }

        let info = pe::inspect(source)?;
        if !info.is_valid_pe {
            return Err(ManageError::invalid(format!(
                "'{name}' is not a Windows DLL."
            )));
        }
        if !info.is_64_bit {
            return Err(ManageError::invalid(format!(
                "'{name}' is 32-bit. Games that use these libraries are 64-bit."
            )));
        }
        let Some(version) = version_of(&info) else {
            return Err(ManageError::invalid(format!(
                "'{name}' carries no version. Without one there is no way to tell it apart from \
                 the build already in the game, so it cannot be offered as a choice."
            )));
        };

        let dir = self.dir_for(def.file_name, &version);
        let dest = dir.join(def.file_name);
        let digest = hash::sha256(source).unwrap_or_default();

        if dest.is_file() && !digest.is_empty() && hash::sha256(&dest).as_deref() == Some(&digest) {
            // Byte-identical to what is already held. Say so rather than rewriting it: the
            // existing entry keeps whichever provenance it was first recorded with.
            log!("[Library] {} {version} is already held.", def.file_name);
            return Ok(read_entry(&dir, def.file_name).unwrap_or(LibraryDll {
                file_name: def.file_name.to_string(),
                version,
                path: dest,
                origin,
                source_label: source_label.to_string(),
                sha256: digest,
            }));
        }

        fs::create_dir_all(&dir)?;
        fs::copy(source, &dest)?;
        let entry = LibraryDll {
            file_name: def.file_name.to_string(),
            version: version.clone(),
            path: dest,
            origin,
            source_label: source_label.to_string(),
            sha256: digest,
        };
        write_meta(&dir, &entry);
        log!(
            "[Library] Added {} {version} ({source_label}).",
            def.file_name
        );
        Ok(entry)
    }

    /// Removes one held build. (The caller decides whether a game still uses it: the
    /// library copy is what a re-swap or a version comparison reads.)
    pub fn delete(&self, entry: &LibraryDll) -> Result<()> {
        let Some(dir) = entry.path.parent() else {
            return Ok(());
        };
        if !dir.is_dir() {
            return Ok(());
        }
        fs::remove_dir_all(dir)?;
        log!("[Library] Removed {} {}.", entry.file_name, entry.version);

        // Leave no empty per-DLL folder behind, so the Storage page's counts match what a
        // user would count by eye.
        if let Some(parent) = dir.parent()
            && parent.is_dir()
            && safe_directories(parent).is_empty()
        {
            let _ = fs::remove_dir(parent);
        }
        Ok(())
    }
}

impl Default for DllLibrary {
    fn default() -> Self {
        Self::new()
    }
}

fn collect_dlls(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => collect_dlls(&p, out),
            Ok(t)
                if t.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")) =>
            {
                out.push(p)
            }
            _ => {}
        }
    }
}

/// One row per build: the same DLSS version shipping in six games is one choice, not six.
/// Keeps whichever source is named first alphabetically, so the list is stable between
/// scans rather than reordering with directory enumeration.
fn deduplicate_by_build(mut found: Vec<HarvestableDll>) -> Vec<HarvestableDll> {
    found.sort_by_key(|e| {
        (
            e.file_name.to_lowercase(),
            e.version.to_lowercase(),
            e.game_name.to_lowercase(),
        )
    });
    found.dedup_by(|b, a| {
        a.file_name.eq_ignore_ascii_case(&b.file_name) && a.version.eq_ignore_ascii_case(&b.version)
    });
    found.sort_by(|a, b| {
        swappable::display_order(&a.file_name)
            .cmp(&swappable::display_order(&b.file_name))
            .then_with(|| compare_descending(&a.version, &b.version))
    });
    found
}

// -- Per-entry metadata -------------------------------------------------------
//
// A tiny file beside each held DLL, recording where it came from. The version is already
// in the directory name; provenance is not derivable from anything on disk.

fn meta_path(version_dir: &Path) -> PathBuf {
    version_dir.join("origin.json")
}

fn write_meta(version_dir: &Path, entry: &LibraryDll) {
    let meta = LibraryEntryMeta {
        version: entry.version.clone(),
        origin: entry.origin.as_str().to_string(),
        source_label: entry.source_label.clone(),
        sha256: Some(entry.sha256.clone()),
        added_utc: IsoDateTime::utc_now().as_str().to_string(),
    };
    let result = json::to_string(&meta)
        .map_err(|e| e.to_string())
        .and_then(|t| fs::write(meta_path(version_dir), t).map_err(|e| e.to_string()));
    if let Err(e) = result {
        // Provenance is a nicety; the DLL is the thing. Never fail an add over it.
        log!(
            "[Library] Could not record where {} came from: {e}",
            entry.file_name
        );
    }
}

fn read_meta(version_dir: &Path) -> Option<LibraryEntryMeta> {
    let bytes = fs::read(meta_path(version_dir)).ok()?;
    json::from_slice::<Option<LibraryEntryMeta>>(&bytes)
        .ok()
        .flatten()
}

fn read_entry(version_dir: &Path, file_name: &str) -> Option<LibraryDll> {
    let path = version_dir.join(file_name);
    if !path.is_file() {
        return None;
    }
    let meta = read_meta(version_dir);
    Some(LibraryDll {
        file_name: file_name.to_string(),
        version: meta
            .as_ref()
            .map(|m| m.version.clone())
            .unwrap_or_else(|| dir_name(version_dir)),
        path,
        origin: DllOrigin::parse(meta.as_ref().map(|m| m.origin.as_str())),
        source_label: meta
            .as_ref()
            .map(|m| m.source_label.clone())
            .unwrap_or_else(|| "unknown origin".to_string()),
        sha256: meta.and_then(|m| m.sha256).unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::DetectedComponent;
    use crate::pe::test_data::{TEST_AMD64, TEST_I386, build_pe};

    struct Fixture {
        _tmp: tempfile::TempDir,
        cache: PathBuf,
        work: PathBuf,
        lib: DllLibrary,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("Cache");
        let work = tmp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        Fixture {
            lib: DllLibrary::with_cache_dir(cache.clone()),
            cache,
            work,
            _tmp: tmp,
        }
    }

    fn write(dir: &Path, name: &str, machine: u16, version: Option<&str>) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let p = dir.join(name);
        fs::write(&p, build_pe(machine, version, false)).unwrap();
        p
    }

    fn component(file: &str, version: &str) -> DetectedComponent {
        DetectedComponent {
            file_name: file.into(),
            version: Some(version.into()),
            relative_path: file.into(),
            ..Default::default()
        }
    }

    #[test]
    fn importing_records_the_version_read_from_the_binary() {
        let f = fixture();
        let src = write(&f.work, "nvngx_dlss.dll", TEST_AMD64, Some("310.3.0.0"));
        let entry = f.lib.import(&src).unwrap();
        assert_eq!(entry.version, "310.3.0.0");
        assert_eq!(entry.origin, DllOrigin::Imported);
        assert!(entry.path.is_file());
        assert!(f.lib.has("nvngx_dlss.dll", "310.3.0.0"));
        assert_eq!(f.lib.for_file("NVNGX_DLSS.dll"), vec![entry]);
    }

    #[test]
    fn importing_something_we_cannot_swap_is_refused() {
        let f = fixture();
        let src = write(&f.work, "some_other.dll", TEST_AMD64, Some("1.0.0.0"));
        let e = f.lib.import(&src).unwrap_err();
        assert!(
            e.to_string()
                .contains("not a DLL this app knows how to swap")
        );
    }

    #[test]
    fn importing_32_bit_is_refused() {
        let f = fixture();
        let src = write(&f.work, "nvngx_dlss.dll", TEST_I386, Some("310.3.0.0"));
        assert!(
            f.lib
                .import(&src)
                .unwrap_err()
                .to_string()
                .contains("32-bit")
        );
    }

    #[test]
    fn importing_something_with_no_version_is_refused() {
        let f = fixture();
        let src = write(&f.work, "nvngx_dlss.dll", TEST_AMD64, None);
        assert!(
            f.lib
                .import(&src)
                .unwrap_err()
                .to_string()
                .contains("no version")
        );
    }

    #[test]
    fn a_missing_file_and_a_non_dll_are_refused() {
        let f = fixture();
        assert!(f.lib.import(&f.work.join("nvngx_dlss.dll")).is_err());
        let p = f.work.join("libxess.dll");
        fs::write(&p, "not a pe").unwrap();
        assert!(
            f.lib
                .import(&p)
                .unwrap_err()
                .to_string()
                .contains("not a Windows DLL")
        );
    }

    #[test]
    fn importing_the_same_bytes_twice_keeps_the_first_provenance() {
        let f = fixture();
        let src = write(&f.work, "libxess.dll", TEST_AMD64, Some("2.0.1.0"));
        let first = f.lib.import(&src).unwrap();
        let again = f
            .lib
            .add(&src, DllOrigin::Harvested, "from Somewhere", None)
            .unwrap();
        assert_eq!(again.origin, DllOrigin::Imported);
        assert_eq!(again.source_label, first.source_label);
        assert_eq!(f.lib.all().len(), 1);
    }

    #[test]
    fn a_zip_of_dlls_imports_each_swappable_one_once() {
        let f = fixture();
        let zip = f.work.join("pack.zip");
        let dll = build_pe(TEST_AMD64, Some("310.1.0.0"), false);
        let xess = build_pe(TEST_AMD64, Some("2.0.1.0"), false);
        {
            let mut w = zip::ZipWriter::new(fs::File::create(&zip).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            for (name, bytes) in [
                ("a/nvngx_dlss.dll", &dll),
                ("b/NVNGX_DLSS.dll", &dll),
                ("libxess.dll", &xess),
                ("readme.dll", &xess),
            ] {
                use std::io::Write;
                w.start_file(name, opts).unwrap();
                w.write_all(bytes).unwrap();
            }
            w.finish().unwrap();
        }
        let added = f.lib.import_any(&zip).unwrap();
        assert_eq!(added.len(), 2);

        let none = f.work.join("none.zip");
        {
            let mut w = zip::ZipWriter::new(fs::File::create(&none).unwrap());
            w.start_file("x.txt", zip::write::SimpleFileOptions::default())
                .unwrap();
            w.finish().unwrap();
        }
        assert!(
            f.lib
                .import_any(&none)
                .unwrap_err()
                .to_string()
                .contains("holds none of the DLLs")
        );
    }

    #[test]
    fn harvestable_builds_are_listed_once_per_build_from_the_first_game_by_name() {
        let f = fixture();
        let mut games = Vec::new();
        for name in ["Game B", "Game A"] {
            let dir = f.work.join(name);
            write(&dir, "nvngx_dlss.dll", TEST_AMD64, Some("310.1.0.0"));
            let mut g = Game {
                name: name.into(),
                install_path: dir.to_string_lossy().into(),
                ..Default::default()
            };
            g.detected_components
                .push(component("nvngx_dlss.dll", "310.1.0.0"));
            games.push(g);
        }
        let found = f.lib.harvestable(&games, None);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].game_name, "Game A");
        assert!(!found[0].in_library);
        assert!(f.lib.harvestable(&games, Some("libxess.dll")).is_empty());
    }

    #[test]
    fn our_own_installed_files_are_not_offered_back_as_the_games_build() {
        let f = fixture();
        let dir = f.work.join("g");
        write(&dir, "nvngx_dlss.dll", TEST_AMD64, Some("310.1.0.0"));
        let mut c = component("nvngx_dlss.dll", "310.1.0.0");
        c.source = ComponentSource::Manager;
        let mut g = Game {
            name: "G".into(),
            install_path: dir.to_string_lossy().into(),
            ..Default::default()
        };
        g.detected_components.push(c);
        assert!(f.lib.harvestable(&[g], None).is_empty());
    }

    #[test]
    fn harvesting_says_which_game_it_came_from_and_survives_a_reload() {
        let f = fixture();
        let dir = f.work.join("g");
        write(&dir, "libxess.dll", TEST_AMD64, Some("2.0.1.0"));
        let mut g = Game {
            name: "Test Game".into(),
            install_path: dir.to_string_lossy().into(),
            ..Default::default()
        };
        g.detected_components
            .push(component("libxess.dll", "2.0.1.0"));
        let h = f.lib.harvestable(&[g], None).remove(0);
        let entry = f.lib.harvest(&h).unwrap();
        assert_eq!(entry.origin, DllOrigin::Harvested);
        assert_eq!(entry.source_label, "from Test Game");
        let reloaded = f.lib.for_file("libxess.dll");
        assert_eq!(reloaded[0].source_label, "from Test Game");
        assert_eq!(reloaded[0].origin, DllOrigin::Harvested);
    }

    #[test]
    fn a_version_becomes_a_safe_folder_name() {
        for (v, want) in [
            ("4.1.1", "4.1.1"),
            ("310.3.0.0", "310.3.0.0"),
            ("2.0.1-beta", "2.0.1-beta"),
            ("...", "unknown"),
            ("", "unknown"),
        ] {
            assert_eq!(safe_version(v), want);
        }
        for hostile in ["/../../etc", "..", "../4.1.1", "C:\\Windows\\System32"] {
            let s = safe_version(hostile);
            assert!(!s.contains('/') && !s.contains('\\'), "{s}");
            assert_ne!(s, "..");
            assert!(!s.starts_with('.'));
        }
    }

    #[test]
    fn version_of_treats_all_zero_as_absent() {
        let pe = |f: Option<&str>, p: Option<&str>| PeFileInfo {
            file_version: f.map(Into::into),
            product_version: p.map(Into::into),
            ..Default::default()
        };
        assert_eq!(
            version_of(&pe(Some("0.0.0.0"), Some("1,2,3,4"))).as_deref(),
            Some("1.2.3.4")
        );
        assert_eq!(version_of(&pe(None, None)), None);
        assert_eq!(version_of(&pe(Some(" "), Some("0.0"))), None);
    }

    #[test]
    fn optiscaler_releases_already_downloaded_are_a_source_scanned_recursively() {
        let f = fixture();
        let release = f.cache.join("OptiScaler").join("v0.9.4");
        write(&release, "libxess.dll", TEST_AMD64, Some("2.1.0.0"));
        write(
            &release.join("D3D12_Optiscaler"),
            "amd_fidelityfx_dx12.dll",
            TEST_AMD64,
            Some("1.1.2.0"),
        );
        for n in ["OptiScaler.dll", "nvapi64.dll", "dxgi.dll"] {
            write(&release, n, TEST_AMD64, Some("1.0.0.0"));
        }
        let found = f.lib.optiscaler_release_dlls(None);
        assert_eq!(found.len(), 2);
        let x = f.lib.optiscaler_release_dlls(Some("libxess.dll"));
        assert_eq!(x.len(), 1);
        assert_eq!(x[0].version, "2.1.0.0");
        assert_eq!(x[0].game_name, "OptiScaler v0.9.4");
        assert!(!x[0].in_library);

        let up = write(
            &release,
            "amd_fidelityfx_upscaler_dx12.dll",
            TEST_AMD64,
            Some("4.1.1.0"),
        );
        assert!(up.is_file());
        assert_eq!(
            f.lib
                .optiscaler_release_dlls(Some("amd_fidelityfx_upscaler_dx12.dll"))
                .len(),
            1
        );
    }

    #[test]
    fn a_build_already_held_is_marked_rather_than_offered_twice() {
        let f = fixture();
        let src = write(&f.work, "libxess.dll", TEST_AMD64, Some("2.1.0.0"));
        f.lib.import(&src).unwrap();
        write(
            &f.cache.join("OptiScaler").join("v0.9.4"),
            "libxess.dll",
            TEST_AMD64,
            Some("2.1.0.0"),
        );
        assert!(f.lib.optiscaler_release_dlls(None)[0].in_library);
    }

    #[test]
    fn community_builds_already_downloaded_are_a_source() {
        let f = fixture();
        write(
            &f.cache.join("Extras").join("4.0.2d"),
            "amdxcffx64.dll",
            TEST_AMD64,
            Some("4.0.2.0"),
        );
        let found = f.lib.community_build_dlls(Some("amdxcffx64.dll"));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].version, "4.0.2.0");
        assert_eq!(found[0].game_name, "community build 4.0.2d");
    }

    #[test]
    fn both_int8_names_are_known_but_neither_is_offered_as_a_swap() {
        use crate::components::fsr4::int8_build;
        assert!(int8_build::is_known("amd_fidelityfx_upscaler_dx12.dll"));
        assert!(int8_build::is_known("amdxcffx64.dll"));
        for n in int8_build::KNOWN_DLL_NAMES {
            assert!(!swappable::is_swappable(n));
        }
    }

    #[test]
    fn deleting_leaves_no_empty_per_dll_folder() {
        let f = fixture();
        let src = write(&f.work, "libxess.dll", TEST_AMD64, Some("2.1.0.0"));
        let e = f.lib.import(&src).unwrap();
        f.lib.delete(&e).unwrap();
        assert!(f.lib.all().is_empty());
        assert!(!f.lib.root().join("libxess.dll").exists());
    }

    #[test]
    fn origin_metadata_written_the_c_sharp_way_is_read() {
        let f = fixture();
        let dir = f.lib.root().join("libxess.dll").join("2.0.1.0");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("libxess.dll"), "x").unwrap();
        fs::write(
            dir.join("origin.json"),
            r#"{"Version":"2.0.1.0","Origin":"Harvested","SourceLabel":"from G","Sha256":"AB","AddedUtc":"2026-01-01T00:00:00.0000000Z"}"#,
        )
        .unwrap();
        let all = f.lib.all();
        assert_eq!(all[0].origin, DllOrigin::Harvested);
        assert_eq!(all[0].sha256, "AB");
    }
}
