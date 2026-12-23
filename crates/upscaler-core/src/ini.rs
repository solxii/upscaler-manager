// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! OptiScaler.ini reading and section-aware editing. Replaces
//! Services/OptiScalerConfigReader.cs, Components/IniKeyChange.cs and the generic ini
//! helpers of Services/GameInstallationService.cs (`ReadIniValue`, `IniDocumentsKey`,
//! `ModifyOptiScalerIniKey`).
//!
//! The editor works line by line, like the C# code: comments, blank lines and ordering of
//! untouched lines survive. As in C# (`File.ReadAllLines`/`WriteAllLines`) the file is
//! split on any line ending and written back with the platform newline (CRLF on Windows,
//! LF elsewhere) and a trailing newline; a UTF-8/UTF-16 BOM is read but not written.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

/// File name of the config OptiScaler keeps beside the game executable.
pub const INI_FILE_NAME: &str = "OptiScaler.ini";

#[cfg(windows)]
const NEWLINE: &str = "\r\n";
#[cfg(not(windows))]
const NEWLINE: &str = "\n";

/// The game's OptiScaler.ini, however it spells the name.
pub(crate) fn ini_path_in(game_dir: &Path) -> std::path::PathBuf {
    crate::fsutil::join_case(game_dir, INI_FILE_NAME)
}

/// A single, section-aware change to `OptiScaler.ini`, shown verbatim in the preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IniKeyChange {
    pub section: String,
    pub key: String,
    pub value: String,
}

impl IniKeyChange {
    pub fn new(section: &str, key: &str, value: &str) -> Self {
        Self {
            section: section.into(),
            key: key.into(),
            value: value.into(),
        }
    }
}

impl fmt::Display for IniKeyChange {
    /// Renders as it appears in the ini, e.g. `[FSR] UpscalerIndex = 0`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {} = {}", self.section, self.key, self.value)
    }
}

/// One setting, said in words rather than ini syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFact {
    /// What the setting controls, e.g. "Upscaler in use".
    pub label: String,
    /// What it is currently set to, in plain language.
    pub value: String,
    /// The ini key behind it, for anyone who wants to check.
    pub source: String,
}

fn fact(label: &str, value: impl Into<String>, source: &str) -> ConfigFact {
    ConfigFact {
        label: label.into(),
        value: value.into(),
        source: source.into(),
    }
}

// ---------------------------------------------------------------------------------------
// Text helpers mirroring .NET behaviour
// ---------------------------------------------------------------------------------------

/// `OrdinalIgnoreCase` equality.
fn eq_ic(a: &str, b: &str) -> bool {
    a == b || a.to_uppercase() == b.to_uppercase()
}

