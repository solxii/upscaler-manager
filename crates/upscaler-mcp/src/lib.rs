// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! MCP server for Upscaler Manager: a thin layer over `upscaler_core::session::Session`
//! (new in the Rust port; there is no C# counterpart).
//!
//! Transport is stdio only; the server opens no network listener. Tools that only read are
//! always on. Tools that change game files exist only when the process was started with
//! `--allow-changes`. Blocking `Session` calls run on tokio's blocking pool.

use rmcp::{
    ErrorData as McpError, ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router,
};
use serde::{Deserialize, Serialize};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use upscaler_core::net::app_update::current_version;
use upscaler_core::session::{
    CancelToken, Channel, GameFilter, InstallRequest, Session, SessionError,
};

pub const HELP: &str = "\
upscaler-mcp: MCP server for Upscaler Manager (stdio only, no network listener)

USAGE:
    upscaler-mcp [--allow-changes]

OPTIONS:
    --allow-changes   Also offer the tools that change game files (install, uninstall,
                      repair, swap_dll, undo_swap, scan_games). Without it the server is
                      read-only.
    -h, --help        Show this text
    -V, --version     Show the version";

/// What the command line asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Serve { allow_changes: bool },
    Help,
    Version,
}

/// Parses the arguments after the program name. The only setting is `--allow-changes`, and
/// it is a flag on purpose, so it is visible in the MCP client's own configuration.
pub fn parse_args<I, S>(args: I) -> Result<Command, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut allow_changes = false;
    for arg in args {
        match arg.as_ref() {
            "--allow-changes" => allow_changes = true,
            "-h" | "--help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            other => return Err(format!("Unknown argument '{other}'.")),
        }
    }
    Ok(Command::Serve { allow_changes })
}

/// Names of the tools that never change anything.
pub const READ_TOOLS: &[&str] = &[
    "app_version",
    "check_health",
    "doctor",
    "game_info",
    "install_preview",
    "list_games",
    "list_optiscaler_versions",
    "network_connections",
    "read_log",
    "read_optiscaler_ini",
    "storage_list",
    "swap_slots",
];

/// Names of the tools that change files; only offered with `--allow-changes`.
pub const WRITE_TOOLS: &[&str] = &[
    "install",
    "repair",
    "scan_games",
    "swap_dll",
    "undo_swap",
    "uninstall",
];

const INSTRUCTIONS: &str = "\
Upscaler Manager manages OptiScaler and DLSS/FSR/XeSS files in PC games. These tools list \
the games it found, check a game's health (`check_health`; `doctor` still works but is deprecated), show what an install would change, \
which DLLs can be swapped, what is stored on disk, the game's OptiScaler.ini and the app \
log. Name a game by id (for example steam:1245620) or by name; if a name matches several \
games you get the candidates back. The server is read-only unless it was started with \
--allow-changes; only then are install, uninstall, repair, swap_dll, undo_swap and \
scan_games offered, and each can be undone with uninstall or undo_swap. The app has no \
telemetry; network_connections lists every host it can contact.";

const CHANGES_NOTE: &str = "This tool changes game files. Changes can be undone with \
uninstall (installs) or undo_swap (DLL swaps).";

/// Largest log reply, in bytes.
pub const LOG_MAX_BYTES: usize = 64 * 1024;
const LOG_DEFAULT_LINES: usize = 200;
const LOG_MAX_LINES: usize = 1000;
const INI_MAX_BYTES: u64 = 64 * 1024;

