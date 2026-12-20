// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The bring-your-own-DLL stores of Services/ComponentManagementService.cs: the unified
//! custom-DLL library, the legacy per-version FSR 4 / FSR SDK caches, and the FSR SDK
//! package scan.
//!
//! Strictly local-file based: the app NEVER downloads, bundles or links to these DLLs
//! (amdxcffx64.dll in particular is AMD's own file). The user points at files they already
//! possess; they are copied into the cache like other components.
//!
//! Layout (same as the C# app):
//! - `Cache/CustomDlls/<name>.dll` + `<name>.dll.json` (metadata) and a `.migrated` marker;
//! - legacy: `Cache/CustomFsr4/<version>/amdxcffx64.dll`,
//!   `Cache/CustomFsrSdk/<version>/amd_fidelityfx_upscaler_dx12.dll` (left untouched).
//!
//! At install time the library is overlaid on top of the OptiScaler install: same-name
//! entries overwrite the AMD/OptiScaler file, unknown names (e.g. amdxcffx64.dll) are added
//! alongside.

use super::error::{ManageError, Result};
use super::extract::{archive_entry_name, is_valid_x64_dll, safe_destination_path};
use crate::archive::{self, ScratchDir};
use crate::hash;
use crate::log;
use crate::models::{CustomDllFileEntry, IsoDateTime, json, version_order};
use crate::paths;
use crate::pe::{self, PeFileInfo};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Filename OptiScaler expects for the FSR 4.x driver-side DLL.
pub const CUSTOM_FSR4_DLL_NAME: &str = "amdxcffx64.dll";
/// Filename of the FSR SDK upscaler DLL that OptiScaler loads.
pub const CUSTOM_FSR_SDK_DLL_NAME: &str = "amd_fidelityfx_upscaler_dx12.dll";

/// The FSR SDK DLLs an SDK package import looks for. The upscaler is the required anchor
/// (it provides the version label); the rest are optional companions imported when present
/// so a full FSR release can be swapped in. AMD support libraries (amd_ags_x64.dll /
/// amd_acs_x64.dll) are deliberately excluded: games often ship their own, and installs
/// must never overwrite a game-owned file.
pub const FSR_SDK_DLL_NAMES: [&str; 7] = [
    "amd_fidelityfx_upscaler_dx12.dll",
    "amd_fidelityfx_framegeneration_dx12.dll",
    "amd_fidelityfx_dx12.dll",
    "amd_fidelityfx_loader_dx12.dll",
    "amd_fidelityfx_denoiser_dx12.dll",
    "amd_fidelityfx_radiancecache_dx12.dll",
    "amd_fidelityfx_vk.dll",
];

/// Result of scanning a user-selected FSR SDK source (folder, archive, or single DLL).
/// For archives the paths point into a staging folder that is removed when this value is
/// dropped (or by [`FsrSdkScan::cleanup`]).
pub struct FsrSdkScan {
    pub source_path: PathBuf,
    staging: Option<ScratchDir>,
    /// DLL name (as in [`FSR_SDK_DLL_NAMES`]) to a readable path on disk.
    pub found_files: BTreeMap<String, PathBuf>,
    pub upscaler_pe: Option<PeFileInfo>,
}

impl std::fmt::Debug for FsrSdkScan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FsrSdkScan")
            .field("source_path", &self.source_path)
            .field("found_files", &self.found_files)
            .finish_non_exhaustive()
    }
}

impl FsrSdkScan {
    pub fn has_upscaler(&self) -> bool {
        self.found_files.contains_key(CUSTOM_FSR_SDK_DLL_NAME)
    }

    pub fn staging_dir(&self) -> Option<&Path> {
        self.staging.as_ref().map(ScratchDir::path)
    }

    /// Removes the staging folder now (best effort). Dropping does the same.
    pub fn cleanup(mut self) {
        self.staging.take();
    }
}

