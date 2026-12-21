// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Services/AppUpdateService.cs (and the `execv` call in NativeExec.cs): the
//! app's own update check, finding the right release asset, and swapping the files into
//! the install directory.
//!
//! An update is offered, never forced: [`AppUpdateService::check`] only reads the latest
//! release, and nothing is downloaded until the app calls
//! [`AppUpdateService::run_in_process_update`] because the user pressed "Update now".
//! The last step, "replace the running process", is the [`SelfUpdateHost`] trait the app
//! implements (on Unix the C# calls `execv(2)`, which keeps the PID so Steam Gaming Mode
//! never sees the app exit).
//!
//! Beyond the C#: the downloaded asset is checked against the size and SHA-256 GitHub
//! records for it, when GitHub records them.

use super::client::CancelToken;
use super::download::{DownloadOptions, download_to_file};
use super::github::{Asset, GitHubClient, Release};
use super::{NetError, Result};
use crate::log;
use crate::models::{AppConfiguration, RepositoryConfig, UpdateChannel, version_order};
use std::fs;
use std::path::{Path, PathBuf};

/// Result of an app self-update check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppUpdateCheck {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    /// The release on offer is a testing build ("0.37.0-test.212"), not a release.
    pub latest_is_testing: bool,
}

/// The argv marker the relaunched (updated) process is started with.
pub const UPDATED_MARKER: &str = "--updated";

/// The running app's version: `UPSCALER_MANAGER_VERSION` when it was set at build time
/// (testing builds), else the crate version.
pub fn current_version() -> String {
    let raw = option_env!("UPSCALER_MANAGER_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"));
    normalize_version(Some(raw)).unwrap_or_else(|| "0.0.0".to_string())
}

/// Strips a leading "v" and any "+build" suffix; `None` for blank input.
pub fn normalize_version(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    let v = raw.strip_prefix(['v', 'V']).unwrap_or(raw);
    let v = v.split('+').next().unwrap_or("");
    (!v.is_empty()).then(|| v.to_string())
}

/// .NET's `Version.TryParse`: two to four dot-separated numbers; missing parts rank below 0.
fn parse_version(text: &str) -> Option<[i64; 4]> {
    let parts: Vec<&str> = text.split('.').collect();
    if !(2..=4).contains(&parts.len()) {
        return None;
    }
    let mut out = [-1i64; 4];
    for (i, p) in parts.iter().enumerate() {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        out[i] = p.parse::<i32>().ok()? as i64;
    }
    Some(out)
}

/// True when `latest` is strictly newer than `current`. Falls back to inequality when
/// either side is not parseable as a version.
pub fn is_newer(current: Option<&str>, latest: Option<&str>) -> bool {
    let (Some(current), Some(latest)) = (normalize_version(current), normalize_version(latest))
    else {
        return false;
    };
    if let (Some(c), Some(l)) = (parse_version(&current), parse_version(&latest)) {
        return l > c;
    }
    // A testing build ("0.36.0-test.1") is compared as a version, so a tester is not
    // offered the older release, and is offered the release it became.
    let core = |v: &str| v.split('-').next().unwrap_or("").to_string();
    if parse_version(&core(&current)).is_some() && parse_version(&core(&latest)).is_some() {
        return version_order::is_newer(Some(&latest), Some(&current));
    }
    !current.eq_ignore_ascii_case(&latest)
}

/// A version as the update check orders it: the number first, then a release above any
/// testing build of the same number, then testing builds by their run number.
/// "0.37.0-test.212" < "0.37.0-test.213" < "0.37.0".
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct BuildVersion {
    base: [i64; 4],
    is_release: bool,
    test_run: u64,
}

impl BuildVersion {
    /// "0.37.0" or "0.37.0-test.212" (a leading "v" is fine). Anything else is `None`:
    /// the testing channel never offers a tag it cannot place.
    fn parse(raw: &str) -> Option<Self> {
        let v = normalize_version(Some(raw))?;
        match v.split_once('-') {
            None => Some(Self {
                base: parse_version(&v)?,
                is_release: true,
                test_run: 0,
            }),
            Some((base, pre)) => {
                let run = pre.strip_prefix("test.")?;
                if run.is_empty() || !run.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                Some(Self {
                    base: parse_version(base)?,
                    is_release: false,
                    test_run: run.parse().ok()?,
                })
            }
        }
    }
}

