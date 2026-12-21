//! `sub-next acp` as an editor starts it, before any server is set.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn adapter(
    home: &std::path::Path,
    config: &std::path::Path,
) -> (std::process::Child, impl FnMut(&str) -> serde_json::Value) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_sub-next"))
        .args(["acp", "claude", "--config"])
        .arg(config)
        .env("HOME", home)
        .env_remove("SUB2AGENT_TOKEN")
        .env_remove("SUB2AGENT_SERVER")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let ask = move |line: &str| -> serde_json::Value {
        writeln!(stdin, "{line}").unwrap();
        let mut answer = String::new();
        stdout.read_line(&mut answer).unwrap();
        serde_json::from_str(&answer).unwrap()
    };
    (child, ask)
}

#[test]
fn acp_initialize_without_token_offers_sign_in() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("config.toml");
    let (mut child, mut ask) = adapter(home.path(), &config);
    let init = ask(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{"auth":{"terminal":true}}}}"#,
    );
    let method = &init["result"]["authMethods"][0];
    assert_eq!(method["id"], "sub2agent-login", "{init}");
    assert_eq!(method["type"], "terminal", "{init}");
    assert_eq!(method["args"][0], "--login", "{init}");
    let new = ask(r#"{"jsonrpc":"2.0","id":2,"method":"session/new","params":{}}"#);
    assert_eq!(new["error"]["code"], -32000, "{new}");
    drop(ask);
    let status = child.wait().unwrap();
    assert!(status.success());
    assert!(!config.exists(), "sub acp wrote a config");
}

#[test]
fn malformed_config_reload_refuses_authentication_instead_of_reusing_stale_keys() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("config.toml");
    std::fs::write(
        &config,
        "server = \"ws://127.0.0.1:1\"\ntoken = \"sub_k_test\"\n",
    )
    .unwrap();
    let (mut child, mut ask) = adapter(home.path(), &config);
    let init = ask(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}}"#,
    );
    assert!(init["result"].is_object(), "{init}");
    std::fs::write(&config, "[policy]\nshell = \"invalid\"\n").unwrap();
    for request in [
        r#"{"jsonrpc":"2.0","id":2,"method":"authenticate","params":{"methodId":"sub2agent-login"}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"session/new","params":{}}"#,
    ] {
        let refused = ask(request);
        assert_eq!(refused["error"]["code"], -32603, "{refused}");
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap()
                .contains("config"),
            "{refused}"
        );
    }
    drop(ask);
    assert!(child.wait().unwrap().success());
}

#[test]
fn pre_login_initialize_reports_the_installed_build_version() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("config.toml");
    let (mut child, mut ask) = adapter(home.path(), &path);
    let init = ask(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}}"#,
    );
    drop(ask);
    assert!(child.wait().unwrap().success());
    assert_eq!(init["result"]["agentInfo"]["version"], sub_host::VERSION);
}
