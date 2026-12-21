//! Words that are our own commands never reach the native agent path.
#![cfg(unix)]

use std::process::Command;

#[test]
fn own_commands_are_not_taken_for_agent_names() {
    let home = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error}"));
    let output = Command::new(env!("CARGO_BIN_EXE_sub-next"))
        .args(["host", "status"])
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("XDG_RUNTIME_DIR", home.path().join("run"))
        .env("XDG_STATE_HOME", home.path().join("state"))
        .output()
        .unwrap_or_else(|error| panic!("run sub-next: {error}"));
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(text.contains("no Local Host is running"), "{text}");
}

/// npm-smoke failed on the Rust binary: `sub --version` through the npm
/// launcher printed clap's `sub-next 0.0.0`, not Go's `sub <version>`.
#[test]
fn version_names_the_launcher_command_and_the_build_version() {
    let want = option_env!("SUB2AGENT_VERSION").unwrap_or("dev");
    for arg in ["--version", "-v", "-V", "version"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sub-next"))
            .arg(arg)
            .env("SUB2AGENT_PROG", "sub")
            .output()
            .unwrap_or_else(|error| panic!("run sub-next: {error}"));
        let text = String::from_utf8_lossy(&output.stdout);
        assert_eq!(text, format!("sub {want}\n"), "{arg}");
        assert!(output.status.success(), "{arg}");
    }
}
