// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/AmdDriverLibrary.cs: the player's AMD driver files
//! (`amdxcffx64.dll` and `amdvkffx64.dll`), one folder per version under
//! `Cache/AmdDriverFiles/<version>/`.
//!
//! **Import only.** AMD distributes these files only inside its driver package, so this app
//! never downloads, bundles or links to them. They come from a driver the player already
//! has: the files themselves, a folder they sit in (an unpacked driver), an archive, or
//! AMD's installer (a 7-Zip archive behind a small program; read through `archive.rs`).
//! There is deliberately no network code in this module, and a file is kept only when it is
//! what its name says: a 64-bit DLL that hands out FSR 4 through
//! [`amd_driver_files::PROVIDER_EXPORT`]. A community build under the same name goes in
//! the custom DLLs instead.

use crate::archive::{self, ScratchDir};
use crate::components::amd_driver_files::{self as names, AmdDriverApi};
use crate::log;
use crate::paths;
use crate::pe;
use std::fs;
use std::path::{Path, PathBuf};

/// One imported AMD driver file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AmdDriverFile {
    /// Which API it serves.
    pub api: AmdDriverApi,
    /// Its file version, which is also its folder in the library.
    pub version: String,
    /// Where the library keeps it.
    pub path: PathBuf,
    /// Whether it carries a signature. AMD signs its own; a copy without one has been
    /// altered.
    pub signed: bool,
}

impl AmdDriverFile {
    pub fn file_name(&self) -> &'static str {
        names::name_for(self.api)
    }
}

/// What an import found: the files it kept, and why it passed over others.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AmdDriverImport {
    pub added: Vec<AmdDriverFile>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct AmdDriverLibrary {
    root: PathBuf,
}

fn api_rank(api: AmdDriverApi) -> u8 {
    match api {
        AmdDriverApi::Dx12 => 0,
        AmdDriverApi::Vulkan => 1,
    }
}

/// `System.Version.TryParse`: two to four numeric parts, else 0.0. Missing parts compare
/// lower than zero, as they do in .NET.
fn parse_version(text: &str) -> [i64; 4] {
    let parts: Vec<&str> = text.split('.').collect();
    if !(2..=4).contains(&parts.len()) {
        return [0, 0, -1, -1];
    }
    let mut out = [-1i64; 4];
    for (i, p) in parts.iter().enumerate() {
        match p.trim().parse::<u32>() {
            Ok(n) => out[i] = i64::from(n),
            Err(_) => return [0, 0, -1, -1],
        }
    }
    out
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn find_driver_dlls(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => find_driver_dlls(&p, out),
            Ok(t) if t.is_file() && names::api_of(&file_name_of(&p)).is_some() => out.push(p),
            _ => {}
        }
    }
}

fn holds_no(what: &str) -> String {
    format!("{what} holds no {}.", names::NAMES.join(" or "))
}

impl AmdDriverLibrary {
    /// The library under the app's cache folder.
    pub fn new() -> Self {
        Self::with_root(paths::cache().join("AmdDriverFiles"))
    }

