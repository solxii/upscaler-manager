// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Components/DllRepository.cs and Services/DllRepositoryService.cs: the DLSS
//! Swapper project's archive of vendor upscaler DLLs, as a download source.
//!
//! why this app links to that archive and never mirrors it: the files are hosted by one
//! volunteer, and Nvidia's licence says the SDK "may not be distributed or sublicensed as
//! a stand-alone product". So the bytes come from their host on an explicit press, and the
//! whole source has a switch (`SwapRepositoryDownloads`). There is no FSR 4 in the
//! manifest, so this does not replace the OptiScaler route.
//!
//! The index is cached on disk and re-fetched only when stale; a stale copy beats no list
//! when the network is down. A zip is checked against the manifest's hash before it is
//! opened and the extracted DLL before it is filed. No Authenticode check (there is no
//! wintrust on Linux): the manifest's recorded signature state is shown instead.
//!
//! Left to the caller: marking `InLibrary` (a closure here), the final import into the
//! DLL library (a closure) and `DescribeBuild` (needs the FidelityFX version module).

use super::client::{CancelToken, HttpClient};
use super::download::{DownloadOptions, Transfer, download_to_file};
use super::{NetError, Result};
use crate::archive::{self, ScratchDir};
use crate::log;
use crate::models::version_order::compare_descending;
use md5::{Digest, Md5};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// The index: a half-megabyte JSON file listing every archived build with its URL and hashes.
pub const MANIFEST_URL: &str = "https://beeradmoore.github.io/dlss-swapper/manifest.json";
/// Where the archive comes from, for the row that says so.
pub const SOURCE_NAME: &str = "DLSS Swapper";
/// The project page, so a user can judge the source themselves. Shown, never fetched.
pub const PROJECT_URL: &str = "https://github.com/beeradmoore/dlss-swapper";

/// How long a cached manifest is trusted. A day: builds appear every few weeks at most.
pub const MANIFEST_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepositoryFile {
    /// The manifest's own key for this file's build list.
    pub manifest_key: &'static str,
    /// The file as it sits in a game folder.
    pub file_name: &'static str,
    /// Who wrote the library, not who hosts it.
    pub vendor: &'static str,
}

/// All nine files the manifest carries, keyed by its own naming.
pub const ALL: [RepositoryFile; 9] = [
    RepositoryFile {
        manifest_key: "dlss",
        file_name: "nvngx_dlss.dll",
        vendor: "Nvidia",
    },
    RepositoryFile {
        manifest_key: "dlss_g",
        file_name: "nvngx_dlssg.dll",
        vendor: "Nvidia",
    },
    RepositoryFile {
        manifest_key: "dlss_d",
        file_name: "nvngx_dlssd.dll",
        vendor: "Nvidia",
    },
    RepositoryFile {
        manifest_key: "xess",
        file_name: "libxess.dll",
        vendor: "Intel",
    },
    RepositoryFile {
        manifest_key: "xess_dx11",
        file_name: "libxess_dx11.dll",
        vendor: "Intel",
    },
    RepositoryFile {
        manifest_key: "xess_fg",
        file_name: "libxess_fg.dll",
        vendor: "Intel",
    },
    RepositoryFile {
        manifest_key: "xell",
        file_name: "libxell.dll",
        vendor: "Intel",
    },
    RepositoryFile {
        manifest_key: "fsr_31_dx12",
        file_name: "amd_fidelityfx_dx12.dll",
        vendor: "AMD",
    },
    RepositoryFile {
        manifest_key: "fsr_31_vk",
        file_name: "amd_fidelityfx_vk.dll",
        vendor: "AMD",
    },
];

/// What the archive holds for this file name (case-insensitive), or `None`.
pub fn for_file(file_name: Option<&str>) -> Option<&'static RepositoryFile> {
    let name = file_name?;
    ALL.iter().find(|f| f.file_name.eq_ignore_ascii_case(name))
}

/// True when the archive carries builds of this file.
pub fn covers(file_name: Option<&str>) -> bool {
    for_file(file_name).is_some()
}

/// One archived build, before anything has been downloaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryBuild {
    pub file_name: String,
    /// The file version as the binary reports it; the library and the "in the game now"
    /// row key on it, the manifest's other version fields are labels.
    pub version: String,
    /// The vendor's own name for the build (the FSR marketing version for FidelityFX,
    /// Nvidia's branch label for DLSS), or empty.
    pub label: String,
    /// Where the archive says the file came from, e.g. a game.
    pub provenance: String,
    pub download_url: String,
    pub zip_md5: String,
    pub dll_md5: String,
    pub file_size: i64,
    pub zip_file_size: i64,
    pub is_dev_file: bool,
    pub signature_valid: bool,
    pub in_library: bool,
}

