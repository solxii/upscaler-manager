// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! The command line: the same operations as the window, run headless through
//! `upscaler_core::session::Session`. Replaces nothing in the C# app (new in the Rust port).

use serde::Serialize;
use std::collections::HashMap;
use std::io::{BufRead, IsTerminal, Write};
use upscaler_core::models::{AppConfiguration, InstallRecipe};
use upscaler_core::session::{
    BackendKind, Channel, CheckState, GameFilter, GameSummary, InstallRequest, Progress,
    RemoveReport, Session, SessionError,
};

use crate::page::{OMNI_KEY, Options, SourceKind};
use crate::plan::{self, Releases};

/// The standard ones panic when the reader of a pipe has gone (`... | head`). The command
/// goes on without its words instead, so a change to a game is never cut short.
macro_rules! println {
    ($($t:tt)*) => {{ let _ = writeln!(std::io::stdout(), $($t)*); }};
}
macro_rules! eprintln {
    ($($t:tt)*) => {{ let _ = writeln!(std::io::stderr(), $($t)*); }};
}
macro_rules! eprint {
    ($($t:tt)*) => {{ let _ = write!(std::io::stderr(), $($t)*); }};
}

pub const OK: i32 = 0;
pub const FAILED: i32 = 1;
pub const USAGE: i32 = 2;
pub const NO_GAME: i32 = 3;
pub const DECLINED: i32 = 4;

const COMMANDS: &[&str] = &[
    "scan",
    "info",
    "health",
    // The old name of `health`, still accepted and not listed in the help.
    "doctor",
    "versions",
    "install",
    "remove",
    "repair",
    "swap",
    "unswap",
    "storage",
    "update-check",
    "uninstall-app",
    "help",
    "--help",
    "-h",
    "--version",
    "-V",
];

/// What the window takes; the last two are only for development builds.
const WINDOW_OPTIONS: &[&str] = &["--software", "--fixture", "--screenshots"];

/// True when the arguments are for the command line: a subcommand, or anything the window
/// does not take, which is then answered with the usage and not with a window.
pub fn is_command(args: &[String]) -> bool {
    args.first()
        .is_some_and(|a| !WINDOW_OPTIONS.contains(&a.as_str()) && !a.starts_with("--fixture-"))
}

pub fn help() -> String {
    format!(
        "Upscaler Manager {ver}

Usage: UpscalerManager [COMMAND]
Without a command the window opens (--software forces the software renderer).

Commands (<game> is an id such as steam:1245620, or part of its name):
  scan [--json]                       List the games found.
  info <game>                         Show a game's upscalers and what the Manager changed.
  health <game>                       Check an install and say what is wrong.
  versions [--channel stable|beta|nightly]
                                      List OptiScaler versions.
  install <game> [--version V] [--upscaler auto|ffx|dlss|xess|fsr22|fsr21]
                 [--fsr4-source default|int8|custom|faster|omni]
                 [--omni-build ID]... [--yes]
                                      Show what an install does, then install. It uses
                                      the game's recipe, or what was last installed in
                                      it; an option given here replaces that choice.
  remove <game> [--yes]               Remove OptiScaler and restore the original files.
  repair <game>                       Report files that went missing or changed.
  swap <game> <dll> <version>         Replace a game's DLL with another version.
  unswap <game> <dll> [--force]       Put the original DLL back.
  storage                             List what the Manager keeps on disk.
  update-check                        Check for a newer Manager. Nothing is downloaded.
  uninstall-app [--yes] [--all]       Remove the menu entry and icons. Asks before deleting
                                      downloads, settings, logs and backups (--all: no asking).
  --version                           Print the version.
  --help                              Print this text.

Options for every command:
  --json       Machine-readable output.
  --verbose    Also print the log lines on the terminal.
  --yes, -y    Do not ask for confirmation.

Exit codes: 0 done, 1 failed (or a health check failed), 2 wrong usage,
            3 no game or more than one game matches, 4 you answered no.
Games are only ever changed by install, remove, swap, unswap and uninstall-app; every
change can be undone. Log: the Logs folder in the Manager's data folder.",
        ver = crate::app::app_version()
    )
}

struct Args {
    positional: Vec<String>,
    flags: HashMap<String, Vec<String>>,
}