// -- Tool inputs ----------------------------------------------------------------------

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct ListGamesParams {
    /// Part of the game name, case-insensitive.
    pub search: Option<String>,
    /// Only games this app has put OptiScaler in.
    #[serde(default)]
    pub only_installed: bool,
    /// Leave out games with no upscaler files.
    #[serde(default)]
    pub hide_without_upscaler: bool,
    /// Leave out games with anti-cheat.
    #[serde(default)]
    pub hide_anti_cheat: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct GameParams {
    /// A game id (for example steam:1245620) or a name.
    pub game: String,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct VersionsParams {
    /// stable, beta or nightly. Leave out for all.
    pub channel: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct InstallParams {
    /// A game id or a name.
    pub game: String,
    /// An OptiScaler version. Leave out for the latest stable.
    pub version: Option<String>,
    /// FSR 4 source: default, int8, custom, faster or omni.
    pub backend: Option<String>,
    /// Upscaler id: auto, ffx, dlss, xess, fsr22 or fsr21. Default auto.
    pub upscaler: Option<String>,
    /// Also install fakenvapi.
    #[serde(default)]
    pub add_fakenvapi: bool,
    /// Also install the Nukem frame generation mod (needs the file imported first).
    #[serde(default)]
    pub add_nukem_fg: bool,
    /// An OptiScaler.ini profile by name.
    pub profile: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct LogParams {
    /// How many lines from the end. Default 200, at most 1000.
    pub lines: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SwapParams {
    /// A game id or a name.
    pub game: String,
    /// The DLL, or a part of its name (for example nvngx_dlss).
    pub file: String,
    /// A version, or `latest`.
    pub version: String,
    /// Allow downloading from the DLSS Swapper archive when no local copy has it.
    /// Default false.
    #[serde(default)]
    pub allow_download: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct UndoSwapParams {
    /// A game id or a name.
    pub game: String,
    /// The DLL, or a part of its name.
    pub file: String,
    /// Undo even when the game's file changed since the swap. Default false.
    #[serde(default)]
    pub force: bool,
}

// -- Tool outputs ---------------------------------------------------------------------

#[derive(Serialize)]
struct IniFactOut {
    label: String,
    value: String,
    source: String,
}

#[derive(Serialize)]
struct IniOut {
    game: String,
    directory: String,
    exists: bool,
    facts: Vec<IniFactOut>,
    text: Option<String>,
    truncated: bool,
}

#[derive(Serialize)]
struct ConnectionOut {
    hosts: Vec<&'static str>,
    purpose: &'static str,
    when: &'static str,
    setting: Option<&'static str>,
    enabled: Option<bool>,
}

fn ok_result<T: Serialize>(summary: impl Into<String>, value: &T) -> CallToolResult {
    let json = serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".to_string());
    CallToolResult::success(vec![
        rmcp::model::ContentBlock::text(summary.into()),
        rmcp::model::ContentBlock::text(json),
    ])
}

fn fail_result(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![rmcp::model::ContentBlock::text(message.into())])
}

/// A session failure as a tool result. Ambiguous names are an ordinary answer (the
/// candidates), not an error.
fn session_failure(error: SessionError) -> CallToolResult {
    match error {
        SessionError::Ambiguous { query, candidates } => ok_result(
            format!(
                "'{query}' matches {} games. Call again with one of these ids.",
                candidates.len()
            ),
            &candidates,
        ),
        other => fail_result(other.to_string()),
    }
}

fn from_session<T: Serialize>(
    result: Result<T, SessionError>,
    summary: impl FnOnce(&T) -> String,
) -> CallToolResult {
    match result {
        Ok(value) => ok_result(summary(&value), &value),
        Err(e) => session_failure(e),
    }
}

/// The last `lines` lines of the file, at most `max_bytes` (cut at a line start). Reads
/// only the end of the file.
pub fn tail_file(path: &Path, lines: usize, max_bytes: usize) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let window = (max_bytes as u64).saturating_mul(2).min(len);
    file.seek(SeekFrom::Start(len - window))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let mut all: Vec<&str> = text.lines().collect();
    if window < len && !all.is_empty() {
        all.remove(0); // probably cut mid-line
    }
    let start = all.len().saturating_sub(lines);
    let mut out = all[start..].join("\n");
    if out.len() > max_bytes {
        let mut cut = out.len() - max_bytes;
        while !out.is_char_boundary(cut) {
            cut += 1;
        }
        // Start on a line boundary.
        if let Some(nl) = out[cut..].find('\n') {
            cut += nl + 1;
        }
        out = out[cut..].to_string();
    }
    Ok(out)
}

// -- The server -----------------------------------------------------------------------

#[derive(Clone)]
pub struct UpscalerServer {
    session: Arc<Session>,
    allow_changes: bool,
    tool_router: ToolRouter<Self>,
}

impl UpscalerServer {
    pub fn new(session: Arc<Session>, allow_changes: bool) -> Self {
        let mut tool_router = Self::read_router();
        if allow_changes {
            tool_router += Self::write_router();
        }
        Self {
            session,
            allow_changes,
            tool_router,
        }
    }

    /// Names of the tools this server offers, sorted.
    pub fn tool_names(&self) -> Vec<String> {
        self.tool_router
            .list_all()
            .iter()
            .map(|t| t.name.to_string())
            .collect()
    }

    /// The health check behind `check_health` and its old name `doctor`.
    async fn health(&self, p: GameParams) -> Result<CallToolResult, McpError> {
        let r = self.run(true, move |s| s.doctor(&p.game)).await?;
        Ok(from_session(r, |d| {
            let bad = d
                .checks
                .iter()
                .filter(|c| {
                    matches!(
                        c.state,
                        upscaler_core::session::CheckState::Warn
                            | upscaler_core::session::CheckState::Fail
                    )
                })
                .count();
            format!(
                "{}: {} ({} check(s) need attention).",
                d.game.name,
                if d.healthy {
                    "healthy"
                } else {
                    "problems found"
                },
                bad
            )
        }))
    }

    /// Runs a blocking session call on the blocking pool. The game list is scanned first
    /// when nothing has scanned yet, because every game tool needs it.
    async fn run<T, F>(&self, scan_first: bool, f: F) -> Result<T, McpError>
    where
        T: Send + 'static,
        F: FnOnce(&Session) -> T + Send + 'static,
    {
        let session = self.session.clone();
        tokio::task::spawn_blocking(move || {
            if scan_first && !session.has_scanned() {
                session.scan_games(&mut |_| {});
            }
            f(&session)
        })
        .await
        .map_err(|e| McpError::internal_error(format!("Task failed: {e}"), None))
    }
}

#[tool_router(router = read_router)]
impl UpscalerServer {
    #[tool(
        description = "List the games Upscaler Manager found, with their upscaler files and whether OptiScaler is installed. The first call scans your libraries (read-only; the scan keeps its result cache in the app's data folder)."
    )]
    async fn list_games(
        &self,
        Parameters(p): Parameters<ListGamesParams>,
    ) -> Result<CallToolResult, McpError> {
        let filter = GameFilter {
            search: p.search,
            hide_without_upscaler: p.hide_without_upscaler,
            hide_anti_cheat: p.hide_anti_cheat,
            only_installed: p.only_installed,
        };
        let games = self.run(true, move |s| s.list_games(&filter)).await?;
        Ok(ok_result(format!("{} game(s).", games.len()), &games))
    }

    #[tool(
        description = "Everything known about one game: files found, OptiScaler state, swappable DLLs, FSR 4 status and the launch command. The game is an id or a name."
    )]
    async fn game_info(
        &self,
        Parameters(p): Parameters<GameParams>,
    ) -> Result<CallToolResult, McpError> {
        let r = self.run(true, move |s| s.game_info(&p.game)).await?;
        Ok(from_session(r, |i| {
            format!(
                "{}: OptiScaler {}.",
                i.summary.name,
                i.summary
                    .optiscaler_version
                    .as_deref()
                    .map_or("not installed".to_string(), |v| format!("installed ({v})"))
            )
        }))
    }

    #[tool(
        name = "check_health",
        description = "Health check of one game: folder, files, install record and OptiScaler.ini, each ok, warn or fail with a plain explanation."
    )]
    async fn check_health(
        &self,
        Parameters(p): Parameters<GameParams>,
    ) -> Result<CallToolResult, McpError> {
        self.health(p).await
    }

    #[tool(
        name = "doctor",
        description = "Deprecated: the old name of check_health, which does the same. Health check of one game."
    )]
    async fn doctor(
        &self,
        Parameters(p): Parameters<GameParams>,
    ) -> Result<CallToolResult, McpError> {
        self.health(p).await
    }

    #[tool(
        description = "OptiScaler versions that can be installed, newest first within each channel. May contact GitHub when the app's settings allow listing releases (see network_connections)."
    )]
    async fn list_optiscaler_versions(
        &self,
        Parameters(p): Parameters<VersionsParams>,
    ) -> Result<CallToolResult, McpError> {
        let channel = match p.channel.as_deref().map(str::parse::<Channel>).transpose() {
            Ok(c) => c,
            Err(e) => return Ok(fail_result(e)),
        };
        let versions = self
            .run(false, move |s| s.optiscaler_versions(channel))
            .await?;
        Ok(ok_result(
            format!("{} version(s).", versions.len()),
            &versions,
        ))
    }

    #[tool(
        description = "What an install would change in a game, without changing anything: files written, OptiScaler.ini keys set, conflicts and reasons it would be refused."
    )]
    async fn install_preview(
        &self,
        Parameters(p): Parameters<InstallParams>,
    ) -> Result<CallToolResult, McpError> {
        let request = match build_request(p) {
            Ok(r) => r,
            Err(e) => return Ok(fail_result(e)),
        };
        let r = self.run(true, move |s| s.install_preview(&request)).await?;
        Ok(from_session(r, |p| {
            if p.can_install() {
                format!("Would write {} file(s) in {}.", p.files.len(), p.game)
            } else {
                format!("Would be refused: {}", p.problems.join(" "))
            }
        }))
    }

    #[tool(
        description = "The DLLs of a game that can be swapped (DLSS, XeSS, FidelityFX...) with the version each has now and whether this app swapped it."
    )]
    async fn swap_slots(
        &self,
        Parameters(p): Parameters<GameParams>,
    ) -> Result<CallToolResult, McpError> {
        let r = self.run(true, move |s| s.swap_slots(&p.game)).await?;
        Ok(from_session(r, |v| {
            format!("{} swappable DLL(s).", v.len())
        }))
    }

    #[tool(
        description = "What this app stores on disk (backups, caches, downloaded components), with sizes. Read-only; nothing can be deleted through this server."
    )]
    async fn storage_list(&self) -> Result<CallToolResult, McpError> {
        let entries = self.run(false, |s| s.storage_list()).await?;
        let total: u64 = entries.iter().map(|e| e.bytes).sum();
        Ok(ok_result(
            format!("{} item(s), {total} bytes in total.", entries.len()),
            &entries,
        ))
    }

    #[tool(
        description = "The game's current OptiScaler.ini: the main settings in plain words plus the file text (cut at 64 KiB)."
    )]
    async fn read_optiscaler_ini(
        &self,
        Parameters(p): Parameters<GameParams>,
    ) -> Result<CallToolResult, McpError> {
        let r = self
            .run(true, move |s| -> Result<IniOut, SessionError> {
                let game = s.game(&p.game)?;
                let dir = s.installed_directory(&game);
                let dir_path = Path::new(&dir);
                let exists = upscaler_core::ini::config_exists(dir_path);
                let facts = upscaler_core::ini::read_config(dir_path)
                    .into_iter()
                    .map(|f| IniFactOut {
                        label: f.label,
                        value: f.value,
                        source: f.source,
                    })
                    .collect();
                let (text, truncated) = if exists {
                    read_text_bounded(&dir_path.join(upscaler_core::ini::INI_FILE_NAME))
                } else {
                    (None, false)
                };
                Ok(IniOut {
                    game: upscaler_core::session::GameSummary::of(&game).id,
                    directory: dir,
                    exists,
                    facts,
                    text,
                    truncated,
                })
            })
            .await?;
        Ok(from_session(r, |o| {
            if o.exists {
                format!("OptiScaler.ini found in {}.", o.directory)
            } else {
                format!("No OptiScaler.ini in {}.", o.directory)
            }
        }))
    }

    #[tool(
        description = "The end of the app's log file (default 200 lines, at most 1000 lines and 64 KiB)."
    )]
    async fn read_log(
        &self,
        Parameters(p): Parameters<LogParams>,
    ) -> Result<CallToolResult, McpError> {
        let lines = p.lines.unwrap_or(LOG_DEFAULT_LINES).clamp(1, LOG_MAX_LINES);
        let path = upscaler_core::logfile::log_file();
        let result = tokio::task::spawn_blocking(move || tail_file(&path, lines, LOG_MAX_BYTES))
            .await
            .map_err(|e| McpError::internal_error(format!("Task failed: {e}"), None))?;
        Ok(match result {
            Ok(text) => CallToolResult::success(vec![
                rmcp::model::ContentBlock::text(format!("Last {lines} line(s) at most.")),
                rmcp::model::ContentBlock::text(text),
            ]),
            Err(e) => fail_result(format!("The log could not be read: {e}")),
        })
    }

    #[tool(
        description = "Every internet host the app can contact, why, when, and the setting that switches it off (with its current value). The app has no telemetry or accounts."
    )]
    async fn network_connections(&self) -> Result<CallToolResult, McpError> {
        let settings = serde_json::to_value(self.session.settings()).unwrap_or_default();
        let list: Vec<ConnectionOut> = upscaler_core::net::connections()
            .iter()
            .map(|c| ConnectionOut {
                hosts: c.hosts.to_vec(),
                purpose: c.purpose,
                when: c.when,
                setting: c.setting,
                enabled: c
                    .setting
                    .and_then(|k| settings.get(k))
                    .and_then(|v| v.as_bool()),
            })
            .collect();
        Ok(ok_result(
            format!("{} kind(s) of connection; no telemetry.", list.len()),
            &list,
        ))
    }

    #[tool(description = "The version of this server and of the app, and where its data lives.")]
    async fn app_version(&self) -> Result<CallToolResult, McpError> {
        let value = serde_json::json!({
            "name": "upscaler-mcp",
            "version": current_version(),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "allow_changes": self.allow_changes,
            "data_dir": upscaler_core::paths::root(),
            "log_file": upscaler_core::logfile::log_file(),
        });
        Ok(ok_result(
            format!(
                "Upscaler Manager {} ({}).",
                current_version(),
                if self.allow_changes {
                    "changes allowed"
                } else {
                    "read-only"
                }
            ),
            &value,
        ))
    }
}

