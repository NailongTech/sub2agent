//! The `sub` command line, installed as `sub-next` until it replaces the Go client.

use clap::{Parser, Subcommand};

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
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // `sub <agent>` and `sub pty <agent>`: the vendor's own terminal program,
    // run on the server, with Go's flags.
    let mut args: Vec<_> = std::env::args_os().collect();
    let first = args.get(1).and_then(|a| a.to_str()).unwrap_or("-h");
    let native = !matches!(first, "run" | "help" | "-h" | "--help" | "-V" | "--version");
    if native {
        let prog = sub_pty::cli::prog_name(args.first());
        let rest = args.split_off(if first == "pty" { 2 } else { 1 });
        std::process::exit(sub_pty::cli::main(&prog, rest).await);
    }
    let Command::Run { agent } = Cli::parse().command;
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