impl Args {
    /// `valued` flags take the next argument; any other `--flag` is a switch.
    fn parse(args: &[String], valued: &[&str]) -> Result<Self, String> {
        let mut out = Args {
            positional: Vec::new(),
            flags: HashMap::new(),
        };
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            if let Some(name) = a.strip_prefix("--").filter(|n| !n.is_empty()) {
                let (name, inline) = match name.split_once('=') {
                    Some((n, v)) => (n, Some(v.to_string())),
                    None => (name, None),
                };
                if valued.contains(&name) {
                    let value = match inline {
                        Some(v) => v,
                        None => {
                            i += 1;
                            args.get(i)
                                .cloned()
                                .ok_or_else(|| format!("--{name} needs a value."))?
                        }
                    };
                    out.flags.entry(name.to_string()).or_default().push(value);
                } else if inline.is_some() {
                    return Err(format!("--{name} takes no value."));
                } else {
                    out.flags.entry(name.to_string()).or_default();
                }
            } else if a == "-y" {
                out.flags.entry("yes".into()).or_default();
            } else if a.starts_with('-') && a.len() > 1 {
                return Err(format!("Unknown option {a}."));
            } else {
                out.positional.push(a.clone());
            }
            i += 1;
        }
        Ok(out)
    }

    fn has(&self, flag: &str) -> bool {
        self.flags.contains_key(flag)
    }

    fn value(&self, flag: &str) -> Option<&str> {
        self.flags
            .get(flag)
            .and_then(|v| v.last())
            .map(String::as_str)
    }

    fn known(&self, allowed: &[&str]) -> Result<(), String> {
        let common = ["json", "verbose", "yes"];
        match self
            .flags
            .keys()
            .find(|k| !allowed.contains(&k.as_str()) && !common.contains(&k.as_str()))
        {
            Some(k) => Err(format!("Unknown option --{k}.")),
            None => Ok(()),
        }
    }

    fn need(&self, n: usize, usage: &str) -> Result<(), String> {
        if self.positional.len() == n {
            Ok(())
        } else {
            Err(format!("Usage: UpscalerManager {usage}"))
        }
    }
}

/// Runs the command in `args` and returns the exit code.
pub fn run(args: &[String]) -> i32 {
    let Some((command, rest)) = args.split_first() else {
        return USAGE;
    };
    match command.as_str() {
        "--version" | "-V" => {
            println!("Upscaler Manager {}", crate::app::app_version());
            return OK;
        }
        "--help" | "-h" | "help" => {
            println!("{}", help());
            return OK;
        }
        _ => {}
    }
    // Read off the arguments themselves: a line that cannot be parsed still asked for JSON.
    let wants_json = args
        .iter()
        .any(|a| a == "--json" || a.starts_with("--json="));
    if !COMMANDS.contains(&command.as_str()) {
        let message = if command.starts_with('-') {
            format!("{command} cannot come first. Give the command, then its options.")
        } else {
            format!("There is no command '{command}'.")
        };
        return usage(&message, wants_json);
    }
    if rest.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", help());
        return OK;
    }
    let valued: &[&str] = match command.as_str() {
        "versions" => &["channel"],
        "install" => &["version", "upscaler", "fsr4-source", "omni-build"],
        _ => &[],
    };
    let parsed = match Args::parse(rest, valued) {
        Ok(p) => p,
        Err(e) => return usage(&e, wants_json),
    };
    let json = parsed.has("json");
    upscaler_core::logfile::install(parsed.has("verbose"));
    let outcome = match command.as_str() {
        "scan" => scan(&parsed, json),
        "info" => info(&parsed, json),
        "health" | "doctor" => health(&parsed, json),
        "versions" => versions(&parsed, json),
        "install" => install(&parsed, json),
        "remove" => remove(&parsed, json),
        "repair" => repair(&parsed, json),
        "swap" => swap(&parsed, json),
        "unswap" => unswap(&parsed, json),
        "storage" => storage(&parsed, json),
        "update-check" => update_check(&parsed, json),
        "uninstall-app" => uninstall_app(&parsed, json),
        _ => Err(Failure::Usage("Unknown command.".into())),
    };
    match outcome {
        Ok(code) => code,
        Err(f) => f.report(json),
    }
}

enum Failure {
    Usage(String),
    Session(SessionError),
    Failed(String),
    Declined,
}

impl From<SessionError> for Failure {
    fn from(e: SessionError) -> Self {
        Failure::Session(e)
    }
}

impl From<String> for Failure {
    fn from(e: String) -> Self {
        Failure::Usage(e)
    }
}

