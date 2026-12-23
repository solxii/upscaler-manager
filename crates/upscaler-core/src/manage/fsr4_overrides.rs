// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/ComponentManagementService.Fsr4Overrides.cs: the release list, the
//! pick, the unpack and the checks of the faster FSR 4.1.1 shader builds
//! (zgauthier2000/fsr4-shader-performance-overrides). The download itself is
//! [`super::ComponentManager::ensure_fsr4_override`].

use super::error::{ManageError, Result};
use crate::archive;
use crate::components::fsr4_shader_overrides::{self as overrides, FasterFsr4Kind};
use crate::pe;
use serde::Deserialize;
use std::fs;
use std::io;
use std::path::Path;

/// One downloadable file of a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
    /// Lowercase hex SHA-256 GitHub publishes for the asset (its `sha256:` digest), if any.
    pub sha256: Option<String>,
}

/// A DLL release of the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fsr4Release {
    pub tag: String,
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawAsset {
    name: Option<String>,
    browser_download_url: Option<String>,
    digest: Option<serde_json::Value>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawRelease {
    tag_name: Option<String>,
    draft: bool,
    assets: Vec<RawAsset>,
}

/// Every DLL release in GitHub's release list, newest first, with each asset's SHA-256
/// taken from the "sha256:" digest GitHub publishes. The project's other releases (the
/// timing kits) and drafts are skipped; anything that is not a release list gives nothing.
pub fn parse_releases(json: &str) -> Vec<Fsr4Release> {
    let Ok(raw) = serde_json::from_str::<Vec<RawRelease>>(json) else {
        return Vec::new();
    };
    let mut releases = Vec::new();
    for release in raw {
        let Some(tag) = release.tag_name else {
            continue;
        };
        if !tag.to_ascii_lowercase().starts_with("dll-") || release.draft {
            continue;
        }
        let assets: Vec<ReleaseAsset> = release
            .assets
            .into_iter()
            .filter_map(|a| {
                let digest = a.digest.as_ref().and_then(|d| d.as_str());
                let sha256 = digest.and_then(|d| {
                    d.get(..7)
                        .filter(|p| p.eq_ignore_ascii_case("sha256:"))
                        .map(|_| d[7..].to_lowercase())
                });
                Some(ReleaseAsset {
                    name: a.name?,
                    url: a.browser_download_url?,
                    sha256,
                })
            })
            .collect();
        if !assets.is_empty() {
            releases.push(Fsr4Release { tag, assets });
        }
    }
    releases
}

/// The newest release carrying `asset_name`, with that asset.
///
/// why not simply the newest release: the project has already renamed its downloads once -
/// four per-GPU files became two zips overnight, and the app that expected the old names
/// failed every install. Taking the newest release that still has the file this build knows
/// means a future rename falls back to the last release it can read instead of failing.
pub fn pick_release<'a>(
    releases: &'a [Fsr4Release],
    asset_name: &str,
) -> Option<(&'a Fsr4Release, &'a ReleaseAsset)> {
    releases.iter().find_map(|r| {
        r.assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(asset_name))
            .map(|a| (r, a))
    })
}

/// The newest release carrying this GPU's 4.1.2 archive, or, for the exact and lossy builds,
/// the newest still carrying the older 4.1.1 zip.
pub fn pick_for_gpu(
    releases: &[Fsr4Release],
    generation: crate::gpu::RadeonGeneration,
    kind: FasterFsr4Kind,
) -> Option<(&Fsr4Release, &ReleaseAsset)> {
    releases
        .iter()
        .find_map(|r| {
            r.assets
                .iter()
                .find(|a| overrides::asset_matches(&a.name, generation))
                .map(|a| (r, a))
        })
        .or_else(|| {
            (!kind.is_lite())
                .then(|| overrides::legacy_asset_for(generation))
                .flatten()
                .and_then(|name| pick_release(releases, name))
        })
}