fn text(element: &serde_json::Value, name: &str) -> String {
    element
        .get(name)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn number(element: &serde_json::Value, name: &str) -> i64 {
    element.get(name).and_then(|v| v.as_i64()).unwrap_or(0)
}

fn flag(element: &serde_json::Value, name: &str) -> bool {
    element.get(name).and_then(|v| v.as_bool()).unwrap_or(false)
}

/// Builds out of a manifest, for one file. An error page or truncated body is no builds.
pub fn parse_builds(json: &str, file: &RepositoryFile) -> Vec<RepositoryBuild> {
    let Ok(doc) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    let Some(list) = doc
        .as_object()
        .and_then(|o| o.get(file.manifest_key))
        .and_then(|l| l.as_array())
    else {
        return Vec::new();
    };
    let mut builds = Vec::new();
    for element in list.iter().filter(|e| e.is_object()) {
        let (version, url, zip_md5) = (
            text(element, "version"),
            text(element, "download_url"),
            text(element, "zip_md5_hash"),
        );
        // A row without these three cannot be offered: nothing to label it with, nowhere
        // to fetch it from, or no way to tell a truncated transfer from a good one.
        if version.is_empty() || url.is_empty() || zip_md5.is_empty() {
            continue;
        }
        // additional_label carries the FSR marketing version for the FidelityFX runtimes;
        // internal_name is the fallback and holds DLSS's branch labels.
        let additional = text(element, "additional_label");
        let label = if additional.is_empty() {
            text(element, "internal_name")
        } else {
            additional
        };
        builds.push(RepositoryBuild {
            file_name: file.file_name.to_string(),
            version,
            label,
            provenance: text(element, "dll_source"),
            download_url: url,
            zip_md5,
            dll_md5: text(element, "md5_hash"),
            file_size: number(element, "file_size"),
            zip_file_size: number(element, "zip_file_size"),
            is_dev_file: flag(element, "is_dev_file"),
            signature_valid: flag(element, "is_signature_valid"),
            in_library: false,
        });
    }
    builds
}

/// Provenance for the library row: who hosts it, and where they say the file came from.
pub fn source_label_for(build: &RepositoryBuild) -> String {
    if build.provenance.is_empty() {
        format!("from the {SOURCE_NAME} archive")
    } else {
        format!("from the {SOURCE_NAME} archive ({})", build.provenance)
    }
}

/// A size for the row, so a 7 MB row reads differently from an 80 MB one.
pub fn describe_size(bytes: i64) -> String {
    let trim = |v: f64| {
        let s = format!("{v:.1}");
        s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
    };
    match bytes {
        b if b <= 0 => String::new(),
        b if b < 1024 * 1024 => format!("{} KB", trim(b as f64 / 1024.0)),
        b => format!("{} MB", trim(b as f64 / (1024.0 * 1024.0))),
    }
}

/// MD5, which is what the manifest records: confirms a transfer arrived intact and
/// matches the index, not a security boundary. Uppercase hex.
pub fn md5_of(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Md5::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode_upper(hasher.finalize()))
}

#[derive(Debug)]
pub struct DllRepositoryService {
    http: HttpClient,
    cache_dir: PathBuf,
    manifest_url: String,
    enabled: bool,
    memory: Mutex<Option<String>>,
}

impl DllRepositoryService {
    /// `enabled` is the `SwapRepositoryDownloads` setting: when off, nothing is fetched
    /// and nothing is listed.
    pub fn new(http: HttpClient, enabled: bool) -> Self {
        Self {
            http,
            cache_dir: Self::default_root(),
            manifest_url: MANIFEST_URL.to_string(),
            enabled,
            memory: Mutex::new(None),
        }
    }

    pub fn default_root() -> PathBuf {
        crate::paths::cache().join("DllRepository")
    }

    pub fn with_cache_dir(mut self, dir: PathBuf) -> Self {
        self.cache_dir = dir;
        self
    }

    pub fn with_manifest_url(mut self, url: &str) -> Self {
        self.manifest_url = url.to_string();
        self
    }

    /// Where the cached index lives, for the Storage page.
    pub fn root(&self) -> &Path {
        &self.cache_dir
    }

    fn cache_path(&self) -> PathBuf {
        self.cache_dir.join("manifest.json")
    }

    fn is_stale(&self) -> bool {
        fs::metadata(self.cache_path())
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .map(|age| age > MANIFEST_MAX_AGE)
            .unwrap_or(true)
    }

    /// Loads the index ahead of need, so the swap picker opens on a current list.
    pub fn warm(&self, cancel: &CancelToken) {
        let _ = self.manifest(cancel);
    }