impl Failure {
    fn report(self, json: bool) -> i32 {
        let (code, message, candidates) = match self {
            Failure::Usage(m) => return usage(&m, json),
            Failure::Declined => (DECLINED, "Nothing was changed.".to_string(), Vec::new()),
            Failure::Session(SessionError::Ambiguous { query, candidates }) => (
                NO_GAME,
                format!("More than one game matches '{query}'. Use the id of one of these:"),
                candidates,
            ),
            Failure::Session(SessionError::NoSuchGame(q)) => (
                NO_GAME,
                format!("No game matches '{q}'. Run 'UpscalerManager scan' to see the list."),
                Vec::new(),
            ),
            Failure::Session(e) => (FAILED, e.to_string(), Vec::new()),
            Failure::Failed(m) => (FAILED, m, Vec::new()),
        };
        if json {
            let value = serde_json::json!({ "error": message, "candidates": candidates });
            println!("{value}");
        } else {
            eprintln!("{message}");
            for c in &candidates {
                eprintln!("  {}  {}", c.id, c.name);
            }
        }
        code
    }
}

fn usage(message: &str, json: bool) -> i32 {
    if json {
        println!("{}", serde_json::json!({ "error": message }));
    } else {
        eprintln!("{message}\nRun 'UpscalerManager --help' for the list of commands.");
    }
    USAGE
}

/// A report of something that partly or wholly did not happen, with the `error` every
/// failure has in `--json`.
fn print_failed_json<T: Serialize>(report: &T, error: String) {
    match serde_json::to_value(report) {
        Ok(mut value) => {
            if let Some(map) = value.as_object_mut() {
                map.insert("error".into(), error.into());
            }
            print_json(&value);
        }
        Err(_) => println!("{}", serde_json::json!({ "error": error })),
    }
}

fn print_json<T: Serialize>(value: &T) {
    match serde_json::to_string_pretty(value) {
        Ok(text) => println!("{text}"),
        Err(e) => eprintln!("Could not write the result: {e}"),
    }
}

/// Asks a yes/no question; anything but yes (including no terminal) is no.
fn confirm(question: &str, args: &Args) -> bool {
    args.has("yes") || ask(question)
}

fn ask(question: &str) -> bool {
    if !std::io::stdin().is_terminal() {
        eprintln!("{question} Not asked: no terminal. Pass --yes (or --all) to go ahead.");
        return false;
    }
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line).is_err() {
        return false;
    }
    matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// A session with the games already scanned.
/// The session every command uses; says once if a damaged settings file was set aside.
fn new_session() -> Session {
    let session = Session::new();
    if let Some(notice) = session.config_notice() {
        eprintln!("{notice}");
    }
    session
}

fn scanned(json: bool) -> Session {
    let session = new_session();
    session.scan_games(&mut scan_printer(json));
    session
}

fn scan_printer(quiet: bool) -> impl FnMut(&Progress) {
    move |p: &Progress| {
        if !quiet {
            eprintln!("{}", p.message);
        }
    }
}

fn progress_printer(json: bool) -> impl FnMut(&Progress) {
    let mut last_step = String::new();
    let mut last_pct = -10.0;
    move |p: &Progress| {
        if json {
            return;
        }
        match p.percent {
            Some(pct) if pct - last_pct >= 10.0 || pct >= 100.0 => {
                eprintln!("{} {pct:.0}%", p.message);
                last_pct = pct;
            }
            Some(_) => {}
            None if p.message != last_step => {
                eprintln!("{}", p.message);
                last_step = p.message.clone();
                last_pct = -10.0;
            }
            None => {}
        }
    }
}

fn one_game(args: &Args, usage: &str) -> Result<String, Failure> {
    args.need(1, usage)?;
    Ok(args.positional[0].clone())
}

fn upscalers_text(g: &GameSummary) -> String {
    let mut parts = Vec::new();
    if let Some(v) = &g.dlss_version {
        parts.push(format!("DLSS {v}"));
    }
    if let Some(v) = &g.fsr_version {
        parts.push(format!("FSR {v}"));
    }
    if let Some(v) = &g.xess_version {
        parts.push(format!("XeSS {v}"));
    }
    if parts.is_empty() {
        "none found".into()
    } else {
        parts.join(", ")
    }
}

// -- Commands ------------------------------------------------------------------------------

