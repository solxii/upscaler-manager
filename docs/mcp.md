# MCP server

`upscaler-mcp` lets an AI assistant that speaks the [Model Context Protocol](https://modelcontextprotocol.io)
look at your games and, only if you allow it, change them. It is a small separate program that
sits next to the app and uses the same code, settings and data folder.

- **Stdio only.** The client starts the program and talks to it over stdin/stdout. It opens no
  network port and accepts no connections.
- **Read-only by default.** Tools that change game files exist only when the program is started
  with `--allow-changes`. This is a command-line flag on purpose, so it is visible in your MCP
  client's config and cannot be switched on from inside a conversation or a settings file.
- **No telemetry, no accounts.** The server sends nothing anywhere. The only connections are the
  app's own, listed in [network.md](network.md) (the `network_connections` tool shows them).

## Setup

Where `upscaler-mcp` is, inside the folder you unpacked:

| System | Path |
| --- | --- |
| Windows | `mcp\upscaler-mcp.exe` |
| Linux, macOS | `upscaler-mcp`, beside the app |

Use its full path below.

On Windows, releases up to 0.37.0 kept `upscaler-mcp.exe` beside the app. Updating moves it
into `mcp`, so an assistant set up before then reports that it cannot start the server:
change the path in its settings to the one in `mcp`. If the old file is still there, it is
the old version and you can delete it.

If an assistant is running the server while you update from 0.37.0 on Windows, the app may
not reopen by itself. Start `UpscalerManager.exe`, then restart the assistant.

### Claude Desktop

Add to `claude_desktop_config.json` (Settings, Developer, Edit config):

```json
{
  "mcpServers": {
    "upscaler-manager": {
      "command": "/path/to/upscaler-mcp"
    }
  }
}
```

To allow changes, add `"args": ["--allow-changes"]`.

### Claude Code

```sh
claude mcp add upscaler-manager -- /path/to/upscaler-mcp
# with changes allowed:
claude mcp add upscaler-manager -- /path/to/upscaler-mcp --allow-changes
```

### Other MCP clients

Run `/path/to/upscaler-mcp [--allow-changes]` as a stdio server. No environment variables are
needed. On Windows use the full path to `mcp\upscaler-mcp.exe`.

## Tools

Naming a game: pass its id (for example `steam:1245620`) or its name. If a name matches several
games, the tool answers with the list of candidates (not an error) and you call again with an id.
Every answer is a one-line summary followed by JSON.

Read-only (always available):

| Tool | What it does |
| --- | --- |
| `list_games` | Games found, with filters (`search`, `only_installed`, `hide_without_upscaler`, `hide_anti_cheat`) |
| `game_info` | Everything known about one game |
| `check_health` | The health check: ok, warn or fail per item. `doctor` is the old name and still works, but is deprecated |
| `list_optiscaler_versions` | Versions that can be installed (`channel`: stable, beta, nightly) |
| `install_preview` | What an install would change, without changing anything |
| `swap_slots` | A game's swappable DLLs and their versions |
| `storage_list` | What the app stores on disk, with sizes |
| `read_optiscaler_ini` | The game's current OptiScaler.ini: main settings in words, plus the text (64 KiB at most) |
| `read_log` | The end of the app log (200 lines by default, 1000 lines and 64 KiB at most) |
| `network_connections` | Every host the app can contact, why, and its switch |
| `app_version` | Version, platform, data folder, and whether changes are allowed |

Only with `--allow-changes` (each one says in its description that it changes game files):

| Tool | What it does | Undo |
| --- | --- | --- |
| `install` | Install OptiScaler into a game | `uninstall` |
| `uninstall` | Remove the install and put the original files back | `install` again |
| `repair` | Roll back an unfinished install, report missing or changed files | `uninstall` |
| `swap_dll` | Replace a DLL with another build, keeping the original | `undo_swap` |
| `undo_swap` | Put back the DLL a swap replaced | `swap_dll` again |
| `scan_games` | Scan the libraries again and refresh the analysis cache | none needed |

Deleting backups, removing stored items and uninstalling the app are not available over MCP in
any mode.

## Good to know

- The first game tool call scans your game libraries, which is read-only for the games but
  keeps the scan's result cache in the app's data folder, as the app does.
- `list_optiscaler_versions` can contact GitHub if the app's settings allow listing releases.
  `install` can download the components it needs; `swap_dll` downloads only when
  `allow_download` is true.
- The server writes to the same app log as the app. `read_log` shows it.
- Known limit: the assistant sees what the tools return, including your game folders and
  library names. Only connect assistants you trust with that.
