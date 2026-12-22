// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Swapping a game's DLLs for other builds, and FSR 4 without OptiScaler.
//!
//! Where a build comes from, in the order they are tried for a named version: the library
//! (builds already held), other games and the OptiScaler releases already downloaded
//! (copied into the library first), and, when allowed, the DLLs index (downloaded, with
//! its hashes checked). The swap itself keeps the game's original in the backup store.

use super::omni::split_id;
use super::types::*;
use super::{CancelToken, Result, Session, SessionError};
use crate::components::fidelityfx_files;
use crate::components::fidelityfx_layout::FidelityFxRole;
use crate::components::fsr4_swap::{FidelityFxFile, Fsr4Sources};
use crate::manage::{HarvestableDll, LibraryDll};
use crate::models::version_order::{compare_descending, is_newer};
use crate::models::{Game, SwappedFile};
use crate::net::NetError;
use crate::net::dll_repository::{self, RepositoryBuild};
use crate::net::download::Transfer;
use crate::swap::dll::{SwapBuild, SwapSlot, describe_build};
use crate::swap::fsr4::{self, read_upscaler};

fn library_build(entry: &LibraryDll) -> BuildInfo {
    BuildInfo {
        file_name: entry.file_name.clone(),
        version: entry.version.clone(),
        kind: "library".into(),
        source: "in your library".into(),
        display: describe_build(&entry.file_name, &entry.version, &entry.path),
        in_library: true,
    }
}

fn harvest_build(h: &HarvestableDll, kind: &str) -> BuildInfo {
    BuildInfo {
        file_name: h.file_name.clone(),
        version: h.version.clone(),
        kind: kind.into(),
        source: format!("in {}", h.game_name),
        display: describe_build(&h.file_name, &h.version, &h.path),
        in_library: h.in_library,
    }
}

fn archive_build(b: &RepositoryBuild) -> BuildInfo {
    BuildInfo {
        file_name: b.file_name.clone(),
        version: b.version.clone(),
        kind: "archive".into(),
        source: format!("in the {} archive", dll_repository::SOURCE_NAME),
        display: if b.label.is_empty() {
            b.version.clone()
        } else {
            format!("{} ({})", b.label, b.version)
        },
        in_library: b.in_library,
    }
}

/// The version a slot's files are at: the newest of its copies, since a swap writes all of
/// them. `None` when any copy does not say.
fn current_version(slot: &SwapSlot) -> Option<&str> {
    let mut newest: Option<&str> = None;
    for copy in &slot.copies {
        let version = copy
            .version
            .as_deref()
            .filter(|v| v.chars().any(|c| ('1'..='9').contains(&c)))?;
        if newest.is_none_or(|n| is_newer(Some(version), Some(n))) {
            newest = Some(version);
        }
    }
    newest
}

/// The newest version among builds sorted newest first.
fn newest_of<'a>(held: &'a [LibraryDll], local: &'a [HarvestableDll]) -> Option<&'a str> {
    let held = held.first().map(|b| b.version.as_str());
    let local = local.first().map(|b| b.version.as_str());
    match (held, local) {
        (Some(h), Some(l)) if is_newer(Some(l), Some(h)) => Some(l),
        (Some(h), _) => Some(h),
        (None, l) => l,
    }
}

impl Session {
    // -- Single DLLs ------------------------------------------------------------------

    /// One row per swappable DLL present in the game. Records of swaps the game has since
    /// replaced are dropped first.
    pub fn swap_slots(&self, query: &str) -> Result<Vec<SwapSlot>> {
        let game = self.game(query)?;
        let _ = self.dll_swaps.forget_stale_swaps(&game);
        self.fsr4.forget_stale(&game);
        Ok(self.dll_swaps.slots(&game))
    }