fn scan(args: &Args, json: bool) -> Result<i32, Failure> {
    args.known(&[])?;
    args.need(0, "scan [--json]")?;
    // Asked for: every game folder is read again.
    let session = new_session();
    session.rescan_games(&mut scan_printer(json));
    let games = session.list_games(&GameFilter::default());
    if json {
        print_json(&games);
    } else if games.is_empty() {
        println!("No games found.");
    } else {
        for g in &games {
            let state = match (&g.optiscaler_version, g.optiscaler_installed) {
                (Some(v), true) => format!("OptiScaler {v}"),
                (None, true) => "OptiScaler".to_string(),
                _ => String::new(),
            };
            println!(
                "{:<22} {}  [{}]  {}",
                g.id,
                g.name,
                upscalers_text(g),
                state
            );
        }
        println!("{} game(s).", games.len());
    }
    Ok(OK)
}

fn info(args: &Args, json: bool) -> Result<i32, Failure> {
    args.known(&[])?;
    let query = one_game(args, "info <game>")?;
    let session = scanned(json);
    let info = session.game_info(&query)?;
    if json {
        print_json(&info);
        return Ok(OK);
    }
    let g = &info.summary;
    println!("{}  ({})", g.name, g.id);
    println!("Folder:      {}", g.install_path);
    println!("Upscalers:   {}", upscalers_text(g));
    if let Some(v) = &g.dlss_frame_gen_version {
        println!("Frame gen:   DLSS-G {v}");
    }
    match (&g.optiscaler_version, g.optiscaler_installed) {
        (Some(v), true) => println!("OptiScaler:  {v} in {}", info.installed_directory),
        (None, true) => println!("OptiScaler:  installed in {}", info.installed_directory),
        _ => println!("OptiScaler:  not installed"),
    }
    if let Some(a) = &g.anti_cheat {
        println!("Anti-cheat:  {a} (OptiScaler can get you banned online)");
    }
    for slot in info.swap_slots.iter().filter(|s| s.swapped.is_some()) {
        println!("Swapped:     {}", slot.file_name);
    }
    if let Some(build) = &info.fsr4.active_build {
        println!("FSR 4 set:   {build}");
    }
    match &info.launch {
        Some(l) => println!("Start with:  {} {}", l.program, l.args.join(" ")),
        None => println!("Start with:  not known"),
    }
    Ok(OK)
}

fn health(args: &Args, json: bool) -> Result<i32, Failure> {
    args.known(&[])?;
    let query = one_game(args, "health <game>")?;
    let session = scanned(json);
    let report = session.doctor(&query)?;
    if json {
        print_json(&report);
    } else {
        println!("{}", report.game.name);
        for c in &report.checks {
            let mark = match c.state {
                CheckState::Ok => "ok  ",
                CheckState::Note => "note",
                CheckState::Warn => "warn",
                CheckState::Fail => "FAIL",
            };
            println!("[{mark}] {}: {}", c.label, c.detail);
        }
        println!(
            "{}",
            if report.healthy && report.checks.iter().any(|c| c.state == CheckState::Warn) {
                "It works, but see the lines marked warn."
            } else if report.healthy {
                "Nothing is wrong."
            } else {
                "Something is wrong. See the lines marked FAIL."
            }
        );
    }
    Ok(if report.healthy { OK } else { FAILED })
}

fn versions(args: &Args, json: bool) -> Result<i32, Failure> {
    args.known(&["channel"])?;
    args.need(0, "versions [--channel stable|beta|nightly]")?;
    let channel = match args.value("channel") {
        Some(c) => Some(
            c.parse::<Channel>()
                .map_err(|_| "The channel is stable, beta or nightly.".to_string())?,
        ),
        None => None,
    };
    let session = new_session();
    // Listing may use the network (GitHub), unless switched off in Settings.
    let _ = session.check_for_updates(false, &upscaler_core::net::CancelToken::new());
    let list = session.optiscaler_versions(channel);
    if json {
        print_json(&list);
    } else if list.is_empty() {
        println!("No versions known. Connect to the internet and try again.");
    } else {
        for v in &list {
            println!(
                "{:<10} {:<28}{}{}",
                format!("{:?}", v.channel).to_lowercase(),
                v.label,
                if v.latest { "  latest" } else { "" },
                if v.downloaded { "  downloaded" } else { "" }
            );
        }
    }
    Ok(OK)
}

