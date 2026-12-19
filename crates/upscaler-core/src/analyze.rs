// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! In-game detection. Replaces Services/GameAnalyzerService.cs (and the small slice of
//! Services/AntiCheat.cs it needs).
//!
//! Walks a game folder once and reports which upscaling technologies it carries: DLSS,
//! FSR, XeSS, frame generation, OptiScaler, and every catalogued file individually.
//!
//! # For the scanner
//!
//! Use [`GameAnalyzer`], which [`GameAnalyzerService`] implements:
//! `analyzer.analyze_game(&mut game, force_refresh)` fills the detection fields of a
//! [`Game`] (served from the in-memory cache while the folder is unchanged). Without a
//! `Game`, [`analyze`] takes the folder and returns a [`GameAnalysis`], whose
//! `detected_components` is the per-file list; [`GameAnalysis::apply_to`] copies it onto a
//! game. The backup store belongs to another module, so what the analyzer needs from it is
//! the small [`AnalyzerHost`] trait; [`NoHost`] answers "nothing".
//!
//! # Cost
//!
//! One directory walk, then PE version resources and (only for the two FidelityFX runtimes
//! whose version resource is an SDK build number) one provider-table read. Nothing is
//! hashed, and nothing touches the network.

use crate::components::{catalog, fidelityfx_version, walk};
use crate::models::version_order::Version;
use crate::models::{ComponentSource, DetectedComponent, Game, InstallationManifest, IsoDateTime};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const DLSS_NAMES: [&str; 1] = ["nvngx_dlss.dll"];
const DLSS_FRAME_GEN_NAMES: [&str; 1] = ["nvngx_dlssg.dll"];
const FSR_NAMES: [&str; 9] = [
    "amd_fidelityfx_dx12.dll",
    "amd_fidelityfx_vk.dll",
    "amd_fidelityfx_upscaler_dx12.dll",
    "amd_fidelityfx_loader_dx12.dll",
    "ffx_fsr2_api_x64.dll",
    "ffx_fsr2_api_dx12_x64.dll",
    "ffx_fsr2_api_vk_x64.dll",
    "ffx_fsr3_api_x64.dll",
    "ffx_fsr3_api_dx12_x64.dll",
];
const XESS_NAMES: [&str; 1] = ["libxess.dll"];

const MANIFEST_NAME: &str = "optiscaler_manifest.json";
const LOG_NAME: &str = "optiscaler.log";
const INI_NAME: &str = "OptiScaler.ini";

/// What the cached analysis is expected to contain: 1 was component detection, 2 added
/// `DetectedComponent.FsrVersion`.
///
/// why: bump this whenever a scan starts producing something it did not before. The cache is
/// keyed on the game folder's write stamp and nothing else, so an unchanged folder serves an
/// answer from an older build of this app indefinitely.
const ANALYSIS_SCHEMA_VERSION: i32 = 3;

// ---------------------------------------------------------------------------------------
// What the analyzer needs from the rest of the app
// ---------------------------------------------------------------------------------------

/// What the analyzer needs from the backup store and installer, which other modules own.
pub trait AnalyzerHost: Send + Sync {
    /// The install manifest kept in the external backup store for this game directory, or
    /// `None` when the store holds no valid backup for it (`HasValidBackup` and
    /// `LoadManifest` together).
    fn external_manifest(&self, game_dir: &Path) -> Option<InstallationManifest>;

    /// Finishes or rolls back an install that never committed
    /// (`RecoverIncompleteInstallIfNeeded`). Errors are the host's to swallow.
    fn recover_incomplete_install(&self, game_dir: &Path);
}

/// A host with no backup store: only the manifest, log and ini inside the game are used.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoHost;

impl AnalyzerHost for NoHost {
    fn external_manifest(&self, _game_dir: &Path) -> Option<InstallationManifest> {
        None
    }
    fn recover_incomplete_install(&self, _game_dir: &Path) {}
}

/// The analyzer as the scanner sees it.
pub trait GameAnalyzer {
    /// Fills the detection fields of `game` from its install folder. Does nothing when the
    /// folder is missing. `force_refresh` skips the cache.
    fn analyze_game(&self, game: &mut Game, force_refresh: bool);
}

/// The default [`GameAnalyzer`].
pub struct GameAnalyzerService {
    host: Box<dyn AnalyzerHost>,
}

impl GameAnalyzerService {
    pub fn new(host: Box<dyn AnalyzerHost>) -> Self {
        Self { host }
    }
}

impl Default for GameAnalyzerService {
    fn default() -> Self {
        Self::new(Box::new(NoHost))
    }
}

impl GameAnalyzer for GameAnalyzerService {
    fn analyze_game(&self, game: &mut Game, force_refresh: bool) {
        analyze_game(game, self.host.as_ref(), force_refresh);
    }
}

// ---------------------------------------------------------------------------------------
// Result
// ---------------------------------------------------------------------------------------

/// Everything the analyzer finds in one game folder. The same shape as the C# analysis
/// cache entry, minus its stamp.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameAnalysis {
    pub dlss_version: Option<String>,
    pub dlss_path: Option<String>,
    pub dlss_frame_gen_version: Option<String>,
    pub dlss_frame_gen_path: Option<String>,
    pub fsr_version: Option<String>,
    pub fsr_path: Option<String>,
    pub xess_version: Option<String>,
    pub xess_path: Option<String>,
    pub is_optiscaler_installed: bool,
    pub optiscaler_version: Option<String>,
    /// Every catalogued file, individually, upscalers first.
    pub detected_components: Vec<DetectedComponent>,
    pub anti_cheat: Option<String>,
}

impl GameAnalysis {
    /// Copies the detection fields onto `game`.
    pub fn apply_to(&self, game: &mut Game) {
        game.dlss_version = self.dlss_version.clone();
        game.dlss_path = self.dlss_path.clone();
        game.dlss_frame_gen_version = self.dlss_frame_gen_version.clone();
        game.dlss_frame_gen_path = self.dlss_frame_gen_path.clone();
        game.fsr_version = self.fsr_version.clone();
        game.fsr_path = self.fsr_path.clone();
        game.xess_version = self.xess_version.clone();
        game.xess_path = self.xess_path.clone();
        game.is_optiscaler_installed = self.is_optiscaler_installed;
        game.optiscaler_version = self.optiscaler_version.clone();
        game.detected_components = self.detected_components.clone();
        game.anti_cheat = self.anti_cheat.clone();
    }

    /// The detection fields of `game`.
    pub fn from_game(game: &Game) -> Self {
        Self {
            dlss_version: game.dlss_version.clone(),
            dlss_path: game.dlss_path.clone(),
            dlss_frame_gen_version: game.dlss_frame_gen_version.clone(),
            dlss_frame_gen_path: game.dlss_frame_gen_path.clone(),
            fsr_version: game.fsr_version.clone(),
            fsr_path: game.fsr_path.clone(),
            xess_version: game.xess_version.clone(),
            xess_path: game.xess_path.clone(),
            is_optiscaler_installed: game.is_optiscaler_installed,
            optiscaler_version: game.optiscaler_version.clone(),
            detected_components: game.detected_components.clone(),
            anti_cheat: game.anti_cheat.clone(),
        }
    }
}

// ---------------------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------------------

