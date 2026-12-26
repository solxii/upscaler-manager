// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! docs/dependencies.md names every direct dependency of every crate, and nothing else.

use std::collections::BTreeSet;
use std::path::PathBuf;

const CRATES: [(&str, &str); 3] = [
    ("upscaler-core", "core"),
    ("upscaler-manager", "app"),
    ("upscaler-mcp", "mcp"),
];

fn repo(path: &str) -> String {
    let full = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// `(name, "core" | "core (dev)" | ...)` for every entry of every dependency section.
fn declared() -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    for (folder, short) in CRATES {
        let manifest = repo(&format!("crates/{folder}/Cargo.toml"));
        let mut user = None;
        // Brackets still open: a feature list may run over several lines.
        let mut open = 0i32;
        for line in manifest.lines().map(str::trim) {
            if line.starts_with('#') {
                continue;
            }
            if open == 0 && line.starts_with('[') {
                let section = line.trim_matches(['[', ']']);
                user = if section.ends_with("dev-dependencies") {
                    Some(format!("{short} (dev)"))
                } else if section.ends_with("build-dependencies") {
                    Some(format!("{short} (build)"))
                } else if section.ends_with("dependencies") {
                    Some(short.to_string())
                } else {
                    assert!(
                        !section.contains("dependencies."),
                        "{folder}: write [{section}] as one line, this test reads no other form"
                    );
                    None
                };
                continue;
            }
            if open == 0
                && let Some(user) = &user
                && let Some((key, _)) = line.split_once('=')
            {
                let name = key.trim().split('.').next().unwrap_or_default();
                found.insert((name.to_string(), user.clone()));
            }
            open += line.matches(['[', '{']).count() as i32;
            open -= line.matches([']', '}']).count() as i32;
        }
    }
    found
}

/// The same pairs, from the table's first two columns.
fn documented() -> BTreeSet<(String, String)> {
    repo("docs/dependencies.md")
        .lines()
        .filter(|l| l.starts_with("| `"))
        .flat_map(|line| {
            let mut cells = line.split('|').skip(1).map(str::trim);
            let name = cells.next().unwrap_or_default().trim_matches('`');
            let users = cells.next().unwrap_or_default();
            users
                .split(", ")
                .map(|user| (name.to_string(), user.to_string()))
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn the_table_lists_every_direct_dependency() {
    let (declared, documented) = (declared(), documented());
    let missing: Vec<_> = declared.difference(&documented).collect();
    let stale: Vec<_> = documented.difference(&declared).collect();
    assert!(
        missing.is_empty() && stale.is_empty(),
        "docs/dependencies.md: missing {missing:?}, no longer declared {stale:?}"
    );
}