/// The newest published release or testing build in `releases` (drafts and tags that are
/// not a version are skipped), with its version. Used on the Testing channel.
fn newest_with_testing(releases: &[Release]) -> Option<(&Release, String)> {
    releases
        .iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let tag = normalize_version(r.tag_name.as_deref())?;
            Some((BuildVersion::parse(&tag)?, r, tag))
        })
        .max_by_key(|(key, _, _)| *key)
        .map(|(_, r, tag)| (r, tag))
}

/// True for a testing build with no package for `rid`: testing builds are only made for
/// some platforms, so on the others the Testing channel passes them over.
pub fn is_untestable_here(release: &Release, rid: &str) -> bool {
    let testing =
        normalize_version(release.tag_name.as_deref()).is_some_and(|v| is_testing_version(&v));
    testing
        && select_asset_url(
            release
                .assets
                .iter()
                .map(|a| (a.name.as_str(), a.browser_download_url.as_str())),
            rid,
        )
        .is_none()
}

/// True when `latest` is a testing build.
pub fn is_testing_version(version: &str) -> bool {
    BuildVersion::parse(version).is_some_and(|v| !v.is_release)
}

/// True when `latest` is newer than `current`, placing testing builds between releases
/// ("0.37.0-test.212" -> "0.37.0-test.213" -> "0.37.0"); other versions as [`is_newer`].
pub fn is_newer_build(current: Option<&str>, latest: Option<&str>) -> bool {
    if let (Some(c), Some(l)) = (
        current.and_then(BuildVersion::parse),
        latest.and_then(BuildVersion::parse),
    ) {
        return l > c;
    }
    is_newer(current, latest)
}

/// The release the Testing channel offers over `current`: the newest of the releases and
/// testing builds, when it is newer.
pub fn pick_testing_update<'a>(current: &str, releases: &'a [Release]) -> Option<&'a Release> {
    let (release, tag) = newest_with_testing(releases)?;
    is_newer_build(Some(current), Some(&tag)).then_some(release)
}

/// The runtime identifier used to match a release asset ("linux-x64").
pub fn current_rid() -> String {
    let os = if cfg!(windows) {
        "win"
    } else if cfg!(target_os = "macos") {
        "osx"
    } else {
        "linux"
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    };
    format!("{os}-{arch}")
}

/// The release-asset download URL matching `rid` (name ending "-<rid>.zip").
pub fn select_asset_url<'a>(
    assets: impl IntoIterator<Item = (&'a str, &'a str)>,
    rid: &str,
) -> Option<&'a str> {
    let suffix = format!("-{rid}.zip").to_ascii_lowercase();
    assets
        .into_iter()
        .find(|(name, _)| name.to_ascii_lowercase().ends_with(&suffix))
        .map(|(_, url)| url)
}

/// Files that travel beside the executable and are never the app itself.
const NON_EXECUTABLE_NAMES: &[&str] = &["update.sh", "update.ps1", "config.json", "VERSION"];
const NON_EXECUTABLE_EXTENSIONS: &[&str] = &[
    ".json", ".so", ".dylib", ".dll", ".pdb", ".txt", ".md", ".sh", ".ps1", ".config",
];

/// The application executable inside an extracted payload: the single top-level file that
/// is not one of the things shipped alongside it. Prefers an exact match on the current
/// name, so an ordinary same-name update never has to guess. `None` when more than one
/// file is plausible: too ambiguous to act on.
pub fn find_payload_executable_name(extract_dir: &Path, current_exe_name: &str) -> Option<String> {
    if extract_dir.join(current_exe_name).is_file() {
        return Some(current_exe_name.to_string());
    }
    let mut candidate: Option<String> = None;
    let mut names: Vec<String> = fs::read_dir(extract_dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for name in names {
        if NON_EXECUTABLE_NAMES
            .iter()
            .any(|n| n.eq_ignore_ascii_case(&name))
        {
            continue;
        }
        if let Some(dot) = name.rfind('.') {
            let ext = &name[dot..];
            if ext.len() > 1
                && NON_EXECUTABLE_EXTENSIONS
                    .iter()
                    .any(|e| e.eq_ignore_ascii_case(ext))
            {
                continue;
            }
        }
        if candidate.is_some() {
            return None;
        }
        candidate = Some(name);
    }
    candidate
}

fn move_overwrite(src: &Path, dest: &Path) -> std::io::Result<()> {
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir)?;
    }
    match fs::rename(src, dest) {
        Ok(()) => Ok(()),
        Err(_) => {
            // Not the same filesystem: copy beside the target, then rename that, so the
            // target is still replaced in one step.
            let mut tmp = dest.as_os_str().to_owned();
            tmp.push(".new");
            let tmp = PathBuf::from(tmp);
            fs::copy(src, &tmp)?;
            fs::rename(&tmp, dest)?;
            let _ = fs::remove_file(src);
            Ok(())
        }
    }
}