/// `Path.GetFullPath`: absolute, with `.` and `..` resolved lexically (symlinks are not
/// followed).
fn full_path(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// A path as a case-insensitive set/map key, the way the C# analyzer compares them.
fn key_of(path: &Path) -> String {
    full_path(path).to_string_lossy().to_lowercase()
}

fn make_relative(install_path: &Path, full: &Path) -> String {
    match full.strip_prefix(full_path(install_path)) {
        Ok(rel) if rel.as_os_str().is_empty() => ".".to_string(),
        Ok(rel) => rel.to_string_lossy().into_owned(),
        Err(_) => full.to_string_lossy().into_owned(),
    }
}

// ---------------------------------------------------------------------------------------
// Anti-cheat (stand-in for Services/AntiCheat.cs)
// ---------------------------------------------------------------------------------------

/// Which kernel-level anti-cheat a game ships, if any. OptiScaler and replacement DLLs
/// change what a game loads, which is exactly what these exist to catch, so a game that
/// carries one is flagged before anything is installed into it.
///
/// Private stand-in: AntiCheat.cs is not in this module's list. Same marker table and the
/// same Steam install-script check.
mod anti_cheat {
    use std::path::Path;

    const EASY_ANTI_CHEAT: &str = "Easy Anti-Cheat";
    const BATTLEYE: &str = "BattlEye";
    const DENUVO: &str = "Denuvo Anti-Cheat";

    pub(super) const MARKERS: [(&str, &str); 10] = [
        ("start_protected_game.exe", EASY_ANTI_CHEAT),
        ("EasyAntiCheat_EOS.exe", EASY_ANTI_CHEAT),
        ("EasyAntiCheat_EOS_Setup.exe", EASY_ANTI_CHEAT),
        ("EasyAntiCheat_x64.dll", EASY_ANTI_CHEAT),
        ("EasyAntiCheat_Setup.exe", EASY_ANTI_CHEAT),
        ("BEService.exe", BATTLEYE),
        ("BEService_x64.exe", BATTLEYE),
        ("BEClient_x64.dll", BATTLEYE),
        ("AntiCheatInstaller.exe", DENUVO),
        ("Elytra-Setup.msi", DENUVO),
    ];

    /// The anti-cheat named by any of these file names, or `None`.
    pub(super) fn from_files<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<String> {
        names.into_iter().find_map(|name| {
            MARKERS
                .iter()
                .find(|(marker, _)| marker.eq_ignore_ascii_case(name))
                .map(|(_, found)| found.to_string())
        })
    }

    /// The anti-cheat a Steam install script in the game's root declares, or `None`. Steam
    /// installs some anti-cheats on first launch, so their files are not on disk until then
    /// - but the script that installs them is.
    pub(super) fn from_steam_install_scripts(root: &Path) -> Option<String> {
        let entries = match std::fs::read_dir(root) {
            Ok(e) => e,
            Err(e) => {
                crate::log!(
                    "[AntiCheat] Could not read install scripts in '{}': {e}",
                    root.display()
                );
                return None;
            }
        };
        let mut scripts: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("vdf")))
            .collect();
        scripts.sort();
        for vdf in scripts {
            let text = match std::fs::read(&vdf) {
                Ok(bytes) => String::from_utf8_lossy(&bytes).to_lowercase(),
                Err(e) => {
                    crate::log!(
                        "[AntiCheat] Could not read install scripts in '{}': {e}",
                        root.display()
                    );
                    return None;
                }
            };
            if text.contains("battleye") {
                return Some(BATTLEYE.to_string());
            }
            if text.contains("easyanticheat") || text.contains("easy anti-cheat") {
                return Some(EASY_ANTI_CHEAT.to_string());
            }
            if text.contains("anticheat") || text.contains("anti-cheat") {
                return Some("an anti-cheat".to_string());
            }
        }
        None
    }
}

// ---------------------------------------------------------------------------------------
// File collection
// ---------------------------------------------------------------------------------------

/// Relevant files by name (case-insensitive), in the order each name was first seen.
#[derive(Default)]
struct Collected {
    order: Vec<String>,
    files: HashMap<String, (String, Vec<PathBuf>)>,
}

impl Collected {
    fn add(&mut self, name: &str, path: PathBuf) {
        let key = name.to_lowercase();
        match self.files.get_mut(&key) {
            Some((_, list)) => list.push(path),
            None => {
                self.order.push(key.clone());
                self.files.insert(key, (name.to_string(), vec![path]));
            }
        }
    }

    fn get(&self, name: &str) -> &[PathBuf] {
        self.files
            .get(&name.to_lowercase())
            .map_or(&[], |(_, list)| list.as_slice())
    }

    /// (name as first seen, paths), in first-seen order.
    fn entries(&self) -> impl Iterator<Item = (&str, &[PathBuf])> {
        self.order
            .iter()
            .filter_map(|k| self.files.get(k))
            .map(|(name, list)| (name.as_str(), list.as_slice()))
    }
}

/// Every file name worth noticing, lower-cased: the version-detection names, the OptiScaler
/// markers, the anti-cheat markers and everything the details view can describe - add-ons
/// and runtimes included, not just the four technologies the game list summarises.
fn target_file_names() -> std::collections::HashSet<String> {
    let mut set: std::collections::HashSet<String> = [MANIFEST_NAME, LOG_NAME, INI_NAME]
        .into_iter()
        .chain(DLSS_NAMES)
        .chain(DLSS_FRAME_GEN_NAMES)
        .chain(FSR_NAMES)
        .chain(XESS_NAMES)
        .chain(anti_cheat::MARKERS.iter().map(|(m, _)| *m))
        .chain(catalog::file_names())
        .map(str::to_lowercase)
        .collect();
    set.shrink_to_fit();
    set
}

/// Traverses the game directory once and classifies all relevant files by name.
fn collect_relevant_files(root: &Path) -> Collected {
    let targets = target_file_names();
    let mut result = Collected::default();
    walk::for_each_file(root, true, |path| {
        if let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned())
            && targets.contains(&name.to_lowercase())
        {
            result.add(&name, path.to_path_buf());
        }
        true
    });
    result
}

// ---------------------------------------------------------------------------------------
// Version reading
// ---------------------------------------------------------------------------------------

/// The file version of a PE, read from the resource section alone (at most 4 MB of it)
/// rather than the whole file. `"0.0.0.0"` when the file is not a PE, has no version
/// resource or cannot be read.
fn read_pe_file_version(path: &Path) -> String {
    pe_file_version(path).unwrap_or_else(|| "0.0.0.0".to_string())
}

