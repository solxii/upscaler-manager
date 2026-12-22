// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! "Doctor": every check the app can make on one game, as one list of
//! `{label, state, detail}`.
//!
//! Nothing here changes the game or touches the network (the one write is copying an
//! earlier version's in-game backup record into the app's own store). The checks are the ones the C# app
//! and the install module carry, gathered: the folder and executable, a running game, the
//! install record and any install that never finished, the recorded files against what is
//! on disk, the originals the backup store should hold, OptiScaler.ini and the injected DLL,
//! swapped DLLs and FSR 4 sets that the game has since replaced, anti-cheat, and whether a
//! newer OptiScaler is known.

use super::types::*;
use super::{Result, Session};
use crate::models::version_order;
use crate::swap::dll::{SwapStanding, running_process_in, standing_of};
use crate::swap::fsr4;
use std::path::{Path, PathBuf};

fn safe_relative(path: &str) -> bool {
    let p = Path::new(path);
    !path.is_empty()
        && !p.is_absolute()
        && !p
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
}

impl Session {
    /// How many original files the app's backup record for this game lists, or `None` when
    /// the app holds no finished record (the game was set up without it). A plain read.
    pub fn backup_record_files(&self, query: &str) -> Option<usize> {
        let game = self.game(query).ok()?;
        let store = self.installer.store();
        let exe_dir = Path::new(&game.executable_path)
            .parent()
            .filter(|d| !game.executable_path.is_empty() && !d.as_os_str().is_empty())
            .map(Path::to_path_buf);
        exe_dir
            .into_iter()
            .chain([PathBuf::from(&game.install_path)])
            .find_map(|k| store.load_manifest(&k))
            .filter(|m| m.operation_status.eq_ignore_ascii_case("committed"))
            .map(|m| m.backed_up_files.len())
    }

    /// The game's health check. See the [module docs](self).
    pub fn doctor(&self, query: &str) -> Result<DoctorReport> {
        let game = self.game(query)?;
        let mut checks = Vec::new();
        let ok = |label: &str, detail: String| Check::new(label, CheckState::Ok, detail);
        let note = |label: &str, detail: String| Check::new(label, CheckState::Note, detail);
        let warn = |label: &str, detail: String| Check::new(label, CheckState::Warn, detail);
        let fail = |label: &str, detail: String| Check::new(label, CheckState::Fail, detail);

        // The game itself.
        let folder = Path::new(&game.install_path);
        if folder.is_dir() {
            checks.push(ok("Game folder", game.install_path.clone()));
        } else {
            checks.push(fail(
                "Game folder",
                format!(
                    "{} is not there. Was the game moved or uninstalled?",
                    game.install_path
                ),
            ));
        }
        if game.executable_path.is_empty() {
            // Most launchers do not name one; installs go by the game's folder.
            checks.push(note(
                "Game executable",
                "The launcher does not name one, so the game's folder is used.".into(),
            ));
        } else if Path::new(&game.executable_path).is_file() {
            checks.push(ok("Game executable", game.executable_path.clone()));
        } else {
            checks.push(fail(
                "Game executable",
                format!("{} is missing.", game.executable_path),
            ));
        }
        if folder.is_dir()
            && let Some(running) = running_process_in(folder)
        {
            checks.push(warn(
                "Game running",
                format!("{running} looks like it is running. Close it before changing files."),
            ));
        }

        // The install record.
        let store = self.installer.store();
        // A record kept in the game's own folder by an earlier version of this app: move it
        // into the store (copies, never deletes, and does nothing when one is there already)
        // so every check below sees one kind of record.
        for dir in [Path::new(&game.executable_path).parent(), Some(folder)]
            .into_iter()
            .flatten()
            .filter(|d| !d.as_os_str().is_empty())
        {
            let legacy = dir.join("OptiScalerBackup").join("manifest.json");
            if legacy.is_file() && store.load_manifest(dir).is_none() {
                let _ = store.migrate_from_legacy(&legacy);
            }
        }
        let found: Option<(PathBuf, crate::models::InstallationManifest)> = {
            let mut keys = Vec::new();
            if let Some(dir) = Path::new(&game.executable_path)
                .parent()
                .filter(|d| !game.executable_path.is_empty() && !d.as_os_str().is_empty())
            {
                keys.push(dir.to_path_buf());
            }
            keys.push(folder.to_path_buf());
            keys.into_iter()
                .find_map(|k| store.load_manifest(&k).map(|m| (k, m)))
        };
        let unfinished_install = found
            .as_ref()
            .is_some_and(|(_, m)| !m.operation_status.eq_ignore_ascii_case("committed"));
        match &found {
            Some((_, m)) if unfinished_install => {
                checks.push(fail(
                    "OptiScaler install",
                    format!(
                        "An earlier install never finished ({}). Run repair to roll it back.",
                        m.operation_status
                    ),
                ));
            }
            Some((key, m)) => {
                let dir = m
                    .installed_game_directory
                    .as_deref()
                    .filter(|d| !d.is_empty() && Path::new(d).is_dir())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| key.clone());
                checks.push(ok(
                    "OptiScaler install",
                    format!(
                        "OptiScaler {} is installed in {}.",
                        m.optiscaler_version
                            .as_deref()
                            .unwrap_or("(unknown version)"),
                        dir.display()
                    ),
                ));
                self.installed_checks(&game, key, m, &dir, &mut checks);
            }
            None if game.is_optiscaler_installed => checks.push(warn(
                "OptiScaler install",
                "OptiScaler was installed without this app, so Remove can't restore the game's \
                 original files. Reinstall here to let the app track it."
                    .into(),
            )),
            None => checks.push(ok("OptiScaler install", "Not installed.".into())),
        }

