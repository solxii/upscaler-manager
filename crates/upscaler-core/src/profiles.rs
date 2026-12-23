// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! OptiScaler.ini profiles: the built-in default, imported and saved profiles, and
//! applying one to a game's ini. Replaces Services/ProfileManagementService.cs.
//!
//! On disk, as in the C# app: `{app data}/Profiles/builtin/{name}.json` and
//! `.../custom/{name}.json`, each an indented `OptiScalerProfile`.
//!
//! Differences from C#: no 5-second profile cache (every call reads the folder; the
//! folder is tiny), the "Generated:" timestamp is UTC (no local-time lookup in std), and
//! files are written through a temp file and renamed.

use crate::backup::{BackupError, atomic_write};
use crate::models::{OptiScalerProfile, json};
use crate::paths;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const EMBEDDED_TEMPLATE: &str = include_str!("../../../assets/OptiScaler_example.ini");

#[cfg(windows)]
const NEWLINE: &str = "\r\n";
#[cfg(not(windows))]
const NEWLINE: &str = "\n";

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("Cannot delete built-in profiles")]
    BuiltInProtected,
    #[error("INI file not found: {0}")]
    IniNotFound(PathBuf),
    #[error("Profile name cannot be used as a file name: '{0}'")]
    InvalidName(String),
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("Could not write profile: {0}")]
    Json(#[from] serde_json::Error),
}

impl From<BackupError> for ProfileError {
    fn from(e: BackupError) -> Self {
        match e {
            BackupError::Io { path, source } => Self::Io { path, source },
            BackupError::Json(e) => Self::Json(e),
            other => Self::Io {
                path: PathBuf::new(),
                source: io::Error::other(other.to_string()),
            },
        }
    }
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> ProfileError + '_ {
    move |source| ProfileError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// The profile folders.
#[derive(Debug, Clone)]
pub struct ProfileStore {
    built_in_dir: PathBuf,
    custom_dir: PathBuf,
}

impl ProfileStore {
    /// The store under the app-data `Profiles` folder; creates it and the built-in
    /// default profile if missing.
    pub fn new() -> Result<Self, ProfileError> {
        Self::with_root(paths::profiles())
    }

    pub fn with_root(root: PathBuf) -> Result<Self, ProfileError> {
        let store = Self {
            built_in_dir: root.join("builtin"),
            custom_dir: root.join("custom"),
        };
        for d in [&root, &store.built_in_dir, &store.custom_dir] {
            fs::create_dir_all(d).map_err(io_err(d))?;
        }
        if let Err(e) = store.initialize_built_in_profiles() {
            // Another copy of the app starting for the first time may have just written the
            // same file, through the same temporary name.
            let default = OptiScalerProfile::create_default();
            let file = format!("{}.json", sanitize_file_name(&default.name));
            if !store.built_in_dir.join(file).is_file() {
                return Err(e);
            }
        }
        Ok(store)
    }

    fn initialize_built_in_profiles(&self) -> Result<(), ProfileError> {
        let default = OptiScalerProfile::create_default();
        let file = format!("{}.json", sanitize_file_name(&default.name));
        if self.built_in_dir.join(&file).exists() {
            return Ok(());
        }
        let legacy_path = self.built_in_dir.join("Default.json");
        if legacy_path.exists()
            && let Some(mut legacy) = load_profile_from_file(&legacy_path)
        {
            legacy.name = default.name.clone();
            legacy.description = default.description.clone();
            self.save_profile(&legacy, true)?;
            let _ = fs::remove_file(&legacy_path);
            crate::log!(
                "[Profiles] Migrated legacy default profile to: {}",
                default.name
            );
            return Ok(());
        }
        self.save_profile(&default, true)?;
        crate::log!("[Profiles] Created built-in profile: {}", default.name);
        Ok(())
    }

    /// Built-in profiles first, then custom, each sorted by name. Unreadable files are
    /// skipped (and logged).
    pub fn all_profiles(&self) -> Vec<OptiScalerProfile> {
        let mut profiles = Vec::new();
        for (dir, built_in) in [(&self.built_in_dir, true), (&self.custom_dir, false)] {
            let entries = match fs::read_dir(dir) {
                Ok(e) => e,
                Err(e) => {
                    crate::log!("[Profiles] Error loading profiles: {e}");
                    continue;
                }
            };
            for path in entries.flatten().map(|e| e.path()) {
                if path
                    .extension()
                    .is_none_or(|x| !x.eq_ignore_ascii_case("json"))
                {
                    continue;
                }
                match load_profile_from_file(&path) {
                    Some(mut p) => {
                        p.is_built_in = built_in;
                        profiles.push(p);
                    }
                    None => crate::log!("[Profiles] Failed to load profile {}", path.display()),
                }
            }
        }
        profiles.sort_by(|a, b| {
            b.is_built_in
                .cmp(&a.is_built_in)
                .then_with(|| name_order(&a.name, &b.name))
        });
        profiles
    }