    pub fn with_root(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Everything imported, newest version first, DirectX 12 before Vulkan.
    pub fn list(&self) -> Vec<AmdDriverFile> {
        let Ok(rd) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut files = Vec::new();
        for dir in rd
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        {
            for name in names::NAMES {
                let path = dir.path().join(name);
                if !path.is_file() {
                    continue;
                }
                let signed = pe::inspect(&path)
                    .map(|i| i.has_authenticode_signature)
                    .unwrap_or(false);
                if let Some(api) = names::api_of(name) {
                    files.push(AmdDriverFile {
                        api,
                        version: file_name_of(&dir.path()),
                        path,
                        signed,
                    });
                }
            }
        }
        files.sort_by(|a, b| {
            parse_version(&b.version)
                .cmp(&parse_version(&a.version))
                .then(api_rank(a.api).cmp(&api_rank(b.api)))
        });
        files
    }

    /// The newest imported file for `api`, or `None`.
    pub fn newest(&self, api: AmdDriverApi) -> Option<AmdDriverFile> {
        self.list().into_iter().find(|f| f.api == api)
    }

    /// Removes one imported file, and its version folder once that is empty.
    pub fn delete(&self, file: &AmdDriverFile) -> std::io::Result<()> {
        if file.path.is_file() {
            fs::remove_file(&file.path)?;
        }
        if let Some(dir) = file.path.parent()
            && dir.is_dir()
            && fs::read_dir(dir)?.next().is_none()
        {
            fs::remove_dir(dir)?;
        }
        Ok(())
    }

    /// Imports every driver file found in `sources`: files, folders searched all the way
    /// down, archives (.zip, .7z, .rar) and AMD's installer. `status` is told what is being
    /// looked through ("Looking through x.exe...").
    pub fn import(
        &self,
        sources: &[PathBuf],
        mut status: Option<&mut dyn FnMut(&str)>,
    ) -> AmdDriverImport {
        let mut result = AmdDriverImport::default();
        let staging = match ScratchDir::new("um_amd_") {
            Ok(s) => s,
            Err(e) => {
                result
                    .notes
                    .push(format!("Could not make a work folder: {e}"));
                return result;
            }
        };
        for source in sources {
            let label = file_name_of(source);
            if source.is_dir() {
                let mut found = Vec::new();
                find_driver_dlls(source, &mut found);
                if found.is_empty() {
                    result.notes.push(holds_no(&label));
                }
                for f in found {
                    self.consider(&f, &mut result);
                }
            } else if !source.exists() {
                result
                    .notes
                    .push(format!("{} does not exist.", source.display()));
            } else if names::api_of(&label).is_some() {
                self.consider(source, &mut result);
            } else {
                if let Some(s) = status.as_mut() {
                    s(&format!("Looking through {label}\u{2026}"));
                }
                let stem = source
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let dir = staging.path().join(format!(
                    "{}_{}_{stem}",
                    result.added.len(),
                    result.notes.len()
                ));
                match archive::extract_driver_files(source, &dir, &mut |n| {
                    names::api_of(n).is_some()
                }) {
                    Ok(extracted) => {
                        if extracted.is_empty() {
                            result.notes.push(holds_no(&label));
                        }
                        for f in extracted {
                            self.consider(&f, &mut result);
                        }
                    }
                    Err(e) => result.notes.push(format!("{label}: {e}")),
                }
            }
        }
        result
    }

    /// Keeps a file when it is what it is named: a 64-bit DLL that hands out FSR 4 through
    /// the provider export. A driver package can hold the same file several times (one copy
    /// per hardware family); one copy per version is kept.
    fn consider(&self, path: &Path, result: &mut AmdDriverImport) {
        let name = file_name_of(path);
        let Some(api) = names::api_of(&name) else {
            return;
        };
        let info = pe::inspect(path).unwrap_or_default();
        if !info.is_valid_pe || !info.is_64_bit {
            result
                .notes
                .push(format!("{name}: not a 64-bit Windows DLL."));
            return;
        }
        if !pe::exports::read(path)
            .iter()
            .any(|e| e == names::PROVIDER_EXPORT)
        {
            result.notes.push(format!(
                "{name}: not AMD's driver file (it has no {}). A community build under this \
                 name goes in Custom DLLs instead.",
                names::PROVIDER_EXPORT
            ));
            return;
        }

        let version = info
            .file_version
            .clone()
            .unwrap_or_else(|| "unversioned".to_string());
        // The canonical name, so the library finds it again on a case-sensitive disk.
        let dest = self.root.join(&version).join(names::name_for(api));
        if result
            .added
            .iter()
            .any(|a| a.api == api && a.version == version)
        {
            return;
        }
        if dest.exists() {
            result
                .notes
                .push(format!("{name} {version} was already imported."));
            return;
        }
        let copied = dest
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::copy(path, &dest).map(|_| ()));
        if let Err(e) = copied {
            result
                .notes
                .push(format!("{name}: could not be copied ({e})."));
            return;
        }
        result.added.push(AmdDriverFile {
            api,
            version: version.clone(),
            path: dest,
            signed: info.has_authenticode_signature,
        });
        log!(
            "[AmdDriver] Imported {name} {version}{} from {}",
            if info.has_authenticode_signature {
                ""
            } else {
                " (unsigned)"
            },
            path.display()
        );
    }
}

impl Default for AmdDriverLibrary {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pe::test_data::{build_pe, build_versioned_pe_exporting};

