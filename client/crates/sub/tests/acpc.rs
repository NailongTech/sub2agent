//! Optional legacy acpc launcher. A real subprocess records exactly what the
//! external program receives. There is no vendor program, key or network.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SUB: &str = env!("CARGO_BIN_EXE_sub-next");
const CONFIG: &str = "odd \"settings\"\\here.toml";

fn fixture() -> (tempfile::TempDir, Command) {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("acpc");
    fs::write(
        &bin,
        r#"#!/bin/sh
set -eu
printf '%s\n' "$ACPC_CONFIG" > config.path
printf '%s\n' "$@" > args
# Hard links let the test inspect the actual mode after the launcher exits.
ln "$ACPC_CONFIG" observed.toml
ls -ld "${ACPC_CONFIG%/*}" > dir.mode
if test "${SUB2AGENT_TOKEN:-}" = "fake-override"; then touch token-override; fi
if test "${SUB2AGENT_SERVER:-}" = "https://127.0.0.1:1"; then touch server-override; fi
exit 7
"#,
    )
    .unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
    let mut cmd = Command::new(SUB);
    cmd.arg("acpc")
        .env("HOME", dir.path())
        .env("TMPDIR", dir.path())
        .env("SUB2AGENT_CONFIG", dir.path().join("config.toml"))
        .env("SUB2AGENT_ACPC", &bin)
        .env_remove("SUB2AGENT_TOKEN")
        .env_remove("SUB2AGENT_SERVER")
        .env_remove("SUB2AGENT_PROG")
        .current_dir(dir.path())
        .stdin(Stdio::null());
    (dir, cmd)
}

fn observed(dir: &Path) -> toml::Table {
    let file = dir.join("observed.toml");
    let text = fs::read_to_string(&file).unwrap();
    assert!(
        !text.contains("fake-") && !text.contains("127.0.0.1:1"),
        "{text}"
    );
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert!(
        fs::read_to_string(dir.join("dir.mode"))
            .unwrap()
            .starts_with("drwx------")
    );
    let path = PathBuf::from(fs::read_to_string(dir.join("config.path")).unwrap().trim());
    assert!(path.is_absolute() && !path.exists());
    assert!(!path.parent().unwrap().exists());
    toml::from_str(&text).unwrap()
}

#[test]
fn acpc_starts_sub_acp_with_private_config_and_propagates_exit_status() {
    let (dir, mut sub) = fixture();
    let config = dir.path().join(CONFIG);
    let original = "token = \"fake-config\"\ndefault_agent = \"codex\"\n";
    fs::write(&config, original).unwrap();
    let output = sub
        .args([
            "--config",
            CONFIG,
            "--model",
            "gpt-5",
            "--cwd",
            "my folder",
            "--server",
            "https://127.0.0.1:1",
            "--token",
            "fake-override",
            "--",
            "resume",
            "--last",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
    assert_eq!(fs::read_to_string(config).unwrap(), original);
    assert_eq!(
        fs::read_to_string(dir.path().join("args")).unwrap(),
        "-C\nmy folder\nresume\n--last\n"
    );
    assert!(dir.path().join("token-override").is_file());
    assert!(dir.path().join("server-override").is_file());
    let cfg = observed(dir.path());
    assert_eq!(cfg["agent"].as_str(), Some("sub-codex"));
    let entries = cfg["agents"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    for (entry, name) in entries.iter().zip(["claude", "codex"]) {
        assert_eq!(entry["slug"].as_str().unwrap(), format!("sub-{name}"));
        let command = Path::new(entry["command"].as_str().unwrap());
        assert_eq!(
            command.canonicalize().unwrap(),
            Path::new(SUB).canonicalize().unwrap()
        );
        let args = entry["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|arg| arg.as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(&args[..3], ["acp", name, "--config"]);
        assert_eq!(
            Path::new(args[3]),
            dir.path().canonicalize().unwrap().join(CONFIG)
        );
        if name == "codex" {
            assert_eq!(&args[4..], ["--model", "gpt-5"]);
        } else {
            assert_eq!(args.len(), 4);
        }
    }
}

#[test]
fn acpc_explicit_binary_and_custom_agent_take_precedence() {
    let (dir, mut sub) = fixture();
    let output = sub
        .env("SUB2AGENT_TOKEN", "fake-env")
        .env("SUB2AGENT_ACPC", dir.path().join("missing"))
        .args(["other-acp", "--acpc", "./acpc", "--", "hello world"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    let cfg = observed(dir.path());
    assert_eq!(cfg["agent"].as_str(), Some("sub-other-acp"));
    assert_eq!(cfg["agents"].as_array().unwrap().len(), 3);
    assert_eq!(
        fs::read_to_string(dir.path().join("args")).unwrap(),
        "hello world\n"
    );
}

#[test]
fn acpc_rejects_unsupported_or_invalid_arguments_before_starting() {
    for args in [
        &["--", "--yolo"][..],
        &["codex", "--", "resume", "--yolo=true"],
        &["--model", "--bad"],
        &["--model", "evil argument"],
        &["../claude"],
        &["cloud:"],
        &["--", "--token=fake-env"],
    ] {
        let (dir, mut sub) = fixture();
        let output = sub
            .env("SUB2AGENT_TOKEN", "fake-env")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(!String::from_utf8_lossy(&output.stderr).contains("fake-env"));
        assert!(!dir.path().join("config.path").exists());
    }
}

#[test]
fn acpc_refuses_without_key_and_keeps_user_settings_untouched() {
    let (dir, mut sub) = fixture();
    let output = sub.output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("not set up yet"),
        "{output:?}"
    );
    assert!(!dir.path().join("config.path").exists());
    assert!(!dir.path().join("config.toml").exists());
}

#[test]
fn acpc_missing_program_leaves_no_temporary_files() {
    let (dir, mut sub) = fixture();
    let output = sub
        .env("SUB2AGENT_TOKEN", "fake-env")
        .env("SUB2AGENT_ACPC", dir.path().join("missing"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(!String::from_utf8_lossy(&output.stderr).contains("fake-env"));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn acpc_will_not_send_a_saved_key_to_a_different_server() {
    for via_flag in [true, false] {
        let (dir, mut sub) = fixture();
        fs::write(
            dir.path().join("config.toml"),
            "server = \"https://127.0.0.1:11\"\ntoken = \"fake-stored\"\n",
        )
        .unwrap();
        if via_flag {
            sub.args(["--server", "https://127.0.0.1:12"]);
        } else {
            sub.env("SUB2AGENT_SERVER", "https://127.0.0.1:12");
        }
        let output = sub.output().unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("SUB2AGENT_TOKEN"),
            "{output:?}"
        );
        assert!(!String::from_utf8_lossy(&output.stderr).contains("fake-stored"));
        assert!(!dir.path().join("config.path").exists());
    }
}