/// What `install` asks for, and what to remember of it: what the window would install in
/// this game (its recipe, or what was last installed there), with the options on top.
fn build_request(
    args: &Args,
    cfg: &AppConfiguration,
    opts: &Options,
    releases: Releases,
    game: &GameSummary,
) -> Result<(InstallRequest, InstallRecipe), Failure> {
    let source = args
        .value("fsr4-source")
        .map(|s| {
            s.parse::<BackendKind>().map_err(|_| {
                "The FSR 4 source is default, int8, custom, faster or omni.".to_string()
            })
        })
        .transpose()?;
    let builds = args.flags.get("omni-build");

    let mut recipe = plan::effective(cfg, &game.id, game.optiscaler_installed);
    // What an option decides is not asked of the recipe.
    if args.value("version").is_some() {
        recipe.opti_scaler_version = None;
    }
    if args.value("upscaler").is_some() {
        recipe.upscaler = None;
    }
    if source.is_some() || builds.is_some() {
        recipe.fsr4_source = None;
        recipe.fsr4_builds = None;
    }
    let missing = plan::missing(&recipe, opts, releases);
    if !missing.is_empty() {
        return Err(Failure::Failed(format!(
            "The choices for {} name {}, not on this computer. Give --version, --upscaler or --fsr4-source, or change the recipe in the window.",
            game.name,
            missing.join(", ")
        )));
    }

    let page = plan::recipe_page(0, &recipe, opts, releases);
    let installed = game.optiscaler_version.as_deref().filter(|v| *v != "?");
    // As the window: no update is offered for a game with anti-cheat or without an upscaler.
    let offer = (game.anti_cheat.is_none() && game.has_upscaler)
        .then(|| plan::offered(installed, page.follow_spec.as_deref(), releases))
        .flatten();
    let version = args
        .value("version")
        .map(str::to_string)
        .or_else(|| page.version(installed, offer));
    let mut request = page.request(&game.id, version, opts);
    let mut keep = page.choices(opts, releases.stable);

    if let Some(v) = args.value("version") {
        let newest = releases.stable.is_some_and(|s| s.eq_ignore_ascii_case(v));
        keep.opti_scaler_version =
            (!newest && !matches!(v, "latest" | "stable")).then(|| v.to_string());
    }
    if let Some(u) = args.value("upscaler") {
        request.upscaler = u.to_string();
        keep.upscaler = (u != "auto").then(|| u.to_string());
    }
    if let Some(backend) = source {
        request.backend = backend;
        request.faster_kind = Default::default();
        request.int8_version = None;
        request.omni_builds = Vec::new();
        request.driver_files = Vec::new();
    }
    if let Some(builds) = builds {
        request.omni_builds = builds.clone();
    }
    if source.is_some() || builds.is_some() {
        keep.fsr4_builds = None;
        keep.fsr4_source = match request.backend {
            BackendKind::Default => Some("optiscaler".into()),
            BackendKind::Custom => Some("custom".into()),
            BackendKind::Faster => Some("faster:exact".into()),
            // The newest of the list, whichever that is when it is installed again.
            BackendKind::Int8 => opts
                .sources
                .iter()
                .find_map(|s| matches!(s.kind, SourceKind::Extras(_)).then(|| s.kind.key())),
            BackendKind::Omniloader => {
                keep.fsr4_builds = Some(request.omni_builds.clone()).filter(|b| !b.is_empty());
                Some(OMNI_KEY.into())
            }
        };
    }
    keep.fsr4_source_placed = match request.backend {
        // Without a version named the newest is placed, which `fsr4_source` holds.
        BackendKind::Int8 if request.int8_version.is_none() => keep.fsr4_source.clone(),
        _ => plan::placed(&request),
    };
    Ok((request, keep))
}

