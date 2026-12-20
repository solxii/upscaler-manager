// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Spawns the real binary and talks MCP to it over stdio. Uses a temporary HOME so no real
//! data is read, and needs no network.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn exchange(args: &[&str]) -> (Vec<String>, String) {
    exchange_calling(args, &[]).0
}

/// Initializes, lists tools, then calls each `(tool, arguments)` and returns the replies.
fn exchange_calling(
    args: &[&str],
    calls: &[(&str, serde_json::Value)],
) -> ((Vec<String>, String), Vec<serde_json::Value>) {
    let home = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_upscaler-mcp"))
        .args(args)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env("XDG_CACHE_HOME", home.path().join("cache"))
        .env_remove("HTTPS_PROXY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut send = |v: serde_json::Value| {
        writeln!(stdin, "{v}").unwrap();
        stdin.flush().unwrap();
    };
    let mut read_id = |id: i64| -> serde_json::Value {
        loop {
            let mut line = String::new();
            assert!(out.read_line(&mut line).unwrap() > 0, "server closed");
            let v: serde_json::Value = serde_json::from_str(&line).unwrap();
            if v["id"] == id {
                return v;
            }
        }
    };
    send(
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},
        "clientInfo":{"name":"test","version":"0"}}}),
    );
    let init = read_id(1);
    let instructions = init["result"]["instructions"].as_str().unwrap().to_string();
    send(serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    send(serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
    let list = read_id(2);
    let mut names: Vec<String> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    names.sort();
    let mut replies = Vec::new();
    for (i, (tool, arguments)) in calls.iter().enumerate() {
        let id = 10 + i as i64;
        send(
            serde_json::json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":tool,"arguments":arguments}}),
        );
        replies.push(read_id(id));
    }
    drop(stdin);
    let _ = child.wait();
    ((names, instructions), replies)
}

#[test]
fn read_only_by_default() {
    let (names, instructions) = exchange(&[]);
    assert_eq!(names, upscaler_mcp::READ_TOOLS);
    assert!(instructions.contains("read-only"));
}

#[test]
fn allow_changes_adds_write_tools() {
    let (names, _) = exchange(&["--allow-changes"]);
    for t in upscaler_mcp::READ_TOOLS
        .iter()
        .chain(upscaler_mcp::WRITE_TOOLS)
    {
        assert!(names.contains(&t.to_string()), "missing {t}");
    }
    assert_eq!(
        names.len(),
        upscaler_mcp::READ_TOOLS.len() + upscaler_mcp::WRITE_TOOLS.len()
    );
}

#[test]
fn unknown_flag_is_refused() {
    let out = Command::new(env!("CARGO_BIN_EXE_upscaler-mcp"))
        .arg("--port=1")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn tools_answer_with_an_empty_library() {
    let (_, replies) = exchange_calling(
        &[],
        &[
            ("list_games", serde_json::json!({})),
            ("game_info", serde_json::json!({"game": "nothing"})),
            ("network_connections", serde_json::json!({})),
        ],
    );
    assert_eq!(replies[0]["result"]["content"][0]["text"], "0 game(s).");
    assert_eq!(replies[1]["result"]["isError"], true);
    let net = replies[2]["result"]["content"][1]["text"].as_str().unwrap();
    assert!(net.contains("api.github.com"));
}
