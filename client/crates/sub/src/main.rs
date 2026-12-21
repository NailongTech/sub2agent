//! The `sub` command line, installed as `sub-next` until it replaces the Go client.

mod cloud;
mod prompt;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "sub-next", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Open the terminal interface on any ACP agent: `sub-next run -- <command>`
    Run {
        #[arg(last = true, required = true)]
        agent: Vec<String>,
    },
    /// Serve ACP on stdio for an editor, with the agent on the server
    Acp(cloud::AcpArgs),
    /// Point the client at a server with a key
    Init(cloud::InitArgs),
    /// Portal password to transcript key: sync sessions with the server, encrypted
    Login(cloud::LoginArgs),
    /// Upload this project's local sessions
    Sync(cloud::SyncArgs),
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let agent = match Cli::parse().command {
        Command::Run { agent } => agent,
        Command::Acp(args) => cloud::acp(args).await,
        Command::Init(args) => cloud::init(args),
        Command::Login(args) => cloud::login(args).await,
        Command::Sync(args) => cloud::sync(args).await,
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
