//! `sub <agent> [flags]` and `sub pty <agent> [flags]`, with the flags, the
//! messages and the exit codes of the Go client.

use std::ffi::OsString;
use std::path::PathBuf;

use sub_wire::Secret;
use sub_wire::config::{default_client_path, load_client};

use crate::run::{RunOptions, run};

/// Go's `flag` package exits with this on a usage error.
const USAGE_ERROR: i32 = 2;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Flags {
    agent: String,
    config: Option<PathBuf>,
    server: String,
    token: String,
    model: String,
    resume: String,
    cwd: String,
    steal: bool,
}

/// Runs the command; `args` follow the program name, or `pty`.
pub async fn main(prog: &str, args: Vec<OsString>) -> i32 {
    let flags = match parse(args) {
        Ok(flags) => flags,
        Err(None) => {
            eprint!("{}", usage(prog));
            return 0;
        }
        Err(Some(e)) => {
            eprintln!("{e}");
            eprint!("{}", usage(prog));
            return USAGE_ERROR;
        }
    };
    let fail = |e: &dyn std::fmt::Display| {
        eprintln!("{prog}: {e}");
        1
    };
    let config_path = match flags.config {
        Some(path) => path,
        None => match default_client_path() {
            Ok(path) => path,
            Err(e) => return fail(&e),
        },
    };
    let mut config = match load_client(&config_path) {
        Ok(config) => config,
        Err(e) => return fail(&e),
    };
    if !flags.server.is_empty() {
        config.server = flags.server;
    }
    if !flags.token.is_empty() {
        config.token = Secret::new(flags.token);
    }
    let options = RunOptions {
        agent: flags.agent,
        model: flags.model,
        cwd: (!flags.cwd.is_empty()).then(|| flags.cwd.into()),
        resume_id: flags.resume,
        steal: flags.steal,
        config_path: Some(config_path),
    };
    match run(&config, options).await {
        Ok(code) => code,
        Err(e) => fail(&e),
    }
}

/// The program's name in messages, as Go has it.
pub fn prog_name(argv0: Option<&OsString>) -> String {
    let prog = argv0
        .map(PathBuf::from)
        .and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned()))
        .unwrap_or_default();
    let prog = prog.strip_suffix(".exe").unwrap_or(&prog);
    if prog.is_empty() { "sub" } else { prog }.into()
}

fn usage(prog: &str) -> String {
    format!(
        "Usage: {prog} [pty] <agent> [flags]\n\
         \x20 -config string\tpath to config.toml\n\
         \x20 -cwd string\tlocal workspace directory (default: current dir)\n\
         \x20 -model string\tmodel override\n\
         \x20 -resume string\tresume session ID\n\
         \x20 -server string\toverride server WebSocket URL\n\
         \x20 -steal\ttake over an already-attached remote session\n\
         \x20 -token string\toverride API token (or set SUB2AGENT_TOKEN)\n"
    )
}

/// Go's rules: the agent comes first or after the flags, a flag has one or
/// two dashes, its value follows as the next word or after `=`, and the
/// first other word ends the flags. `Err(None)` asks for help.
fn parse(args: Vec<OsString>) -> Result<Flags, Option<String>> {
    let mut flags = Flags::default();
    let mut words = Vec::new();
    for arg in args {
        let word = arg
            .into_string()
            .map_err(|a| Some(format!("not valid Unicode: {a:?}")))?;
        words.push(word);
    }
    let mut words = words.into_iter().peekable();
    if let Some(first) = words.next_if(|w| !w.starts_with('-')) {
        flags.agent = first;
    }
    while let Some(word) = words.next_if(|w| w.starts_with('-') && w.len() > 1) {
        if word == "--" {
            break;
        }
        let word = word.strip_prefix("--").unwrap_or(&word[1..]);
        let (name, inline) = match word.split_once('=') {
            Some((name, value)) => (name, Some(value.to_string())),
            None => (word, None),
        };
        if name == "h" || name == "help" {
            return Err(None);
        }
        if name == "steal" {
            flags.steal = match inline.as_deref() {
                None | Some("true" | "1" | "t" | "T" | "TRUE" | "True") => true,
                Some("false" | "0" | "f" | "F" | "FALSE" | "False") => false,
                Some(value) => {
                    return Err(Some(format!(
                        "invalid boolean value {value:?} for -steal: parse error"
                    )));
                }
            };
            continue;
        }
        let field = match name {
            "server" => &mut flags.server,
            "token" => &mut flags.token,
            "model" => &mut flags.model,
            "resume" => &mut flags.resume,
            "cwd" => &mut flags.cwd,
            "config" => {
                let value = match inline {
                    Some(value) => value,
                    None => words.next().ok_or_else(|| needs(name))?,
                };
                flags.config = Some(value.into());
                continue;
            }
            _ => return Err(Some(format!("flag provided but not defined: -{name}"))),
        };
        *field = match inline {
            Some(value) => value,
            None => words.next().ok_or_else(|| needs(name))?,
        };
    }
    if flags.agent.is_empty()
        && let Some(word) = words.next()
    {
        flags.agent = word;
    }
    Ok(flags)
}

fn needs(name: &str) -> Option<String> {
    Some(format!("flag needs an argument: -{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(args: &[&str]) -> Result<Flags, Option<String>> {
        parse(args.iter().map(OsString::from).collect())
    }

    #[test]
    fn flags_are_read_as_go_reads_them() {
        let want = Flags {
            agent: "codex".into(),
            model: "m".into(),
            resume: "r".into(),
            steal: true,
            config: Some("c.toml".into()),
            ..Flags::default()
        };
        for args in [
            &[
                "codex",
                "-model",
                "m",
                "--resume=r",
                "-steal",
                "--config",
                "c.toml",
            ][..],
            &[
                "-model=m",
                "-resume",
                "r",
                "--steal=true",
                "-config=c.toml",
                "codex",
            ],
        ] {
            assert_eq!(parsed(args), Ok(want.clone()), "{args:?}");
        }
        assert_eq!(parsed(&[]), Ok(Flags::default()));
        assert!(!parsed(&["claude", "-steal=false"]).unwrap().steal);
    }

    #[test]
    fn wrong_flags_are_usage_errors() {
        let error = |args: &[&str]| parsed(args).unwrap_err().unwrap();
        assert_eq!(error(&["-yolo"]), "flag provided but not defined: -yolo");
        assert_eq!(
            error(&["claude", "-model"]),
            "flag needs an argument: -model"
        );
        assert!(error(&["-steal=maybe"]).contains("invalid boolean"));
        assert_eq!(parsed(&["claude", "-h"]), Err(None));
    }

    #[test]
    fn program_name_drops_folder_and_exe() {
        let name = |s: &str| prog_name(Some(&OsString::from(s)));
        assert_eq!(name("/usr/bin/sub-next"), "sub-next");
        assert_eq!(name("sub.exe"), "sub");
        assert_eq!(prog_name(None), "sub");
    }
}