    /// The manifest text, from memory, then disk, then the network. `None` when all
    /// fail, which is not an error: this is an extra route and every other source still
    /// works without it.
    pub fn manifest(&self, cancel: &CancelToken) -> Option<String> {
        if !self.enabled {
            return None;
        }
        let mut memory = self.memory.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(json) = memory.as_ref() {
            return Some(json.clone());
        }
        let cached = fs::read_to_string(self.cache_path()).ok();
        if let Some(json) = cached.as_ref().filter(|_| !self.is_stale()) {
            *memory = Some(json.clone());
            return memory.clone();
        }
        log!("[Repository] Fetching the {SOURCE_NAME} index.");
        let fetched = self.fetch_manifest(cancel);
        match fetched {
            Ok(json) => {
                self.write_cache(&json);
                *memory = Some(json);
            }
            Err(e) => {
                // A stale index is far better than none: it lists builds that were real
                // yesterday, and every download is hash-checked anyway.
                log!(
                    "[Repository] Could not fetch the index: {e}{}",
                    if cached.is_some() {
                        " Using the cached copy."
                    } else {
                        ""
                    }
                );
                *memory = cached;
            }
        }
        memory.clone()
    }

    fn fetch_manifest(&self, cancel: &CancelToken) -> Result<String> {
        let mut resp = self.http.get_with_retry(&self.manifest_url, &[], cancel)?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(NetError::Status {
                status,
                url: self.manifest_url.clone(),
            });
        }
        let body = super::client::read_text(&mut resp)?;
        // Parse before storing: an error page served with a 200 would otherwise replace
        // a good cache with something unusable.
        serde_json::from_str::<serde_json::Value>(&body)
            .map_err(|e| NetError::Json(e.to_string()))?;
        Ok(body)
    }

    fn write_cache(&self, json: &str) {
        let result =
            fs::create_dir_all(&self.cache_dir).and_then(|()| fs::write(self.cache_path(), json));
        if let Err(e) = result {
            // Not fatal: the list is already in memory for this session.
            log!("[Repository] Could not cache the index: {e}");
        }
    }

    /// What the archive holds for this file, newest first. Empty when the archive does
    /// not cover it, or when there is no index to read. `in_library(file, version)` marks
    /// builds the DLL library already has.
    pub fn available(
        &self,
        file_name: &str,
        in_library: &dyn Fn(&str, &str) -> bool,
        cancel: &CancelToken,
    ) -> Vec<RepositoryBuild> {
        let Some(file) = for_file(Some(file_name)) else {
            return Vec::new();
        };
        let Some(json) = self.manifest(cancel) else {
            return Vec::new();
        };
        let mut builds = parse_builds(&json, file);
        for b in &mut builds {
            b.in_library = in_library(&b.file_name, &b.version);
        }
        builds.sort_by(|a, b| compare_descending(&a.version, &b.version));
        builds
    }

    /// Drops the cached index, so the next listing fetches a fresh one.
    pub fn forget_cached_index(&self) {
        let mut memory = self.memory.lock().unwrap_or_else(|e| e.into_inner());
        *memory = None;
        let _ = fs::remove_file(self.cache_path());
    }

    /// Fetches one archived build and hands the extracted DLL to `import`, which files
    /// it in the library and returns what the caller wants back.
    ///
    /// Three gates, in this order: the archive's bytes against the manifest's zip hash,
    /// the extracted DLL against the manifest's file hash, and then whatever `import`
    /// checks (the 64-bit-PE-with-a-version check a hand-imported file gets). A download
    /// is not more trustworthy than a local file, so it does not skip the last one.
    pub fn download<T>(
        &self,
        build: &RepositoryBuild,
        progress: Option<&mut dyn FnMut(Transfer)>,
        cancel: &CancelToken,
        import: impl FnOnce(&Path) -> Result<T>,
    ) -> Result<T> {
        if !self.enabled {
            return Err(NetError::Disabled);
        }
        let staging = ScratchDir::new("um-repo-")?;
        let archive_path = staging.path().join("build.zip");
        let dll_path = staging.path().join(&build.file_name);

        log!(
            "[Repository] Downloading {} {} from {SOURCE_NAME}.",
            build.file_name,
            build.version
        );
        download_to_file(
            &self.http,
            &build.download_url,
            &archive_path,
            DownloadOptions {
                progress,
                cancel: cancel.clone(),
                ..Default::default()
            },
        )?;

        let archive_hash = md5_of(&archive_path)?;
        if !archive_hash.eq_ignore_ascii_case(&build.zip_md5) {
            return Err(NetError::HashMismatch(format!(
                "The downloaded archive does not match what the index says it should be ({archive_hash} rather than {}). Nothing was added.",
                build.zip_md5.to_uppercase()
            )));
        }

        archive::extract_named(&archive_path, &build.file_name, &dll_path)?;

        let dll_hash = md5_of(&dll_path)?;
        if !build.dll_md5.is_empty() && !dll_hash.eq_ignore_ascii_case(&build.dll_md5) {
            return Err(NetError::HashMismatch(format!(
                "{} inside the archive does not match what the index says it should be ({dll_hash} rather than {}). Nothing was added.",
                build.file_name,
                build.dll_md5.to_uppercase()
            )));
        }

        let result = import(&dll_path)?;
        log!(
            "[Repository] Added {} {} from {SOURCE_NAME}.",
            build.file_name,
            build.version
        );
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