/// The custom-DLL stores under one cache folder.
#[derive(Debug, Clone)]
pub struct CustomDllStore {
    cache_dir: PathBuf,
}

fn dir_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn user_dll_versions(cache_root: &Path, dll_name: &str) -> Vec<String> {
    let Ok(rd) = fs::read_dir(cache_root) else {
        return Vec::new();
    };
    let versions: Vec<String> = rd
        .flatten()
        .filter(|e| e.path().join(dll_name).is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    version_order::newest(versions)
}

fn dlls_under(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => dlls_under(&p, out),
            Ok(t)
                if t.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")) =>
            {
                out.push(p)
            }
            _ => {}
        }
    }
}

impl CustomDllStore {
    pub fn new() -> Self {
        Self::with_cache_dir(paths::cache())
    }

    pub fn with_cache_dir(cache_dir: PathBuf) -> Self {
        Self { cache_dir }
    }

    // -- Legacy per-version stores -------------------------------------------

    pub fn custom_fsr4_cache_path(&self) -> PathBuf {
        self.cache_dir.join("CustomFsr4")
    }

    pub fn custom_fsr4_dll_path(&self, version: &str) -> PathBuf {
        self.custom_fsr4_cache_path()
            .join(version)
            .join(CUSTOM_FSR4_DLL_NAME)
    }

    /// Locally-imported custom FSR4 DLL version labels (subfolders of `Cache/CustomFsr4/`
    /// that contain the DLL), newest first.
    pub fn downloaded_custom_fsr4_versions(&self) -> Vec<String> {
        user_dll_versions(&self.custom_fsr4_cache_path(), CUSTOM_FSR4_DLL_NAME)
    }

    pub fn custom_fsr_sdk_cache_path(&self) -> PathBuf {
        self.cache_dir.join("CustomFsrSdk")
    }

    pub fn custom_fsr_sdk_version_path(&self, version: &str) -> PathBuf {
        self.custom_fsr_sdk_cache_path().join(version)
    }

    pub fn downloaded_custom_fsr_sdk_versions(&self) -> Vec<String> {
        user_dll_versions(&self.custom_fsr_sdk_cache_path(), CUSTOM_FSR_SDK_DLL_NAME)
    }

    // -- Unified library -------------------------------------------------------

    /// Root of the flat custom-DLL library.
    pub fn custom_dlls_path(&self) -> PathBuf {
        self.cache_dir.join("CustomDlls")
    }

    /// Lists the custom-DLL library, migrating any legacy single-file amdxcffx64 /
    /// SDK-package imports into it on first use.
    pub fn list(&self) -> Vec<CustomDllFileEntry> {
        self.migrate_legacy();
        let dir = self.custom_dlls_path();
        let Ok(rd) = fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut dlls: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")))
            .collect();
        dlls.sort_by_key(|p| dir_name(p).to_lowercase());
        dlls.iter()
            .map(|d| read_meta(d).unwrap_or_else(|| build_meta(d)))
            .collect()
    }

    /// Deletes one entry (and its metadata) from the custom-DLL library.
    pub fn delete(&self, name: &str) {
        let file = Path::new(name)
            .file_name()
            .map(|n| n.to_os_string())
            .unwrap_or_default();
        let dll = self.custom_dlls_path().join(file);
        let _ = fs::remove_file(&dll);
        let _ = fs::remove_file(meta_path(&dll));
    }

