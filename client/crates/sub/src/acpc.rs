//! Launch an optional external acpc using this executable as its ACP adapter.
//! The private config is per invocation. Leave the user's ACPC_HOME alone so
//! existing history remains available.

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};
use serde_json::json;
use sub_wire::{config, proto};

#[derive(clap::Args)]
pub struct Args {
    /// Cloud agent to select (defaults to the configured agent)
    agent: Option<String>,
    /// Path to the sub client config.toml
    #[arg(long)]
    config: Option<PathBuf>,
    /// Override the server address
    #[arg(long)]
    server: Option<String>,
    /// Override the API key (prefer SUB2AGENT_TOKEN)
    #[arg(long)]
    token: Option<String>,
    /// Set a model for the selected agent only
    #[arg(long)]
    model: Option<String>,
    /// Working directory for acpc
    #[arg(long)]
    cwd: Option<PathBuf>,
    /// External executable (default: SUB2AGENT_ACPC, next to sub, then PATH)
    #[arg(long)]
    acpc: Option<PathBuf>,
    /// Arguments for acpc, e.g. -- resume --last
    #[arg(last = true, value_name = "ACPC_ARGS")]
    extra: Vec<OsString>,
}

pub fn run(args: Args) -> anyhow::Result<()> {
    let path = std::path::absolute(crate::local::config_path(args.config)?)?;
    // Apply CLI and environment overrides together so a server override
    // cannot send the previous server's saved key to a different endpoint.
    let server = args.server.filter(|s| !s.is_empty());
    let token = args.token.filter(|s| !s.is_empty());
    let cfg = config::load_client_with(&path, |name| {
        match name {
            "SUB2AGENT_SERVER" => server.as_ref(),
            "SUB2AGENT_TOKEN" => token.as_ref(),
            _ => None,
        }
        .map(OsString::from)
        .or_else(|| std::env::var_os(name))
    })?;
    let agent = args.agent.as_deref().unwrap_or(&cfg.default_agent);
    let agent = if agent.is_empty() { "claude" } else { agent };
    let agent = agent.strip_prefix("cloud:").unwrap_or(agent);
    let model = args.model.as_deref().unwrap_or_default();
    if let Err(e) = proto::valid_agent_name(agent) {
        usage(e);
    }
    if !model.is_empty()
        && let Err(e) = proto::valid_model(model)
    {
        usage(e);
    }
    for arg in &args.extra {
        let word = arg.to_string_lossy();
        match word.split('=').next() {
            Some("--yolo") => usage("automatic permission approval is unsupported"),
            Some("--token") => usage("set SUB2AGENT_TOKEN instead of passing a token to acpc"),
            _ => {}
        }
    }
    // A nested invocation of sub acp loads this file again. Pass overrides
    // only through the child environment, never the generated config or argv.
    sub_remote::check_configured(&cfg, Some(&path))?;
    sub_remote::session_url(&cfg.server)?;

    let exe = std::env::current_exe()?;
    let mut command = Command::new(binary(args.acpc, &exe)?);
    if let Some(server) = server {
        command.env("SUB2AGENT_SERVER", server);
    }
    if let Some(token) = token {
        command.env("SUB2AGENT_TOKEN", token);
    }
    if let Some(cwd) = args.cwd {
        command.arg("-C").arg(cwd);
    }
    let dir = write_config(&exe, agent, model, &path)?;
    let status = command
        .env("ACPC_CONFIG", dir.path().join("config.toml"))
        .args(args.extra)
        .status()
        .context("could not start acpc")?;
    // process::exit does not run destructors.
    dir.close().context("removing the temporary acpc config")?;
    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
    Ok(())
}

fn usage(message: impl std::fmt::Display) -> ! {
    eprintln!("{} acpc: {message}", crate::cloud::prog());
    std::process::exit(2)
}

fn binary(explicit: Option<PathBuf>, exe: &Path) -> anyhow::Result<PathBuf> {
    let override_path = || {
        std::env::var_os("SUB2AGENT_ACPC")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
    };
    if let Some(path) = explicit.or_else(override_path) {
        // Accept an explicit ./acpc, but do not search relative PATH entries.
        if path.components().count() > 1 {
            return Ok(std::path::absolute(path)?);
        }
        return path
            .to_str()
            .and_then(sub_host::look::look_path)
            .context("the specified acpc program was not found on PATH");
    }
    let sibling = exe.with_file_name(format!("acpc{}", std::env::consts::EXE_SUFFIX));
    if sibling.is_file() {
        return Ok(sibling);
    }
    if let Some(path) = sub_host::look::look_path("acpc") {
        return Ok(path);
    }
    bail!("acpc is optional. Install it next to sub or on PATH, or set SUB2AGENT_ACPC to its path")
}

fn write_config(
    exe: &Path,
    agent: &str,
    model: &str,
    config: &Path,
) -> anyhow::Result<tempfile::TempDir> {
    let exe = exe.to_str().context("sub executable path is not UTF-8")?;
    let config = config.to_str().context("config path is not UTF-8")?;
    let mut names = vec!["claude", "codex"];
    if !names.contains(&agent) {
        names.insert(0, agent);
    }
    let entries = names
        .into_iter()
        .map(|name| {
            let mut args = vec!["acp", name, "--config", config];
            if name == agent && !model.is_empty() {
                args.extend(["--model", model]);
            }
            json!({
                "slug": format!("sub-{name}"),
                "name": format!("sub2agent {name}"),
                "command": exe,
                "args": args,
            })
        })
        .collect::<Vec<_>>();
    let text = toml::to_string(&json!({"agent": format!("sub-{agent}"), "agents": entries}))?;

    let mut dir = tempfile::Builder::new();
    dir.prefix("sub-acpc-");
    let mut file = OpenOptions::new();
    file.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        dir.permissions(std::fs::Permissions::from_mode(0o700));
        file.mode(0o600);
    }
    let dir = dir.tempdir()?;
    file.open(dir.path().join("config.toml"))?
        .write_all(text.as_bytes())?;
    Ok(dir)
}