/// Writes one build out of a release archive to `destination`. Every build shares one file
/// name, so the folder it sits in is what picks - by its whole name: `exact` must not take
/// `4.1.2l-exact`'s file.
pub fn extract_override(zip: &Path, kind: FasterFsr4Kind, destination: &Path) -> Result<()> {
    let folder = kind.folder().to_lowercase();
    let mut done = false;
    archive::visit(zip, &mut |meta, data| {
        if done || meta.is_dir || meta.is_symlink {
            return Ok(());
        }
        let key = meta.key.replace('\\', "/").to_lowercase();
        let mut parts = key.rsplit('/');
        if parts.next() == Some(overrides::DLL_NAME) && parts.next() == Some(folder.as_str()) {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            // Beside its place until whole: a file there is taken for the build.
            let part = crate::fsutil::temp_path_for(destination);
            let written = fs::File::create(&part)
                .and_then(|mut out| io::copy(data, &mut out))
                .and_then(|_| fs::rename(&part, destination));
            if written.is_err() {
                let _ = fs::remove_file(&part);
            }
            written?;
            done = true;
        }
        Ok(())
    })?;
    if done {
        Ok(())
    } else {
        Err(ManageError::Invalid(format!(
            "{} holds no {}.",
            zip.file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default(),
            overrides::entry_for(kind)
        )))
    }
}

