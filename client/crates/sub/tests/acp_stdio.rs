//! `sub-next acp` as an editor starts it, before any server is set.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

#[test]
fn acp_initialize_without_token_offers_sign_in() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("config.toml");
    let mut child = Command::new(env!("CARGO_BIN_EXE_sub-next"))
        .args(["acp", "claude", "--config"])
        .arg(&config)
        .env("HOME", home.path())
        .env_remove("SUB2AGENT_TOKEN")
        .env_remove("SUB2AGENT_SERVER")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut ask = |line: &str| -> serde_json::Value {
        writeln!(stdin, "{line}").unwrap();
        let mut answer = String::new();
        stdout.read_line(&mut answer).unwrap();
        serde_json::from_str(&answer).unwrap()
    };
    let init = ask(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{"auth":{"terminal":true}}}}"#,
    );
    let method = &init["result"]["authMethods"][0];
    assert_eq!(method["id"], "sub2agent-login", "{init}");
    assert_eq!(method["type"], "terminal", "{init}");
    assert_eq!(method["args"][0], "--login", "{init}");
    let new = ask(r#"{"jsonrpc":"2.0","id":2,"method":"session/new","params":{}}"#);
    assert_eq!(new["error"]["code"], -32000, "{new}");
    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success());
    assert!(!config.exists(), "sub acp wrote a config");
}