fn pe_file_version(path: &Path) -> Option<String> {
    fn at(f: &mut fs::File, offset: u64, len: usize) -> Option<Vec<u8>> {
        f.seek(SeekFrom::Start(offset)).ok()?;
        let mut buf = vec![0u8; len];
        f.read_exact(&mut buf).ok()?;
        Some(buf)
    }
    fn u16_at(f: &mut fs::File, offset: u64) -> Option<u16> {
        at(f, offset, 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }
    fn u32_at(f: &mut fs::File, offset: u64) -> Option<u32> {
        at(f, offset, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    let mut f = fs::File::open(path).ok()?;
    if u16_at(&mut f, 0)? != 0x5A4D {
        return None;
    }
    let pe = u64::from(u32_at(&mut f, 0x3C)?);
    if u32_at(&mut f, pe)? != 0x0000_4550 {
        return None;
    }
    let sections = u64::from(u16_at(&mut f, pe + 6)?);
    let opt_size = u64::from(u16_at(&mut f, pe + 20)?);
    let opt = pe + 24;
    let is64 = u16_at(&mut f, opt)? == 0x20B;

    // DataDirectory[2] is the resource table: PE32 data directories start at offset 96 of
    // the optional header, PE32+ at 112.
    let dir = opt + if is64 { 112 } else { 96 } + 16;
    let rsrc_rva = u32_at(&mut f, dir)?;
    let rsrc_size = u32_at(&mut f, dir + 4)?;
    if rsrc_rva == 0 || rsrc_size == 0 {
        return None;
    }

    // The section containing the resource RVA.
    let mut rsrc_offset: u32 = 0;
    let table = opt + opt_size;
    for i in 0..sections {
        let h = at(&mut f, table + i * 40, 40)?;
        let va = u32::from_le_bytes([h[12], h[13], h[14], h[15]]);
        let raw_size = u32::from_le_bytes([h[16], h[17], h[18], h[19]]);
        let raw = u32::from_le_bytes([h[20], h[21], h[22], h[23]]);
        if va <= rsrc_rva && u64::from(rsrc_rva) < u64::from(va) + u64::from(raw_size) {
            rsrc_offset = raw.wrapping_add(rsrc_rva - va);
            break;
        }
    }
    if rsrc_offset == 0 {
        return None;
    }

    // Version resources are tiny: cap the read at 4 MB, and at what the file really holds.
    f.seek(SeekFrom::Start(u64::from(rsrc_offset))).ok()?;
    let mut data = Vec::new();
    (&mut f)
        .take(u64::from(rsrc_size.min(4 * 1024 * 1024)))
        .read_to_end(&mut data)
        .ok()?;

    // VS_FIXEDFILEINFO: signature FEEF04BD, then dwStrucVersion 0x00010000.
    for i in 0..data.len().saturating_sub(19) {
        if data[i..i + 4] != [0xBD, 0x04, 0xEF, 0xFE] {
            continue;
        }
        let word = |o: usize| {
            u32::from_le_bytes([
                data[i + o],
                data[i + o + 1],
                data[i + o + 2],
                data[i + o + 3],
            ])
        };
        if word(4) != 0x0001_0000 {
            continue;
        }
        let (ms, ls) = (word(8), word(12));
        if ms == 0 && ls == 0 {
            continue;
        }
        return Some(format!(
            "{}.{}.{}.{}",
            ms >> 16,
            ms & 0xFFFF,
            ls >> 16,
            ls & 0xFFFF
        ));
    }
    None
}

/// The version a file reports, as the details view and the game list read it. Same answer
/// on every OS, because it is read from the PE itself.
fn get_file_version(path: &Path) -> String {
    read_pe_file_version(path)
}

/// The version a file actually declares, or `None` when it declares none.
///
/// A DLL with no version resource reads back as 0.0.0.0, and passing that through puts
/// "DLSS 0.0" next to a game - a version the file does not claim and the user cannot act
/// on. The technology is still detected; only the number is dropped.
fn declared_version(version: Option<&str>) -> Option<String> {
    let version = version.filter(|v| !v.trim().is_empty())?;
    let numeric = version
        .split(' ')
        .next()
        .unwrap_or("")
        .trim_start_matches(['v', 'V']);
    let zero = Version {
        major: 0,
        minor: 0,
        build: 0,
        revision: 0,
    };
    (Version::parse(numeric) != Some(zero)).then(|| version.to_string())
}

/// The newest version among the files with these names, skipping the ignored ones.
fn find_best_version(
    collected: &Collected,
    names: &[&str],
    ignored: &std::collections::HashSet<String>,
) -> Option<(String, Option<String>)> {
    let mut highest = Version::new(0, 0);
    let mut best: Option<(&PathBuf, String)> = None;

    for name in names {
        for file in collected.get(name) {
            if ignored.contains(&key_of(file)) {
                continue;
            }
            let version = get_file_version(file);

            // Clean up version string if it contains "FSR ", e.g. "FSR 3.1.4".
            let mut parseable = version.as_str();
            if parseable.len() >= 4 && parseable[..4].eq_ignore_ascii_case("FSR ") {
                parseable = parseable[4..].trim();
            }
            // Also take only the first component if there are spaces, e.g. "3.1.0 (release)".
            let parseable = parseable.split(' ').next().unwrap_or("");

            if let Some(current) = Version::parse(parseable)
                && current > highest
            {
                highest = current;
                best = Some((file, version));
            }
        }
    }

    best.map(|(path, version)| {
        (
            path.to_string_lossy().into_owned(),
            declared_version(Some(&version)),
        )
    })
}

// ---------------------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------------------

/// Turns the collected files into the list the details view renders: what each one is, the
/// version on disk, and whether this app is the reason it is there - `manager_files` holds
/// the absolute paths its manifest recorded. Anything else is left unattributed rather than
/// credited to the game, because a file could equally have come from a mod, another tool,
/// or the player.
fn describe_components(
    install_path: &Path,
    collected: &Collected,
    manager_files: &std::collections::HashSet<String>,
) -> Vec<DetectedComponent> {
    let mut found = Vec::new();

    for (file_name, paths) in collected.entries() {
        // Manifests, logs, the ini - not components.
        let Some(def) = catalog::for_file(file_name) else {
            continue;
        };
        for path in paths {
            let full = full_path(path);
            let version = declared_version(Some(&get_file_version(path)));
            found.push(DetectedComponent {
                technology: def.technology.to_string(),
                file_name: file_name.to_string(),
                version,
                // AMD stamps its FidelityFX runtimes with an SDK build number, so the
                // version resource alone would tell a player nothing and read like a
                // downgrade beside a game's FSR 3 library.
                fsr_version: if fidelityfx_version::translates(file_name) {
                    fidelityfx_version::from_binary(path)
                } else {
                    None
                },
                relative_path: make_relative(install_path, &full),
                role: def.role,
                vendor: def.vendor.to_string(),
                explanation: def.explanation.to_string(),
                source: if manager_files.contains(&key_of(&full)) {
                    ComponentSource::Manager
                } else {
                    ComponentSource::Unattributed
                },
            });
        }
    }

    found.sort_by(|a, b| {
        catalog::role_order(a.role)
            .cmp(&catalog::role_order(b.role))
            .then_with(|| cmp_ic(&a.technology, &b.technology))
            .then_with(|| cmp_ic(&a.relative_path, &b.relative_path))
    });
    found
}

fn cmp_ic(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_uppercase().cmp(&b.to_uppercase())
}

/// What OptiScaler detection found, before the other components are looked at.
#[derive(Default)]
struct OptiScalerFindings {
    installed: bool,
    version: Option<String>,
    /// Paths the app's manifest says it wrote - not the game's own copies of the same name.
    ignored: std::collections::HashSet<String>,
    managed: std::collections::HashSet<String>,
}

fn find_optiscaler(
    game_name: &str,
    install_path: &Path,
    executable_path: Option<&Path>,
    collected: &Collected,
    host: &dyn AnalyzerHost,
) -> OptiScalerFindings {
    let mut found = OptiScalerFindings::default();
    let mut block_heuristic_fallback = false;

    fn record(found: &mut OptiScalerFindings, root: &Path, manifest: &InstallationManifest) {
        for file in &manifest.installed_files {
            let absolute = key_of(&root.join(file));
            found.ignored.insert(absolute.clone());
            found.managed.insert(absolute);
        }
    }

    // ── Priority 0: external backup store ──────────────────────────────────────────────
    // A valid external backup means OptiScaler was installed (and tracked) by v1.0.5+.
    // Check candidate game dirs derived from the install path and the executable's folder.
    let mut candidates: Vec<PathBuf> = vec![install_path.to_path_buf()];
    if let Some(dir) = executable_path.and_then(Path::parent)
        && !dir.as_os_str().is_empty()
    {
        candidates.push(dir.to_path_buf());
    }
    for candidate in candidates.iter().filter(|d| d.is_dir()) {
        let Some(manifest) = host.external_manifest(candidate) else {
            continue;
        };
        if !manifest.operation_status.eq_ignore_ascii_case("committed") {
            continue;
        }
        found.installed = true;
        if let Some(v) = manifest
            .optiscaler_version
            .as_deref()
            .filter(|v| !v.is_empty())
        {
            found.version = Some(v.to_string());
        }
        // InstalledFiles are relative to the directory the files were actually written to -
        // for nested layouts (.../SB/Binaries/Win64) that is not the game root. Both
        // consumers match on absolute paths, so resolve them here or nothing ever matches.
        let install_root = match manifest.installed_game_directory.as_deref() {
            Some(recorded) if !recorded.is_empty() && Path::new(recorded).is_dir() => {
                PathBuf::from(recorded)
            }
            _ => candidate.clone(),
        };
        record(&mut found, &install_root, &manifest);
        crate::log!(
            "[Analyzer] Priority 0 (external store) detected OptiScaler {} for '{game_name}'",
            manifest.optiscaler_version.as_deref().unwrap_or("")
        );
        return found;
    }

    // ── Priority 1: manifest ───────────────────────────────────────────────────────────
    if let Some(manifest_path) = collected.get(MANIFEST_NAME).first() {
        match fs::read_to_string(manifest_path)
            .map_err(|e| e.to_string())
            .and_then(|json| {
                serde_json::from_str::<Option<InstallationManifest>>(&json)
                    .map_err(|e| e.to_string())
            }) {
            Ok(Some(manifest)) => {
                // Only a committed manifest should be treated as a valid installation.
                let committed = manifest.operation_status.eq_ignore_ascii_case("committed");
                if !committed {
                    block_heuristic_fallback = true;
                    host.recover_incomplete_install(install_path);
                }

                // The absolute game directory, to validate expected markers and ignored files.
                let origin: PathBuf = match manifest.installed_game_directory.as_deref() {
                    Some(dir) if !dir.is_empty() => PathBuf::from(dir),
                    _ => manifest_path
                        .parent()
                        .and_then(Path::parent)
                        .map(Path::to_path_buf)
                        .unwrap_or_default(),
                };

                let mut markers_look_valid = true;
                if committed
                    && !origin.as_os_str().is_empty()
                    && !manifest.expected_final_markers.is_empty()
                {
                    markers_look_valid = manifest
                        .expected_final_markers
                        .iter()
                        .any(|rel| origin.join(rel).exists());
                }

                if committed && markers_look_valid {
                    found.installed = true;
                    if let Some(v) = manifest
                        .optiscaler_version
                        .as_deref()
                        .filter(|v| !v.is_empty())
                    {
                        found.version = Some(v.to_string());
                    }
                    if !origin.as_os_str().is_empty() {
                        record(&mut found, &origin, &manifest);
                    }
                }
            }
            Ok(None) => {}
            Err(e) => crate::log!(
                "[Analyzer] Corrupt manifest in '{}': {e}",
                install_path.display()
            ),
        }
    }

    // ── Priority 2: runtime log (overrides if it has richer version info) ─────────────
    if !block_heuristic_fallback
        && (!found.installed || found.version.as_deref().is_none_or(str::is_empty))
        && let Some(log_path) = collected.get(LOG_NAME).first()
    {
        match read_logged_version(log_path) {
            Ok(Some(version)) => {
                found.installed = true;
                found.version = Some(version);
            }
            Ok(None) => {}
            Err(e) => crate::log!("[Analyzer] Error reading OptiScaler log for '{game_name}': {e}"),
        }
    }

    // ── Priority 3: OptiScaler.ini presence (no version - last resort) ────────────────
    if !block_heuristic_fallback && !found.installed && !collected.get(INI_NAME).is_empty() {
        found.installed = true;
    }

    found
}

/// The version on the first of the log's first ten lines that names OptiScaler, e.g.
/// "[2024-...] [Init] OptiScaler v0.7.0-rc1".
fn read_logged_version(log: &Path) -> std::io::Result<Option<String>> {
    const NEEDLE: &str = "optiscaler v";
    let mut reader = BufReader::new(fs::File::open(log)?);
    for _ in 0..10 {
        let mut raw = Vec::new();
        if reader.read_until(b'\n', &mut raw)? == 0 {
            break;
        }
        let line = String::from_utf8_lossy(&raw);
        let Some(idx) = line.to_ascii_lowercase().find(NEEDLE) else {
            continue;
        };
        let tail = line[idx + NEEDLE.len()..].trim();
        let version = tail.split([' ', '\t', '\r', '\n']).next().unwrap_or("");
        return Ok((!version.is_empty()).then(|| version.to_string()));
    }
    Ok(None)
}

/// Analyzes one game folder. `executable_path` (if known) adds its folder as a place to
/// look for the app's install record; `game_name` is for the log only.
///
/// Never fails: anything unreadable is logged and left out.
pub fn analyze(
    game_name: &str,
    install_path: &Path,
    executable_path: Option<&Path>,
    host: &dyn AnalyzerHost,
) -> GameAnalysis {
    let mut analysis = GameAnalysis::default();
    let collected = collect_relevant_files(install_path);

    // Collected in the same pass as the upscalers rather than a second walk.
    analysis.anti_cheat = anti_cheat::from_files(collected.entries().map(|(n, _)| n))
        .or_else(|| anti_cheat::from_steam_install_scripts(install_path));

    // OptiScaler first, so its installed files can be ignored when looking for native DLLs.
    //
    // Two sets that happen to hold the same paths but answer different questions, and must
    // stay apart: `ignored` is version-detection hygiene (skip our own copies so the
    // game's own FSR/XeSS version is reported), `managed` is attribution (which files this
    // app is responsible for).
    let optiscaler = find_optiscaler(game_name, install_path, executable_path, &collected, host);
    analysis.is_optiscaler_installed = optiscaler.installed;
    analysis.optiscaler_version = optiscaler.version;

    if let Some((path, version)) = find_best_version(&collected, &DLSS_NAMES, &optiscaler.ignored) {
        analysis.dlss_path = Some(path);
        analysis.dlss_version = version;
    }
    if let Some((path, version)) =
        find_best_version(&collected, &DLSS_FRAME_GEN_NAMES, &optiscaler.ignored)
    {
        analysis.dlss_frame_gen_path = Some(path);
        analysis.dlss_frame_gen_version = version;
    }
    if let Some((path, version)) = find_best_version(&collected, &FSR_NAMES, &optiscaler.ignored) {
        analysis.fsr_path = Some(path);
        analysis.fsr_version = version;
    }
    if let Some((path, version)) = find_best_version(&collected, &XESS_NAMES, &optiscaler.ignored) {
        analysis.xess_path = Some(path);
        analysis.xess_version = version;
    }

    // Everything, individually. The calls above collapse each technology to a single "best"
    // version for the game list; the details view needs each file on its own, because one
    // game can carry several FSR libraries at different versions and that difference is
    // exactly what decides what you can enable.
    analysis.detected_components =
        describe_components(install_path, &collected, &optiscaler.managed);
    analysis
}

// ---------------------------------------------------------------------------------------
// Cache
// ---------------------------------------------------------------------------------------

/// One cached analysis, in the C# `analysis_cache.json` shape.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct AnalysisCacheEntry {
    /// Which build's idea of an analysis this is. Absent (and so zero) in every entry
    /// written before this existed, which is exactly the behaviour wanted: they are stale.
    schema_version: i32,
    directory_write_stamp_utc: IsoDateTime,
    dlss_version: Option<String>,
    dlss_path: Option<String>,
    dlss_frame_gen_version: Option<String>,
    dlss_frame_gen_path: Option<String>,
    fsr_version: Option<String>,
    fsr_path: Option<String>,
    xess_version: Option<String>,
    xess_path: Option<String>,
    is_optiscaler_installed: bool,
    optiscaler_version: Option<String>,
    detected_components: Option<Vec<DetectedComponent>>,
    anti_cheat: Option<String>,
}

impl AnalysisCacheEntry {
    fn from_analysis(analysis: &GameAnalysis, stamp: IsoDateTime) -> Self {
        Self {
            schema_version: ANALYSIS_SCHEMA_VERSION,
            directory_write_stamp_utc: stamp,
            dlss_version: analysis.dlss_version.clone(),
            dlss_path: analysis.dlss_path.clone(),
            dlss_frame_gen_version: analysis.dlss_frame_gen_version.clone(),
            dlss_frame_gen_path: analysis.dlss_frame_gen_path.clone(),
            fsr_version: analysis.fsr_version.clone(),
            fsr_path: analysis.fsr_path.clone(),
            xess_version: analysis.xess_version.clone(),
            xess_path: analysis.xess_path.clone(),
            is_optiscaler_installed: analysis.is_optiscaler_installed,
            optiscaler_version: analysis.optiscaler_version.clone(),
            detected_components: Some(analysis.detected_components.clone()),
            anti_cheat: analysis.anti_cheat.clone(),
        }
    }

    fn to_analysis(&self) -> GameAnalysis {
        GameAnalysis {
            dlss_version: self.dlss_version.clone(),
            dlss_path: self.dlss_path.clone(),
            dlss_frame_gen_version: self.dlss_frame_gen_version.clone(),
            dlss_frame_gen_path: self.dlss_frame_gen_path.clone(),
            fsr_version: self.fsr_version.clone(),
            fsr_path: self.fsr_path.clone(),
            xess_version: self.xess_version.clone(),
            xess_path: self.xess_path.clone(),
            is_optiscaler_installed: self.is_optiscaler_installed,
            optiscaler_version: self.optiscaler_version.clone(),
            detected_components: self.detected_components.clone().unwrap_or_default(),
            anti_cheat: self.anti_cheat.clone(),
        }
    }
}

/// Cache entries by case-insensitive folder path; the original spelling is kept for the file.
#[derive(Default)]
struct Cache {
    entries: HashMap<String, (String, AnalysisCacheEntry)>,
    disk_loaded: bool,
}

static CACHE: std::sync::LazyLock<Mutex<Cache>> =
    std::sync::LazyLock::new(|| Mutex::new(Cache::default()));

fn lock_cache() -> std::sync::MutexGuard<'static, Cache> {
    CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Resolved on every use, not once: it must follow the app data folder wherever it is now.
fn disk_cache_path() -> PathBuf {
    crate::paths::root().join("analysis_cache.json")
}

/// A folder's last write time as the cache stamps it.
fn write_stamp(path: &Path) -> IsoDateTime {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or_else(IsoDateTime::min_value, |d| {
            IsoDateTime::from_unix(d.as_secs() as i64, d.subsec_nanos())
        })
}

/// (whole seconds, 100 ns ticks) of a stamp, so a stamp written with trailing zeros trimmed
/// still equals one written with all seven digits.
fn stamp_value(stamp: &IsoDateTime) -> Option<(i64, u32)> {
    let secs = stamp.unix_secs()?;
    let text = stamp.as_str();
    let ticks = text
        .get(19..)
        .and_then(|rest| rest.strip_prefix('.'))
        .map(|rest| {
            let digits: String = rest
                .chars()
                .take_while(char::is_ascii_digit)
                .take(7)
                .collect();
            format!("{digits:0<7}").parse().unwrap_or(0)
        })
        .unwrap_or(0);
    Some((secs, ticks))
}

/// Forgets the cached analysis for a folder, e.g. after an install changed it.
pub fn invalidate_cache_for_path(install_path: &Path) {
    if install_path.as_os_str().is_empty() {
        return;
    }
    lock_cache().entries.remove(&key_of(install_path));
}

/// Loads the cache the last run flushed. Only the first call does anything.
pub fn load_cache_from_disk() {
    let mut cache = lock_cache();
    if cache.disk_loaded {
        return;
    }
    cache.disk_loaded = true;

    let path = disk_cache_path();
    if !path.is_file() {
        return;
    }
    match fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|json| {
            serde_json::from_str::<Option<HashMap<String, AnalysisCacheEntry>>>(&json)
                .map_err(|e| e.to_string())
        }) {
        Ok(Some(loaded)) => {
            crate::log!(
                "[Analyzer] Loaded {} cached entries from disk.",
                loaded.len()
            );
            for (key, entry) in loaded {
                cache.entries.insert(key.to_lowercase(), (key, entry));
            }
        }
        Ok(None) => {}
        Err(e) => crate::log!("[Analyzer] Failed to load disk cache: {e}"),
    }
}

/// Writes the cache for the next run.
pub fn flush_cache_to_disk() {
    let snapshot: std::collections::BTreeMap<String, AnalysisCacheEntry> = lock_cache()
        .entries
        .values()
        .map(|(key, entry)| (key.clone(), entry.clone()))
        .collect();
    let path = disk_cache_path();
    let write = || -> Result<(), String> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string(&snapshot).map_err(|e| e.to_string())?;
        fs::write(&path, json).map_err(|e| e.to_string())
    };
    match write() {
        Ok(()) => crate::log!(
            "[Analyzer] Flushed {} cache entries to disk.",
            snapshot.len()
        ),
        Err(e) => crate::log!("[Analyzer] Failed to flush cache to disk: {e}"),
    }
}