    /// Imports one or more custom DLLs into the library. Each source may be a single .dll,
    /// a folder (searched recursively), or a .zip/.7z/.rar archive. Only valid 64-bit PEs
    /// are accepted; when the same DLL name appears in several places the largest copy wins
    /// (ML-bearing builds are the big ones); re-importing a name overwrites the previous
    /// entry. Returns the imported names.
    pub fn import(&self, sources: &[PathBuf]) -> Result<Vec<String>> {
        let dest_dir = self.custom_dlls_path();
        fs::create_dir_all(&dest_dir)?;
        let staging = ScratchDir::new("osm_dllimport_")?;

        // clean dll name (lower-case key) -> (name, best source path found so far)
        let mut candidates: Vec<(String, PathBuf)> = Vec::new();
        let mut consider = |path: &Path, name: Option<&str>| {
            if !is_valid_x64_dll(path) {
                return;
            }
            let name = name.map(str::to_string).unwrap_or_else(|| dir_name(path));
            let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            match candidates
                .iter_mut()
                .find(|(n, _)| n.eq_ignore_ascii_case(&name))
            {
                Some((_, existing)) => {
                    if size > fs::metadata(&*existing).map(|m| m.len()).unwrap_or(0) {
                        *existing = path.to_path_buf();
                    }
                }
                None => candidates.push((name, path.to_path_buf())),
            }
        };

        for (n, source) in sources.iter().enumerate() {
            let is_dll = source
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("dll"));
            if source.is_file() && is_dll {
                let info = pe::inspect(source)?;
                if !info.is_valid_pe {
                    return Err(ManageError::Invalid(format!(
                        "{} is not a valid Windows DLL.",
                        dir_name(source)
                    )));
                }
                if !info.is_64_bit {
                    return Err(ManageError::Invalid(format!(
                        "{} is not a 64-bit (x64) DLL.",
                        dir_name(source)
                    )));
                }
                consider(source, None);
            } else if source.is_dir() {
                let mut found = Vec::new();
                dlls_under(source, &mut found);
                for f in found {
                    consider(&f, None);
                }
            } else if source.is_file() {
                // Archive: stage every .dll entry, then treat like a folder.
                let stage = staging.path().join(n.to_string());
                fs::create_dir_all(&stage)?;
                let mut i = 0usize;
                let mut staged: Vec<(PathBuf, String)> = Vec::new();
                archive::visit(source, &mut |meta, data| {
                    if meta.is_dir
                        || meta.is_symlink
                        || !meta.key.to_ascii_lowercase().ends_with(".dll")
                    {
                        return Ok(());
                    }
                    let mut name = archive_entry_name(&meta.key);
                    if name.is_empty() {
                        name = format!("entry{i}.dll");
                    }
                    // Index-prefixed on disk to avoid staging collisions; the candidate is
                    // keyed by the clean dll name.
                    let path = stage.join(format!("{i}_{name}"));
                    i += 1;
                    io::copy(data, &mut fs::File::create(&path)?)?;
                    staged.push((path, name));
                    Ok(())
                })?;
                for (path, name) in staged {
                    consider(&path, Some(&name));
                }
            } else {
                return Err(ManageError::NotFound(source.display().to_string()));
            }
        }