    /// Case-insensitive lookup.
    pub fn profile_by_name(&self, name: &str) -> Option<OptiScalerProfile> {
        self.all_profiles()
            .into_iter()
            .find(|p| p.name.to_uppercase() == name.to_uppercase())
    }

    /// The built-in default, falling back to a legacy "Default" and then to a fresh one.
    pub fn default_profile(&self) -> OptiScalerProfile {
        self.profile_by_name(OptiScalerProfile::BUILT_IN_DEFAULT_NAME)
            .or_else(|| self.profile_by_name("Default"))
            .unwrap_or_else(OptiScalerProfile::create_default)
    }

    /// Saves under `{sanitized name}.json`, replacing a profile of the same name.
    pub fn save_profile(
        &self,
        profile: &OptiScalerProfile,
        is_built_in: bool,
    ) -> Result<(), ProfileError> {
        let result = self.save_inner(profile, is_built_in);
        if let Err(e) = &result {
            crate::log!("[Profiles] Failed to save profile {}: {e}", profile.name);
        }
        result
    }

    fn save_inner(
        &self,
        profile: &OptiScalerProfile,
        is_built_in: bool,
    ) -> Result<(), ProfileError> {
        let dir = if is_built_in {
            &self.built_in_dir
        } else {
            &self.custom_dir
        };
        let stem = sanitize_file_name(&profile.name);
        if stem.is_empty() {
            return Err(ProfileError::InvalidName(profile.name.clone()));
        }
        let path = dir.join(format!("{stem}.json"));
        let text = json::to_string(profile)?;
        atomic_write(&path, text.as_bytes())?;
        crate::log!(
            "[Profiles] Saved profile: {} to {}",
            profile.name,
            path.display()
        );
        Ok(())
    }