/// Fills `game`'s detection fields from its install folder, from the cache while the
/// folder's write stamp is unchanged. Does nothing when the folder is missing.
pub fn analyze_game(game: &mut Game, host: &dyn AnalyzerHost, force_refresh: bool) {
    if game.install_path.is_empty() || !Path::new(&game.install_path).is_dir() {
        return;
    }
    let install_path = PathBuf::from(&game.install_path);
    let normalized = full_path(&install_path);
    let stamp = write_stamp(&normalized);
    let key = key_of(&normalized);

    if !force_refresh {
        let cache = lock_cache();
        if let Some((_, cached)) = cache.entries.get(&key)
            && stamp_value(&cached.directory_write_stamp_utc) == stamp_value(&stamp)
            && cached.schema_version == ANALYSIS_SCHEMA_VERSION
            // Belt and braces: an entry carrying no list at all would leave the details
            // view empty until the folder changed.
            && cached.detected_components.is_some()
        {
            cached.to_analysis().apply_to(game);
            return;
        }
    }

    let executable =
        (!game.executable_path.is_empty()).then(|| PathBuf::from(&game.executable_path));
    let analysis = analyze(&game.name, &install_path, executable.as_deref(), host);
    analysis.apply_to(game);

    lock_cache().entries.insert(
        key,
        (
            normalized.to_string_lossy().into_owned(),
            AnalysisCacheEntry::from_analysis(&analysis, stamp),
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{TechChip, TechRole};
    use crate::pe::test_data::{TEST_AMD64, build_pe};

    struct TestDir(tempfile::TempDir);

    impl TestDir {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }

        fn path(&self) -> &Path {
            self.0.path()
        }

        fn place(&self, relative: &str, version: Option<&str>) {
            let path = self.path().join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, build_pe(TEST_AMD64, version, false)).unwrap();
        }

        fn analyze(&self) -> Game {
            self.analyze_with(&NoHost)
        }

        fn analyze_with(&self, host: &dyn AnalyzerHost) -> Game {
            let mut game = Game {
                name: "Test".into(),
                install_path: self.path().to_string_lossy().into_owned(),
                ..Default::default()
            };
            analyze_game(&mut game, host, true);
            game
        }
    }

    /// A backup store holding one manifest, whatever directory is asked about.
    struct StoreWith(InstallationManifest);

    impl AnalyzerHost for StoreWith {
        fn external_manifest(&self, _dir: &Path) -> Option<InstallationManifest> {
            Some(self.0.clone())
        }
        fn recover_incomplete_install(&self, _dir: &Path) {}
    }

    fn manifest(dir: &Path, files: &[&str]) -> InstallationManifest {
        InstallationManifest {
            operation_status: "committed".into(),
            optiscaler_version: Some("0.9.4".into()),
            installed_game_directory: Some(dir.to_string_lossy().into_owned()),
            installed_files: files.iter().map(|f| f.to_string()).collect(),
            ..Default::default()
        }
    }

    fn source_of(game: &Game, name: &str) -> ComponentSource {
        game.detected_components
            .iter()
            .find(|c| c.file_name.eq_ignore_ascii_case(name))
            .unwrap_or_else(|| panic!("{name} not detected"))
            .source
    }

    // ── Catalogue-driven detection (GameDetailsTests) ───────────────────────────────

    #[test]
    fn reports_every_component_not_one_per_technology() {
        let d = TestDir::new();
        d.place("amd_fidelityfx_upscaler_dx12.dll", None);
        d.place("amd_fidelityfx_dx12.dll", None);
        d.place("Engine/Binaries/nvngx_dlss.dll", None);
        d.place("libxess.dll", None);
        let found = d.analyze().detected_components;
        assert_eq!(found.len(), 4);
        for f in [
            "amd_fidelityfx_upscaler_dx12.dll",
            "amd_fidelityfx_dx12.dll",
            "libxess.dll",
        ] {
            assert!(found.iter().any(|c| c.file_name == f), "{f}");
        }
    }

    #[test]
    fn reports_where_each_component_lives_relative_to_the_game() {
        let d = TestDir::new();
        d.place("Engine/Binaries/nvngx_dlss.dll", None);
        let game = d.analyze();
        let dlss = game
            .detected_components
            .iter()
            .find(|c| c.file_name == "nvngx_dlss.dll")
            .unwrap();
        assert!(!dlss.relative_path.contains(d.path().to_str().unwrap()));
        assert!(dlss.relative_path.contains("Binaries"));
    }

    #[test]
    fn unknown_files_are_ignored() {
        let d = TestDir::new();
        d.place("some_random_game.dll", None);
        assert!(d.analyze().detected_components.is_empty());
    }

    #[test]
    fn components_are_grouped_by_what_they_do() {
        let d = TestDir::new();
        d.place("nvngx_dlss.dll", None);
        d.place("nvngx_dlssg.dll", None);
        d.place("libxell.dll", None);
        let found = d.analyze().detected_components;
        let role = |n: &str| found.iter().find(|c| c.file_name == n).unwrap().role;
        assert_eq!(role("nvngx_dlss.dll"), TechRole::Upscaler);
        assert_eq!(role("nvngx_dlssg.dll"), TechRole::FrameGeneration);
        assert_eq!(role("libxell.dll"), TechRole::LatencyReduction);
        // Upscalers first - that is the section a player looks at.
        assert_eq!(found[0].role, TechRole::Upscaler);
    }

    #[test]
    fn reports_the_version_actually_on_disk() {
        let d = TestDir::new();
        d.place("amd_fidelityfx_upscaler_dx12.dll", Some("4.1.1.0"));
        let found = d.analyze().detected_components;
        assert_eq!(found.len(), 1);
        assert!(found[0].version.as_deref().unwrap().starts_with("4.1.1"));
    }

    #[test]
    fn the_same_technology_at_different_versions_is_reported_separately() {
        let d = TestDir::new();
        d.place("amd_fidelityfx_upscaler_dx12.dll", Some("4.1.1.0"));
        d.place("bin/ffx_fsr3_api_x64.dll", Some("3.1.5.0"));
        let found = d.analyze().detected_components;
        assert_eq!(found.len(), 2);
        let version = |n: &str| {
            found
                .iter()
                .find(|c| c.file_name == n)
                .unwrap()
                .version
                .clone()
                .unwrap()
        };
        assert!(version("amd_fidelityfx_upscaler_dx12.dll").starts_with("4.1.1"));
        assert!(version("ffx_fsr3_api_x64.dll").starts_with("3.1.5"));
    }

    #[test]
    fn a_file_with_no_version_resource_reports_no_version() {
        let d = TestDir::new();
        d.place("libxess.dll", None);
        let game = d.analyze();
        assert_eq!(game.detected_components.len(), 1);
        assert_eq!(game.detected_components[0].version, None);
        // Still detected as a technology, only the number is dropped.
        assert!(game.xess_path.is_some());
        assert_eq!(game.xess_version, None);
    }

    #[test]
    fn files_the_game_shipped_are_not_credited_to_the_manager() {
        let d = TestDir::new();
        d.place("nvngx_dlss.dll", None);
        let game = d.analyze();
        assert_eq!(
            game.detected_components[0].source,
            ComponentSource::Unattributed
        );
    }

    #[test]
    fn the_summary_fields_hold_the_newest_version_of_each_technology() {
        let d = TestDir::new();
        d.place("nvngx_dlss.dll", Some("3.7.10.0"));
        d.place("bin/nvngx_dlss.dll", Some("310.2.1.0"));
        d.place("nvngx_dlssg.dll", Some("3.8.1.0"));
        d.place("amd_fidelityfx_dx12.dll", Some("1.0.1.38338"));
        d.place("ffx_fsr3_api_x64.dll", Some("3.1.5.0"));
        let game = d.analyze();
        assert_eq!(game.dlss_version.as_deref(), Some("310.2.1.0"));
        assert!(
            game.dlss_path
                .as_deref()
                .unwrap()
                .ends_with("bin/nvngx_dlss.dll")
        );
        assert_eq!(game.dlss_frame_gen_version.as_deref(), Some("3.8.1.0"));
        assert_eq!(game.fsr_version.as_deref(), Some("3.1.5.0"));
        assert!(game.has_upscaler());
    }

    #[test]
    fn a_stale_frame_generation_result_does_not_survive_a_rescan() {
        let d = TestDir::new();
        d.place("nvngx_dlssg.dll", Some("3.8.1.0"));
        let mut game = d.analyze();
        assert!(game.dlss_frame_gen_path.is_some());
        fs::remove_file(d.path().join("nvngx_dlssg.dll")).unwrap();
        analyze_game(&mut game, &NoHost, true);
        assert_eq!(game.dlss_frame_gen_path, None);
        assert_eq!(game.dlss_frame_gen_version, None);
    }

    #[test]
    fn names_are_matched_case_insensitively_and_dot_folders_are_skipped() {
        let d = TestDir::new();
        d.place("NvNgx_Dlss.dll", Some("3.7.0.0"));
        d.place(".hidden/libxess.dll", Some("1.3.0.0"));
        let game = d.analyze();
        assert_eq!(game.detected_components.len(), 1);
        assert_eq!(game.detected_components[0].file_name, "NvNgx_Dlss.dll");
    }

    #[test]
    fn a_missing_folder_leaves_the_game_alone() {
        let mut game = Game {
            install_path: "/definitely/not/here".into(),
            dlss_path: Some("kept".into()),
            ..Default::default()
        };
        analyze_game(&mut game, &NoHost, true);
        assert_eq!(game.dlss_path.as_deref(), Some("kept"));
    }

    #[test]
    fn the_chips_show_both_technologies_even_when_the_app_installed_the_fsr_library() {
        let d = TestDir::new();
        d.place("nvngx_dlss.dll", None);
        d.place("amd_fidelityfx_upscaler_dx12.dll", None);
        let host = StoreWith(manifest(d.path(), &["amd_fidelityfx_upscaler_dx12.dll"]));
        let game = d.analyze_with(&host);
        assert_eq!(
            source_of(&game, "amd_fidelityfx_upscaler_dx12.dll"),
            ComponentSource::Manager
        );
        // The summary field still skips it, which is what that field is for.
        assert_eq!(game.fsr_path, None);
        let labels: Vec<String> = TechChip::for_game(&game)
            .iter()
            .map(|c| c.label.split(' ').next().unwrap().to_string())
            .collect();
        assert!(labels.contains(&"DLSS".to_string()));
        assert!(labels.contains(&"FSR".to_string()));
    }

    // ── Attribution (ComponentAttributionTests) ─────────────────────────────────────

    #[test]
    fn a_file_the_manifest_records_is_credited_to_the_app() {
        let d = TestDir::new();
        d.place("dlssg_to_fsr3_amd_is_better.dll", Some("1.2.3.4"));
        let host = StoreWith(manifest(d.path(), &["dlssg_to_fsr3_amd_is_better.dll"]));
        assert_eq!(
            source_of(&d.analyze_with(&host), "dlssg_to_fsr3_amd_is_better.dll"),
            ComponentSource::Manager
        );
    }

    #[test]
    fn a_file_the_manifest_does_not_record_is_not_credited_to_the_app() {
        let d = TestDir::new();
        d.place("nvngx_dlss.dll", Some("1.2.3.4"));
        d.place("dlssg_to_fsr3_amd_is_better.dll", Some("1.2.3.4"));
        let host = StoreWith(manifest(d.path(), &["dlssg_to_fsr3_amd_is_better.dll"]));
        let game = d.analyze_with(&host);
        assert_eq!(
            source_of(&game, "dlssg_to_fsr3_amd_is_better.dll"),
            ComponentSource::Manager
        );
        assert_eq!(
            source_of(&game, "nvngx_dlss.dll"),
            ComponentSource::Unattributed
        );
    }

    #[test]
    fn attribution_works_when_the_install_directory_is_nested() {
        // OptiScaler installed into <Game>/SB/Binaries/Win64, so manifest paths are relative
        // to that, while the scan walks the game root.
        let d = TestDir::new();
        let nested = d.path().join("SB/Binaries/Win64");
        d.place(
            "SB/Binaries/Win64/dlssg_to_fsr3_amd_is_better.dll",
            Some("1.2.3.4"),
        );
        d.place("SB/Binaries/Win64/libxess.dll", Some("1.2.3.4"));
        let host = StoreWith(manifest(&nested, &["dlssg_to_fsr3_amd_is_better.dll"]));
        let game = d.analyze_with(&host);
        assert_eq!(
            source_of(&game, "dlssg_to_fsr3_amd_is_better.dll"),
            ComponentSource::Manager
        );
        assert_eq!(
            source_of(&game, "libxess.dll"),
            ComponentSource::Unattributed
        );
    }

    #[test]
    fn a_file_the_app_overwrote_is_still_credited_to_the_app() {
        let d = TestDir::new();
        d.place("libxess.dll", Some("1.2.3.4"));
        let host = StoreWith(manifest(d.path(), &["libxess.dll"]));
        assert_eq!(
            source_of(&d.analyze_with(&host), "libxess.dll"),
            ComponentSource::Manager
        );
    }

    #[test]
    fn with_no_install_nothing_is_credited_to_the_app() {
        let d = TestDir::new();
        d.place("nvngx_dlss.dll", Some("1.2.3.4"));
        d.place("libxess.dll", Some("1.2.3.4"));
        let game = d.analyze();
        assert!(
            game.detected_components
                .iter()
                .all(|c| c.source == ComponentSource::Unattributed)
        );
    }

    #[test]
    fn an_uncommitted_external_manifest_is_not_an_install() {
        let d = TestDir::new();
        d.place("libxess.dll", Some("1.2.3.4"));
        let mut m = manifest(d.path(), &["libxess.dll"]);
        m.operation_status = "started".into();
        let game = d.analyze_with(&StoreWith(m));
        assert!(!game.is_optiscaler_installed);
        assert_eq!(
            source_of(&game, "libxess.dll"),
            ComponentSource::Unattributed
        );
    }

    // ── OptiScaler detection priorities ─────────────────────────────────────────────

    fn write(d: &TestDir, relative: &str, text: &str) {
        let path = d.path().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn the_in_game_manifest_is_read_when_committed_and_its_markers_exist() {
        let d = TestDir::new();
        write(&d, "OptiScaler.dll", "x");
        let mut m = manifest(d.path(), &["OptiScaler.dll"]);
        m.expected_final_markers = vec!["OptiScaler.dll".into()];
        write(
            &d,
            "OptiScaler/optiscaler_manifest.json",
            &serde_json::to_string(&m).unwrap(),
        );
        let game = d.analyze();
        assert!(game.is_optiscaler_installed);
        assert_eq!(game.optiscaler_version.as_deref(), Some("0.9.4"));

        // Markers that are gone mean the install is gone.
        fs::remove_file(d.path().join("OptiScaler.dll")).unwrap();
        assert!(!d.analyze().is_optiscaler_installed);
    }

    #[test]
    fn an_uncommitted_manifest_blocks_the_log_and_ini_guesses_and_asks_the_host_to_recover() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Counting(AtomicUsize);
        impl AnalyzerHost for Counting {
            fn external_manifest(&self, _d: &Path) -> Option<InstallationManifest> {
                None
            }
            fn recover_incomplete_install(&self, _d: &Path) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let d = TestDir::new();
        let mut m = manifest(d.path(), &[]);
        m.operation_status = "started".into();
        write(
            &d,
            "optiscaler_manifest.json",
            &serde_json::to_string(&m).unwrap(),
        );
        write(&d, "OptiScaler.ini", "[Upscalers]\n");
        write(&d, "optiscaler.log", "[x] OptiScaler v0.9.0\n");
        let host = Counting(AtomicUsize::new(0));
        assert!(!d.analyze_with(&host).is_optiscaler_installed);
        assert_eq!(host.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_corrupt_manifest_falls_through_to_the_log() {
        let d = TestDir::new();
        write(&d, "optiscaler_manifest.json", "{ not json");
        write(
            &d,
            "optiscaler.log",
            "[2024] [Init] OptiScaler v0.7.0-rc1 loaded\n",
        );
        let game = d.analyze();
        assert!(game.is_optiscaler_installed);
        assert_eq!(game.optiscaler_version.as_deref(), Some("0.7.0-rc1"));
    }

    #[test]
    fn the_log_is_only_read_for_its_first_ten_lines() {
        let d = TestDir::new();
        let late = format!("{}OptiScaler v1.0\n", "noise\n".repeat(10));
        write(&d, "optiscaler.log", &late);
        assert!(!d.analyze().is_optiscaler_installed);
    }

    #[test]
    fn the_ini_alone_is_the_last_resort_and_gives_no_version() {
        let d = TestDir::new();
        write(&d, "OptiScaler.ini", "[Upscalers]\n");
        let game = d.analyze();
        assert!(game.is_optiscaler_installed);
        assert_eq!(game.optiscaler_version, None);
    }

    // ── Anti-cheat ──────────────────────────────────────────────────────────────────

    #[test]
    fn anti_cheat_comes_from_marker_files_then_steam_install_scripts() {
        let d = TestDir::new();
        write(&d, "bin/BEService_x64.exe", "x");
        assert_eq!(d.analyze().anti_cheat.as_deref(), Some("BattlEye"));

        let d = TestDir::new();
        write(
            &d,
            "installscript.vdf",
            "\"Run Process\" { \"EasyAntiCheat\" }",
        );
        assert_eq!(d.analyze().anti_cheat.as_deref(), Some("Easy Anti-Cheat"));

        let d = TestDir::new();
        write(&d, "installscript.vdf", "\"anti-cheat\"");
        assert_eq!(d.analyze().anti_cheat.as_deref(), Some("an anti-cheat"));

        assert_eq!(TestDir::new().analyze().anti_cheat, None);
    }

    // ── Version reading ─────────────────────────────────────────────────────────────

    #[test]
    fn the_file_version_is_read_from_the_resource_section() {
        let d = TestDir::new();
        d.place("a.dll", Some("3.7.10.0"));
        assert_eq!(get_file_version(&d.path().join("a.dll")), "3.7.10.0");
        d.place("b.dll", None);
        assert_eq!(get_file_version(&d.path().join("b.dll")), "0.0.0.0");
        write(&d, "c.dll", "not a dll");
        assert_eq!(get_file_version(&d.path().join("c.dll")), "0.0.0.0");
        assert_eq!(get_file_version(&d.path().join("missing.dll")), "0.0.0.0");
    }

    #[test]
    fn declared_version_drops_all_zero_versions_only() {
        assert_eq!(declared_version(Some("0.0.0.0")), None);
        assert_eq!(declared_version(Some("v0.0.0.0 (x)")), None);
        assert_eq!(declared_version(Some("")), None);
        assert_eq!(declared_version(None), None);
        assert_eq!(declared_version(Some("0.0")).as_deref(), Some("0.0"));
        assert_eq!(
            declared_version(Some("3.1.4.0")).as_deref(),
            Some("3.1.4.0")
        );
    }

    #[test]
    fn fidelityfx_runtimes_carry_the_fsr_version_from_their_provider_table() {
        let d = TestDir::new();
        let mut bytes = build_pe(TEST_AMD64, Some("1.0.1.38338"), false);
        bytes.extend_from_slice(b"\x00\x01\x01\x00\x01\x01\x003.1.2\x00\x01\x01\x01\x01");
        let path = d.path().join("amd_fidelityfx_dx12.dll");
        fs::write(&path, bytes).unwrap();
        let game = d.analyze();
        let c = &game.detected_components[0];
        assert_eq!(c.fsr_version.as_deref(), Some("3.1.2"));
        assert_eq!(
            crate::components::DetectedComponentExt::version_text(c),
            "FSR 3.1.2  (1.0.1.38338)"
        );
    }

    // ── Cache ───────────────────────────────────────────────────────────────────────

    #[test]
    fn an_unchanged_folder_is_served_from_the_cache_and_a_forced_scan_is_not() {
        let d = TestDir::new();
        d.place("nvngx_dlss.dll", Some("3.7.0.0"));
        let mut game = Game {
            install_path: d.path().to_string_lossy().into_owned(),
            ..Default::default()
        };
        analyze_game(&mut game, &NoHost, false);
        assert_eq!(game.dlss_version.as_deref(), Some("3.7.0.0"));

        // A change that leaves the folder's own write stamp alone is not noticed...
        let stamp = fs::metadata(d.path()).unwrap().modified().unwrap();
        fs::write(
            d.path().join("nvngx_dlss.dll"),
            build_pe(TEST_AMD64, Some("3.8.0.0"), false),
        )
        .unwrap();
        fs::File::open(d.path())
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        let mut again = game.clone();
        again.dlss_version = None;
        analyze_game(&mut again, &NoHost, false);
        assert_eq!(again.dlss_version.as_deref(), Some("3.7.0.0"));

        // ...until the entry is invalidated or the scan is forced.
        invalidate_cache_for_path(d.path());
        analyze_game(&mut again, &NoHost, false);
        assert_eq!(again.dlss_version.as_deref(), Some("3.8.0.0"));
    }

    #[test]
    fn a_cache_entry_written_the_c_sharp_way_loads() {
        let json = r#"{"C:\\Games\\X":{"SchemaVersion":3,"DirectoryWriteStampUtc":"2026-03-04T05:06:07.1234567Z",
            "DlssVersion":"3.7.0.0","DlssPath":"C:\\Games\\X\\nvngx_dlss.dll","DlssFrameGenVersion":null,
            "IsOptiscalerInstalled":true,"OptiscalerVersion":"0.9.4","AntiCheat":null,
            "DetectedComponents":[{"Technology":"DLSS","FileName":"nvngx_dlss.dll","Version":"3.7.0.0",
            "FsrVersion":null,"VersionText":"3.7.0.0","FidelityFxRole":0,"RelativePath":"nvngx_dlss.dll",
            "Role":0,"Source":1,"Vendor":"Nvidia","Explanation":"x"}]}}"#;
        let map: HashMap<String, AnalysisCacheEntry> = serde_json::from_str(json).unwrap();
        let entry = &map["C:\\Games\\X"];
        assert_eq!(entry.schema_version, 3);
        assert_eq!(
            entry.detected_components.as_ref().unwrap()[0].source,
            ComponentSource::Manager
        );
        assert_eq!(
            stamp_value(&entry.directory_write_stamp_utc),
            stamp_value(&IsoDateTime::from_unix(
                entry.directory_write_stamp_utc.unix_secs().unwrap(),
                123_456_700
            ))
        );
        let analysis = entry.to_analysis();
        assert!(analysis.is_optiscaler_installed);
        assert_eq!(analysis.dlss_version.as_deref(), Some("3.7.0.0"));

        // An entry from before schema versions existed reads as stale.
        let old: HashMap<String, AnalysisCacheEntry> =
            serde_json::from_str(r#"{"a":{"DlssVersion":"1.0"}}"#).unwrap();
        assert_ne!(old["a"].schema_version, ANALYSIS_SCHEMA_VERSION);
        assert!(old["a"].detected_components.is_none());
    }

    #[test]
    fn the_cache_survives_a_trip_through_the_disk() {
        let _scoped = crate::paths::ScopedAppData::new();
        let d = TestDir::new();
        d.place("libxess.dll", Some("1.3.0.0"));
        let mut game = Game {
            install_path: d.path().to_string_lossy().into_owned(),
            ..Default::default()
        };
        analyze_game(&mut game, &NoHost, true);
        flush_cache_to_disk();
        let text = fs::read_to_string(disk_cache_path()).unwrap();
        assert!(text.contains("\"SchemaVersion\":3"));
        assert!(text.contains("\"XessVersion\":\"1.3.0.0\""));
        assert!(text.contains("\"DirectoryWriteStampUtc\""));
    }

    #[test]
    fn the_service_implements_the_scanner_trait() {
        let d = TestDir::new();
        d.place("libxess.dll", Some("1.3.0.0"));
        let mut game = Game {
            install_path: d.path().to_string_lossy().into_owned(),
            ..Default::default()
        };
        let analyzer: &dyn GameAnalyzer = &GameAnalyzerService::default();
        analyzer.analyze_game(&mut game, true);
        assert_eq!(game.xess_version.as_deref(), Some("1.3.0.0"));
        let direct = analyze("Test", d.path(), None, &NoHost);
        assert_eq!(direct.detected_components.len(), 1);
    }
}
