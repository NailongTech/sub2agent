//! The commands that talk to a sub2agent server, as the Go `sub` has them.

use std::path::PathBuf;
use std::sync::Arc;

use clap::Args;
use sub_wire::Secret;
use sub_wire::config::{self, ClientConfig};

/// `sub acp [agent]`: what an editor starts as its agent command.
#[derive(Args)]
pub struct AcpArgs {
    /// claude, codex or another agent the server offers
    agent: Option<String>,
    /// Path to config.toml
    #[arg(long)]
    config: Option<PathBuf>,
    /// Override the server address
    #[arg(long)]
    server: Option<String>,
    /// Override the API key (or set SUB2AGENT_TOKEN)
    #[arg(long)]
    token: Option<String>,
    /// Model override
    #[arg(long)]
    model: Option<String>,
    /// Local workspace directory (default: current dir)
    #[arg(long)]
    cwd: Option<PathBuf>,
    /// Sign in to sub2agent interactively (run by an ACP client's terminal sign-in)
    #[arg(long)]
    login: bool,
}

fn fail(command: &str, error: impl std::fmt::Display) -> ! {
    eprintln!("sub-next {command}: {error}");
    std::process::exit(1)
}

fn config_path(given: Option<PathBuf>) -> PathBuf {
    match given {
        Some(path) => path,
        None => config::default_client_path().unwrap_or_else(|e| fail("config", e)),
    }
}

/// Serves ACP on stdio; stdout carries only protocol messages. Never
/// returns: stdin may still be read on a blocking thread.
pub async fn acp(args: AcpArgs) -> ! {
    let path = config_path(args.config);
    if args.login {
        fail(
            "acp",
            "--login is not in this build yet; use `sub acp --login`",
        );
    }
    let agent = args.agent.unwrap_or_default();
    if agent.starts_with("local:") {
        fail(
            "acp",
            "local agents are not in this build yet; use `sub acp local:...`",
        );
    }
    let (server, token) = (args.server, args.token);
    let load = {
        let path = path.clone();
        move || -> Result<ClientConfig, String> {
            let mut config = config::load_client(&path).map_err(|e| e.to_string())?;
            if let Some(server) = &server {
                config.server = server.clone();
            }
            if let Some(token) = &token {
                config.token = Secret::new(token.clone());
            }
            Ok(config)
        }
    };
    let config = load().unwrap_or_else(|e| fail("acp", e));
    let cwd = match args.cwd {
        Some(dir) => std::path::absolute(dir),
        None => std::env::current_dir(),
    }
    .unwrap_or_else(|e| fail("acp", e));
    let options = sub_remote::acp::AcpOptions {
        agent,
        model: args.model.unwrap_or_default(),
        cwd,
        home: std::env::home_dir(),
        config_path: Some(path),
        network: sub_remote::Network::from_env(),
        reload: Arc::new(load),
        log: Arc::new(|line| eprintln!("{line}")),
        version: env!("CARGO_PKG_VERSION").into(),
    };
    let served =
        sub_remote::acp::serve(config, options, tokio::io::stdin(), tokio::io::stdout()).await;
    match served {
        Ok(()) => std::process::exit(0),
        Err(e) => fail("acp", e),
    }
}
