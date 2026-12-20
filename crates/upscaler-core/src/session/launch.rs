// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Starting a game through its launcher, from what the scanners recorded in `Game.launch`.
//!
//! | Launcher | Command |
//! |---|---|
//! | Steam | `steam steam://rungameid/<id>`, or `flatpak run com.valvesoftware.Steam steam://rungameid/<id>` |
//! | Heroic | `xdg-open heroic://launch/<runner>/<app>`, or `flatpak run com.heroicgameslauncher.hgl heroic://launch/<runner>/<app>` |
//! | Lutris | `lutris lutris:rungameid/<id>`, or `flatpak run net.lutris.Lutris lutris:rungameid/<id>` |
//! | Epic | `xdg-open com.epicgames.launcher://apps/<id>?action=launch&silent=true` |
//!
//! On Windows the URL is opened with `cmd /C start`. Nothing goes through a shell: the id is
//! one argument, and ids that are not plain are refused.

use super::types::LaunchCommand;
use super::{Result, Session, SessionError};
use crate::models::{Game, GamePlatform};
use std::process::{Command, Stdio};

const STEAM_FLATPAK: &str = "com.valvesoftware.Steam";
const HEROIC_FLATPAK: &str = "com.heroicgameslauncher.hgl";
const LUTRIS_FLATPAK: &str = "net.lutris.Lutris";

fn plain(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn flatpak(app: &str, url: String) -> LaunchCommand {
    LaunchCommand {
        program: "flatpak".into(),
        args: vec!["run".into(), app.into(), url],
    }
}

fn open_url(url: String) -> LaunchCommand {
    if cfg!(windows) {
        LaunchCommand {
            program: "cmd".into(),
            args: vec!["/C".into(), "start".into(), String::new(), url],
        }
    } else {
        LaunchCommand {
            program: "xdg-open".into(),
            args: vec![url],
        }
    }
}

/// How to start `game`, or `None` when nothing is known about its launcher.
pub fn launch_command(game: &Game) -> Option<LaunchCommand> {
    // Games saved before launch info existed: a Steam game's app id is enough.
    let steam_fallback;
    let launch = match game.launch.as_ref() {
        Some(l) => l,
        None if game.platform == GamePlatform::Steam && !game.app_id.is_empty() => {
            steam_fallback = crate::models::LaunchInfo {
                launcher: "steam".into(),
                id: game.app_id.clone(),
                ..Default::default()
            };
            &steam_fallback
        }
        None => return None,
    };
    if !plain(&launch.id) {
        return None;
    }
    let id = &launch.id;
    match launch.launcher.to_ascii_lowercase().as_str() {
        "steam" => {
            let url = format!("steam://rungameid/{id}");
            Some(if launch.flatpak {
                flatpak(STEAM_FLATPAK, url)
            } else if cfg!(windows) {
                open_url(url)
            } else {
                LaunchCommand {
                    program: "steam".into(),
                    args: vec![url],
                }
            })
        }
        "heroic" => {
            let url = match launch.runner.as_deref().filter(|r| plain(r)) {
                Some(runner) => format!("heroic://launch/{runner}/{id}"),
                None => format!("heroic://launch/{id}"),
            };
            Some(if launch.flatpak {
                flatpak(HEROIC_FLATPAK, url)
            } else {
                open_url(url)
            })
        }
        "lutris" => {
            let url = format!("lutris:rungameid/{id}");
            Some(if launch.flatpak {
                flatpak(LUTRIS_FLATPAK, url)
            } else {
                LaunchCommand {
                    program: "lutris".into(),
                    args: vec![url],
                }
            })
        }
        "epic" => Some(open_url(format!(
            "com.epicgames.launcher://apps/{id}?action=launch&silent=true"
        ))),
        _ => None,
    }
}

impl Session {
    /// How a game would be started, without starting it.
    pub fn launch_command_for(&self, query: &str) -> Result<Option<LaunchCommand>> {
        Ok(launch_command(&self.game(query)?))
    }

    /// Asks the game's launcher to start it. Returns once the launcher has been started;
    /// the game is the launcher's from there.
    pub fn launch_game(&self, query: &str) -> Result<LaunchCommand> {
        let game = self.game(query)?;
        let command = launch_command(&game).ok_or_else(|| {
            SessionError::msg(format!(
                "{} cannot be started from here. Start it from its launcher.",
                game.name
            ))
        })?;
        crate::log!("[Launch] {}: {}", game.name, command.display());
        let mut child = Command::new(&command.program)
            .args(&command.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                SessionError::msg(format!(
                    "Could not start {} ({}): {e}",
                    game.name, command.program
                ))
            })?;
        // The launcher's own process is short-lived; reap it so it does not linger.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(command)
    }
}