#[tool_router(router = write_router)]
impl UpscalerServer {
    #[tool(
        description = "Install OptiScaler into a game. This changes game files. Changes can be undone with uninstall. May download the chosen components. Use install_preview first."
    )]
    async fn install(
        &self,
        Parameters(p): Parameters<InstallParams>,
    ) -> Result<CallToolResult, McpError> {
        let request = match build_request(p) {
            Ok(r) => r,
            Err(e) => return Ok(fail_result(e)),
        };
        let r = self
            .run(true, move |s| {
                s.install(&request, &mut |_| {}, &CancelToken::new())
            })
            .await?;
        Ok(from_session(r, |i| {
            format!("Installed {} file(s) in {}.", i.files_installed, i.game)
        }))
    }

    #[tool(
        description = "Remove what this app installed in a game and put the original files back. This changes game files. It is the undo for install."
    )]
    async fn uninstall(
        &self,
        Parameters(p): Parameters<GameParams>,
    ) -> Result<CallToolResult, McpError> {
        let r = self.run(true, move |s| s.uninstall(&p.game)).await?;
        Ok(from_session(r, |u| {
            let mut text = format!(
                "Removed {} file(s), restored {} in {}.",
                u.deleted, u.restored, u.game
            );
            if let Some(to) = &u.moved_to {
                text.push_str(&format!(" Kept {} file(s) in {to}.", u.moved_aside.len()));
            }
            if !u.kept_newer.is_empty() {
                text.push_str(&format!(
                    " Left as they are, changed since the install: {}.",
                    u.kept_newer.join(", ")
                ));
            }
            if let Some(advice) = &u.advice {
                text.push_str(&format!(" {advice}"));
            }
            text
        }))
    }

    #[tool(
        description = "Repair a game's install: roll back an install that never finished and report recorded files that are gone or changed. Does not download. This changes game files. Changes can be undone with uninstall."
    )]
    async fn repair(
        &self,
        Parameters(p): Parameters<GameParams>,
    ) -> Result<CallToolResult, McpError> {
        let r = self.run(true, move |s| s.repair(&p.game)).await?;
        Ok(from_session(r, |v| {
            format!("{} issue(s) in {}.", v.issues.len(), v.game)
        }))
    }

    #[tool(
        description = "Replace a game's DLL (DLSS, XeSS, FidelityFX...) with another build, keeping the original. This changes game files. Changes can be undone with undo_swap. Downloads only if allow_download is true."
    )]
    async fn swap_dll(
        &self,
        Parameters(p): Parameters<SwapParams>,
    ) -> Result<CallToolResult, McpError> {
        let r = self
            .run(true, move |s| {
                s.swap_dll(
                    &p.game,
                    &p.file,
                    &p.version,
                    p.allow_download,
                    // No override here: a game with anti-cheat is refused.
                    false,
                    &mut |_| {},
                    &CancelToken::new(),
                )
            })
            .await?;
        Ok(from_session(r, |v| {
            format!(
                "Swapped {} to {} in {} place(s).",
                v.file_name, v.version, v.copies
            )
        }))
    }

    #[tool(
        description = "Put back the DLL a swap replaced. This changes game files. It is the undo for swap_dll."
    )]
    async fn undo_swap(
        &self,
        Parameters(p): Parameters<UndoSwapParams>,
    ) -> Result<CallToolResult, McpError> {
        let r = self
            .run(true, move |s| s.undo_swap(&p.game, &p.file, p.force))
            .await?;
        Ok(from_session(r, |v| {
            let mut text = format!("Restored {} in {} place(s).", v.file_name, v.copies);
            if !v.kept.is_empty() {
                text.push_str(&format!(
                    " What was there had changed; it was copied to {} first.",
                    v.kept.join(", ")
                ));
            }
            text
        }))
    }

    #[tool(
        description = "Scan the game libraries again and refresh the app's analysis cache in its data folder. Does not touch game files."
    )]
    async fn scan_games(&self) -> Result<CallToolResult, McpError> {
        let games = self.run(false, |s| s.rescan_games(&mut |_| {})).await?;
        Ok(ok_result(format!("Found {} game(s).", games.len()), &games))
    }
}

