# Specification

What Upscaler Manager does and how it is built, for someone about to change it. The
[README](../README.md) is the user's page.

## Scope

The app manages the upscalers of games that are already installed: it puts
[OptiScaler](https://github.com/optiscaler/OptiScaler) in and takes it out, swaps a game's
DLSS, FSR and XeSS DLLs, and offers FSR 4 builds. Every change can be undone.

It belongs if it serves that. It does not belong if it would:

- install, update or launch games beyond starting the one you are setting up;
- get around anti-cheat;
- download or bundle a file its owner does not distribute on its own;
- need an account, or send anything about the user anywhere.

Linux is the main platform. Windows is supported. On macOS the interface runs and managing
games is not a goal.

## Parts

| Part | What it is |
| --- | --- |
| `crates/upscaler-core` | All the logic, no window. `session::Session` is the one API the three front ends call. |
| `crates/upscaler-manager` | The Slint window and the command line (`src/cli.rs`), one binary. |
| `crates/upscaler-mcp` | The MCP server, a separate small binary ([mcp.md](mcp.md)). |
| `native/omniloader` | A C++ DLL that loads several FSR builds ([README](../native/omniloader/README.md)). Embedded in the app when built. |
| `scripts` | `update.sh` and `update.ps1`, shipped in each release archive, and the third-party notices generator. |

Session inputs and results are plain serde types, progress goes through a callback, long
operations take a cancel token, and one game takes one change at a time.

## Behaviour

### Finding games

Launchers are scanned in parallel: Steam everywhere; Epic, GOG, Xbox, EA, Battle.net and
Ubisoft on Windows; Heroic and Lutris wherever they are found. Folders the user adds are
scanned too: each subfolder with an executable is a game. A scan only reads the games, and
makes no network connection. Exclusion rules drop entries that are not games (Proton,
runtimes).

Each game's folder is read for upscaler files, versions (from the PE version resource),
OptiScaler and anti-cheat (Easy Anti-Cheat, BattlEye, Denuvo Anti-Cheat). Results are
cached in `analysis_cache.json` and reused while the folder is unchanged. The GPU is read
from sysfs and `lspci` on Linux and from the registry on Windows.

### Installing OptiScaler

The order is the safety story (`session/install.rs`):

1. Refuse what can be refused without the network, and a game with anti-cheat unless the
   user agreed.
2. Download every file needed.
3. Write to the game as one transaction: any failure puts the folder back.

The preview lists the files and the `OptiScaler.ini` keys before anything is written; the
quick install in the library skips showing it. OptiScaler.dll goes in as `dxgi.dll`. The
ini is edited line by line, and the keys and upscaler names written are those the release's
own ini documents.

An update also removes what the previous release placed and the new one does not. An
install that never finished is undone on repair.

### Backups and removal

Before a file is overwritten, the original is copied to the backup store outside the game
folder and recorded in a manifest. **Remove** deletes what the app created and puts the
originals back. A file that a game update has since replaced is left alone and reported.
A file the app cannot attribute is copied to `Leftovers` rather than deleted
(`install/ownership.rs`). **Check health** lists every check on one game without changing it.

### Swaps

A swap writes every copy of one DLL in the game and keeps each original. It is refused for
a file OptiScaler owns, across FidelityFX generations, and, on Linux, while the game is
running. Builds come from the app's library (harvested from games or imported), other
games, downloaded OptiScaler releases and the DLSS Swapper archive, whose files are checked
against its published hashes. See [swapping.md](swapping.md) and
[fidelityfx.md](fidelityfx.md).

### FSR 4

With OptiScaler, the FSR 4 upscaler can come from the release itself, a DLL the user
imported, the OptiScaler-Extras builds, the shader override builds (not offered on RX 9000
or on an unknown GPU), or several of these behind the omniloader. AMD driver files are
import only. Extras is off for a new install and the shader overrides are off by default;
a saved setting is kept.

Without OptiScaler, FSR 4 is written as a set of FidelityFX files with its own record,
undone as one unit. It has not been run against a real game.
[fidelityfx.md](fidelityfx.md) has the reasoning.

### Recipes

A recipe is a named set of install choices: OptiScaler version or channel, FSR 4 source and
builds, ini profile, upscaler and advanced switches. One is the default; a game can be given
another by name. What was last installed in a game is remembered and reused for update and
repair. A recipe that names something that is not there is refused, not substituted. The
window and the command line build the same request from a recipe.

### Updates

The app asks its own GitHub repository for a newer release at startup and every 6 hours,
unless switched off. Nothing is downloaded until the user asks. On Linux and macOS it
replaces its files and execs the new binary, keeping the process id so Steam does not see
it exit. On Windows `update.ps1` does the work after the app closes. A download is checked
against the size and SHA-256 GitHub records. The Testing channel also offers pre-releases,
built for Linux x64 only.

Component release lists (OptiScaler stable, beta and nightly, fakenvapi, OptiPatcher and
others) are read at most every 15 minutes and cached, so they work offline.

### Controller and input

Controllers are read from evdev on Linux, on their own threads, with no polling. Presses are
dropped while the window is not in front. Every control has a focus id and each screen
describes its rows (`nav.rs`), so controller, keyboard and mouse share one focus model.

### Command line and MCP

The command line runs the same operations headless, with `--json` and stable exit codes
(`UpscalerManager --help`). The MCP server is stdio only and read-only unless started with
`--allow-changes`.

## Design decisions

- **The core has no window.** The command line and MCP server stay thin, and the rules that
  touch user files are tested without a display.
- **Same files on disk as the earlier C# app.** Users upgrade in place. A format change needs
  a migration and a test that loads the old file.
- **Backups outside the game folder.** A launcher's file check removes stray files in the
  game folder, and a reinstall removes the folder.
- **Read binaries, do not trust names.** One FidelityFX filename covers two incompatible
  generations.
- **Connections are data.** `net/connections.rs` is what Settings shows, and a test keeps
  [network.md](network.md) and the README in step with it.
- **No async runtime in the app.** `ureq` with rustls, short-lived worker threads, one thread
  that writes settings in order. Only the MCP server uses tokio.
- **Settings are merged on save**, so two processes do not revert each other. A damaged file
  is renamed and kept.
- **The look** is set out in [DESIGN.md](../DESIGN.md).

## Files

The data folder is `$XDG_CONFIG_HOME/UpscalerManager` or `~/.config/UpscalerManager` on
Linux and macOS, and `%APPDATA%\UpscalerManager` on Windows. A folder under the app's old
name is moved there.

| Path in it | Content |
| --- | --- |
| `config.json` | Settings and recipes. JSON, PascalCase names; unknown names are ignored, missing ones take defaults. |
| `Profiles/builtin/`, `Profiles/custom/` | OptiScaler.ini profiles, one JSON file each |
| `Backups/<game>/manifest.json` | What an install created and replaced |
| `Backups/<game>/swaps.json`, `fsr4swap.json` | DLL swaps and the FSR 4 set |
| `Backups/<game>/files/` | The original files |
| `Cache/` | Downloads, cover art, imports and the DLL library. Imports and builds taken from games cannot be downloaded again. |
| `*_cache.json`, `versions.json` | Release lists and the analysis cache |
| `Leftovers/<game>/` | Files set aside instead of deleted |
| `Logs/upscaler-manager.log` | Log, rotated at 2 MB, one previous file |

`<game>` is the last two path segments plus 8 hex digits of a SHA-256 of the full path.

On Linux the app also writes a desktop entry and icons under `$XDG_DATA_HOME` (by default
`~/.local/share`). `uninstall-app` removes them.

## Dependencies

[dependencies.md](dependencies.md) lists each direct dependency and why it is there.