fn install(args: &Args, json: bool) -> Result<i32, Failure> {
    args.known(&["version", "upscaler", "fsr4-source", "omni-build"])?;
    let query = one_game(
        args,
        "install <game> [--version V] [--upscaler ID] [--fsr4-source KIND] [--yes]",
    )?;
    let session = scanned(json);
    let game = session.find_game(&query)?;
    let cfg = session.settings();
    let (_, opts, _) = crate::app::read_options(&session);
    let (updates, _) = crate::app::read_releases(&session);
    let releases = Releases {
        stable: updates.latest_stable.as_deref(),
        beta: updates.latest_beta.as_deref(),
        nightly: updates.latest_nightly.as_deref(),
    };
    let (mut request, keep) = build_request(args, &cfg, &opts, releases, &game)?;
    let preview = session.install_preview(&request)?;
    if !preview.problems.is_empty() {
        if json {
            print_failed_json(&preview, preview.problems.join(" "));
        } else {
            for p in &preview.problems {
                eprintln!("{p}");
            }
        }
        return Ok(FAILED);
    }
    if !json {
        println!(
            "{}",
            if game.optiscaler_installed && cfg.last_installs.contains_key(&game.id) {
                "Using what was last installed in this game.".to_string()
            } else {
                let recipes = cfg.recipes_or_standard();
                format!(
                    "Using the recipe {}.",
                    recipes[cfg.recipe_for_game(&game.id)].name
                )
            }
        );
        println!(
            "Install OptiScaler {} in {}:",
            preview.version.as_deref().unwrap_or("(latest)"),
            preview.game
        );
        for f in &preview.files {
            println!("  {f}");
        }
        for n in preview.conflicts.iter().chain(&preview.notes) {
            println!("Note: {n}");
        }
    }
    let question = match &preview.anti_cheat {
        Some(anti_cheat) => {
            // Said on stderr too: --yes and --json print no note.
            eprintln!("This game uses {anti_cheat}: you can be banned in online play.");
            "Install anyway?"
        }
        None => "Install now?",
    };
    if !confirm(question, args) {
        return Err(Failure::Declined);
    }
    request.allow_anti_cheat = preview.anti_cheat.is_some();
    let cancel = upscaler_core::net::CancelToken::new();
    let mut progress = progress_printer(json);
    let report = session.install(&request, &mut progress, &cancel)?;
    session.update_settings(|c| {
        c.last_installs.insert(game.id.clone(), keep);
    });
    if json {
        print_json(&report);
    } else {
        println!(
            "Installed OptiScaler {} in {}: {} file(s), {} original(s) backed up.",
            report.optiscaler_version.as_deref().unwrap_or(""),
            report.game,
            report.files_installed,
            report.files_backed_up
        );
        for n in &report.notes {
            println!("Note: {n}");
        }
        println!(
            "Set the launch option or DLL override for your launcher as the OptiScaler page says."
        );
    }
    Ok(OK)
}

fn remove(args: &Args, json: bool) -> Result<i32, Failure> {
    args.known(&[])?;
    let query = one_game(args, "remove <game> [--yes]")?;
    let session = scanned(json);
    let game = session.find_game(&query)?;
    if !confirm(
        &format!(
            "Remove OptiScaler from {} and restore the original files?",
            game.name
        ),
        args,
    ) {
        return Err(Failure::Declined);
    }
    let report = session.uninstall(&game.id)?;
    if json && !report.failed.is_empty() {
        let error = format!("Could not remove {}.", report.failed.join(", "));
        print_failed_json(&report, error);
    } else if json {
        print_json(&report);
    } else if report.deleted == 0 && report.restored == 0 && report.failed.is_empty() {
        println!(
            "OptiScaler is not installed in {}. Nothing was changed.",
            report.game
        );
    } else {
        println!(
            "Removed from {}: {} file(s) deleted, {} original(s) restored.",
            report.game, report.deleted, report.restored
        );
        for line in removal_lines(&report) {
            println!("{line}");
        }
    }
    Ok(if report.failed.is_empty() { OK } else { FAILED })
}

/// What a removal has to say beyond its counts, one line each.
fn removal_lines(report: &RemoveReport) -> Vec<String> {
    let mut lines = Vec::new();
    for m in &report.missing_backups {
        lines.push(format!("No backup for {m}"));
    }
    for f in &report.failed {
        lines.push(format!("Could not remove {f}"));
    }
    if let Some(to) = &report.moved_to {
        for f in &report.moved_aside {
            lines.push(format!("Kept in {to}: {f}"));
        }
    }
    for f in &report.kept_newer {
        lines.push(format!("Changed since the install and left as it is: {f}"));
    }
    if let Some(advice) = &report.advice {
        if report.uncertain.is_empty() {
            lines.push(advice.clone());
        } else {
            lines.push(format!("{advice} ({})", report.uncertain.join(", ")));
        }
    }
    lines
}

/// Where an undo put the changed files it replaced, one line each.
fn kept_lines(kept: &[String]) -> Vec<String> {
    kept.iter()
        .map(|f| format!("The file there had changed since. A copy is at {f}"))
        .collect()
}

fn repair(args: &Args, json: bool) -> Result<i32, Failure> {
    args.known(&[])?;
    let query = one_game(args, "repair <game>")?;
    let session = scanned(json);
    let summary = session.repair(&query)?;
    if json {
        print_json(&summary);
    } else {
        if summary.recovered_incomplete_install {
            println!("An interrupted install was cleaned up.");
        }
        if summary.issues.is_empty() {
            println!("Every recorded file is in place.");
        }
        for i in &summary.issues {
            println!("{i:?}");
        }
    }
    Ok(OK)
}