        // Anti-cheat.
        if let Some(anti_cheat) = &game.anti_cheat {
            checks.push(warn(
                "Anti-cheat",
                format!(
                    "{} ships {anti_cheat}. Injecting a DLL, or swapping one, can get you banned in online play.",
                    game.name
                ),
            ));
        }

        // Swapped DLLs and FSR 4 without OptiScaler.
        let _ = self.dll_swaps.forget_stale_swaps(&game);
        self.fsr4.forget_stale(&game);
        for slot in self.dll_swaps.slots(&game) {
            let Some(swapped) = &slot.swapped else {
                continue;
            };
            let label = format!("Swapped {}", slot.file_name);
            checks.push(match standing_of(Some(swapped)) {
                SwapStanding::Intact => ok(
                    &label,
                    format!(
                        "{} is the build this app put in. Undo puts the game's own back.",
                        swapped.installed_version
                    ),
                ),
                SwapStanding::PartlyReplaced => warn(
                    &label,
                    "The game has replaced some copies since. Undo restores the rest.".into(),
                ),
                SwapStanding::Replaced => warn(
                    &label,
                    "The game has replaced every copy since. Forget the swap to clear the record."
                        .into(),
                ),
                SwapStanding::NotOurs => continue,
            });
        }
        if let Some(active) = self.fsr4.current(&game) {
            let label = "FSR 4 without OptiScaler";
            checks.push(match fsr4::standing_of(Some(&active)) {
                SwapStanding::Intact => ok(label, format!("{} is set up.", active.build_label)),
                SwapStanding::PartlyReplaced => warn(
                    label,
                    "The game has replaced part of the set since. Undo restores the rest.".into(),
                ),
                _ => warn(
                    label,
                    "The game has replaced the set since. Forget it to clear the record.".into(),
                ),
            });
            if found.is_some() {
                checks.push(fail(
                    "FSR 4 and OptiScaler together",
                    "Both are set up in this game. Undo FSR 4 first, or remove OptiScaler.".into(),
                ));
            }
        }