fn build_request(p: InstallParams) -> Result<InstallRequest, String> {
    let mut r = InstallRequest {
        game: p.game,
        version: p.version,
        add_fakenvapi: p.add_fakenvapi,
        add_nukem_fg: p.add_nukem_fg,
        profile: p.profile,
        ..InstallRequest::default()
    };
    if let Some(b) = p.backend {
        r.backend = b.parse()?;
    }
    if let Some(u) = p.upscaler {
        r.upscaler = u;
    }
    Ok(r)
}

fn read_text_bounded(path: &Path) -> (Option<String>, bool) {
    let Ok(file) = std::fs::File::open(path) else {
        return (None, false);
    };
    let mut buf = Vec::new();
    if file.take(INI_MAX_BYTES + 1).read_to_end(&mut buf).is_err() {
        return (None, false);
    }
    let truncated = buf.len() as u64 > INI_MAX_BYTES;
    buf.truncate(INI_MAX_BYTES as usize);
    (Some(String::from_utf8_lossy(&buf).into_owned()), truncated)
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for UpscalerServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions(INSTRUCTIONS)
            .with_server_info(rmcp::model::Implementation::new(
                "upscaler-mcp",
                current_version(),
            ))
    }
}

/// Serves MCP on stdin/stdout until the client disconnects.
pub async fn serve_stdio(allow_changes: bool) -> Result<(), Box<dyn std::error::Error>> {
    // The app's own log file, as the app does it. Never echoed: stdout is the protocol.
    upscaler_core::logfile::install(false);
    let session = tokio::task::spawn_blocking(|| Arc::new(Session::new())).await?;
    let server = UpscalerServer::new(session, allow_changes)
        .serve(rmcp::transport::stdio())
        .await?;
    server.waiting().await?;
    Ok(())
}