/// Decodes file bytes like `File.ReadAllLines` (BOM-detecting, lossy otherwise).
fn decode(bytes: &[u8]) -> String {
    let utf16 = |b: &[u8], le: bool| {
        let units: Vec<u16> = b
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| {
                if le {
                    u16::from_le_bytes([c[0], c[1]])
                } else {
                    u16::from_be_bytes([c[0], c[1]])
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, true),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, false),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Splits on `\r\n`, `\n` or `\r`, with no empty element after a final terminator.
pub fn split_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                lines.push(std::mem::take(&mut cur));
            }
            '\n' => lines.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

fn read_lines(path: &Path) -> io::Result<Vec<String>> {
    Ok(split_lines(&decode(&fs::read(path)?)))
}

fn write_lines(path: &Path, lines: &[String]) -> io::Result<()> {
    let mut out = String::new();
    for l in lines {
        out.push_str(l);
        out.push_str(NEWLINE);
    }
    crate::fsutil::fault::point()?;
    fs::write(path, out)
}

fn is_comment(line: &str) -> bool {
    line.starts_with(';') || line.starts_with('#')
}

// ---------------------------------------------------------------------------------------
// Generic helpers lifted from GameInstallationService
// ---------------------------------------------------------------------------------------

/// One setting's value from the installed OptiScaler.ini, or `None` when it is absent,
/// commented out or left at "auto" ("auto" means "you decide", so it is never a path).
pub fn read_ini_value(game_dir: &Path, section: &str, key: &str) -> Option<String> {
    let path = ini_path_in(game_dir);
    if !path.is_file() {
        return None;
    }
    match read_lines(&path) {
        Ok(lines) => value_in_lines(&lines, section, key),
        Err(e) => {
            crate::log!("[Install] Could not read OptiScaler.ini: {e}");
            None
        }
    }
}

/// [`read_ini_value`] over already-split lines.
pub fn value_in_lines(lines: &[String], section: &str, key: &str) -> Option<String> {
    let header = format!("[{section}]");
    let mut in_section = false;
    for raw in lines {
        let line = raw.trim();
        if is_comment(line) {
            continue;
        }
        if line.starts_with('[') {
            in_section = eq_ic(line, &header);
            continue;
        }
        if !in_section {
            continue;
        }
        let Some(eq) = line.find('=').filter(|&i| i > 0) else {
            continue;
        };
        if !eq_ic(line[..eq].trim(), key) {
            continue;
        }
        let value = line[eq + 1..].trim();
        return if value.is_empty() || value.eq_ignore_ascii_case("auto") {
            None
        } else {
            Some(value.to_string())
        };
    }
    None
}

/// Whether the installed OptiScaler.ini mentions a key at all inside a section, in a
/// comment or as a setting. Tells an old release from a current one by what its own
/// config documents, rather than by parsing a version number.
pub fn ini_documents_key(game_dir: &Path, section: &str, key: &str) -> bool {
    let path = ini_path_in(game_dir);
    if !path.is_file() {
        return false;
    }
    match read_lines(&path) {
        Ok(lines) => lines_document_key(&lines, section, key),
        Err(e) => {
            crate::log!("[Upscaler] Could not read OptiScaler.ini: {e}");
            false
        }
    }
}

/// [`ini_documents_key`] over already-split lines.
pub fn lines_document_key(lines: &[String], section: &str, key: &str) -> bool {
    let header = format!("[{section}]");
    let mut in_section = false;
    for raw in lines {
        let line = raw.trim();
        if line.starts_with('[') {
            in_section = eq_ic(line, &header);
            continue;
        }
        if in_section && contains_word_ignore_case(line, key) {
            return true;
        }
    }
    false
}

/// Equivalent of `Regex.IsMatch(line, @"\b" + Regex.Escape(key) + @"\b", IgnoreCase)`.
fn contains_word_ignore_case(line: &str, key: &str) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let fold = |c: char| c.to_lowercase().next().unwrap_or(c);
    let hay: Vec<char> = line.chars().collect();
    let needle: Vec<char> = key.chars().map(fold).collect();
    let boundary = |at: usize| {
        let before = at > 0 && is_word(hay[at - 1]);
        let after = at < hay.len() && is_word(hay[at]);
        before != after
    };
    if needle.len() > hay.len() {
        return false;
    }
    (0..=hay.len() - needle.len()).any(|p| {
        hay[p..p + needle.len()]
            .iter()
            .zip(&needle)
            .all(|(&h, &n)| fold(h) == n)
            && boundary(p)
            && boundary(p + needle.len())
    })
}

/// Sets `[section] key=value` in OptiScaler.ini, creating the file or section when
/// missing. An existing key is replaced in place; a new key goes right after the section
/// header; a missing section is appended at the end after a blank line.
pub fn modify_optiscaler_ini_key(
    game_dir: &Path,
    section: &str,
    key: &str,
    value: &str,
) -> io::Result<()> {
    let path = ini_path_in(game_dir);
    if !path.is_file() {
        crate::fsutil::fault::point()?;
        return fs::write(&path, format!("[{section}]\n{key}={value}\n"));
    }
    let result = read_lines(&path).and_then(|mut lines| {
        set_key_in_lines(&mut lines, section, key, value);
        write_lines(&path, &lines)
    });
    if let Err(e) = &result {
        crate::log!("[Ini] Failed to set [{section}] {key}={value}: {e}");
    }
    result
}