        // A newer OptiScaler is known (from the lists already fetched).
        if let (Some(installed), Some(latest)) = (
            game.optiscaler_version
                .as_deref()
                .filter(|_| game.is_optiscaler_installed),
            self.components()
                .latest_stable_version()
                .map(str::to_string),
        ) && version_order::is_newer(Some(&latest), Some(installed))
        {
            // The "Updates" filter in the library already says so; the install itself is fine.
            checks.push(note(
                "OptiScaler version",
                format!(
                    "{installed} is installed; {latest} is available. Updates are never automatic."
                ),
            ));
        }

        let healthy = checks.iter().all(|c| c.state != CheckState::Fail);
        Ok(DoctorReport {
            unfinished_install,
            game: GameSummary::of(&game),
            checks,
            healthy,
        })
    }

    fn installed_checks(
        &self,
        game: &crate::models::Game,
        key: &Path,
        m: &crate::models::InstallationManifest,
        dir: &Path,
        checks: &mut Vec<Check>,
    ) {
        // Recorded files against what is on disk.
        let issues = self.installer.verify(game);
        let recorded = m.files_created.len() + m.files_overwritten.len();
        if issues.is_empty() {
            checks.push(Check::new(
                "Installed files",
                CheckState::Ok,
                format!("All {recorded} recorded files are in place."),
            ));
        }
        for issue in &issues {
            checks.push(if issue.missing {
                Check::new(
                    "Installed files",
                    CheckState::Fail,
                    format!(
                        "{} is missing. The game or a verify may have removed it.",
                        issue.relative_path
                    ),
                )
            } else {
                Check::new(
                    "Installed files",
                    CheckState::Warn,
                    format!("{} has changed since the install.", issue.relative_path),
                )
            });
        }

        // The originals a removal would put back.
        let files_dir = self.installer.store().files_dir(key);
        let missing_originals: Vec<&str> = m
            .files_overwritten
            .iter()
            .map(|r| {
                r.backup_relative_path
                    .as_deref()
                    .unwrap_or(&r.relative_path)
            })
            .filter(|rel| safe_relative(rel) && !files_dir.join(rel).is_file())
            .collect();
        if m.files_overwritten.is_empty() {
            checks.push(Check::new(
                "Backups",
                CheckState::Ok,
                "No game file was overwritten, so there is nothing to restore.".to_string(),
            ));
        } else if missing_originals.is_empty() {
            checks.push(Check::new(
                "Backups",
                CheckState::Ok,
                format!(
                    "The {} original file(s) are in the backup store.",
                    m.files_overwritten.len()
                ),
            ));
        } else {
            checks.push(Check::new(
                "Backups",
                CheckState::Fail,
                format!(
                    "The backup of {} is gone, so removing OptiScaler cannot restore it. \
                     Verify the game's files in its launcher afterwards.",
                    missing_originals.join(", ")
                ),
            ));
        }

        // OptiScaler's own files.
        if m.includes_optiscaler {
            if !m.injection_method.is_empty() {
                let present = dir.join(&m.injection_method).is_file();
                checks.push(Check::new(
                    "OptiScaler DLL",
                    if present {
                        CheckState::Ok
                    } else {
                        CheckState::Fail
                    },
                    if present {
                        format!("{} is in place.", m.injection_method)
                    } else {
                        format!(
                            "{} is missing, so OptiScaler is not loaded.",
                            m.injection_method
                        )
                    },
                ));
            }
            let ini = dir.join(crate::ini::INI_FILE_NAME);
            checks.push(Check::new(
                "OptiScaler.ini",
                if ini.is_file() {
                    CheckState::Ok
                } else {
                    CheckState::Warn
                },
                if ini.is_file() {
                    "OptiScaler.ini is in place.".to_string()
                } else {
                    "OptiScaler.ini is missing. OptiScaler starts with its defaults.".to_string()
                },
            ));
        }
        let overwritten = self.dll_swaps.swaps_optiscaler_would_overwrite(game);
        if !overwritten.is_empty() {
            checks.push(Check::new(
                "Swapped files",
                CheckState::Warn,
                format!(
                    "An update would replace files you swapped: {}.",
                    overwritten.join(", ")
                ),
            ));
        }
    }
}