    fn driver_dll(version: &str) -> Vec<u8> {
        build_versioned_pe_exporting(
            version,
            &[names::PROVIDER_EXPORT, "UpdateFfxApiProviderEx"],
            None,
            None,
        )
    }

    struct Fx {
        tmp: tempfile::TempDir,
        lib: AmdDriverLibrary,
    }

    fn fx() -> Fx {
        let tmp = tempfile::tempdir().unwrap();
        let lib = AmdDriverLibrary::with_root(tmp.path().join("lib"));
        Fx { tmp, lib }
    }

    impl Fx {
        fn file(&self, rel: &str, bytes: &[u8]) -> PathBuf {
            let p = self.tmp.path().join("src").join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, bytes).unwrap();
            p
        }

        /// An archive laid out like AMD's driver installer: the DX12 file twice (one copy
        /// per hardware family) and the Vulkan file once, all 2.4.0.1234.
        fn installer_7z(&self) -> PathBuf {
            let staging = self.tmp.path().join("pack");
            for rel in [
                "Packages/Drivers/Display/WT6A_INF/B1/amdxcffx64.dll",
                "Packages/Drivers/Display/WT7_INF/B2/amdxcffx64.dll",
                "Packages/Drivers/Display/WT6A_INF/B1/amdvkffx64.dll",
            ] {
                let p = staging.join(rel);
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(&p, driver_dll("2.4.0.1234")).unwrap();
            }
            let out = self.tmp.path().join("installer.7z");
            sevenz_rust2::compress_to_path(&staging, &out).unwrap();
            out
        }
    }

    #[test]
    fn a_driver_file_is_kept_by_version() {
        let f = fx();
        let src = f.file("amdxcffx64.dll", &driver_dll("2.4.0.1234"));
        let r = f.lib.import(&[src], None);
        assert_eq!(r.added.len(), 1);
        assert_eq!(r.added[0].api, AmdDriverApi::Dx12);
        assert_eq!(r.added[0].version, "2.4.0.1234");
        assert_eq!(f.lib.list(), r.added);
    }

    // A community build in the driver file's slot is a renamed FidelityFX module: it has
    // the ffx functions and no provider export, so it does not count as AMD's file.
    #[test]
    fn a_community_build_under_the_driver_name_is_turned_away() {
        let f = fx();
        let src = f.file(
            "amdxcffx64.dll",
            &build_versioned_pe_exporting("4.0.2.0", &["ffxCreateContext", "ffxQuery"], None, None),
        );
        let r = f.lib.import(&[src], None);
        assert!(r.added.is_empty());
        assert!(r.notes.iter().any(|n| n.contains("not AMD's driver file")));
        assert!(f.lib.list().is_empty());
    }

    #[test]
    fn a_file_that_is_not_a_64_bit_dll_is_turned_away() {
        let f = fx();
        let src = f.file(
            "amdvkffx64.dll",
            &build_pe(crate::pe::test_data::TEST_I386, Some("1.0.0.0"), false),
        );
        let r = f.lib.import(&[src], None);
        assert!(r.notes[0].contains("not a 64-bit Windows DLL"));
    }

    #[test]
    fn a_folder_is_searched_all_the_way_down() {
        let f = fx();
        f.file(
            "tree/Packages/Drivers/Display/WT6A_INF/B1/amdxcffx64.dll",
            &driver_dll("2.4.0.1234"),
        );
        f.file(
            "tree/Packages/Drivers/Display/WT6A_INF/B1/amdvkffx64.dll",
            &driver_dll("2.4.0.1234"),
        );
        f.file(
            "tree/Packages/Drivers/Display/WT6A_INF/B1/atidxx64.dll",
            &build_pe(0x8664, None, false),
        );
        let r = f.lib.import(&[f.tmp.path().join("src/tree")], None);
        let mut apis: Vec<_> = r.added.iter().map(|a| api_rank(a.api)).collect();
        apis.sort();
        assert_eq!(apis, [0, 1]);
    }

    #[test]
    fn an_empty_folder_says_what_it_lacks() {
        let f = fx();
        f.file("empty/readme.txt", b"x");
        let r = f.lib.import(&[f.tmp.path().join("src/empty")], None);
        assert_eq!(
            r.notes,
            ["empty holds no amdxcffx64.dll or amdvkffx64.dll."]
        );
    }

    #[test]
    fn a_zip_is_read() {
        use std::io::Write;
        let f = fx();
        let zip_path = f.tmp.path().join("d.zip");
        let mut w = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
        w.start_file(
            "driver/amdxcffx64.dll",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        w.write_all(&driver_dll("2.4.1.0")).unwrap();
        w.finish().unwrap();
        let r = f.lib.import(&[zip_path], None);
        assert_eq!(r.added.len(), 1);
        assert_eq!(r.added[0].version, "2.4.1.0");
    }

    // The same file appears once per hardware family in a driver package; one copy is kept.
    #[test]
    fn a_7z_laid_out_like_amds_installer_gives_each_file_once() {
        let f = fx();
        let mut said = Vec::new();
        let r = f.lib.import(
            &[f.installer_7z()],
            Some(&mut |s: &str| said.push(s.to_string())),
        );
        assert_eq!(r.added.len(), 2);
        assert!(
            r.added
                .iter()
                .any(|a| a.api == AmdDriverApi::Dx12 && a.version == "2.4.0.1234")
        );
        assert!(r.added.iter().any(|a| a.api == AmdDriverApi::Vulkan));
        assert!(said[0].starts_with("Looking through installer.7z"));
    }

    // AMD's installer is a program with the 7-Zip archive appended. The program is stood in
    // for by bytes that include a false start of the signature, which must not be taken.
    #[test]
    fn an_installer_with_the_archive_behind_a_program_is_read() {
        let f = fx();
        let mut stub = vec![0x90u8; 70_000];
        stub[0] = b'M';
        stub[1] = b'Z';
        stub[1234..1236].copy_from_slice(b"7z");
        stub[1236..1241].copy_from_slice(&[0xBC, 0xAF, 0x27, 0x1C, 9]);
        let mut bytes = stub;
        bytes.extend(fs::read(f.installer_7z()).unwrap());
        let exe = f.tmp.path().join("amd-installer.exe");
        fs::write(&exe, bytes).unwrap();
        let r = f.lib.import(&[exe], None);
        assert_eq!(r.added.len(), 2);
    }

    #[test]
    fn importing_again_says_so_and_keeps_one_copy() {
        let f = fx();
        let src = f.file("amdxcffx64.dll", &driver_dll("2.4.0.1234"));
        f.lib.import(std::slice::from_ref(&src), None);
        let again = f.lib.import(&[src], None);
        assert!(again.added.is_empty());
        assert!(again.notes.iter().any(|n| n.contains("already imported")));
        assert_eq!(f.lib.list().len(), 1);
    }

    #[test]
    fn versions_are_listed_newest_first_and_can_be_removed() {
        let f = fx();
        let a = f.file("a/amdxcffx64.dll", &driver_dll("2.3.9.0"));
        let b = f.file("b/amdxcffx64.dll", &driver_dll("2.10.0.0"));
        f.lib.import(&[a], None);
        f.lib.import(&[b], None);
        let versions: Vec<_> = f.lib.list().into_iter().map(|x| x.version).collect();
        assert_eq!(versions, ["2.10.0.0", "2.3.9.0"]);
        assert_eq!(
            f.lib.newest(AmdDriverApi::Dx12).unwrap().version,
            "2.10.0.0"
        );

        f.lib.delete(&f.lib.list()[0]).unwrap();
        let left = f.lib.list();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].version, "2.3.9.0");
        assert!(!f.lib.root().join("2.10.0.0").exists());
    }

    #[test]
    fn something_that_is_not_an_archive_says_so() {
        let f = fx();
        let r = f.lib.import(&[f.file("notes.txt", b"hello")], None);
        assert!(r.added.is_empty());
        assert!(r.notes.iter().any(|n| n.contains("holds no")));
    }

    #[test]
    fn a_missing_source_is_reported() {
        let f = fx();
        let r = f.lib.import(&[f.tmp.path().join("nope.exe")], None);
        assert!(r.notes[0].ends_with("does not exist."));
    }

    #[test]
    fn versions_parse_like_system_version() {
        assert!(parse_version("2.10.0.0") > parse_version("2.3.9.0"));
        assert!(parse_version("2.4") < parse_version("2.4.0"));
        assert_eq!(parse_version("unversioned"), [0, 0, -1, -1]);
        assert_eq!(parse_version("1.2.3.4.5"), [0, 0, -1, -1]);
    }
}