/// Used by tests and docs: the note every write tool carries.
pub fn changes_note() -> &'static str {
    CHANGES_NOTE
}

#[cfg(test)]
mod tests {
    use super::*;
    use upscaler_core::session::SessionOptions;

    #[test]
    fn args_default_is_read_only() {
        assert_eq!(
            parse_args(Vec::<String>::new()),
            Ok(Command::Serve {
                allow_changes: false
            })
        );
    }

    #[test]
    fn args_allow_changes_flag() {
        assert_eq!(
            parse_args(["--allow-changes"]),
            Ok(Command::Serve {
                allow_changes: true
            })
        );
    }

    #[test]
    fn args_help_version_and_unknown() {
        assert_eq!(parse_args(["--help"]), Ok(Command::Help));
        assert_eq!(parse_args(["-V"]), Ok(Command::Version));
        assert!(parse_args(["--allow-change"]).is_err());
        assert!(parse_args(["--http"]).is_err());
    }

    fn server(allow_changes: bool) -> UpscalerServer {
        // One session for all tests, kept off the real data folder (and built once, so the
        // stores do not race to create their folders).
        static SESSION: std::sync::OnceLock<Arc<Session>> = std::sync::OnceLock::new();
        let session = SESSION.get_or_init(|| {
            let dir =
                std::env::temp_dir().join(format!("upscaler-mcp-test-{}", std::process::id()));
            upscaler_core::paths::set_root_override(Some(dir));
            Arc::new(Session::with_options(SessionOptions {
                scanners: Some(Vec::new()),
                ..SessionOptions::default()
            }))
        });
        UpscalerServer::new(session.clone(), allow_changes)
    }