/// What is wrong with a downloaded build, or `None` when it can be installed: it must be a
/// 64-bit Windows DLL at AMD's [`overrides::REQUIRED_BASE_VERSION`].
pub fn override_problem(dll: &Path) -> Option<String> {
    let info = pe::inspect(dll).unwrap_or_default();
    if !info.is_valid_pe || !info.is_64_bit {
        return Some(format!(
            "The downloaded {} is not a 64-bit Windows DLL.",
            overrides::DLL_NAME
        ));
    }
    if info.file_version.as_deref() != Some(overrides::REQUIRED_BASE_VERSION) {
        return Some(format!(
            "The downloaded build is version {}, not {}.",
            info.file_version.as_deref().unwrap_or("unknown"),
            overrides::REQUIRED_BASE_VERSION
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pe::test_data::{TEST_AMD64, TEST_I386, build_pe};
    use std::io::Write;

    #[test]
    fn the_folder_in_the_zip_picks_the_build() {
        for (kind, want) in [
            (FasterFsr4Kind::Exact, "MZexact"),
            (FasterFsr4Kind::Lossy, "MZlossy"),
            (FasterFsr4Kind::LiteExact, "MZlite-exact"),
            (FasterFsr4Kind::LiteLossy, "MZlite-lossy"),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let zip_path = tmp.path().join("release.zip");
            let mut w = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
            // The Lite folders come first, as in the real archives: "exact" must not take
            // "4.1.2l-exact"'s file just because the path ends the same way.
            for (n, t) in [
                (
                    "4.1.2l-exact/amd_fidelityfx_upscaler_dx12.dll",
                    "MZlite-exact",
                ),
                (
                    "4.1.2l-lossy/amd_fidelityfx_upscaler_dx12.dll",
                    "MZlite-lossy",
                ),
                ("exact/amd_fidelityfx_upscaler_dx12.dll", "MZexact"),
                ("lossy/amd_fidelityfx_upscaler_dx12.dll", "MZlossy"),
                ("lossy/WARNING.txt", "read me"),
            ] {
                w.start_file(n, zip::write::SimpleFileOptions::default())
                    .unwrap();
                w.write_all(t.as_bytes()).unwrap();
            }
            w.finish().unwrap();
            let dest = tmp.path().join("out.dll");
            extract_override(&zip_path, kind, &dest).unwrap();
            assert_eq!(fs::read_to_string(dest).unwrap(), want);
        }
    }

    #[test]
    fn a_zip_without_the_build_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let zip_path = tmp.path().join("r.zip");
        let mut w = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
        w.start_file("x.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        w.finish().unwrap();
        let e =
            extract_override(&zip_path, FasterFsr4Kind::Exact, &tmp.path().join("o")).unwrap_err();
        assert!(
            e.to_string()
                .contains("holds no exact/amd_fidelityfx_upscaler_dx12.dll")
        );
    }

    #[test]
    fn a_downloaded_build_must_be_a_64_bit_dll_of_that_version() {
        let tmp = tempfile::tempdir().unwrap();
        let dll = |bytes: Vec<u8>| {
            let p = tmp
                .path()
                .join(format!("{}.dll", bytes.len() + rand_suffix()));
            fs::write(&p, bytes).unwrap();
            p
        };
        assert_eq!(
            override_problem(&dll(build_pe(TEST_AMD64, Some("4.1.1.2740"), false))),
            None
        );
        assert!(
            override_problem(&dll(build_pe(TEST_AMD64, Some("4.1.0.604"), false)))
                .unwrap()
                .contains("4.1.0.604")
        );
        assert!(
            override_problem(&dll(build_pe(TEST_I386, Some("4.1.1.2740"), false)))
                .unwrap()
                .contains("64-bit")
        );
        assert!(
            override_problem(&tmp.path().join("missing.dll"))
                .unwrap()
                .contains("64-bit")
        );
    }

    fn rand_suffix() -> usize {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        N.fetch_add(1, Ordering::Relaxed) * 1_000_000
    }

    const JSON: &str = r#"[
      { "tag_name": "timing-kit-2026-10-08", "draft": false,
        "assets": [ { "name": "timing-kit.tar.gz", "browser_download_url": "https://example/kit", "digest": "sha256:aa" } ] },
      { "tag_name": "dll-2026-10-07", "draft": false,
        "assets": [
          { "name": "amd_fidelityfx_upscaler_dx12.dll", "browser_download_url": "https://example/dll", "digest": "sha256:ABCDEF" },
          { "name": "test-lossy.zip", "browser_download_url": "https://example/lossy", "digest": null } ] },
      { "tag_name": "dll-2026-10-06.6", "draft": false,
        "assets": [ { "name": "amd_fidelityfx_upscaler_dx12.dll", "browser_download_url": "https://example/old" } ] },
      { "tag_name": "dll-draft", "draft": true, "assets": [ { "name": "a", "browser_download_url": "u" } ] }
    ]"#;

    #[test]
    fn the_newest_dll_release_is_read_with_githubs_checksums() {
        let releases = parse_releases(JSON);
        assert_eq!(
            releases.iter().map(|r| r.tag.as_str()).collect::<Vec<_>>(),
            ["dll-2026-10-07", "dll-2026-10-06.6"]
        );
        let dll = releases[0]
            .assets
            .iter()
            .find(|a| a.name == "amd_fidelityfx_upscaler_dx12.dll")
            .unwrap();
        assert_eq!(dll.sha256.as_deref(), Some("abcdef"));
        let lossy = releases[0]
            .assets
            .iter()
            .find(|a| a.name == "test-lossy.zip")
            .unwrap();
        assert_eq!(lossy.sha256, None);
    }

    #[test]
    fn the_newest_release_that_has_the_file_wins() {
        let asset = |n: &str, s: Option<&str>| ReleaseAsset {
            name: n.into(),
            url: format!("https://example/{n}"),
            sha256: s.map(Into::into),
        };
        let releases = vec![
            Fsr4Release {
                tag: "dll-2026-10-20".into(),
                assets: vec![asset("renamed.zip", None)],
            },
            Fsr4Release {
                tag: "dll-2026-10-09".into(),
                assets: vec![asset("fsr4.1.1-cyboman.zip", Some("aa"))],
            },
            Fsr4Release {
                tag: "dll-2026-10-07".into(),
                assets: vec![asset("test-rdna2.zip", Some("bb"))],
            },
        ];
        let (release, a) = pick_release(&releases, "fsr4.1.1-cyboman.zip").unwrap();
        assert_eq!(release.tag, "dll-2026-10-09");
        assert_eq!(a.sha256.as_deref(), Some("aa"));
        assert!(pick_release(&releases, "nowhere.zip").is_none());
    }

    #[test]
    fn no_dll_release_means_nothing_to_offer() {
        assert!(parse_releases(r#"[ { "tag_name": "timing-kit-1", "assets": [] } ]"#).is_empty());
        assert!(parse_releases("{}").is_empty());
        assert!(parse_releases("not json").is_empty());
    }

    /// Unpacked straight into its place, a file cut short or damaged would be taken for
    /// the build the next time.
    #[test]
    fn a_damaged_entry_leaves_nothing_in_the_builds_place() {
        let tmp = tempfile::tempdir().unwrap();
        let zip_path = tmp.path().join("r.zip");
        let mut w = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
        w.start_file(
            "exact/amd_fidelityfx_upscaler_dx12.dll",
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
        w.write_all(b"MZ-the-whole-build").unwrap();
        w.finish().unwrap();
        let mut bytes = fs::read(&zip_path).unwrap();
        let at = bytes.windows(5).position(|x| x == b"whole").unwrap();
        bytes[at] = b'W';
        fs::write(&zip_path, bytes).unwrap();
        let dest = tmp.path().join("out/build.dll");
        assert!(extract_override(&zip_path, FasterFsr4Kind::Exact, &dest).is_err());
        assert!(!dest.exists());
    }
}