fn files_under(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<std::result::Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let ty = e.file_type()?;
        if ty.is_dir() {
            files_under(&e.path(), out)?;
        } else if ty.is_file() {
            out.push(e.path());
        }
    }
    Ok(())
}

/// Moves an extracted payload over the install directory and returns the path of the
/// executable now installed, which is not necessarily the one running (a release may
/// rename the application). The executable is moved last: a mid-way failure never leaves
/// a half-written binary to re-exec.
pub fn swap_files_into_place(
    extract_dir: &Path,
    install_dir: &Path,
    current_exe_name: &str,
) -> std::io::Result<PathBuf> {
    let payload_exe = find_payload_executable_name(extract_dir, current_exe_name)
        .unwrap_or_else(|| current_exe_name.to_string());
    let mut files = Vec::new();
    files_under(extract_dir, &mut files)?;
    let mut exe_source: Option<PathBuf> = None;
    for src in files {
        let rel = src.strip_prefix(extract_dir).unwrap_or(&src).to_path_buf();
        if rel == Path::new(&payload_exe) {
            exe_source = Some(src);
            continue;
        }
        move_overwrite(&src, &install_dir.join(&rel))?;
    }
    let installed = install_dir.join(&payload_exe);
    if let Some(src) = exe_source {
        move_overwrite(&src, &installed)?;
    }
    // A renamed application would otherwise leave its previous executable behind, still
    // runnable and still the old version.
    if payload_exe != current_exe_name {
        log!("[AppUpdate] The application was renamed: {current_exe_name} -> {payload_exe}");
        let _ = fs::remove_file(install_dir.join(current_exe_name));
    }
    Ok(installed)
}

/// What the app provides for the last step of an update.
pub trait SelfUpdateHost {
    /// The running executable (`std::env::current_exe`).
    fn current_exe(&self) -> Option<PathBuf>;
    /// The arguments the process was started with, without the program name.
    fn launch_args(&self) -> Vec<String>;
    /// Replaces this process with `exe` and `args`, keeping the PID on Unix (`execv(2)`
    /// with `argv = [exe, args..]`). Returns only on failure, with a message such as the
    /// errno; on success control does not come back. A host that cannot keep the PID may
    /// start the new process, return `Ok`, and quit right after.
    fn restart(&self, exe: &Path, args: &[String]) -> std::result::Result<(), String>;
}

/// The latest release's asset for this platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatestAsset {
    pub url: String,
    pub tag: Option<String>,
    pub sha256: Option<String>,
    pub size: Option<u64>,
}

/// The command line that runs the bundled updater detached (the Windows route): the
/// script waits for the pid, swaps the files in place and relaunches the app. `--force`
/// because the app has already decided an update is warranted, and the script must not
/// second-guess it from a stale on-disk VERSION file (an endless no-op update loop).
pub fn build_self_update_command(
    install_dir: &Path,
    pid: u32,
    is_windows: bool,
) -> (String, String) {
    let script = install_dir.join(if is_windows {
        "update.ps1"
    } else {
        "update.sh"
    });
    let script = script.display();
    if is_windows {
        (
            "powershell".to_string(),
            format!(
                "-NoProfile -ExecutionPolicy Bypass -File \"{script}\" -WaitPid {pid} -Relaunch -Force"
            ),
        )
    } else {
        (
            "/bin/sh".to_string(),
            format!("\"{script}\" --wait-pid {pid} --relaunch --force"),
        )
    }
}

/// Name of the bundled updater script for an OS.
pub fn updater_script_name(is_windows: bool) -> &'static str {
    if is_windows {
        "update.ps1"
    } else {
        "update.sh"
    }
}