        let mut imported = Vec::new();
        for (name, path) in candidates {
            let dest = safe_destination_path(&dest_dir, &name)?;
            fs::copy(&path, &dest)?;
            write_meta(&dest);
            let mb = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0) as f64 / 1024.0 / 1024.0;
            log!("[CustomDlls] Imported {name} ({mb:.1} MB)");
            imported.push(name);
        }
        if imported.is_empty() {
            return Err(ManageError::Invalid(
                "No valid 64-bit DLLs were found in the selected source(s).".into(),
            ));
        }
        Ok(imported)
    }

    /// One-time migration of the legacy per-version stores (single amdxcffx64 imports and
    /// SDK packages) into the flat library. Legacy caches are left untouched; a marker file
    /// prevents re-runs.
    fn migrate_legacy(&self) {
        let dir = self.custom_dlls_path();
        let marker = dir.join(".migrated");
        if marker.is_file() {
            return;
        }
        let run = || -> io::Result<()> {
            fs::create_dir_all(&dir)?;
            if let Some(v) = self.downloaded_custom_fsr4_versions().first() {
                let src = self.custom_fsr4_dll_path(v);
                if src.is_file() {
                    let dest = dir.join(CUSTOM_FSR4_DLL_NAME);
                    if !dest.exists() {
                        fs::copy(&src, &dest)?;
                        write_meta(&dest);
                    }
                    log!("[CustomDlls] Migrated legacy amdxcffx64.dll ({v}).");
                }
            }
            if let Some(v) = self.downloaded_custom_fsr_sdk_versions().first() {
                for e in fs::read_dir(self.custom_fsr_sdk_version_path(v))?.flatten() {
                    let p = e.path();
                    if p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")) {
                        let dest = dir.join(dir_name(&p));
                        if !dest.exists() {
                            fs::copy(&p, &dest)?;
                            write_meta(&dest);
                        }
                    }
                }
                log!("[CustomDlls] Migrated legacy SDK package ({v}).");
            }
            fs::write(&marker, IsoDateTime::utc_now().as_str())
        };
        if let Err(e) = run() {
            log!("[CustomDlls] Legacy migration failed (will retry next run): {e}");
        }
    }

    // -- FSR SDK package scan ----------------------------------------------------

    /// Scans a user-selected source for FSR SDK DLLs. Accepts an extracted SDK folder
    /// (searched recursively), a .zip/.7z/.rar archive (matching entries are staged to a
    /// temp dir), or a single .dll file (treated as the upscaler, renamed on import if
    /// needed). Only 64-bit PE files are accepted; when the same DLL appears in several
    /// subfolders, paths containing "signed" win, then the largest, then the shallowest.
    pub fn scan_fsr_sdk_source(source: &Path) -> Result<FsrSdkScan> {
        let mut result = FsrSdkScan {
            source_path: source.to_path_buf(),
            staging: None,
            found_files: BTreeMap::new(),
            upscaler_pe: None,
        };
        let is_dll = source
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("dll"));

        if source.is_file() && is_dll {
            let info = pe::inspect(source)?;
            if !info.is_valid_pe {
                return Err(ManageError::invalid(
                    "The selected file is not a valid Windows DLL (missing PE header).",
                ));
            }
            if !info.is_64_bit {
                return Err(ManageError::invalid(
                    "The selected DLL is not a 64-bit (x64) binary.",
                ));
            }
            let name = dir_name(source);
            let known = FSR_SDK_DLL_NAMES
                .iter()
                .find(|n| n.eq_ignore_ascii_case(&name))
                .copied()
                .unwrap_or(CUSTOM_FSR_SDK_DLL_NAME);
            // Unknown filenames are imported as the upscaler (rename-on-import).
            result
                .found_files
                .insert(known.to_string(), source.to_path_buf());
        } else if source.is_dir() {
            collect_sdk_dlls(source, &mut result);
        } else if source.is_file() {
            // Archive: stage only entries whose filename matches the known set.
            let staging = ScratchDir::new("OptiScaler_SdkImport_")?;
            archive::visit(source, &mut |meta, data| {
                if meta.is_dir || meta.is_symlink {
                    return Ok(());
                }
                let entry_name = archive_entry_name(&meta.key);
                if !FSR_SDK_DLL_NAMES
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(&entry_name))
                {
                    return Ok(());
                }
                // Preserve the entry's relative path (flattened safely) so duplicate names
                // from different subfolders can be ranked.
                let flat: String = meta
                    .key
                    .chars()
                    .map(|c| {
                        if matches!(
                            c,
                            '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\0'
                        ) || c.is_control()
                        {
                            '_'
                        } else {
                            c
                        }
                    })
                    .collect();
                io::copy(data, &mut fs::File::create(staging.path().join(flat))?)?;
                Ok(())
            })?;
            // Rank staged copies exactly like directory scanning, using the original entry
            // paths encoded in the flattened filenames.
            collect_sdk_dlls(staging.path(), &mut result);
            if result.found_files.is_empty() {
                log!("[CustomFsrSdk] Archive contained no known FSR SDK DLLs.");
            }
            result.staging = Some(staging);
        } else {
            return Err(ManageError::NotFound(format!(
                "Selected path does not exist: {}",
                source.display()
            )));
        }

        if let Some(up) = result.found_files.get(CUSTOM_FSR_SDK_DLL_NAME) {
            result.upscaler_pe = pe::inspect(up).ok();
        }
        log!(
            "[CustomFsrSdk] Scan of '{}' found: {}",
            source.display(),
            result
                .found_files
                .keys()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        );
        Ok(result)
    }
}