    fn slot_for(&self, game: &Game, file: &str) -> Result<SwapSlot> {
        let slots = self.dll_swaps.slots(game);
        let lower = file.trim().to_lowercase();
        let exact: Vec<&SwapSlot> = slots
            .iter()
            .filter(|s| s.file_name.to_lowercase() == lower)
            .collect();
        let pool: Vec<&SwapSlot> = if exact.is_empty() {
            slots
                .iter()
                .filter(|s| !lower.is_empty() && s.file_name.to_lowercase().contains(&lower))
                .collect()
        } else {
            exact
        };
        match pool.as_slice() {
            [one] => Ok((*one).clone()),
            [] => Err(SessionError::msg(format!(
                "{} has no swappable '{file}'. It has: {}.",
                game.name,
                if slots.is_empty() {
                    "none".to_string()
                } else {
                    slots
                        .iter()
                        .map(|s| s.file_name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            ))),
            many => Err(SessionError::msg(format!(
                "'{file}' matches {}. Use the full name.",
                many.iter()
                    .map(|s| s.file_name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }

    /// Builds of one DLL the library holds, newest first.
    pub fn library_builds(&self, file_name: &str) -> Vec<BuildInfo> {
        self.library
            .for_file(file_name)
            .iter()
            .map(library_build)
            .collect()
    }

    /// Builds of one DLL that could go into a game, from the library, the user's other
    /// games and the OptiScaler releases already downloaded: no network. The game being
    /// looked at is left out, as swapping a game's file for itself achieves nothing.
    pub fn local_builds(&self, file_name: &str, exclude: Option<&str>) -> Result<Vec<BuildInfo>> {
        let exclude_path = match exclude {
            Some(q) => Some(self.game(q)?.install_path.to_lowercase()),
            None => None,
        };
        let others: Vec<Game> = self
            .games()
            .into_iter()
            .filter(|g| Some(g.install_path.to_lowercase()) != exclude_path)
            .collect();
        let mut builds: Vec<BuildInfo> = self
            .library
            .for_file(file_name)
            .iter()
            .map(library_build)
            .collect();
        builds.extend(
            self.library
                .harvestable(&others, Some(file_name))
                .iter()
                .map(|h| harvest_build(h, "game")),
        );
        let release = self
            .library
            .optiscaler_release_dlls(Some(file_name))
            .into_iter()
            .chain(self.library.community_build_dlls(Some(file_name)));
        builds.extend(release.map(|h| harvest_build(&h, "optiscaler")));
        builds.sort_by(|a, b| compare_descending(&a.version, &b.version));
        Ok(builds)
    }

    /// What the DLLs index holds for one file, newest first. Empty when archive downloads
    /// are off, the file is not covered, or the index cannot be read. The index is cached
    /// for a day.
    pub fn archive_builds(&self, file_name: &str, cancel: &CancelToken) -> Vec<BuildInfo> {
        self.repository_builds(file_name, cancel)
            .iter()
            .map(archive_build)
            .collect()
    }

    fn repository_builds(&self, file_name: &str, cancel: &CancelToken) -> Vec<RepositoryBuild> {
        if !self.settings().swap_repository_downloads {
            return Vec::new();
        }
        self.repository()
            .available(file_name, &|f, v| self.library.has(f, v), cancel)
    }

    /// The builds of one DLL held already and those lying in the user's other games or the
    /// OptiScaler releases already downloaded, each newest first: no network.
    fn builds_at_hand(
        &self,
        game: &Game,
        file_name: &str,
    ) -> (Vec<LibraryDll>, Vec<HarvestableDll>) {
        let others: Vec<Game> = self
            .games()
            .into_iter()
            .filter(|g| !g.install_path.eq_ignore_ascii_case(&game.install_path))
            .collect();
        let mut local: Vec<HarvestableDll> = self.library.harvestable(&others, Some(file_name));
        local.extend(self.library.optiscaler_release_dlls(Some(file_name)));
        local.extend(self.library.community_build_dlls(Some(file_name)));
        local.sort_by(|a, b| compare_descending(&a.version, &b.version));
        let mut held = self.library.for_file(file_name);
        held.sort_by(|a, b| compare_descending(&a.version, &b.version));
        (held, local)
    }

    fn harvest_build_file(&self, h: &HarvestableDll, progress: ProgressFn) -> Result<LibraryDll> {
        progress(&Progress::step(format!(
            "Copying {} {} from {}...",
            h.file_name, h.version, h.game_name
        )));
        Ok(self.library.harvest(h)?)
    }

    fn download_build(
        &self,
        build: &RepositoryBuild,
        progress: ProgressFn,
        cancel: &CancelToken,
    ) -> Result<LibraryDll> {
        let message = format!(
            "Downloading {} {} from the {} archive...",
            build.file_name,
            build.version,
            dll_repository::SOURCE_NAME
        );
        progress(&Progress::step(message.clone()));
        let mut report = |t: Transfer| progress(&Progress::transfer(message.clone(), t));
        match self
            .repository()
            .download(build, Some(&mut report), cancel, |p| {
                self.library
                    .import(p)
                    .map_err(|e| NetError::Other(e.to_string()))
            }) {
            Ok(entry) => Ok(entry),
            Err(NetError::Cancelled) => Err(SessionError::Cancelled),
            Err(e) => Err(e.into()),
        }
    }

    /// For each swappable DLL of a game that has one, the build strictly newer than the
    /// game's file that swapping to "latest" would install. A DLL whose version cannot be
    /// read has none. With `allow_download` the archive index is consulted too (it is
    /// cached for a day); without it, no network is used.
    pub fn newer_builds(
        &self,
        query: &str,
        allow_download: bool,
        cancel: &CancelToken,
    ) -> Result<Vec<NewerBuild>> {
        let game = self.game(query)?;
        let mut out = Vec::new();
        for slot in self.dll_swaps.slots(&game) {
            let Some(current) = current_version(&slot) else {
                continue;
            };
            let newer = |v: &str| is_newer(Some(v), Some(current));
            let (held, local) = self.builds_at_hand(&game, &slot.file_name);
            let at_hand = newest_of(&held, &local).filter(|v| newer(v));
            let found = match at_hand {
                Some(version) => Some((version.to_string(), false)),
                None if allow_download => self
                    .repository_builds(&slot.file_name, cancel)
                    .into_iter()
                    .find(|b| !b.is_dev_file)
                    .filter(|b| newer(&b.version))
                    .map(|b| (b.version, true)),
                None => None,
            };
            if let Some((version, download)) = found {
                out.push(NewerBuild {
                    file_name: slot.file_name,
                    version,
                    download,
                });
            }
        }
        Ok(out)
    }

    /// The newest build strictly newer than the game's file, put in the library.
    /// [`SessionError::AlreadyNewest`] when builds exist but none is newer.
    fn obtain_newer(
        &self,
        game: &Game,
        slot: &SwapSlot,
        allow_download: bool,
        progress: ProgressFn,
        cancel: &CancelToken,
    ) -> Result<LibraryDll> {
        let file_name = slot.file_name.as_str();
        let Some(current) = current_version(slot) else {
            return Err(SessionError::msg(format!(
                "The version of the game's {file_name} can't be read, so the app can't tell \
                 whether another build is newer. Nothing was changed. Choose a version from \
                 the list instead."
            )));
        };
        let newer = |v: &str| is_newer(Some(v), Some(current));
        let (held, local) = self.builds_at_hand(game, file_name);
        match (
            held.first().filter(|l| newer(&l.version)),
            local.first().filter(|h| newer(&h.version)),
        ) {
            (Some(l), Some(h)) if is_newer(Some(&h.version), Some(&l.version)) => {
                return self.harvest_build_file(h, progress);
            }
            (Some(l), _) => return Ok(l.clone()),
            (None, Some(h)) => return self.harvest_build_file(h, progress),
            (None, None) => {}
        }
        let archive = if allow_download && self.settings().swap_repository_downloads {
            Some(self.repository_builds(file_name, cancel))
        } else {
            None
        };
        let release = archive
            .iter()
            .flatten()
            .find(|b| !b.is_dev_file)
            .filter(|b| newer(&b.version));
        if let Some(build) = release {
            return self.download_build(build, progress, cancel);
        }
        Self::check_cancel(cancel)?;
        let hint = if archive.is_some() {
            ""
        } else {
            " To look in the DLL archive too, turn its downloads on in Settings > Network."
        };
        let none_at_all =
            held.is_empty() && local.is_empty() && archive.is_none_or(|a| a.is_empty());
        Err(if none_at_all {
            SessionError::msg(format!(
                "No build of {file_name} is available to swap in.{hint}"
            ))
        } else {
            SessionError::AlreadyNewest(format!(
                "{file_name} {current} is already the newest build available. Nothing was \
                 changed.{hint}"
            ))
        })
    }

    /// Finds `version` of `file_name` and puts it in the library.
    fn obtain_build(
        &self,
        game: &Game,
        file_name: &str,
        version: &str,
        allow_download: bool,
        progress: ProgressFn,
        cancel: &CancelToken,
    ) -> Result<LibraryDll> {
        let same = |v: &str| v.eq_ignore_ascii_case(version);

        // 1. Held in the library, or 2. in the user's other games or the OptiScaler
        // releases already downloaded (copied into the library first).
        let (held, local) = self.builds_at_hand(game, file_name);
        if let Some(entry) = held.iter().find(|e| same(&e.version)) {
            return Ok(entry.clone());
        }
        if let Some(found) = local.iter().find(|h| same(&h.version)) {
            return self.harvest_build_file(found, progress);
        }

        // 3. The DLLs index.
        if allow_download {
            let builds = self.repository_builds(file_name, cancel);
            if let Some(build) = builds.iter().find(|b| same(&b.version)) {
                return self.download_build(build, progress, cancel);
            }
        }
        Err(SessionError::msg(format!(
            "No build {version} of {file_name} is in your library, your other games or the \
             downloaded OptiScaler releases{}.",
            if allow_download {
                ", and the archive does not list it"
            } else {
                ". Downloads from the archive are not allowed here"
            }
        )))
    }

    /// Replaces a game's DLL with a build, in every folder it sits in, backing the game's own
    /// up first. `file` may be a part of the name when it is unambiguous; `version` may be
    /// `latest`, which only ever installs a build strictly newer than the game's file. `allow_download` lets the archive be used when nothing local has it.
    #[allow(clippy::too_many_arguments)]
    pub fn swap_dll(
        &self,
        query: &str,
        file: &str,
        version: &str,
        allow_download: bool,
        allow_anti_cheat: bool,
        progress: ProgressFn,
        cancel: &CancelToken,
    ) -> Result<SwapReport> {
        let mut game = self.game(query)?;
        let _op = self.begin(&game)?;
        self.reanalyze(&mut game);
        Self::check_anti_cheat(&game, allow_anti_cheat)?;
        let _ = self.dll_swaps.forget_stale_swaps(&game);
        let slot = self.slot_for(&game, file)?;
        let entry = if matches!(version.to_lowercase().as_str(), "latest" | "newest") {
            self.obtain_newer(&game, &slot, allow_download, progress, cancel)?
        } else {
            self.obtain_build(
                &game,
                &slot.file_name,
                version,
                allow_download,
                progress,
                cancel,
            )?
        };
        Self::check_cancel(cancel)?;
        progress(&Progress::step(format!(
            "Swapping {} to {}...",
            slot.file_name, entry.version
        )));
        let swapped = self.dll_swaps.swap(
            &game,
            &slot,
            &SwapBuild {
                file_name: entry.file_name.clone(),
                version: entry.version.clone(),
                path: entry.path.clone(),
                source_label: entry.source_label.clone(),
            },
        )?;
        self.reanalyze(&mut game);
        Ok(SwapReport {
            game: game_id(&game),
            file_name: entry.file_name,
            version: entry.version,
            source: entry.source_label,
            copies: swapped.copies.len().max(1),
            kept: Vec::new(),
        })
    }

    /// Puts the game's own DLL back. `force` is for a file the game has since changed.
    pub fn undo_swap(&self, query: &str, file: &str, force: bool) -> Result<SwapReport> {
        let game = self.game(query)?;
        let _op = self.begin(&game)?;
        let slot = self.slot_for(&game, file)?;
        let swapped: SwappedFile = slot.swapped.clone().ok_or_else(|| {
            SessionError::msg(format!("{} was not swapped by this app.", slot.file_name))
        })?;
        let kept = self.dll_swaps.revert(&game, &swapped, force)?;
        let mut game = game;
        self.reanalyze(&mut game);
        Ok(SwapReport {
            game: game_id(&game),
            file_name: slot.file_name,
            version: swapped.original_version.unwrap_or_default(),
            source: "the game's own".into(),
            copies: swapped.copies.len().max(1),
            kept: shown(&kept),
        })
    }

    /// Clears a swap the game has since replaced, restoring whatever copies are still ours
    /// and leaving the rest alone. Returns the folders left alone.
    pub fn forget_swap(&self, query: &str, file: &str) -> Result<Vec<String>> {
        let game = self.game(query)?;
        let _op = self.begin(&game)?;
        let slot = self.slot_for(&game, file)?;
        let swapped = slot.swapped.ok_or_else(|| {
            SessionError::msg(format!("{} was not swapped by this app.", slot.file_name))
        })?;
        let left = self.dll_swaps.revert_what_remains(&game, &swapped)?;
        let mut game = game;
        self.reanalyze(&mut game);
        Ok(left)
    }

    /// Whether the builds this app swapped into the game are still there.
    pub fn swap_standings(&self, query: &str) -> Result<Vec<SwapStandingReport>> {
        let game = self.game(query)?;
        Ok(self
            .dll_swaps
            .slots(&game)
            .into_iter()
            .filter(|s| s.swapped.is_some())
            .map(|s| SwapStandingReport {
                standing: crate::swap::dll::standing_of(s.swapped.as_ref()),
                file_name: s.file_name,
            })
            .collect())
    }

    // -- FSR 4 without OptiScaler -----------------------------------------------------

    /// The newest OptiScaler release already on disk and complete: the latest stable one if
    /// it is there, otherwise the newest stable, otherwise anything.
    fn cached_optiscaler_release(&self) -> Option<String> {
        let c = self.components();
        let held: Vec<String> = c
            .downloaded_optiscaler_versions()
            .into_iter()
            .filter(|v| c.is_optiscaler_cache_complete(v))
            .collect();
        let latest = c.latest_stable_version().map(str::to_string);
        held.iter()
            .find(|v| latest.as_deref().is_some_and(|l| l.eq_ignore_ascii_case(v)))
            .or_else(|| held.iter().find(|v| !c.is_beta(v)))
            .or_else(|| held.first())
            .cloned()
    }

    /// Finds the upscaler a build is, and the loader and frame generation module to go with
    /// it for a game on the SDK 1 runtime. A problem is returned, not thrown: it is the
    /// answer to "can I use this".
    fn resolve_fsr4_sources(
        &self,
        game_files: &[FidelityFxFile],
        build_id: &str,
        fetch_builds: bool,
        progress: ProgressFn,
        cancel: &CancelToken,
    ) -> Result<std::result::Result<Fsr4Sources, String>> {
        let (source, value) = split_id(build_id);
        let label = self.omni_label(build_id);
        let needs_loader = game_files
            .iter()
            .any(|f| f.role == FidelityFxRole::Monolith);

        // The release is read for its upscaler, and for the loader and frame generation
        // module an SDK 1 game needs. It is the same download an install makes.
        let mut fetch_problem = None;
        let mut release = self.cached_optiscaler_release();
        if release.is_none() && (source == "optiscaler" || needs_loader) {
            match self.fetch_optiscaler_release(progress, cancel) {
                Ok(v) => release = Some(v),
                Err(e) if e.is_cancelled() => return Err(e),
                Err(e) => fetch_problem = Some(e.to_string()),
            }
        }
        let release_dir = release
            .as_ref()
            .map(|v| self.components().optiscaler_cache_path(v));
        let release_files = release_dir
            .as_deref()
            .map(fidelityfx_files::scan)
            .unwrap_or_default();

        let upscaler_path = match source {
            "optiscaler" => match release_files
                .iter()
                .find(|f| f.role == FidelityFxRole::Upscaler)
            {
                Some(f) => f.full_path.clone(),
                None => {
                    return Ok(Err(fetch_problem.unwrap_or_else(|| match &release {
                        None => "No OptiScaler release is downloaded yet. Pick another build, or install OptiScaler once.".to_string(),
                        Some(r) => format!("OptiScaler {r} ships no FSR upscaler."),
                    })));
                }
            },
            "faster" => {
                if fetch_builds {
                    let kind = crate::components::FasterFsr4Kind::from_id(value);
                    let dir = release_dir.clone().unwrap_or_default();
                    match self.prepare_faster(&dir, kind, false, progress, cancel) {
                        Ok(p) => p,
                        Err(e) if e.is_cancelled() => return Err(e),
                        Err(e) => return Ok(Err(e.to_string())),
                    }
                } else {
                    Default::default()
                }
            }
            "extras" => match self.omni_source_if_cached(build_id).filter(|p| p.is_file()) {
                Some(p) => p,
                None if !fetch_builds => Default::default(),
                None => match self.download_extras(value, progress, cancel) {
                    Ok(p) => p,
                    Err(e) if e.is_cancelled() => return Err(e),
                    Err(e) => return Ok(Err(e.to_string())),
                },
            },
            "custom" => self.omni_source_if_cached(build_id).unwrap_or_default(),
            _ => return Ok(Err(format!("Unknown build: {label}"))),
        };

        let mut version = None;
        if !upscaler_path.as_os_str().is_empty() {
            if !upscaler_path.is_file() {
                return Ok(Err("That build's file is missing.".into()));
            }
            match read_upscaler(&upscaler_path) {
                Ok(file) => version = file.version,
                Err(reason) => {
                    return Ok(Err(format!("{label} cannot be used here: {reason}.")));
                }
            }
        }

        let (mut loader, mut frames) = (None, None);
        if needs_loader {
            let custom = fidelityfx_files::scan(&self.custom.custom_dlls_path());
            // The set the upscaler came from first: a loader and modules of one release
            // belong together.
            let origins: [&[FidelityFxFile]; 2] = if source == "custom" {
                [&custom, &release_files]
            } else {
                [&release_files, &custom]
            };
            for origin in origins {
                (loader, frames) = fsr4::find_companions_in(origin);
                if loader.is_some() {
                    break;
                }
            }
        }
        Ok(Ok(Fsr4Sources {
            upscaler_path,
            label,
            upscaler_version: version,
            loader,
            frame_generation: frames,
        }))
    }

    fn fetch_optiscaler_release(
        &self,
        progress: ProgressFn,
        cancel: &CancelToken,
    ) -> Result<String> {
        if self.components().latest_stable_version().is_none() {
            let _ = self.components().check_for_updates(false, cancel);
        }
        let version = self
            .components()
            .latest_stable_version()
            .map(str::to_string)
            .ok_or_else(|| {
                SessionError::msg(
                    "No OptiScaler release is available and none is downloaded. Connect to the internet and try again.",
                )
            })?;
        let message = format!("Downloading OptiScaler {version}...");
        progress(&Progress::step(message.clone()));
        let mut report = |t: Transfer| progress(&Progress::transfer(message.clone(), t));
        self.components()
            .ensure_optiscaler(&version, Some(&mut report), cancel)?;
        Ok(version)
    }

    /// What setting up FSR 4 with this build would do to the game. Nothing is written. With
    /// `fetch_builds` off, a build that is not downloaded yet is planned by its name alone.
    /// The OptiScaler release is fetched either way when its files are needed, because which
    /// route a game gets depends on whether it has a loader.
    pub fn fsr4_preview(
        &self,
        query: &str,
        build_id: &str,
        fetch_builds: bool,
        progress: ProgressFn,
        cancel: &CancelToken,
    ) -> Result<Fsr4PreviewReport> {
        let game = self.game(query)?;
        let files = fsr4_files(&game);
        Ok(self
            .fsr4_plan(&game, &files, build_id, fetch_builds, progress, cancel)?
            .0)
    }

    fn fsr4_plan(
        &self,
        game: &Game,
        files: &[FidelityFxFile],
        build_id: &str,
        fetch_builds: bool,
        progress: ProgressFn,
        cancel: &CancelToken,
    ) -> Result<(
        Fsr4PreviewReport,
        Option<(crate::components::fsr4_swap::Fsr4Plan, Fsr4Sources)>,
    )> {
        let sources =
            match self.resolve_fsr4_sources(files, build_id, fetch_builds, progress, cancel)? {
                Ok(s) => s,
                Err(problem) => {
                    return Ok((
                        Fsr4PreviewReport {
                            problem: Some(problem),
                            ..Default::default()
                        },
                        None,
                    ));
                }
            };
        let plan = self.fsr4.plan(game, &sources, Some(files));
        let report = Fsr4PreviewReport {
            steps: plan
                .steps
                .iter()
                .map(|s| Fsr4Step {
                    directory: s.directory.to_string_lossy().into_owned(),
                    file_name: s.file_name.clone(),
                    source: s.source_text.clone(),
                    replaces: s.replaces_text.clone(),
                })
                .collect(),
            summary: plan.summary.clone(),
            warnings: plan.warnings.clone(),
            loses_frame_generation: plan.loses_frame_generation,
            problem: plan.refusal.clone(),
        };
        Ok((report, Some((plan, sources))))
    }

    /// Downloads what the build needs, then writes the set into the game, backing up what
    /// it replaces.
    pub fn fsr4_apply(
        &self,
        query: &str,
        build_id: &str,
        allow_anti_cheat: bool,
        progress: ProgressFn,
        cancel: &CancelToken,
    ) -> Result<Fsr4PreviewReport> {
        let mut game = self.game(query)?;
        let _op = self.begin(&game)?;
        self.reanalyze(&mut game);
        Self::check_anti_cheat(&game, allow_anti_cheat)?;
        if let Some(refused) = self.fsr4.refusal(&game) {
            return Err(SessionError::msg(refused));
        }
        let files = fsr4_files(&game);
        let (report, planned) = self.fsr4_plan(&game, &files, build_id, true, progress, cancel)?;
        if let Some(problem) = &report.problem {
            return Err(SessionError::msg(problem.clone()));
        }
        let Some((plan, sources)) = planned else {
            return Err(SessionError::msg("That build cannot be used."));
        };
        Self::check_cancel(cancel)?;
        progress(&Progress::step("Writing the files..."));
        self.fsr4.apply(&game, &plan, &sources)?;
        self.reanalyze(&mut game);
        Ok(report)
    }

    /// Puts the game's own files back and removes the ones the set added. Returns where
    /// changed files were copied before being overwritten.
    pub fn fsr4_undo(&self, query: &str, force: bool) -> Result<Vec<String>> {
        let game = self.game(query)?;
        let _op = self.begin(&game)?;
        let kept = self.fsr4.revert(&game, force)?;
        let mut game = game;
        self.reanalyze(&mut game);
        Ok(shown(&kept))
    }

    /// Undoes what is still ours when the game has replaced part of the set since, and
    /// clears the record. Returns the files left alone.
    pub fn fsr4_forget(&self, query: &str) -> Result<Vec<String>> {
        let game = self.game(query)?;
        let _op = self.begin(&game)?;
        let left = self.fsr4.revert_what_remains(&game)?;
        let mut game = game;
        self.reanalyze(&mut game);
        Ok(left)
    }
}

fn shown(paths: &[std::path::PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

fn fsr4_files(game: &Game) -> Vec<FidelityFxFile> {
    crate::swap::fsr4::Fsr4SwapService::scan(game)
}
