//! The commands that talk to a sub2agent server, as the Go `sub` has them.

use std::io::{self, IsTerminal as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::Args;
use sub_remote::account::{self, Prompts};
use sub_remote::push::{PushSession, Pusher};
use sub_wire::Secret;
use sub_wire::config::{self, ClientConfig};

use crate::prompt;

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

/// `sub init`: points the client at a server with a key.
#[derive(Args)]
pub struct InitArgs {
    /// Path to config.toml
    #[arg(long)]
    config: Option<PathBuf>,
    /// sub2agentd address, e.g. https://sub2agent.example.com
    #[arg(long)]
    server: Option<String>,
    /// API key (sub_k_...); default $SUB2AGENT_TOKEN
    #[arg(long)]
    token: Option<String>,
    /// Default agent
    #[arg(long)]
    agent: Option<String>,
}

/// `sub login`: the portal password gives the transcript key.
#[derive(Args)]
pub struct LoginArgs {
    /// Path to config.toml
    #[arg(long)]
    config: Option<PathBuf>,
}

/// `sub sync`: uploads this project's local sessions.
#[derive(Args)]
pub struct SyncArgs {
    /// Path to config.toml
    #[arg(long)]
    config: Option<PathBuf>,
    /// Project directory (default: current dir)
    #[arg(long)]
    cwd: Option<PathBuf>,
    /// Upload without asking
    #[arg(long)]
    yes: bool,
    /// Only these sessions
    ids: Vec<String>,
}

/// The name the user typed. The npm launcher runs the binary by its full
/// path and passes the command name in SUB2AGENT_PROG, since Windows cannot
/// set argv[0] for a child.
pub fn prog_name(argv0: &str, from_launcher: &str) -> String {
    if !from_launcher.is_empty() {
        return from_launcher.to_string();
    }
    let base = argv0.rsplit(['/', '\\']).next().unwrap_or_default();
    let base = base.strip_suffix(".exe").unwrap_or(base);
    if base.is_empty() || base == "." {
        return "sub".into();
    }
    base.to_string()
}

fn prog() -> String {
    let argv0 = std::env::args_os().next().unwrap_or_default();
    let launcher = std::env::var("SUB2AGENT_PROG").unwrap_or_default();
    prog_name(&argv0.to_string_lossy(), &launcher)
}

fn fail(command: &str, error: impl std::fmt::Display) -> ! {
    fail_with(command, error, 1)
}

fn fail_with(command: &str, error: impl std::fmt::Display, code: i32) -> ! {
    eprintln!("{} {command}: {error}", prog());
    std::process::exit(code)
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
        let (mut read, mut read_secret) = (prompt::line, prompt::secret);
        let prompts = Prompts {
            read: &mut read,
            read_secret: &mut read_secret,
        };
        let signed_in = account::acp_login(&path, &mut io::stderr(), prompts).await;
        match signed_in {
            Ok(()) => std::process::exit(0),
            Err(e) => fail("acp", e),
        }
    }
    let agent = args.agent.unwrap_or_default();
    if agent.starts_with("local:") {
        // Local agents run under the Local Host (spec §13.3).
        let local = tokio::task::spawn_blocking(move || crate::local::acp(&path, &agent)).await;
        match local {
            Ok(Ok(())) => std::process::exit(0),
            Ok(Err(e)) => fail("acp", e),
            Err(e) => fail("acp", e),
        }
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

/// Points the client at a server with a key, changing only what it is
/// given: run again with another key to switch keys. The key comes from
/// --token or, kept off the command line, SUB2AGENT_TOKEN.
pub fn init(args: InitArgs) -> ! {
    let path = config_path(args.config);
    let token = args
        .token
        .filter(|t| !t.is_empty())
        .or_else(|| std::env::var("SUB2AGENT_TOKEN").ok())
        .unwrap_or_default();
    let server = args.server.unwrap_or_default();
    if !server.is_empty()
        && let Err(e) = sub_remote::session_url(&server)
    {
        fail_with("init", e, 2);
    }
    let agent = args.agent.unwrap_or_default();
    let written = config::update_client(&path, |c| {
        if !server.is_empty() {
            c.server = server;
        }
        if !token.is_empty() {
            c.token = Secret::new(token);
        }
        if !agent.is_empty() {
            c.default_agent = agent;
        }
    });
    if let Err(e) = written {
        fail("init", e);
    }
    println!("Wrote 0600 client config to {}", path.display());
    std::process::exit(0)
}

/// Saves the transcript key the portal password derives, so the server can
/// keep this user's transcripts encrypted. The password is not saved.
pub async fn login(args: LoginArgs) -> ! {
    let path = config_path(args.config);
    let config = config::load_client(&path).unwrap_or_else(|e| fail("login", e));
    let password = prompt::secret("Portal password: ")
        .ok()
        .filter(|p| !p.is_empty())
        .map(Secret::new);
    let Some(password) = password else {
        eprintln!("{} login: no password read", prog());
        std::process::exit(1)
    };
    let key = account::fetch_transcript_key(&config.server, &config.token, &password).await;
    let key = key.unwrap_or_else(|e| fail("login", e));
    if let Err(e) = config::update_client(&path, |c| c.transcript.key = key) {
        fail("login", e);
    }
    eprintln!(
        "Transcript key saved to {}: this project's sessions now sync with the server.",
        path.display()
    );
    std::process::exit(0)
}

/// Uploads the project's local claude sessions the archive lacks. Sessions
/// sync themselves only as far as they are used through sub2agent; this is
/// for history made elsewhere.
pub async fn sync(args: SyncArgs) -> ! {
    let path = config_path(args.config);
    let config = config::load_client(&path).unwrap_or_else(|e| fail("sync", e));
    let dir = match args.cwd {
        Some(dir) => dir,
        None => std::env::current_dir().unwrap_or_else(|e| fail("sync", e)),
    };
    let pusher = Pusher::new(&config, &dir).unwrap_or_else(|e| fail("sync", e));
    let mut plan = pusher.plan().await.unwrap_or_else(|e| fail("sync", e));
    if !args.ids.is_empty() {
        plan = pick(plan, &args.ids, &pusher.cwd);
    }
    if plan.is_empty() {
        eprintln!("Nothing to upload: the archive has every local session of this project.");
        std::process::exit(0)
    }
    let mut total = 0;
    for session in &plan {
        total += session.bytes;
        let title = session.title.as_deref().unwrap_or("(no prompt)");
        eprintln!(
            "  {}  {}  {:>8}  {}",
            session.id,
            minute(session.mtime),
            human_bytes(session.bytes),
            title
        );
    }
    eprintln!(
        "{} sessions, {} before compression.",
        plan.len(),
        human_bytes(total)
    );
    if !args.yes {
        if !io::stdin().is_terminal() {
            fail("sync", "not a terminal: pass --yes to upload");
        }
        let answer = prompt::line("Upload them? [y/N] ").unwrap_or_default();
        if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
            std::process::exit(0)
        }
    }
    let mut failed = 0;
    let count = plan.len();
    for (i, session) in plan.iter().enumerate() {
        let (short, all): (String, i64) = (session.id.chars().take(8).collect(), session.bytes);
        let progress = move |sent| {
            eprint!(
                "\r[{}/{count}] {short}  {} / {}   ",
                i + 1,
                human_bytes(sent),
                human_bytes(all)
            );
        };
        let pushed = pusher.push(session, progress).await;
        eprint!("\r[{}/{count}] {}  ", i + 1, session.id);
        match pushed {
            Ok(()) => eprintln!("done"),
            Err(e) => {
                failed += 1;
                eprintln!("failed: {e}");
            }
        }
    }
    std::process::exit(if failed > 0 { 1 } else { 0 })
}

/// The planned sessions named in `ids`, in the plan's order; the others are
/// named on stderr.
fn pick(plan: Vec<PushSession>, ids: &[String], cwd: &Path) -> Vec<PushSession> {
    for id in ids {
        if !plan.iter().any(|s| &s.id == id) {
            eprintln!(
                "{id}: nothing to upload (already archived, or not a session of {})",
                cwd.display()
            );
        }
    }
    plan.into_iter().filter(|s| ids.contains(&s.id)).collect()
}

/// Local time to the minute, as Go's "2006-01-02 15:04".
fn minute(unix: i64) -> String {
    use chrono::TimeZone as _;
    match chrono::Local.timestamp_opt(unix, 0).single() {
        Some(time) => time.format("%Y-%m-%d %H:%M").to_string(),
        None => "????-??-?? ??:??".into(),
    }
}

pub fn human_bytes(n: i64) -> String {
    if n >= 1 << 20 {
        format!("{:.1} MiB", n as f64 / f64::from(1 << 20))
    } else if n >= 1 << 10 {
        format!("{:.1} KiB", n as f64 / f64::from(1 << 10))
    } else {
        format!("{n} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Go: TestProgNameFromNpmLauncher.
    #[test]
    fn prog_name_from_npm_launcher() {
        for (argv0, env, want) in [
            (
                "/usr/lib/node_modules/@sub2agent/linux-x64/bin/sub2agent",
                "sub",
                "sub",
            ),
            ("/usr/local/bin/sub", "", "sub"),
            ("/opt/npm/bin/sub2agent.exe", "", "sub2agent"),
            ("", "", "sub"),
        ] {
            assert_eq!(prog_name(argv0, env), want, "{argv0}");
        }
    }

    #[test]
    fn sizes_read_as_in_go() {
        for (n, want) in [
            (0, "0 B"),
            (1023, "1023 B"),
            (1024, "1.0 KiB"),
            (6 << 20, "6.0 MiB"),
            ((1 << 20) - 1, "1024.0 KiB"),
        ] {
            assert_eq!(human_bytes(n), want);
        }
    }
}