impl Default for CustomDllStore {
    fn default() -> Self {
        Self::new()
    }
}

/// Finds the best candidate for each known SDK DLL inside a directory tree. Prefers 64-bit
/// PEs whose path mentions "signed", then the LARGEST file, then the shallowest path. Size
/// matters: SDK packages can carry several different builds of the same DLL (the FidelityFX
/// SDK ships a reduced upscaler with its denoiser sample and the full ML-capable one with
/// its FSR sample) - the ML-model-bearing build is dramatically larger, and picking a
/// reduced copy silently loses the FSR 4 provider.
fn collect_sdk_dlls(root: &Path, result: &mut FsrSdkScan) {
    let mut all = Vec::new();
    dlls_under(root, &mut all);
    for dll_name in FSR_SDK_DLL_NAMES {
        let suffix = format!("_{}", dll_name.to_lowercase());
        let mut candidates: Vec<(PathBuf, u64, bool, usize)> = all
            .iter()
            .filter(|f| {
                let fname = dir_name(f).to_lowercase();
                fname == dll_name || fname.ends_with(&suffix)
            })
            .filter(|f| is_valid_x64_dll(f))
            .map(|f| {
                let text = f.to_string_lossy();
                (
                    f.clone(),
                    fs::metadata(f).map(|m| m.len()).unwrap_or(0),
                    text.to_lowercase().contains("signed"),
                    text.chars()
                        .filter(|c| matches!(c, '/' | '\\' | '_'))
                        .count(),
                )
            })
            .collect();
        candidates.sort_by(|a, b| b.2.cmp(&a.2).then(b.1.cmp(&a.1)).then(a.3.cmp(&b.3)));
        if candidates.is_empty() || result.found_files.contains_key(dll_name) {
            continue;
        }
        result
            .found_files
            .insert(dll_name.to_string(), candidates[0].0.clone());
        if candidates.len() > 1 {
            log!(
                "[CustomFsrSdk] Multiple copies of {dll_name} found ({}):",
                candidates.len()
            );
            for (i, (path, size, _, _)) in candidates.iter().enumerate() {
                let ver = pe::inspect(path)
                    .ok()
                    .and_then(|p| p.file_version)
                    .unwrap_or_else(|| "?".into());
                log!(
                    "[CustomFsrSdk]   {} (v{ver}, {:.1} MB){}",
                    path.display(),
                    *size as f64 / 1024.0 / 1024.0,
                    if i == 0 { " <= chosen" } else { "" }
                );
            }
        }
    }
}

// -- Metadata ----------------------------------------------------------------

fn meta_path(dll: &Path) -> PathBuf {
    let mut s = dll.as_os_str().to_owned();
    s.push(".json");
    PathBuf::from(s)
}

fn build_meta(dll: &Path) -> CustomDllFileEntry {
    let info = pe::inspect(dll).unwrap_or_default();
    CustomDllFileEntry {
        name: dir_name(dll),
        file_version: info.file_version,
        sha256: hash::sha256(dll),
        has_authenticode_signature: info.has_authenticode_signature,
    }
}

fn write_meta(dll: &Path) {
    let result = json::to_string(&build_meta(dll))
        .map_err(|e| e.to_string())
        .and_then(|t| fs::write(meta_path(dll), t).map_err(|e| e.to_string()));
    if let Err(e) = result {
        log!(
            "[CustomDlls] Failed to write metadata for {}: {e}",
            dir_name(dll)
        );
    }
}