fn swap(args: &Args, json: bool) -> Result<i32, Failure> {
    args.known(&[])?;
    args.need(3, "swap <game> <dll> <version>")?;
    let session = scanned(json);
    let query = &args.positional[0];
    session.refresh_game(query)?;
    let anti_cheat = session.game(query)?.anti_cheat;
    if let Some(anti_cheat) = &anti_cheat {
        eprintln!("This game uses {anti_cheat}: you can be banned in online play.");
        if !confirm("Swap anyway?", args) {
            return Err(Failure::Declined);
        }
    }
    let cancel = upscaler_core::net::CancelToken::new();
    let mut progress = progress_printer(json);
    let report = session.swap_dll(
        query,
        &args.positional[1],
        &args.positional[2],
        true,
        anti_cheat.is_some(),
        &mut progress,
        &cancel,
    )?;
    if json {
        print_json(&report);
    } else {
        println!(
            "{} is now {} in {} ({} cop{}).",
            report.file_name,
            report.version,
            report.game,
            report.copies,
            if report.copies == 1 { "y" } else { "ies" }
        );
    }
    Ok(OK)
}

fn unswap(args: &Args, json: bool) -> Result<i32, Failure> {
    args.known(&["force"])?;
    args.need(2, "unswap <game> <dll> [--force]")?;
    let session = scanned(json);
    let report = session.undo_swap(&args.positional[0], &args.positional[1], args.has("force"))?;
    if json {
        print_json(&report);
    } else {
        println!(
            "{} is back to the original in {}.",
            report.file_name, report.game
        );
        for line in kept_lines(&report.kept) {
            println!("{line}");
        }
    }
    Ok(OK)
}

fn storage(args: &Args, json: bool) -> Result<i32, Failure> {
    args.known(&[])?;
    args.need(0, "storage")?;
    let session = new_session();
    let list = session.storage_list();
    if json {
        print_json(&list);
    } else if list.is_empty() {
        println!("Nothing is stored.");
    } else {
        for e in &list {
            println!("{:>10}  {}  {}", e.size, e.group, e.label);
            if let Some(n) = &e.note {
                println!("            {n}");
            }
        }
    }
    Ok(OK)
}

fn update_check(args: &Args, json: bool) -> Result<i32, Failure> {
    args.known(&[])?;
    args.need(0, "update-check")?;
    let info = new_session().app_update_check();
    if json {
        print_json(&info);
    } else if info.update_available {
        println!(
            "Version {} is available{} (you have {}). {}",
            info.latest_version.as_deref().unwrap_or("?"),
            if info.latest_is_testing {
                " (testing build, not recommended)"
            } else {
                ""
            },
            info.current_version,
            info.releases_url
        );
    } else if info.latest_version.is_some() {
        println!("You have the latest version ({}).", info.current_version);
    } else {
        println!("Could not check. You have {}.", info.current_version);
    }
    Ok(OK)
}