/// Launches the bundled updater detached. The caller must shut the app down right after.
/// Returns `None` on success or a message (the app should stay running).
pub fn start_self_update(install_dir: &Path) -> Option<String> {
    let is_windows = cfg!(windows);
    let script = updater_script_name(is_windows);
    if !install_dir.join(script).is_file() {
        return Some(format!(
            "The updater script ({script}) was not found next to the app."
        ));
    }
    let (file, args) = build_self_update_command(install_dir, std::process::id(), is_windows);
    let mut cmd = std::process::Command::new(&file);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.raw_arg(&args);
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    {
        // The script path is quoted in `args`; split on the quotes we wrote ourselves.
        let script_path = install_dir.join(script);
        cmd.arg(script_path).args([
            "--wait-pid",
            &std::process::id().to_string(),
            "--relaunch",
            "--force",
        ]);
    }
    cmd.current_dir(install_dir);
    match cmd.spawn() {
        Ok(_) => {
            log!("[AppUpdate] Updater launched: {file} {args}");
            None
        }
        Err(e) => {
            log!("[AppUpdate] Failed to launch updater: {e}");
            Some(format!("Could not start the updater: {e}"))
        }
    }
}

/// Checks this application's own repository for a newer release.
#[derive(Debug, Clone)]
pub struct AppUpdateService {
    repo: RepositoryConfig,
    github: GitHubClient,
    channel: UpdateChannel,
}

impl AppUpdateService {
    pub fn new(repo: RepositoryConfig, github: GitHubClient) -> Self {
        Self {
            repo,
            github,
            channel: UpdateChannel::Stable,
        }
    }

    /// Which releases to consider. Stable (the default) is the latest release only.
    pub fn with_channel(mut self, channel: UpdateChannel) -> Self {
        self.channel = channel;
        self
    }

    /// The release this channel offers, newest first by the channel's rules; `None` when
    /// there is none. Stable asks for the latest release, as always.
    fn offered_release(&self) -> Result<Option<Release>> {
        let cancel = CancelToken::new();
        match self.channel {
            UpdateChannel::Stable => Ok(Some(self.github.latest_release(&self.repo, &cancel)?)),
            UpdateChannel::Testing => {
                let mut releases = self.github.releases(&self.repo, &cancel)?;
                // Testing builds are made for Linux x64 only; elsewhere they are skipped.
                let rid = current_rid();
                releases.retain(|r| !is_untestable_here(r, &rid));
                Ok(newest_with_testing(&releases).map(|(r, _)| r.clone()))
            }
        }
    }

    /// URL of the releases page, for the "open releases" action.
    pub fn releases_page_url(&self) -> String {
        format!(
            "https://github.com/{}/{}/releases",
            self.repo.repo_owner, self.repo.repo_name
        )
    }

    /// The check, honouring the config: `None` (and no connection) when the user has
    /// switched the startup check off.
    pub fn check_if_enabled(&self, config: &AppConfiguration) -> Option<AppUpdateCheck> {
        config.check_app_updates.then(|| self.check())
    }

    /// Queries the repo's latest release. `update_available` is false on any failure
    /// (offline, rate limit, missing repo config): the check is best-effort and never
    /// throws.
    pub fn check(&self) -> AppUpdateCheck {
        let current = current_version();
        if self.repo.is_blank() {
            return AppUpdateCheck {
                current_version: current,
                latest_version: None,
                update_available: false,
                latest_is_testing: false,
            };
        }
        match self.offered_release() {
            Ok(Some(release)) => {
                let latest = normalize_version(release.tag_name.as_deref());
                let mut update_available = is_newer_build(Some(&current), latest.as_deref());
                // A testing build is never offered on the Stable channel.
                if self.channel == UpdateChannel::Stable
                    && latest.as_deref().is_some_and(is_testing_version)
                {
                    update_available = false;
                }
                AppUpdateCheck {
                    latest_is_testing: update_available
                        && latest.as_deref().is_some_and(is_testing_version),
                    current_version: current,
                    latest_version: latest,
                    update_available,
                }
            }
            Ok(None) => AppUpdateCheck {
                current_version: current,
                latest_version: None,
                update_available: false,
                latest_is_testing: false,
            },
            Err(e) => {
                log!("[AppUpdate] Check failed: {e}");
                AppUpdateCheck {
                    current_version: current,
                    latest_version: None,
                    update_available: false,
                    latest_is_testing: false,
                }
            }
        }
    }