    fn sorted(list: &[&str]) -> Vec<String> {
        let mut v: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        v.sort();
        v
    }

    #[test]
    fn write_tools_absent_without_flag() {
        let names = server(false).tool_names();
        assert_eq!(names, sorted(READ_TOOLS));
        for w in WRITE_TOOLS {
            assert!(!names.contains(&w.to_string()), "{w} must not be offered");
        }
    }

    #[test]
    fn write_tools_present_with_flag() {
        let names = server(true).tool_names();
        let mut all = READ_TOOLS.to_vec();
        all.extend_from_slice(WRITE_TOOLS);
        assert_eq!(names, sorted(&all));
    }

    #[test]
    fn dangerous_tools_never_exist() {
        let names = server(true).tool_names();
        for banned in [
            "storage_remove",
            "delete_backup",
            "uninstall_app",
            "remove_app",
        ] {
            assert!(!names.iter().any(|n| n == banned));
        }
    }

    #[test]
    fn write_tool_descriptions_say_they_change_files() {
        let s = server(true);
        for tool in s.tool_router.list_all() {
            if WRITE_TOOLS.contains(&tool.name.as_ref()) && tool.name != "scan_games" {
                let d = tool.description.as_deref().unwrap_or_default();
                assert!(d.contains("changes game files"), "{}: {d}", tool.name);
            }
        }
        assert!(changes_note().contains("undo_swap"));
    }

