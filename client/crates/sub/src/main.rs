//! The `sub` command line, installed as `sub-next` until it replaces the Go client.

mod cloud;
mod local;
mod prompt;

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
    /// Serve ACP on stdio for an editor: a cloud agent, or local:<agent> through the Local Host
    Acp(cloud::AcpArgs),
    /// Point the client at a server with a key
    Init(cloud::InitArgs),
    /// Portal password to transcript key: sync sessions with the server, encrypted
    Login(cloud::LoginArgs),
    /// Upload this project's local sessions
    Sync(cloud::SyncArgs),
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
        Command::Acp(args) => cloud::acp(args).await,
        Command::Init(args) => cloud::init(args),
        Command::Login(args) => cloud::login(args).await,
        Command::Sync(args) => cloud::sync(args).await,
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
