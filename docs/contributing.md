# Contributing

The app is a Cargo workspace:

- `crates/upscaler-core`: all the logic, no UI. Scanning, PE reading, installs, backups,
  swaps, downloads. `Session` is the one API the app, the CLI and the MCP server use.
- `crates/upscaler-manager`: the Slint app and its command line (`src/cli.rs`).
- `crates/upscaler-mcp`: the MCP server ([mcp.md](mcp.md)).
- `native/omniloader`: the C++ omniloader DLL, built with MinGW-w64.

Up to v0.36.0 the app was C# with Avalonia. The Rust rewrite reads and writes the same
files, so existing users upgrade in place. Module docs still name the C# files they
replaced; the C# source is in the git history before v0.37.0.

## Rules

1. **Same files on disk.** config.json, install and swap manifests, backups, caches and the
   data folder keep their format and location (field names, casing, enum spellings, date
   formats). A change of format needs a migration and a test that loads the old one.
2. **Idiomatic Rust.** Enums for closed sets, `Result` with `thiserror` errors, no
   `unwrap()` outside tests.
3. **Tests for every rule** that touches a user's files. Use `tempfile` for disk tests.
4. **Linux first, Windows kept.** Windows-only code goes behind `#[cfg(windows)]` and must
   compile; CI builds Linux, Windows and macOS.
5. **Small dependency footprint.** Prefer std. Never add a dependency that needs OpenSSL
   (HTTP uses ureq with rustls).
6. **Logging:** `crate::log!("[Tag] ...")`.
7. **Before you push:** `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`
   and `cargo test --workspace` all clean.
8. **After a dependency change** run `python3 scripts/third-party-notices.py` and commit
   `THIRD-PARTY-NOTICES.txt`; CI fails when it is out of date.
9. **Header** on each new file:
   `// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.`
10. **UI text** follows the writing rules in [DESIGN.md](../DESIGN.md): plain, short,
   specific.
11. **Never download or bundle** a file its owner does not distribute on its own, such as
    AMD's FSR 4 driver files. Those are bring-your-own.

## SOLXII principles (https://solxii.github.io/principles.html)

These apply to every module and override convenience:

- **Small:** few, well-known dependencies. Near-zero CPU when idle: no busy polling, no
  timers that redraw an unchanged UI. No installer needed. Removing the app leaves nothing
  behind (it can clean up its own desktop entry, data folder and caches on request).
- **Long-lasting:** settings stay in plain, readable files. Updates never drop settings.
  Anyone can rebuild from source with `cargo build`.
- **Private:** no telemetry, analytics or accounts. The app needs the internet to do its
  job (downloading OptiScaler and friends), so network use is normal, but it is never
  hidden: every host the app can contact is listed in `docs/network.md` and shown in the
  app's Settings under "Network" (host, what it's for, when it's used, and its switch if
  it has one). Connections live in the `net` module only, so the list stays complete.
  If your module adds or changes a connection, update both.
- **You stay in charge:** manual choices always win over automation. Update checks and
  installs are offered, never forced. Everything automatic (update check, cover art
  downloads, archive downloads, rescans) has a setting to turn it off.
- **Honest:** known limits go in the docs. No nagging, no fake urgency. Donations never
  unlock anything.
- **For everyone:** usable with keyboard, controller and screen reader (set accessible
  roles and labels on every control), readable, respects the system text size and colour
  scheme, runs well on old and slow hardware. Plain language.
- **Open:** GPL-3.0-or-later.

## Headless use

The core must work without the UI: the command line and the MCP server are thin layers
over it. Core operations take plain inputs, report progress through a
callback, return structured results (serde-serializable), and never assume a window.