fn uninstall_app(args: &Args, json: bool) -> Result<i32, Failure> {
    use upscaler_core::desktop::{
        RemoveOptions, backups_needed_message, games_needing_backups, plan_app_traces,
        uninstall_app_traces,
    };
    args.known(&["all"])?;
    args.need(0, "uninstall-app [--yes] [--all]")?;
    let entry_only = RemoveOptions::default();
    let data: Vec<_> = plan_app_traces(&RemoveOptions::everything())
        .into_iter()
        .filter(|t| !plan_app_traces(&entry_only).contains(t))
        .collect();
    // Checked before anything is deleted, so nothing is half done.
    let needed = games_needing_backups(&upscaler_core::paths::root());
    if args.has("all") && !needed.is_empty() {
        return Err(Failure::Session(SessionError::Message(format!(
            "Nothing was removed. {}",
            backups_needed_message(&needed)
        ))));
    }
    // Data is deleted only when asked for: --all, or a yes to the question (never by --yes).
    let delete_data = if args.has("all") {
        true
    } else if data.is_empty() || json || args.has("yes") {
        false
    } else {
        println!("The Manager also keeps data on disk:");
        for t in &data {
            println!("  {:?}: {} ({} bytes)", t.kind, t.path.display(), t.bytes);
        }
        if !needed.is_empty() {
            println!("{}", backups_needed_message(&needed));
        }
        ask(if needed.is_empty() {
            "Delete that data too?"
        } else {
            "Delete the rest of that data?"
        })
    };
    let mut options = if delete_data {
        RemoveOptions::everything()
    } else {
        entry_only
    };
    options.backups &= needed.is_empty();
    if !confirm("Remove the menu entry and icons?", args) {
        return Err(Failure::Declined);
    }
    let report = uninstall_app_traces(&options);
    if json && !report.failed.is_empty() {
        print_failed_json(&report, report.failed.join(" "));
    } else if json {
        print_json(&report);
    } else {
        for t in &report.removed {
            println!("Removed {}", t.path.display());
        }
        for f in &report.failed {
            println!("{f}");
        }
        println!("Games keep their changes: run 'remove' for each game first to restore them.");
        println!("Delete the program file itself to finish.");
    }
    Ok(if report.failed.is_empty() { OK } else { FAILED })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removal_names_the_newer_files_it_left_and_an_undo_where_copies_went() {
        let report = RemoveReport {
            kept_newer: vec!["libxess.dll".into()],
            ..Default::default()
        };
        assert_eq!(
            removal_lines(&report),
            ["Changed since the install and left as it is: libxess.dll"]
        );
        assert_eq!(
            kept_lines(&["/kept/a.dll".into()]),
            ["The file there had changed since. A copy is at /kept/a.dll"]
        );
    }

    const RELEASES: Releases = Releases {
        stable: Some("0.9.5"),
        beta: None,
        nightly: None,
    };

    fn game(installed: Option<&str>) -> GameSummary {
        GameSummary {
            id: "test:a".into(),
            name: "A".into(),
            platform: "Steam".into(),
            install_path: "/nowhere".into(),
            app_id: "1".into(),
            optiscaler_installed: installed.is_some(),
            optiscaler_version: installed.map(str::to_string),
            dlss_version: None,
            dlss_frame_gen_version: None,
            fsr_version: None,
            xess_version: None,
            anti_cheat: None,
            has_upscaler: true,
            launchable: true,
        }
    }

    fn ask(
        flags: &[&str],
        cfg: &AppConfiguration,
        game: &GameSummary,
    ) -> Result<(InstallRequest, InstallRecipe), Failure> {
        let flags: Vec<String> = flags.iter().map(|s| s.to_string()).collect();
        let args = Args::parse(
            &flags,
            &["version", "upscaler", "fsr4-source", "omni-build"],
        )
        .expect("options");
        build_request(&args, cfg, &Options::basic(None), RELEASES, game)
    }

    fn with_recipe(recipe: InstallRecipe) -> AppConfiguration {
        AppConfiguration {
            recipes: vec![recipe],
            ..Default::default()
        }
    }

    #[test]
    fn install_uses_the_recipe_and_options_override_it() {
        let cfg = with_recipe(InstallRecipe {
            name: "Mine".into(),
            opti_scaler_version: Some("0.9.3".into()),
            upscaler: Some("xess".into()),
            ..Default::default()
        });
        let Ok((r, keep)) = ask(&[], &cfg, &game(None)) else {
            panic!("a request")
        };
        assert_eq!(r.version.as_deref(), Some("0.9.3"));
        assert_eq!(r.upscaler, "xess");
        assert_eq!(keep.upscaler.as_deref(), Some("xess"));
        let Ok((r, keep)) = ask(
            &["--version", "0.9.5", "--upscaler", "ffx"],
            &cfg,
            &game(None),
        ) else {
            panic!("a request")
        };
        assert_eq!(r.version.as_deref(), Some("0.9.5"));
        assert_eq!(r.upscaler, "ffx");
        // The newest stable is followed, not kept.
        assert_eq!(keep.opti_scaler_version, None);
    }

    #[test]
    fn install_keeps_what_was_installed_and_refuses_what_is_gone() {
        let mut cfg = with_recipe(InstallRecipe {
            name: "Mine".into(),
            fsr4_source: Some("driver:9.9".into()),
            ..Default::default()
        });
        assert!(matches!(
            ask(&[], &cfg, &game(None)),
            Err(Failure::Failed(_))
        ));
        assert!(ask(&["--fsr4-source", "default"], &cfg, &game(None)).is_ok());
        cfg.last_installs.insert(
            "test:a".into(),
            InstallRecipe {
                upscaler: Some("fsr22".into()),
                ..Default::default()
            },
        );
        let Ok((r, _)) = ask(&[], &cfg, &game(Some("0.9.4"))) else {
            panic!("a request")
        };
        assert_eq!(r.upscaler, "fsr22");
        assert_eq!(r.version.as_deref(), Some("0.9.5"));
    }
}
