//! The `sub` command line, installed as `sub-next` until it replaces the Go client.

mod local;

use std::path::PathBuf;

use clap::{CommandFactory, Parser, Subcommand};

#[derive(Parser)]
#[command(name = "sub-next", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    // Also, outside clap: `sub-next [pty] <agent> [flags]`, the vendor's own
    // terminal program run on the server.
    /// Open the terminal interface on any ACP agent: `sub-next run -- <command>`
    Run {
        #[arg(last = true, required = true)]
        agent: Vec<String>,
    },
    /// Serve ACP on stdio through the Local Host: `sub-next acp local:claude`
    Acp {
        agent: String,
        /// Path to config.toml
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Run the Local Host here, or `status` / `stop` it
    Host {
        op: Option<String>,
        /// Path to config.toml
        #[arg(long)]
        config: Option<PathBuf>,
        /// Exit after 60s with no client and no session
        #[arg(long)]
        auto: bool,
        /// Serve in this process (the default)
        #[arg(long)]
        foreground: bool,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // `sub <agent>` and `sub pty <agent>`: the vendor's own terminal program,
    // run on the server, with Go's flags. Any word that is not one of our
    // commands names an agent.
    let mut args: Vec<_> = std::env::args_os().collect();
    let first = args.get(1).and_then(|a| a.to_str()).unwrap_or("-h");
    let ours = Cli::command()
        .get_subcommands()
        .any(|command| command.get_name() == first);
    let native = !ours && !matches!(first, "help" | "-h" | "--help" | "-V" | "--version");
    if native {
        let prog = sub_pty::cli::prog_name(args.first());
        let rest = args.split_off(if first == "pty" { 2 } else { 1 });
        std::process::exit(sub_pty::cli::main(&prog, rest).await);
    }
    let agent = match Cli::parse().command {
        Command::Run { agent } => agent,
        Command::Acp { agent, config } => return run_acp(config, &agent).await,
        Command::Host {
            op, config, auto, ..
        } => return run_host(config, op.unwrap_or_default(), auto).await,
    };
    let mut words = agent.into_iter();
    let command = acp_client::AgentCommand {
        command: words.next().unwrap_or_default(),
        args: words.collect(),
        env: Vec::new(),
        env_remove: Vec::new(),
        cwd: None,
    };
    sub_tui::run(command, std::env::current_dir()?).await
}

async fn run_acp(config: Option<PathBuf>, agent: &str) -> anyhow::Result<()> {
    if !agent.starts_with("local:") {
        anyhow::bail!("{agent}: only local:<agent> runs here yet");
    }
    let config = local::config_path(config)?;
    let agent = agent.to_string();
    tokio::task::spawn_blocking(move || local::acp(&config, &agent)).await?
}

async fn run_host(config: Option<PathBuf>, op: String, auto: bool) -> anyhow::Result<()> {
    let config = local::config_path(config)?;
    let stop = sub_host::serve::Stop::new();
    let signals = {
        let stop = stop.clone();
        tokio::spawn(async move {
            local::interrupted().await;
            stop.stop();
        })
    };
    let result = tokio::task::spawn_blocking(move || local::host(&config, &op, auto, &stop)).await;
    signals.abort();
    result?
}
