// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Errors found before any command runs, as a script reading `--json` sees them.

use std::process::Command;

#[test]
fn a_usage_error_with_json_is_json_and_keeps_its_exit_code() {
    for args in [
        &["frobnicate", "--json"][..],
        &["--json", "scan"],
        &["scan", "--json=yes"],
        &["install", "--json", "--version"],
        &["info", "--json"],
        &["scan", "--nonsense", "--json"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_UpscalerManager"))
            .args(args)
            .output()
            .expect("run");
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let value: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{args:?}: {e}: {:?}", out.stdout));
        assert!(
            value["error"].as_str().is_some_and(|m| !m.is_empty()),
            "{args:?}"
        );
    }
}