/// Removes `[section] key`, and the section's header when nothing else is set in it.
pub fn remove_optiscaler_ini_key(game_dir: &Path, section: &str, key: &str) -> io::Result<()> {
    let path = ini_path_in(game_dir);
    if !path.is_file() {
        return Ok(());
    }
    let mut lines = read_lines(&path)?;
    let header = format!("[{section}]");
    let Some(start) = lines.iter().position(|l| eq_ic(l.trim(), &header)) else {
        return Ok(());
    };
    let end = lines[start + 1..]
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .map_or(lines.len(), |i| start + 1 + i);
    let is_key = |line: &str| {
        !is_comment(line.trim())
            && line
                .split_once('=')
                .is_some_and(|(k, _)| eq_ic(k.trim(), key))
    };
    let Some(at) = (start + 1..end).find(|&i| is_key(&lines[i])) else {
        return Ok(());
    };
    lines.remove(at);
    if lines[start + 1..end - 1]
        .iter()
        .all(|l| l.trim().is_empty())
    {
        lines.drain(start..end - 1);
    }
    write_lines(&path, &lines)
}

/// The in-memory edit behind [`modify_optiscaler_ini_key`].
pub fn set_key_in_lines(lines: &mut Vec<String>, section: &str, key: &str, value: &str) {
    let header = format!("[{section}]");
    let mut start: Option<usize> = None;
    let mut end = lines.len(); // exclusive

    for (i, raw) in lines.iter().enumerate() {
        let line = raw.trim();
        if !line.starts_with('[') {
            continue;
        }
        match start {
            None => {
                if eq_ic(line, &header) {
                    start = Some(i);
                }
            }
            Some(_) => {
                end = i;
                break;
            }
        }
    }

    let Some(start) = start else {
        if lines.last().is_some_and(|l| !l.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(header);
        lines.push(format!("{key}={value}"));
        return;
    };

    for line in &mut lines[start + 1..end] {
        let trimmed = line.trim_start();
        if is_comment(trimmed) {
            continue;
        }
        let Some(eq) = trimmed.find('=').filter(|&i| i > 0) else {
            continue;
        };
        if eq_ic(trimmed[..eq].trim(), key) {
            *line = format!("{key}={value}");
            return;
        }
    }
    lines.insert(start + 1, format!("{key}={value}"));
}

// ---------------------------------------------------------------------------------------
// OptiScalerConfigReader
// ---------------------------------------------------------------------------------------

/// section -> key -> value, both case-insensitive.
struct Ini(HashMap<String, HashMap<String, String>>);

impl Ini {
    fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.0
            .get(&section.to_uppercase())?
            .get(&key.to_uppercase())
            .map(String::as_str)
    }
    fn get_or_auto(&self, section: &str, key: &str) -> &str {
        self.get(section, key).unwrap_or("auto")
    }
    fn has(&self, section: &str, key: &str) -> bool {
        self.get(section, key).is_some()
    }
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Minimal ini parse: comments and blanks skipped, last duplicate wins.
fn parse_lines(lines: &[String]) -> Ini {
    let mut result: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut section = String::new();
    for raw in lines {
        let line = raw.trim();
        if line.is_empty() || is_comment(line) {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        let Some(eq) = line.find('=').filter(|&i| i > 0) else {
            continue;
        };
        result.entry(section.to_uppercase()).or_default().insert(
            line[..eq].trim().to_uppercase(),
            line[eq + 1..].trim().to_string(),
        );
    }
    Ini(result)
}

fn parse(path: &Path) -> Ini {
    if !path.is_file() {
        return Ini(HashMap::new());
    }
    match read_lines(path) {
        Ok(lines) => parse_lines(&lines),
        Err(e) => {
            crate::log!("[Config] Could not read {}: {e}", path.display());
            Ini(HashMap::new())
        }
    }
}

/// True when the game has an OptiScaler.ini to read.
pub fn config_exists(game_dir: &Path) -> bool {
    ini_path_in(game_dir).is_file()
}

/// Reads the settings that decide behaviour, in words. Empty when there is no ini.
pub fn read_config(game_dir: &Path) -> Vec<ConfigFact> {
    describe(&parse(&ini_path_in(game_dir)))
}

/// [`read_config`] over ini text.
pub fn read_config_text(text: &str) -> Vec<ConfigFact> {
    describe(&parse_lines(&split_lines(text)))
}

fn describe(ini: &Ini) -> Vec<ConfigFact> {
    if ini.is_empty() {
        return Vec::new();
    }
    let get = |s: &str, k: &str| ini.get_or_auto(s, k);
    vec![
        fact(
            "Upscaler in use",
            describe_upscaler(get("Upscalers", "Dx12Upscaler")),
            "[Upscalers] Dx12Upscaler",
        ),
        fact(
            "FSR version requested",
            describe_provider_index(get("FSR", "UpscalerIndex")),
            "[FSR] UpscalerIndex",
        ),
        describe_force(ini),
        fact(
            "FSR 4 model",
            describe_model(get("FSR", "Fsr4Model")),
            "[FSR] Fsr4Model",
        ),
        fact(
            "Frame generation",
            describe_frame_gen(
                get("FrameGen", "FGInput"),
                get("FrameGen", "FGNvngxReplacement"),
            ),
            "[FrameGen] FGInput",
        ),
        fact(
            "Nvidia override",
            describe_spoof(get("Spoofing", "Dxgi"), get("Plugins", "LoadAsiPlugins")),
            "[Spoofing] Dxgi / [Plugins] LoadAsiPlugins",
        ),
        fact(
            "Overlay key",
            describe_key(get("Menu", "ShortcutKey")),
            "[Menu] ShortcutKey",
        ),
    ]
}

/// What `[FSR] UpscalerIndex` selects. One FidelityFX code covers FSR 2.3, 3.1 and 4.x,
/// and this is the position in the list the runtime reports, newest first.
fn describe_provider_index(value: &str) -> String {
    let v = value.trim().to_lowercase();
    match v.as_str() {
        "" | "auto" => "Whichever the FidelityFX library defaults to".into(),
        "0" => "The newest the FidelityFX library provides".into(),
        _ => match v.parse::<i32>() {
            Ok(index) if index > 0 => format!(
                "Entry {index} in the list the library reports, counting from the newest \u{2014} \
                 OptiScaler's overlay names the version actually in use"
            ),
            _ => value.into(),
        },
    }
}

fn describe_upscaler(value: &str) -> String {
    match value.to_lowercase().as_str() {
        "auto" => "Chosen by OptiScaler \u{2014} on DX12, DLSS or FSR 4 where the GPU runs them, XeSS otherwise".into(),
        // Both spellings mean the FidelityFX path; the name changed between releases.
        "ffx" | "fsr31" => "FSR (this is the one that can be FSR 4)".into(),
        "ffx_12" | "fsr31_12" => "FSR, through a DX12 compatibility layer".into(),
        "xess" | "xess_12" => "XeSS".into(),
        "fsr21" | "fsr21_12" => "FSR 2.1".into(),
        "fsr22" | "fsr22_12" => "FSR 2.2".into(),
        "dlss" => "DLSS".into(),
        _ => value.into(),
    }
}

/// What `[FrameGen] FGInput` selects. From the release after 0.9.4, "nvngxfg" replaces
/// "nukems" and the mod serving it is `FGNvngxReplacement`, whose default is Nukem's.
fn describe_frame_gen(value: &str, replacement: &str) -> String {
    match value.to_lowercase().as_str() {
        "auto" | "nofg" => "Off".into(),
        "nukems" => "Nukem's DLSSG-to-FSR3 mod".into(),
        "nvngxfg" => match replacement.to_lowercase().as_str() {
            "auto" | "nukems" => "Nukem's DLSSG-to-FSR3 mod".into(),
            "arturs" => "DLSS Enabler (multi-frame)".into(),
            "ffx" => "AMD FSR frame generation, behind the game's DLSS frame generation".into(),
            "combo" => "FSR frame generation and DLSS Enabler combined".into(),
            "none" => "Off \u{2014} no replacement for DLSS frame generation is set".into(),
            _ => replacement.into(),
        },
        "fsrfg" | "fsrfg30" => "AMD FSR frame generation".into(),
        "dlssg" => "Nvidia DLSS frame generation".into(),
        "upscaler" => "Driven by the upscaler".into(),
        _ => value.into(),
    }
}

fn describe_spoof(dxgi: &str, plugins: &str) -> String {
    match (is_true(dxgi), is_true(plugins)) {
        (true, true) => "On (DXGI spoofing and OptiPatcher)".into(),
        (true, false) => "On (reports the GPU as an RTX 4090)".into(),
        (false, true) => "On (OptiPatcher plugin)".into(),
        (false, false) if dxgi.eq_ignore_ascii_case("auto") => {
            "OptiScaler's default (on for AMD and Intel)".into()
        }
        (false, false) => "Off".into(),
    }
}

fn describe_key(value: &str) -> String {
    if value.eq_ignore_ascii_case("auto") {
        return "Insert (OptiScaler's default)".into();
    }
    match value.to_lowercase().as_str() {
        "0x2d" => "Insert",
        "0x24" => "Home",
        "0x23" => "End",
        "0x2e" => "Delete",
        "0x21" => "Page Up",
        "0x22" => "Page Down",
        "0x70" => "F1",
        "0x71" => "F2",
        "0x72" => "F3",
        "0x73" => "F4",
        "0x74" => "F5",
        "0x75" => "F6",
        "0x76" => "F7",
        "0x77" => "F8",
        "0x78" => "F9",
        "0x79" => "F10",
        "0x7a" => "F11",
        "0x7b" => "F12",
        _ => value,
    }
    .into()
}

/// Whether FSR 4 is forced on a GPU OptiScaler does not list, from whichever key this
/// release uses: renamed twice (Fsr4ForceEnableInt8, Fsr4ForceModel, Fsr4GpuSupport).
fn describe_force(ini: &Ini) -> ConfigFact {
    const LABEL: &str = "Force FSR 4 on unsupported GPUs";
    if ini.has("FSR", "Fsr4GpuSupport") {
        let v = match ini.get_or_auto("FSR", "Fsr4GpuSupport").trim() {
            "1" => "Yes, as FP8",
            "2" => "Yes, as INT8",
            "3" => "Yes, as INT8 RDNA2",
            "4" => "Yes, as INT8 Lite",
            _ => "No",
        };
        return fact(LABEL, v, "[FSR] Fsr4GpuSupport");
    }
    if ini.has("FSR", "Fsr4ForceModel") {
        let v = match ini.get_or_auto("FSR", "Fsr4ForceModel").trim() {
            "1" => "Yes, as FP8",
            "2" => "Yes, as INT8",
            _ => "No",
        };
        return fact(LABEL, v, "[FSR] Fsr4ForceModel");
    }
    let raw = ini.get_or_auto("FSR", "Fsr4ForceEnableInt8");
    let v = if raw.eq_ignore_ascii_case("auto") || !is_true(raw) {
        "No"
    } else {
        "Yes (INT8 mode)"
    };
    fact(LABEL, v, "[FSR] Fsr4ForceEnableInt8")
}

/// What `[FSR] Fsr4Model` picks, on OptiScaler 10 and newer.
fn describe_model(value: &str) -> &'static str {
    match value.trim() {
        "0" => "FP8, the full model",
        "1" => "INT8, the RX 7000 model",
        "2" => "INT8 RDNA2, the RX 6000 model",
        "3" => "INT8 Lite, the small model",
        _ => "The one for this GPU",
    }
}

fn is_true(value: &str) -> bool {
    value.eq_ignore_ascii_case("true")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The file as written, with Windows line endings folded so one expectation fits both.
    fn read_lf(dir: &tempfile::TempDir) -> String {
        fs::read_to_string(ini_path(dir))
            .unwrap()
            .replace("\r\n", "\n")
    }

    fn ini_path(dir: &tempfile::TempDir) -> std::path::PathBuf {
        dir.path().join(INI_FILE_NAME)
    }

    fn set(dir: &tempfile::TempDir, s: &str, k: &str, v: &str) {
        modify_optiscaler_ini_key(dir.path(), s, k, v).unwrap();
    }

    /// Port of IniEditingTests.ValueOf: raw value, even "auto".
    fn value_of(dir: &tempfile::TempDir, section: &str, key: &str) -> Option<String> {
        let header = format!("[{section}]");
        let mut inside = false;
        for raw in read_lines(&ini_path(dir)).unwrap() {
            let line = raw.trim();
            if line.starts_with('[') {
                inside = eq_ic(line, &header);
                continue;
            }
            if !inside {
                continue;
            }
            if let Some(eq) = line.find('=').filter(|&i| i > 0)
                && eq_ic(line[..eq].trim(), key)
            {
                return Some(line[eq + 1..].trim().to_string());
            }
        }
        None
    }

    #[test]
    fn creates_file_and_section_when_missing() {
        let d = tempfile::tempdir().unwrap();
        set(&d, "FSR", "UpscalerIndex", "0");
        assert!(ini_path(&d).exists());
        assert_eq!(value_of(&d, "FSR", "UpscalerIndex").as_deref(), Some("0"));
        assert_eq!(read_lf(&d), "[FSR]\nUpscalerIndex=0\n");
    }

    #[test]
    fn updates_existing_key_in_place() {
        let d = tempfile::tempdir().unwrap();
        fs::write(ini_path(&d), "[FSR]\nUpscalerIndex=auto\nFsr4Update=auto\n").unwrap();
        set(&d, "FSR", "UpscalerIndex", "0");
        assert_eq!(value_of(&d, "FSR", "UpscalerIndex").as_deref(), Some("0"));
        assert_eq!(value_of(&d, "FSR", "Fsr4Update").as_deref(), Some("auto"));
        let count = read_lines(&ini_path(&d))
            .unwrap()
            .iter()
            .filter(|l| l.trim().to_lowercase().starts_with("upscalerindex="))
            .count();
        assert_eq!(count, 1);
    }

    #[test]
    fn inserts_key_into_existing_section() {
        let d = tempfile::tempdir().unwrap();
        fs::write(
            ini_path(&d),
            "[General]\nFoo=bar\n\n[FSR]\nFsr4Update=auto\n",
        )
        .unwrap();
        set(&d, "FSR", "UpscalerIndex", "0");
        assert_eq!(value_of(&d, "FSR", "UpscalerIndex").as_deref(), Some("0"));
        assert_eq!(value_of(&d, "General", "Foo").as_deref(), Some("bar"));
        // New keys go straight after the header.
        assert_eq!(
            read_lf(&d),
            "[General]\nFoo=bar\n\n[FSR]\nUpscalerIndex=0\nFsr4Update=auto\n"
        );
    }

    #[test]
    fn appends_section_when_absent_from_existing_file() {
        let d = tempfile::tempdir().unwrap();
        fs::write(ini_path(&d), "[General]\nFoo=bar\n").unwrap();
        set(&d, "FSR", "Fsr4Update", "true");
        assert_eq!(value_of(&d, "FSR", "Fsr4Update").as_deref(), Some("true"));
        assert_eq!(value_of(&d, "General", "Foo").as_deref(), Some("bar"));
        assert_eq!(
            read_lf(&d),
            "[General]\nFoo=bar\n\n[FSR]\nFsr4Update=true\n"
        );
    }

    #[test]
    fn does_not_match_key_in_different_section() {
        let d = tempfile::tempdir().unwrap();
        fs::write(ini_path(&d), "[Other]\nUpscalerIndex=99\n\n[FSR]\n").unwrap();
        set(&d, "FSR", "UpscalerIndex", "0");
        assert_eq!(
            value_of(&d, "Other", "UpscalerIndex").as_deref(),
            Some("99")
        );
        assert_eq!(value_of(&d, "FSR", "UpscalerIndex").as_deref(), Some("0"));
    }

    #[test]
    fn preserves_comments_blank_lines_and_order() {
        let d = tempfile::tempdir().unwrap();
        let src = "; top\n\n[A]\n; note\nx=1\n#c\n\ny = 2 ; tail\n\n[B]\nz=3\n";
        fs::write(ini_path(&d), src).unwrap();
        set(&d, "A", "y", "9");
        assert_eq!(
            read_lf(&d),
            "; top\n\n[A]\n; note\nx=1\n#c\n\ny=9\n\n[B]\nz=3\n"
        );
    }

    #[test]
    fn commented_key_is_not_replaced() {
        let mut lines = split_lines("[A]\n; k=old\n");
        set_key_in_lines(&mut lines, "A", "k", "new");
        assert_eq!(lines, ["[A]", "k=new", "; k=old"]);
    }

    #[test]
    fn section_and_key_match_ignoring_case() {
        let mut lines = split_lines("[fsr]\nupscalerindex=auto\n");
        set_key_in_lines(&mut lines, "FSR", "UpscalerIndex", "1");
        assert_eq!(lines, ["[fsr]", "UpscalerIndex=1"]);
    }

    #[test]
    fn crlf_and_missing_trailing_newline_are_normalised_like_csharp() {
        let d = tempfile::tempdir().unwrap();
        fs::write(ini_path(&d), "[A]\r\nx=1\r\n[B]\r\ny=2").unwrap();
        set(&d, "A", "x", "5");
        let out = fs::read_to_string(ini_path(&d)).unwrap();
        assert_eq!(out, ["[A]", "x=5", "[B]", "y=2", ""].join(NEWLINE));
    }

    #[test]
    fn utf8_bom_is_read_and_dropped() {
        let d = tempfile::tempdir().unwrap();
        let mut b = vec![0xEF, 0xBB, 0xBF];
        b.extend_from_slice(b"[A]\nx=1\n");
        fs::write(ini_path(&d), b).unwrap();
        set(&d, "A", "x", "2");
        assert_eq!(read_lf(&d), "[A]\nx=2\n");
    }

    #[test]
    fn empty_existing_file_gets_the_section() {
        let d = tempfile::tempdir().unwrap();
        fs::write(ini_path(&d), "").unwrap();
        set(&d, "A", "x", "1");
        assert_eq!(
            fs::read_to_string(ini_path(&d)).unwrap(),
            "[A]\nx=1\n".replace('\n', NEWLINE)
        );
    }

    #[test]
    fn split_lines_matches_read_all_lines() {
        assert_eq!(split_lines(""), Vec::<String>::new());
        assert_eq!(split_lines("a\r\nb\rc\n\nd"), ["a", "b", "c", "", "d"]);
        assert_eq!(split_lines("a\n"), ["a"]);
        assert_eq!(split_lines("\n"), [""]);
    }

    #[test]
    fn key_change_renders_as_in_the_ini() {
        assert_eq!(
            IniKeyChange::new("FSR", "UpscalerIndex", "0").to_string(),
            "[FSR] UpscalerIndex = 0"
        );
    }

    #[test]
    fn read_ini_value_rules() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(read_ini_value(d.path(), "Libraries", "OptiDllPath"), None);
        fs::write(
            ini_path(&d),
            "[Libraries]\n; OptiDllPath=commented\nOptiDllPath = plugins/x.dll \nOther=auto\nEmpty=\n[Z]\nOptiDllPath=zzz\n",
        )
        .unwrap();
        let get = |s, k| read_ini_value(d.path(), s, k);
        assert_eq!(
            get("Libraries", "OptiDllPath").as_deref(),
            Some("plugins/x.dll")
        );
        assert_eq!(
            get("libraries", "optidllpath").as_deref(),
            Some("plugins/x.dll")
        );
        assert_eq!(get("Libraries", "Other"), None);
        assert_eq!(get("Libraries", "Empty"), None);
        assert_eq!(get("Libraries", "Missing"), None);
        assert_eq!(get("Z", "OptiDllPath").as_deref(), Some("zzz"));
    }

    #[test]
    fn ini_documents_key_looks_in_comments_and_settings_of_the_section() {
        let d = tempfile::tempdir().unwrap();
        assert!(!ini_documents_key(d.path(), "FSR", "UpscalerIndex"));
        fs::write(
            ini_path(&d),
            "[FSR]\n; UpscalerIndex picks the entry\nFsr4Update=auto\n\n[Other]\nFsr4Model=1\nFsr4UpdateX=1\n",
        )
        .unwrap();
        assert!(ini_documents_key(d.path(), "FSR", "UpscalerIndex"));
        assert!(ini_documents_key(d.path(), "fsr", "upscalerindex"));
        assert!(!ini_documents_key(d.path(), "FSR", "Fsr4Model"));
        // Whole words only: "Fsr4Update" must not match inside "Fsr4UpdateX".
        assert!(!ini_documents_key(d.path(), "Other", "Fsr4Update"));
        assert!(!ini_documents_key(d.path(), "Upscalers", "UpscalerIndex"));
    }

    #[test]
    fn word_matching_handles_edges() {
        assert!(contains_word_ignore_case("ffx ffx_12", "ffx"));
        assert!(!contains_word_ignore_case("ffx_12", "ffx"));
        assert!(contains_word_ignore_case("a.b", "a.b"));
        assert!(!contains_word_ignore_case("", "x"));
        assert!(!contains_word_ignore_case("ab", "abc"));
    }

    // ---- OptiScalerConfigReader (GameDetailsTests) ----

    fn value(text: &str, label: &str) -> String {
        read_config_text(text)
            .into_iter()
            .find(|f| f.label == label)
            .unwrap()
            .value
    }

    #[test]
    fn no_ini_reads_as_nothing() {
        let d = tempfile::tempdir().unwrap();
        assert!(!config_exists(d.path()));
        assert!(read_config(d.path()).is_empty());
        fs::write(ini_path(&d), "; only a comment\n").unwrap();
        assert!(config_exists(d.path()));
        assert!(read_config(d.path()).is_empty());
    }

    #[test]
    fn says_which_upscaler_will_actually_run() {
        assert!(value("[Upscalers]\nDx12Upscaler=ffx\n", "Upscaler in use").contains("FSR"));
        assert!(value("[Upscalers]\nDx12Upscaler=fsr31\n", "Upscaler in use").contains("FSR"));
    }

    #[test]
    fn calls_out_that_auto_is_not_fsr() {
        let v = value("[Upscalers]\nDx12Upscaler=auto\n", "Upscaler in use");
        assert!(v.contains("OptiScaler") && v.contains("XeSS") && v.contains("FSR 4"));
    }

    #[test]
    fn reports_fsr4_and_frame_generation_in_words() {
        let t = "[FSR]\nUpscalerIndex=0\nFsr4ForceEnableInt8=true\n\n[FrameGen]\nFGInput=nukems\n";
        assert_eq!(
            value(t, "FSR version requested"),
            "The newest the FidelityFX library provides"
        );
        assert!(value(t, "Force FSR 4 on unsupported GPUs").contains("INT8"));
        assert!(value(t, "Frame generation").contains("Nukem"));
    }

    #[test]
    fn reads_the_newer_frame_generation_form_too() {
        assert!(
            value(
                "[FrameGen]\nFGInput=nvngxfg\nFGNvngxReplacement=auto\n",
                "Frame generation"
            )
            .contains("Nukem")
        );
        assert!(
            value(
                "[FrameGen]\nFGInput=nvngxfg\nFGNvngxReplacement=Arturs\n",
                "Frame generation"
            )
            .contains("DLSS Enabler")
        );
    }

    #[test]
    fn reports_nvidia_override_and_overlay_key() {
        let t = "[Spoofing]\nDxgi=true\n\n[Menu]\nShortcutKey=0x78\n";
        assert!(value(t, "Nvidia override").contains("RTX 4090"));
        assert_eq!(value(t, "Overlay key"), "F9");
        assert!(
            value("[Plugins]\nLoadAsiPlugins=true\n", "Nvidia override").contains("OptiPatcher")
        );
    }

    #[test]
    fn comments_and_blank_lines_do_not_confuse_the_reader() {
        let t = "; a comment\n\n[FSR]\n; another\nUpscalerIndex = 0   \n";
        assert_eq!(
            value(t, "FSR version requested"),
            "The newest the FidelityFX library provides"
        );
    }

    #[test]
    fn every_fact_cites_the_key_behind_it() {
        let facts = read_config_text("[FSR]\nFsr4Update=true\n");
        assert_eq!(facts.len(), 7);
        assert!(facts.iter().all(|f| !f.source.trim().is_empty()));
    }

    #[test]
    fn force_key_follows_the_newest_name_present() {
        let v = |t| value(t, "Force FSR 4 on unsupported GPUs");
        assert_eq!(v("[FSR]\nFsr4GpuSupport=4\n"), "Yes, as INT8 Lite");
        assert_eq!(v("[FSR]\nFsr4GpuSupport=9\n"), "No");
        assert_eq!(v("[FSR]\nFsr4ForceModel=1\n"), "Yes, as FP8");
        assert_eq!(v("[FSR]\nFsr4ForceEnableInt8=auto\n"), "No");
        assert_eq!(v("[FSR]\nFsr4Update=1\n"), "No");
    }

    #[test]
    fn provider_index_and_model_descriptions() {
        assert_eq!(
            describe_provider_index("auto"),
            "Whichever the FidelityFX library defaults to"
        );
        assert!(describe_provider_index("2").starts_with("Entry 2 in the list"));
        assert_eq!(describe_provider_index("-1"), "-1");
        assert_eq!(describe_provider_index("x"), "x");
        assert_eq!(describe_model("3"), "INT8 Lite, the small model");
        assert_eq!(describe_model("auto"), "The one for this GPU");
        assert_eq!(describe_key("auto"), "Insert (OptiScaler's default)");
        assert_eq!(describe_key("0xFF"), "0xFF");
        assert_eq!(
            describe_spoof("auto", "auto"),
            "OptiScaler's default (on for AMD and Intel)"
        );
        assert_eq!(describe_spoof("false", "auto"), "Off");
    }
}
