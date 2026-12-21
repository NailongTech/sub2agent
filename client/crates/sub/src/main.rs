//! The `sub` command line, installed as `sub-next` until it replaces the Go client.

mod acpc;
mod agents;
mod cloud;
mod local;
mod print;
mod prompt;

use std::io::Write;
use std::path::PathBuf;

use clap::{Args, CommandFactory, Parser, Subcommand};
use sub_tui::{Ended, Options, Start};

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
    #[command(after_help = PRINT_HELP)]
    Run(Run),
    /// Serve ACP on stdio for an editor: a cloud agent, or local:<agent> through the Local Host
    Acp(cloud::AcpArgs),
    /// Run the optional external acpc client
    Acpc(acpc::Args),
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

#[derive(Args)]
struct Run {
    /// Go on with the newest conversation of this folder
    #[arg(short, long, conflicts_with = "resume")]
    r#continue: bool,
    /// Go on with a conversation, by id or title; without either, choose one
    #[arg(short, long, value_name = "ID")]
    #[allow(clippy::option_option, reason = "what clap wants")]
    resume: Option<Option<String>>,
    /// Send one message, print the reply and exit; piped input is added to it
    #[arg(short, long, value_name = "PROMPT")]
    #[allow(clippy::option_option, reason = "what clap wants")]
    print: Option<Option<String>>,
    /// With -p: how to print
    #[arg(long, value_enum, default_value = "text", requires = "print")]
    output_format: print::Format,
    /// The agent and its arguments
    #[arg(last = true, required = true)]
    agent: Vec<String>,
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
    let run = match Cli::parse().command {
        Command::Run(run) => run,
        Command::Acp(args) => cloud::acp(args).await,
        Command::Acpc(args) => return acpc::run(args),
        Command::Init(args) => cloud::init(args).await,
        Command::Login(args) => cloud::login(args).await,
        Command::Sync(args) => cloud::sync(args).await,
        Command::Host {
            op, config, auto, ..
        } => return run_host(config, op.unwrap_or_default(), auto).await,
    };
    let mut words = run.agent.iter().cloned();
    let agent = acp_client::AgentCommand {
        command: words.next().unwrap_or_default(),
        args: words.collect(),
        env: Vec::new(),
        env_remove: Vec::new(),
        cwd: None,
    };
    if let Some(prompt) = run.print {
        let code = print::run(print::Print {
            managed: false,
            agent,
            cwd: std::env::current_dir()?,
            prompt,
            format: run.output_format,
            resume: run.resume.or(run.r#continue.then_some(None)),
        })
        .await;
        std::process::exit(code);
    }
    let start = match run.resume {
        Some(wanted) => Start::Resume(wanted),
        None if run.r#continue => Start::Continue,
        None => Start::New,
    };
    let options = Options {
        agent,
        cwd: std::env::current_dir()?,
        start,
        agents: local::config_path(None)
            .map(|path| agents::choices(&path))
            .unwrap_or_default(),
    };
    if let Some(ended) = sub_tui::run(options).await? {
        farewell(&ended);
    }
    Ok(())
}

const PRINT_HELP: &str = "\
With -p, nothing asks: a permission request is refused and said so on stderr.
Exit codes with -p:
  0    the agent finished
  1    the agent failed, stopped early or went away
  2    the command line or the input is wrong
  3    the agent needs a login: run without -p and use /login
  4    a permission request was refused
  130  interrupted";

/// Says how to come back, on the normal screen.
fn farewell(ended: &Ended) {
    let agent = std::iter::once(&ended.agent.command).chain(&ended.agent.args);
    // With `=` an id that starts with a dash is still no option.
    let resume = format!("--resume={}", ended.session_id);
    let command: Vec<_> = ["sub-next", "run", &resume, "--"]
        .into_iter()
        .chain(agent.map(String::as_str))
        .map(quoted)
        .collect();
    let title = ended.title.as_deref().unwrap_or("This conversation");
    // The terminal may be gone; `println!` would panic then.
    let _ = writeln!(
        std::io::stdout(),
        "{title}\nResume it with:\n  {}",
        command.join(" ")
    );
}

/// A word as a POSIX shell needs it. Ids come from the agent, so control
/// characters go and nothing in them can run.
fn quoted(word: &str) -> String {
    let word: String = word.chars().filter(|c| !c.is_control()).collect();
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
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
