//! The `sub` command line, installed as `sub-next` until it replaces the Go client.

use std::io::Write;

use clap::{Args, Parser, Subcommand};
use sub_tui::{Ended, Options, Start};

#[derive(Parser)]
#[command(name = "sub-next", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Open the terminal interface on any ACP agent: `sub-next run -- <command>`
    Run(Run),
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
    /// The agent and its arguments
    #[arg(last = true, required = true)]
    agent: Vec<String>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let Command::Run(run) = Cli::parse().command;
    let mut words = run.agent.iter().cloned();
    let agent = acp_client::AgentCommand {
        command: words.next().unwrap_or_default(),
        args: words.collect(),
        env: Vec::new(),
        env_remove: Vec::new(),
        cwd: None,
    };
    let start = match run.resume {
        Some(wanted) => Start::Resume(wanted),
        None if run.r#continue => Start::Continue,
        None => Start::New,
    };
    let options = Options {
        agent,
        cwd: std::env::current_dir()?,
        start,
    };
    if let Some(ended) = sub_tui::run(options).await? {
        farewell(&ended, &run.agent);
    }
    Ok(())
}

/// Says how to come back, on the normal screen.
fn farewell(ended: &Ended, agent: &[String]) {
    // With `=` an id that starts with a dash is still no option.
    let resume = format!("--resume={}", ended.session_id);
    let command: Vec<_> = ["sub-next", "run", &resume, "--"]
        .into_iter()
        .chain(agent.iter().map(String::as_str))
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
