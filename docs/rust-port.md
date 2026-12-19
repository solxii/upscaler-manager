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
