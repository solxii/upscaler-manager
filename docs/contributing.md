# Contributing

The app is a Cargo workspace of three crates and one C++ DLL.
[SPEC.md](SPEC.md) says what the app does, what is in scope and how it is built. Read
[ACCESSIBILITY.md](ACCESSIBILITY.md) before you change the interface.

The app was first C# with Avalonia. The Rust rewrite reads and writes the same files, so
existing users upgrade in place. Module docs still name the C# files they replaced; the
C# source is in the git history.

## Rules

1. **Same files on disk.** config.json, install and swap manifests, backups, caches and the
   data folder keep their format and location (field names, casing, enum spellings, date
   formats). A change of format needs a migration and a test that loads the old one.
2. **Idiomatic Rust.** Enums for closed sets, `Result` with `thiserror` errors, no
   `unwrap()` outside tests.
3. **Tests for every rule** that touches a user's files. Use `tempfile` for disk tests.
4. **Linux first, Windows kept.** Windows-only code goes behind `#[cfg(windows)]` and must
   compile; CI builds Linux, Windows and macOS.
5. **Few dependencies.** Prefer std. A new one needs a written reason in
   [dependencies.md](dependencies.md) (a test checks). Never add one that needs OpenSSL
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
12. **Documents change with the code,** in the same pull request: [SPEC.md](SPEC.md) for
    behaviour and files, [ACCESSIBILITY.md](ACCESSIBILITY.md) for controls, the
    [README](../README.md) for what users see. They describe the app as it is; plans go in
    issues.

## SOLXII principles (https://solxii.github.io/principles.html)

These apply to every module and override convenience:

- **Small:** a written scope, and no feature outside it. No installer. Near-zero CPU when
  idle: no busy polling, no timers that redraw an unchanged window.
- **Long-lasting:** settings stay in plain, readable files. An update never drops them.
  Anyone can build from source.
- **Private:** no telemetry, analytics or accounts. Every host the app can contact is in
  `net/connections.rs`, shown in Settings under Network, and listed in
  [network.md](network.md) and the README. Add or change all of them together.
- **The user stays in charge:** a manual choice wins over automation. Updates are offered,
  never forced. Automatic behaviour has a switch.
- **Honest:** known limits are written down. No nagging, no fake urgency. Donations unlock
  nothing. Release notes list every change a user can notice, removals included.
- **For everyone:** keyboard, controller and screen reader (give every control a role and a
  label), no information by colour alone, plain language, fine on old and slow machines.
- **Open:** GPL-3.0-or-later.

## Releases

A push to `main` with `[release]` in the commit message publishes `v<Cargo version>`. Its
text is `docs/release-notes/<version>.md`, written with the changes: user's view, grouped,
removals included. Without it the workflow fails in its first job. A push to a `claude/` or
`feature/` branch with `[testing]` in the message publishes a Linux x64 pre-release and
needs no notes. CI runs on Linux, Windows and macOS for pushes to `main` and pull requests
to it.

Before a release:

- [ ] What is new is within the scope in [SPEC.md](SPEC.md).
- [ ] No new dependency without its reason.
- [ ] Old settings, records and backups still load, or are migrated.
- [ ] No new connection, or it is listed everywhere above.
- [ ] No telemetry, tracking or account crept in.
- [ ] [ACCESSIBILITY.md](ACCESSIBILITY.md) says what was checked and what was not.
- [ ] README, `docs/` and the release notes are up to date, limits included.
- [ ] `LICENSE` and `THIRD-PARTY-NOTICES.txt` are present and correct.
- [ ] It builds from a clean checkout.

## Headless use

The core must work without the UI: the command line and the MCP server are thin layers
over it. Core operations take plain inputs, report progress through a
callback, return structured results (serde-serializable), and never assume a window.