    #[test]
    fn check_health_is_offered_and_doctor_is_a_deprecated_alias() {
        let s = server(false);
        let names = s.tool_names();
        assert!(names.contains(&"check_health".to_string()));
        assert!(names.contains(&"doctor".to_string()));
        let tools = s.tool_router.list_all();
        let doc = |n: &str| {
            tools
                .iter()
                .find(|t| t.name == n)
                .and_then(|t| t.description.as_deref())
                .unwrap_or_default()
                .to_string()
        };
        assert!(doc("doctor").contains("Deprecated"));
        assert!(!doc("check_health").contains("Deprecated"));
        assert!(INSTRUCTIONS.contains("check_health"));
    }

    #[test]
    fn instructions_mention_read_only_and_telemetry() {
        assert!(INSTRUCTIONS.contains("read-only"));
        assert!(INSTRUCTIONS.contains("--allow-changes"));
        assert!(INSTRUCTIONS.contains("no telemetry"));
    }

    #[test]
    fn tail_keeps_last_lines_and_bounds_size() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("log");
        let text: String = (1..=500).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&p, &text).unwrap();
        let t = tail_file(&p, 3, 1024).unwrap();
        assert_eq!(t, "line 498\nline 499\nline 500");
        let t = tail_file(&p, 1000, 100).unwrap();
        assert!(t.len() <= 100);
        assert!(t.ends_with("line 500"));
        assert!(t.starts_with("line "));
    }

    #[test]
    fn ambiguity_is_a_normal_result() {
        let r = session_failure(SessionError::Ambiguous {
            query: "x".into(),
            candidates: Vec::new(),
        });
        assert_ne!(r.is_error, Some(true));
        let r = session_failure(SessionError::NoSuchGame("x".into()));
        assert_eq!(r.is_error, Some(true));
    }

    #[test]
    fn backend_parses() {
        let p = InstallParams {
            game: "g".into(),
            version: None,
            backend: Some("bogus".into()),
            upscaler: None,
            add_fakenvapi: false,
            add_nukem_fg: false,
            profile: None,
        };
        assert!(build_request(p).is_err());
    }
}