    /// Deletes a custom profile. Built-in profiles are refused.
    pub fn delete_profile(&self, profile: &OptiScalerProfile) -> Result<(), ProfileError> {
        if profile.is_built_in {
            return Err(ProfileError::BuiltInProtected);
        }
        let stem = sanitize_file_name(&profile.name);
        if stem.is_empty() {
            return Err(ProfileError::InvalidName(profile.name.clone()));
        }
        let path = self.custom_dir.join(format!("{stem}.json"));
        if path.is_file() {
            fs::remove_file(&path).map_err(|e| {
                crate::log!("[Profiles] Failed to delete profile {}: {e}", profile.name);
                io_err(&path)(e)
            })?;
            crate::log!("[Profiles] Deleted profile: {}", profile.name);
        }
        Ok(())
    }
}

/// Reads one profile file; `None` when missing or unparseable.
pub fn load_profile_from_file(path: &Path) -> Option<OptiScalerProfile> {
    let bytes = fs::read(path).ok()?;
    match json::from_slice(&bytes) {
        Ok(p) => Some(p),
        Err(e) => {
            crate::log!(
                "[Profiles] Failed to deserialize profile from {}: {e}",
                path.display()
            );
            None
        }
    }
}

/// Reads an OptiScaler.ini into a new (unsaved, custom) profile: sections and their
/// `key=value` pairs; blank lines and `;` lines are skipped. Import = this, then
/// [`ProfileStore::save_profile`].
pub fn create_profile_from_ini(
    ini_path: &Path,
    profile_name: &str,
    description: &str,
) -> Result<OptiScalerProfile, ProfileError> {
    if !ini_path.is_file() {
        return Err(ProfileError::IniNotFound(ini_path.to_path_buf()));
    }
    let text = fs::read(ini_path).map(|b| decode(&b)).map_err(|e| {
        crate::log!("[Profiles] Failed to parse INI file: {e}");
        io_err(ini_path)(e)
    })?;

    let mut profile = OptiScalerProfile {
        name: profile_name.to_string(),
        description: description.to_string(),
        is_built_in: false,
        created_by: "User".to_string(),
        ..Default::default()
    };
    let mut section: Option<String> = None;
    for line in crate::ini::split_lines(&text) {
        let t = line.trim();
        if t.is_empty() || t.starts_with(';') {
            continue;
        }
        if t.starts_with('[') && t.ends_with(']') && t.len() >= 2 {
            let name = t[1..t.len() - 1].to_string();
            profile.ini_settings.entry(name.clone()).or_default();
            section = Some(name);
            continue;
        }
        if let (Some(sec), Some((k, v))) = (&section, t.split_once('=')) {
            profile
                .ini_settings
                .entry(sec.clone())
                .or_default()
                .insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    crate::log!(
        "[Profiles] Created profile '{profile_name}' from INI file with {} sections",
        profile.ini_settings.len()
    );
    Ok(profile)
}

/// The ini text for `profile`: the template (the file at `template_path`, else the
/// bundled OptiScaler_example.ini) with the profile's values written over matching
/// `key=value` lines and a header comment. Comments, blank lines and untouched settings
/// are kept as they are.
pub fn generate_optiscaler_ini(profile: &OptiScalerProfile, template_path: &Path) -> String {
    let template = fs::read(template_path)
        .map(|b| decode(&b))
        .map_err(|e| {
            if template_path.is_file() {
                crate::log!(
                    "[Profiles] Failed to read template '{}': {e}",
                    template_path.display()
                );
            }
        })
        .unwrap_or_else(|_| EMBEDDED_TEMPLATE.to_string());
    apply_profile_to_template(profile, &template)
}

fn apply_profile_to_template(profile: &OptiScalerProfile, template: &str) -> String {
    let mut out: Vec<String> = vec![
        format!(
            "; OptiScaler Configuration - Generated from profile: {}",
            profile.name
        ),
        format!("; {}", profile.description),
        format!("; Generated: {}", now_text()),
        String::new(),
    ];
    let mut section: Option<String> = None;
    // `Split("\r\n" | "\n")` keeps empty pieces, including one after a final newline.
    for line in template.replace("\r\n", "\n").split('\n') {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') && t.len() >= 2 {
            section = Some(t[1..t.len() - 1].to_string());
            out.push(line.to_string());
            continue;
        }
        if !t.is_empty()
            && !t.starts_with(';')
            && let (Some(sec), Some((k, _))) = (&section, t.split_once('='))
            && let Some(value) = profile.ini_settings.get(sec).and_then(|s| s.get(k.trim()))
        {
            out.push(format!("{}={value}", k.trim()));
            continue;
        }
        out.push(line.to_string());
    }
    out.join(NEWLINE)
}

/// Used only when no template exists at all; kept for parity with the C# fallback.
pub fn generate_optiscaler_ini_legacy(profile: &OptiScalerProfile) -> String {
    let mut s = String::new();
    let mut line = |t: &str| {
        s.push_str(t);
        s.push_str(NEWLINE);
    };
    line("; OptiScaler Configuration");
    line(&format!("; Generated from profile: {}", profile.name));
    line(&format!("; {}", profile.description));
    line(&format!("; Generated: {}", now_text()));
    line("");
    let mut sections: Vec<(&String, &BTreeMap<String, String>)> =
        profile.ini_settings.iter().collect();
    sections.sort_by(|a, b| name_order(a.0, b.0));
    for (name, settings) in sections {
        line(&format!("[{name}]"));
        let mut kv: Vec<_> = settings.iter().collect();
        kv.sort_by(|a, b| name_order(a.0, b.0));
        for (k, v) in kv {
            line(&format!("{k}={v}"));
        }
        line("");
    }
    s
}

/// Applies the profile to `{game_dir}/OptiScaler.ini`, using the game's current ini as
/// the template (so its other settings survive), or the bundled one when there is none.
/// Written atomically; on failure the old ini is untouched.
pub fn write_optiscaler_ini_to_file(
    game_dir: &Path,
    profile: &OptiScalerProfile,
) -> Result<(), ProfileError> {
    let ini_path = crate::ini::ini_path_in(game_dir);
    let content = generate_optiscaler_ini(profile, &ini_path);
    match atomic_write(&ini_path, content.as_bytes()) {
        Ok(()) => {
            crate::log!(
                "[Profiles] Generated OptiScaler.ini from profile '{}' at {}",
                profile.name,
                ini_path.display()
            );
            Ok(())
        }
        Err(e) => {
            crate::log!("[Profiles] Failed to write OptiScaler.ini: {e}");
            Err(e.into())
        }
    }
}

/// A profile name made safe as a file name: invalid characters split it, the pieces are
/// joined with `_`, trailing dots dropped. May be empty.
pub fn sanitize_file_name(name: &str) -> String {
    #[cfg(windows)]
    let invalid = |c: char| c.is_control() || "\"<>|:*?\\/".contains(c);
    #[cfg(not(windows))]
    let invalid = |c: char| c == '/' || c == '\0';
    name.split(invalid)
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("_")
        .trim_end_matches('.')
        .to_string()
}

/// Approximates the culture-aware `OrderBy(name)`: case-insensitive first, then
/// lower-case before upper-case.
fn name_order(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| b.cmp(a))
}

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

/// `yyyy-MM-dd HH:mm:ss` (UTC).
fn now_text() -> String {
    let iso = crate::models::IsoDateTime::utc_now();
    iso.as_str()
        .chars()
        .take(19)
        .map(|c| if c == 'T' { ' ' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::ScopedAppData;
    use tempfile::TempDir;

    fn store() -> (TempDir, ProfileStore) {
        let t = TempDir::new().unwrap();
        let s = ProfileStore::with_root(t.path().join("Profiles")).unwrap();
        (t, s)
    }

    fn profile(name: &str, sections: &[(&str, &[(&str, &str)])]) -> OptiScalerProfile {
        let mut p = OptiScalerProfile {
            name: name.into(),
            description: "desc".into(),
            ..Default::default()
        };
        for (s, kvs) in sections {
            let m = p.ini_settings.entry(s.to_string()).or_default();
            for (k, v) in *kvs {
                m.insert(k.to_string(), v.to_string());
            }
        }
        p
    }

    #[test]
    fn several_first_starts_at_once_all_get_a_store() {
        for _ in 0..40 {
            let t = tempfile::tempdir().unwrap();
            let gate = std::sync::Barrier::new(8);
            std::thread::scope(|scope| {
                for _ in 0..8 {
                    scope.spawn(|| {
                        gate.wait();
                        ProfileStore::with_root(t.path().join("Profiles")).unwrap();
                    });
                }
            });
        }
    }

    #[test]
    fn built_in_default_is_created_once() {
        let (t, s) = store();
        let all = s.all_profiles();
        assert_eq!(all.len(), 1);
        assert!(all[0].is_built_in);
        assert_eq!(all[0].name, OptiScalerProfile::BUILT_IN_DEFAULT_NAME);
        assert!(
            t.path()
                .join("Profiles/builtin/OptiScaler Standard.json")
                .is_file()
        );
        let again = ProfileStore::with_root(t.path().join("Profiles")).unwrap();
        assert_eq!(again.all_profiles(), all);
        assert_eq!(again.default_profile().name, "OptiScaler Standard");
    }

    #[test]
    fn legacy_default_profile_is_migrated() {
        let t = TempDir::new().unwrap();
        let root = t.path().join("Profiles");
        fs::create_dir_all(root.join("builtin")).unwrap();
        fs::write(
            root.join("builtin/Default.json"),
            r#"{ "Name": "Default", "Description": "old", "IsBuiltIn": true,
                 "IniSettings": { "Upscalers": { "Dx11Upscaler": "fsr31" } } }"#,
        )
        .unwrap();
        let s = ProfileStore::with_root(root.clone()).unwrap();
        assert!(!root.join("builtin/Default.json").exists());
        let p = s.default_profile();
        assert_eq!(p.name, OptiScalerProfile::BUILT_IN_DEFAULT_NAME);
        assert_eq!(p.ini_settings["Upscalers"]["Dx11Upscaler"], "fsr31");
        assert_ne!(p.description, "old");
    }

    #[test]
    fn save_load_delete_custom_profile() {
        let (t, s) = store();
        let p = profile("My: Profile?", &[("FSR", &[("Mode", "1")])]);
        s.save_profile(&p, false).unwrap();
        let loaded = s.profile_by_name("my: profile?").unwrap();
        assert!(!loaded.is_built_in);
        assert_eq!(loaded.ini_settings["FSR"]["Mode"], "1");
        assert!(
            t.path().join("Profiles/custom/My: Profile?.json").is_file()
                || t.path().join("Profiles/custom/My_ Profile_.json").is_file()
                || t.path().join("Profiles/custom/My_ Profile.json").is_file()
        );
        s.delete_profile(&loaded).unwrap();
        assert!(s.profile_by_name("My: Profile?").is_none());
        s.delete_profile(&loaded).unwrap(); // already gone is fine
    }

    #[test]
    fn built_in_profiles_cannot_be_deleted() {
        let (_t, s) = store();
        let d = s.default_profile();
        assert!(matches!(
            s.delete_profile(&d),
            Err(ProfileError::BuiltInProtected)
        ));
        assert_eq!(s.all_profiles().len(), 1);
    }

    #[test]
    fn profiles_are_sorted_built_in_first_then_by_name() {
        let (_t, s) = store();
        for n in ["zeta", "Alpha", "beta"] {
            s.save_profile(&profile(n, &[]), false).unwrap();
        }
        let names: Vec<_> = s.all_profiles().into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["OptiScaler Standard", "Alpha", "beta", "zeta"]);
    }

    #[test]
    fn a_broken_profile_file_is_skipped() {
        let (t, s) = store();
        fs::write(t.path().join("Profiles/custom/bad.json"), "{ nope").unwrap();
        assert_eq!(s.all_profiles().len(), 1);
    }

    #[test]
    fn an_empty_name_is_refused() {
        let (_t, s) = store();
        let p = profile("///", &[]);
        assert!(matches!(
            s.save_profile(&p, false),
            Err(ProfileError::InvalidName(_))
        ));
    }

    #[test]
    fn profile_json_written_the_csharp_way_loads() {
        let (t, s) = store();
        fs::write(
            t.path().join("Profiles/custom/Perf.json"),
            "{\n  \"Name\": \"Perf\",\n  \"Description\": \"fast\",\n  \"IsBuiltIn\": false,\n  \"CreatedBy\": \"User\",\n  \"CreatedDate\": \"2026-03-04T05:06:07.1234567+02:00\",\n  \"IniSettings\": {\n    \"FSR\": {\n      \"Mode\": \"2\"\n    }\n  }\n}",
        )
        .unwrap();
        let p = s.profile_by_name("perf").unwrap();
        assert_eq!(p.created_date.as_str(), "2026-03-04T05:06:07.1234567+02:00");
        assert_eq!(p.ini_settings["FSR"]["Mode"], "2");
        s.save_profile(&p, false).unwrap();
        let text = fs::read_to_string(t.path().join("Profiles/custom/Perf.json")).unwrap();
        assert!(text.contains("\"CreatedDate\": \"2026-03-04T05:06:07.1234567+02:00\""));
        assert!(text.contains("\"IniSettings\""));
    }

    #[test]
    fn import_parses_sections_and_pairs() {
        let t = TempDir::new().unwrap();
        let ini = t.path().join("x.ini");
        fs::write(
            &ini,
            "\u{feff}; comment\r\n\r\n[Upscalers]\r\nDx11Upscaler = fsr31 \r\nkey=a=b\r\n[Empty]\r\nstray=1\r\n[Upscalers]\r\nExtra=1\r\n",
        )
        .unwrap();
        let p = create_profile_from_ini(&ini, "Imported", "from file").unwrap();
        assert_eq!(p.name, "Imported");
        assert_eq!(p.description, "from file");
        assert!(!p.is_built_in);
        assert_eq!(p.created_by, "User");
        assert_eq!(p.ini_settings["Upscalers"]["Dx11Upscaler"], "fsr31");
        assert_eq!(p.ini_settings["Upscalers"]["key"], "a=b");
        assert_eq!(p.ini_settings["Upscalers"]["Extra"], "1");
        assert_eq!(p.ini_settings["Empty"]["stray"], "1");
        assert!(matches!(
            create_profile_from_ini(&t.path().join("none.ini"), "n", ""),
            Err(ProfileError::IniNotFound(_))
        ));
    }

    #[test]
    fn template_values_are_replaced_and_the_rest_is_kept() {
        let p = profile("P", &[("Upscalers", &[("Dx11Upscaler", "fsr31")])]);
        let tpl = "[Upscalers]\r\n; note\r\nDx11Upscaler = auto\r\nDx12Upscaler=auto\r\n\r\n[Other]\r\nDx11Upscaler=auto\r\n";
        let out = apply_profile_to_template(&p, tpl);
        let lines: Vec<&str> = out.split(NEWLINE).collect();
        assert_eq!(
            lines[0],
            "; OptiScaler Configuration - Generated from profile: P"
        );
        assert_eq!(lines[1], "; desc");
        assert!(lines[2].starts_with("; Generated: 20"));
        assert_eq!(lines[3], "");
        assert_eq!(
            &lines[4..],
            [
                "[Upscalers]",
                "; note",
                "Dx11Upscaler=fsr31",
                "Dx12Upscaler=auto",
                "",
                "[Other]",
                "Dx11Upscaler=auto",
                ""
            ]
        );
    }

    #[test]
    fn writing_to_a_game_uses_its_ini_as_template() {
        let t = TempDir::new().unwrap();
        let game = t.path();
        fs::write(game.join("OptiScaler.ini"), "[A]\nx=1\ny=2\n").unwrap();
        let p = profile("P", &[("A", &[("x", "9")])]);
        write_optiscaler_ini_to_file(game, &p).unwrap();
        let text = fs::read_to_string(game.join("OptiScaler.ini"))
            .unwrap()
            .replace("\r\n", "\n");
        assert!(text.contains("[A]\nx=9\ny=2\n"));
        assert!(!game.join("OptiScaler.ini.um-tmp").exists());
    }

    #[test]
    fn with_no_game_ini_the_bundled_template_is_used() {
        let t = TempDir::new().unwrap();
        let p = profile("P", &[("Upscalers", &[("Dx11Upscaler", "fsr31")])]);
        write_optiscaler_ini_to_file(t.path(), &p).unwrap();
        let text = fs::read_to_string(t.path().join("OptiScaler.ini")).unwrap();
        assert!(text.contains("Dx11Upscaler=fsr31"));
        assert!(text.contains("[Upscalers]"));
    }

    fn set_ro(p: &mut fs::Permissions, ro: bool) {
        p.set_readonly(ro);
    }

    #[test]
    fn a_failed_write_keeps_the_old_ini() {
        let t = TempDir::new().unwrap();
        let game = t.path().join("g");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("OptiScaler.ini"), "[A]\nx=1\n").unwrap();
        // The ini path is made unwritable by turning the target into a directory name clash.
        let p = profile("P", &[("A", &[("x", "9")])]);
        let probe = t.path().join("probe");
        fs::create_dir_all(&probe).unwrap();
        let mut perm = fs::metadata(&probe).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&probe, perm.clone()).unwrap();
        let enforced = fs::write(probe.join("f"), "x").is_err();
        set_ro(&mut perm, false);
        fs::set_permissions(&probe, perm).unwrap();
        if !enforced {
            // Fallback failure: a directory sits at the ini's temp path.
            fs::create_dir_all(game.join("OptiScaler.ini.um-tmp")).unwrap();
            assert!(write_optiscaler_ini_to_file(&game, &p).is_err());
        } else {
            let mut gp = fs::metadata(&game).unwrap().permissions();
            gp.set_readonly(true);
            fs::set_permissions(&game, gp.clone()).unwrap();
            let r = write_optiscaler_ini_to_file(&game, &p);
            set_ro(&mut gp, false);
            fs::set_permissions(&game, gp).unwrap();
            assert!(r.is_err());
        }
        assert_eq!(
            fs::read_to_string(game.join("OptiScaler.ini")).unwrap(),
            "[A]\nx=1\n"
        );
    }

    #[test]
    fn legacy_generation_sorts_sections_and_keys() {
        let p = profile(
            "P",
            &[("b", &[("z", "1"), ("a", "2")]), ("A", &[("k", "v")])],
        );
        let out = generate_optiscaler_ini_legacy(&p);
        let body: Vec<&str> = out.split(NEWLINE).skip(5).collect();
        assert_eq!(body, ["[A]", "k=v", "", "[b]", "a=2", "z=1", "", ""]);
        assert!(out.starts_with("; OptiScaler Configuration"));
    }

    #[test]
    fn sanitize_matches_csharp() {
        assert_eq!(sanitize_file_name("a/b"), "a_b");
        assert_eq!(sanitize_file_name("/a//b/"), "a_b");
        assert_eq!(sanitize_file_name("name..."), "name");
        assert_eq!(
            sanitize_file_name("OptiScaler Standard"),
            "OptiScaler Standard"
        );
    }

    #[test]
    fn default_store_lives_under_app_data() {
        let scope = ScopedAppData::new();
        let s = ProfileStore::new().unwrap();
        assert_eq!(s.all_profiles().len(), 1);
        assert!(scope.root().join("Profiles/builtin").is_dir());
    }
}