    /// The asset for this platform in the latest release. Honours the OSM_UPDATE_URL /
    /// OSM_UPDATE_TAG test overrides (a file path or URL, and a tag), matching the
    /// updater script's overrides so the flow can be harnessed offline.
    pub fn latest_asset(&self, rid: &str) -> Result<Option<LatestAsset>> {
        if let Ok(url) = std::env::var("OSM_UPDATE_URL")
            && !url.is_empty()
        {
            let tag = std::env::var("OSM_UPDATE_TAG").unwrap_or_else(|_| "v0.0.0-test".to_string());
            return Ok(Some(LatestAsset {
                url,
                tag: Some(tag),
                sha256: None,
                size: None,
            }));
        }
        let Some(release) = self.offered_release()? else {
            return Ok(None);
        };
        let found: Option<&Asset> = release.assets.iter().find(|a| {
            a.name
                .to_ascii_lowercase()
                .ends_with(&format!("-{rid}.zip").to_ascii_lowercase())
        });
        Ok(found.map(|a| LatestAsset {
            url: a.browser_download_url.clone(),
            tag: release.tag_name.clone(),
            sha256: a.sha256(),
            size: a.size,
        }))
    }

    /// Downloads this platform's latest release, swaps every file into the install dir,
    /// then asks the host to restart. Call it only after the user chose to update.
    /// Returns a human-readable error on failure (the app stays running, untouched); on
    /// success the host's restart does not return.
    pub fn run_in_process_update(
        &self,
        host: &dyn SelfUpdateHost,
        report: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> std::result::Result<(), String> {
        let Some(exe) = host.current_exe() else {
            return Err("Could not determine the install directory.".into());
        };
        let Some(dir) = exe.parent().map(Path::to_path_buf) else {
            return Err("Could not determine the install directory.".into());
        };
        let exe_name = exe
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();

        // Stage INSIDE the install dir so every move is a same-filesystem rename(2):
        // atomic, and able to replace the running binary (a cross-fs move would fall back
        // to copy, which fails with ETXTBSY on the live exe).
        let staging = dir.join(".osm-update");
        let outcome = self.stage_and_swap(&staging, &dir, &exe_name, report, cancel);
        let _ = fs::remove_dir_all(&staging);
        let installed = match outcome {
            Ok(path) => path,
            Err(e) => {
                log!("[AppUpdate] In-process update failed: {e}");
                return Err(match e {
                    NetError::Other(m) => m,
                    other => format!("Update failed: {other}"),
                });
            }
        };

        report("Restarting...");
        // Preserve the original launch args (minus any prior marker) and append ours, so
        // anything Steam passed survives the restart and the process comes back knowing
        // it was just updated.
        let mut args: Vec<String> = host
            .launch_args()
            .into_iter()
            .filter(|a| a != UPDATED_MARKER)
            .collect();
        args.push(UPDATED_MARKER.to_string());
        host.restart(&installed, &args).map_err(|e| {
            format!("The updated app could not be restarted ({e}). Please reopen it - it is already updated.")
        })
    }

    fn stage_and_swap(
        &self,
        staging: &Path,
        dir: &Path,
        exe_name: &str,
        report: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<PathBuf> {
        report("Finding the latest release...");
        let Some(asset) = self.latest_asset(&current_rid())? else {
            return Err(NetError::Other(
                "No download was found for this platform.".into(),
            ));
        };
        let _ = fs::remove_dir_all(staging);
        fs::create_dir_all(staging)?;

        report("Downloading the update...");
        let zip = staging.join("pkg.zip");
        self.fetch_package(&asset, &zip, cancel)?;

        report("Extracting...");
        let extract = staging.join("extract");
        crate::archive::extract_all(&zip, &extract)?;
        if find_payload_executable_name(&extract, exe_name).is_none() {
            return Err(NetError::Other(
                "The update package does not contain the application.".into(),
            ));
        }

        report("Applying the update...");
        // The payload may carry a differently-named executable; restart whatever was
        // actually installed, not the name we are running under, or we would relaunch the
        // version we just replaced and re-offer the same update forever.
        Ok(swap_files_into_place(&extract, dir, exe_name)?)
    }

    fn fetch_package(&self, asset: &LatestAsset, dest: &Path, cancel: &CancelToken) -> Result<()> {
        // The file:// (or bare path) test override as well as https.
        let local = asset
            .url
            .strip_prefix("file://")
            .map(PathBuf::from)
            .or_else(|| {
                Path::new(&asset.url)
                    .is_file()
                    .then(|| PathBuf::from(&asset.url))
            });
        if let Some(src) = local {
            fs::copy(src, dest)?;
            return Ok(());
        }
        download_to_file(
            self.github.http(),
            &asset.url,
            dest,
            DownloadOptions {
                cancel: cancel.clone(),
                sha256: asset.sha256.clone(),
                expected_size: asset.size,
                ..Default::default()
            },
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
