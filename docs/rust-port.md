# Rust port: working rules

The C# app (src/, tests/) stays the shipping app until the Rust app reaches parity.
The Rust workspace lives at the repo root: `crates/upscaler-core` (logic, no UI) and
`crates/upscaler-manager` (the Slint app, later).

## Rules for every module

1. **Port behaviour, not syntax.** Read the C# file(s) you own and their tests in
   tests/UpscalerManager.Core.Tests. Keep every rule, guard and edge case. Write idiomatic
   Rust: enums for closed sets, `Result` with `thiserror` errors, no `unwrap()` outside tests.
2. **Same files on disk.** Existing users upgrade in place. config.json, install manifests,
   swap manifests, backups, caches and the data directory layout must be read and written
   in exactly the same format and location as the C# app (field names, casing, enum
   spellings, date formats). Add a test that loads a JSON sample written the C# way.
3. **Port the tests.** Every C# test for your files gets a Rust equivalent (unit tests in the
   module or `crates/upscaler-core/tests/`). Use `tempfile` for disk tests.
4. **Linux first, Windows kept.** Windows-only code goes behind `#[cfg(windows)]`; it must
   still compile in principle, but Linux is what gets built and tested here.
5. **Small dependency footprint.** Prefer std. Ask in your report before adding anything
   heavy. Never add a dependency that needs OpenSSL (use rustls if HTTP is needed).
6. **Stay in your lane.** Only create or edit the files your task lists, plus one
   `pub mod name;` line in `crates/upscaler-core/src/lib.rs` and dependency lines in
   `crates/upscaler-core/Cargo.toml`. If you need something another module owns, write the
   smallest private stand-in and say so in your report.
7. **Logging:** `crate::log!("[Tag] ...")`, same tags as the C# `Log.Write` calls.
8. **Before you finish:** `cargo fmt`, `cargo clippy --all-targets -- -D warnings`,
   `cargo test` all clean. Commit on your branch with a clear message. Do not push.
9. **Header** on each new file:
   `// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.`
   then a `//!` doc line naming the C# files the module replaces.
10. User-facing strings: plain and short, as in the current C# UI.

## Report back

What you ported (C# file -> Rust module), tests ported and passing, anything left out or
stubbed, deviations from the C# behaviour and why, and dependencies added.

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

The core must work without the UI, so a command-line tool and an optional MCP server can be
added later as thin layers. Core operations take plain inputs, report progress through a
callback, return structured results (serde-serializable), and never assume a window.