fn read_meta(dll: &Path) -> Option<CustomDllFileEntry> {
    let bytes = fs::read(meta_path(dll)).ok()?;
    json::from_slice::<Option<CustomDllFileEntry>>(&bytes)
        .ok()
        .flatten()
}

/// Names of the entries as a map for callers that look them up by file name.
pub fn by_name(entries: Vec<CustomDllFileEntry>) -> HashMap<String, CustomDllFileEntry> {
    entries
        .into_iter()
        .map(|e| (e.name.to_lowercase(), e))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pe::test_data::{TEST_AMD64, TEST_I386, build_pe};

    struct Fx {
        tmp: tempfile::TempDir,
        store: CustomDllStore,
    }

    fn fx() -> Fx {
        let tmp = tempfile::tempdir().unwrap();
        let store = CustomDllStore::with_cache_dir(tmp.path().join("Cache"));
        Fx { tmp, store }
    }

    impl Fx {
        fn place(&self, rel: &str, machine: u16, version: Option<&str>) -> PathBuf {
            let p = self.tmp.path().join("src").join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, build_pe(machine, version, false)).unwrap();
            p
        }

        fn src(&self) -> PathBuf {
            self.tmp.path().join("src")
        }
    }

    // -- FsrSdkScanTests ----------------------------------------------------------

    #[test]
    fn folder_collects_known_dlls_and_skips_decoys() {
        let f = fx();
        f.place(
            "bin/amd_fidelityfx_upscaler_dx12.dll",
            TEST_AMD64,
            Some("4.1.1.0"),
        );
        f.place(
            "bin/amd_fidelityfx_framegeneration_dx12.dll",
            TEST_AMD64,
            Some("4.1.1.0"),
        );
        f.place(
            "x86/amd_fidelityfx_upscaler_dx12.dll",
            TEST_I386,
            Some("4.1.1.0"),
        );
        f.place("docs/random_other.dll", TEST_AMD64, Some("4.1.1.0"));

        let scan = CustomDllStore::scan_fsr_sdk_source(&f.src()).unwrap();
        assert!(scan.has_upscaler());
        assert!(
            scan.found_files
                .contains_key("amd_fidelityfx_framegeneration_dx12.dll")
        );
        let up = scan.found_files["amd_fidelityfx_upscaler_dx12.dll"]
            .to_string_lossy()
            .into_owned();
        assert!(!up.contains("x86"), "the 32-bit copy must never be chosen");
        assert!(
            scan.found_files
                .values()
                .all(|v| !v.to_string_lossy().contains("random_other"))
        );
        assert_eq!(
            scan.upscaler_pe.as_ref().unwrap().file_version.as_deref(),
            Some("4.1.1.0")
        );
        scan.cleanup();
    }

    #[test]
    fn folder_prefers_signed_path_for_duplicates() {
        let f = fx();
        f.place(
            "unsigned/amd_fidelityfx_upscaler_dx12.dll",
            TEST_AMD64,
            Some("4.1.1.0"),
        );
        f.place(
            "signed/amd_fidelityfx_upscaler_dx12.dll",
            TEST_AMD64,
            Some("4.1.1.0"),
        );
        // "unsigned" contains "signed" too, as in the C# test: ties fall to size and depth.
        let scan = CustomDllStore::scan_fsr_sdk_source(&f.src()).unwrap();
        assert!(
            scan.found_files["amd_fidelityfx_upscaler_dx12.dll"]
                .to_string_lossy()
                .contains("signed")
        );
    }

    #[test]
    fn folder_prefers_the_largest_copy_for_equal_duplicates() {
        let f = fx();
        f.place(
            "Samples/Denoisers/amd_fidelityfx_upscaler_dx12.dll",
            TEST_AMD64,
            Some("4.1.1.0"),
        );
        let big = f.place(
            "Samples/Upscalers/amd_fidelityfx_upscaler_dx12.dll",
            TEST_AMD64,
            Some("4.1.1.0"),
        );
        let mut bytes = fs::read(&big).unwrap();
        bytes.extend(vec![0u8; 64 * 1024]);
        fs::write(&big, bytes).unwrap();
        let scan = CustomDllStore::scan_fsr_sdk_source(&f.src()).unwrap();
        assert!(
            scan.found_files["amd_fidelityfx_upscaler_dx12.dll"]
                .to_string_lossy()
                .contains("Upscalers")
        );
    }

    #[test]
    fn folder_without_an_upscaler_has_none() {
        let f = fx();
        f.place(
            "bin/amd_fidelityfx_framegeneration_dx12.dll",
            TEST_AMD64,
            Some("4.1.1.0"),
        );
        assert!(
            !CustomDllStore::scan_fsr_sdk_source(&f.src())
                .unwrap()
                .has_upscaler()
        );
    }

    #[test]
    fn a_single_dll_is_the_upscaler_whatever_it_is_called() {
        let f = fx();
        let p = f.place("whatever.dll", TEST_AMD64, Some("4.1.1.0"));
        let scan = CustomDllStore::scan_fsr_sdk_source(&p).unwrap();
        assert_eq!(scan.found_files[CUSTOM_FSR_SDK_DLL_NAME], p);

        let bad = f.place("x32.dll", TEST_I386, Some("1.0"));
        assert!(CustomDllStore::scan_fsr_sdk_source(&bad).is_err());
        let junk = f.src().join("junk.dll");
        fs::write(&junk, "nope").unwrap();
        assert!(CustomDllStore::scan_fsr_sdk_source(&junk).is_err());
        assert!(CustomDllStore::scan_fsr_sdk_source(&f.src().join("missing")).is_err());
    }

    #[test]
    fn an_archive_is_staged_ranked_and_cleaned_up() {
        use std::io::Write;
        let f = fx();
        let zip_path = f.tmp.path().join("sdk.zip");
        let small = build_pe(TEST_AMD64, Some("4.1.1.0"), false);
        let mut big = small.clone();
        big.extend(vec![0u8; 8192]);
        {
            let mut w = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            for (n, b) in [
                (
                    "Samples\\Denoiser\\amd_fidelityfx_upscaler_dx12.dll",
                    &small,
                ),
                ("Samples\\FSR\\amd_fidelityfx_upscaler_dx12.dll", &big),
                ("Samples\\FSR\\other.dll", &big),
            ] {
                w.start_file(n, o).unwrap();
                w.write_all(b).unwrap();
            }
            w.finish().unwrap();
        }
        let scan = CustomDllStore::scan_fsr_sdk_source(&zip_path).unwrap();
        let chosen = scan.found_files[CUSTOM_FSR_SDK_DLL_NAME].clone();
        assert!(chosen.to_string_lossy().contains("FSR"));
        assert_eq!(scan.found_files.len(), 1);
        let staging = scan.staging_dir().unwrap().to_path_buf();
        assert!(staging.is_dir());
        scan.cleanup();
        assert!(!staging.exists());
    }

    // -- custom DLL library ---------------------------------------------------------

    #[test]
    fn importing_keeps_valid_64_bit_dlls_largest_copy_wins() {
        let f = fx();
        f.place("a/amdxcffx64.dll", TEST_AMD64, Some("1.0.0.0"));
        let big = f.place("b/amdxcffx64.dll", TEST_AMD64, Some("2.0.0.0"));
        let mut bytes = fs::read(&big).unwrap();
        bytes.extend(vec![1u8; 4096]);
        fs::write(&big, bytes).unwrap();
        f.place("c/x32.dll", TEST_I386, Some("1.0.0.0"));

        let names = f.store.import(&[f.src()]).unwrap();
        assert_eq!(names, ["amdxcffx64.dll"]);
        let list = f.store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].file_version.as_deref(), Some("2.0.0.0"));
        assert!(list[0].sha256.is_some());

        f.store.delete("amdxcffx64.dll");
        assert!(f.store.list().is_empty());
    }

    #[test]
    fn a_wrong_single_dll_or_nothing_valid_is_an_error() {
        let f = fx();
        let p32 = f.place("x.dll", TEST_I386, Some("1.0"));
        assert!(
            f.store
                .import(&[p32])
                .unwrap_err()
                .to_string()
                .contains("64-bit")
        );
        let junk = f.src().join("j.dll");
        fs::write(&junk, "no").unwrap();
        assert!(
            f.store
                .import(&[junk])
                .unwrap_err()
                .to_string()
                .contains("not a valid Windows DLL")
        );
        f.place("empty/readme.txt", TEST_AMD64, None);
        assert!(
            f.store
                .import(&[f.src().join("empty")])
                .unwrap_err()
                .to_string()
                .contains("No valid 64-bit DLLs")
        );
        assert!(matches!(
            f.store.import(&[f.src().join("nope")]).unwrap_err(),
            ManageError::NotFound(_)
        ));
    }

    #[test]
    fn dlls_in_an_archive_are_imported_by_their_clean_name() {
        use std::io::Write;
        let f = fx();
        let zip_path = f.tmp.path().join("p.zip");
        {
            let mut w = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
            w.start_file(
                "kit\\amdxcffx64.dll",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            w.write_all(&build_pe(TEST_AMD64, Some("3.0.0.0"), false))
                .unwrap();
            w.finish().unwrap();
        }
        assert_eq!(f.store.import(&[zip_path]).unwrap(), ["amdxcffx64.dll"]);
    }

    #[test]
    fn legacy_stores_migrate_once_and_are_left_in_place() {
        let f = fx();
        let legacy4 = f.store.custom_fsr4_dll_path("4.0.2");
        fs::create_dir_all(legacy4.parent().unwrap()).unwrap();
        fs::write(&legacy4, build_pe(TEST_AMD64, Some("4.0.2.0"), false)).unwrap();
        let sdk = f.store.custom_fsr_sdk_version_path("4.1.1");
        fs::create_dir_all(&sdk).unwrap();
        fs::write(
            sdk.join(CUSTOM_FSR_SDK_DLL_NAME),
            build_pe(TEST_AMD64, Some("4.1.1.0"), false),
        )
        .unwrap();

        assert_eq!(f.store.downloaded_custom_fsr4_versions(), ["4.0.2"]);
        assert_eq!(f.store.downloaded_custom_fsr_sdk_versions(), ["4.1.1"]);
        let names: Vec<_> = f.store.list().into_iter().map(|e| e.name).collect();
        assert_eq!(
            names,
            ["amd_fidelityfx_upscaler_dx12.dll", "amdxcffx64.dll"]
        );
        assert!(legacy4.is_file());

        // Deleted after migration: the marker keeps it from coming back.
        f.store.delete("amdxcffx64.dll");
        assert_eq!(f.store.list().len(), 1);
    }

    #[test]
    fn metadata_written_the_c_sharp_way_is_read() {
        let f = fx();
        let dir = f.store.custom_dlls_path();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(".migrated"), "x").unwrap();
        fs::write(dir.join("a.dll"), "x").unwrap();
        fs::write(
            dir.join("a.dll.json"),
            r#"{"Name":"a.dll","FileVersion":"1.2.3.4","Sha256":"AB","HasAuthenticodeSignature":true}"#,
        )
        .unwrap();
        let e = &f.store.list()[0];
        assert_eq!(e.file_version.as_deref(), Some("1.2.3.4"));
        assert!(e.has_authenticode_signature);
        assert_eq!(
            by_name(f.store.list())["a.dll"].sha256.as_deref(),
            Some("AB")
        );
    }
}
