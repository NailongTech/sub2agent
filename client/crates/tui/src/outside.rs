//! Leaving the terminal to another program for a while: an editor for the
//! draft, or the shell after Ctrl+Z.

use std::io::Write;
use std::process::Stdio;

use tokio::process::Command;

use crate::signals::Signals;

#[derive(Debug, PartialEq)]
pub enum Outside {
    /// Edit this text in the user's editor.
    Edit(String),
    Suspend,
}

#[derive(Debug)]
pub enum Back {
    Edited(Result<String, String>),
    Resumed,
    /// Asked to end meanwhile.
    End,
}

pub async fn run(outside: Outside, signals: &mut Signals) -> Back {
    let back = match outside {
        Outside::Edit(text) => tokio::select! {
            edited = edit(&text) => Back::Edited(edited),
            () = signals.recv_end() => Back::End,
        },
        Outside::Suspend => {
            suspend().await;
            Back::Resumed
        }
    };
    // Ctrl+C pressed in the editor was meant for it.
    let _ = signals.forget_interrupts();
    back
}

async fn edit(text: &str) -> Result<String, String> {
    let failed = |error: std::io::Error| format!("The editor could not be used: {error}");
    // Created readable by its owner only.
    let mut file = tempfile::Builder::new()
        .prefix("sub-prompt-")
        .suffix(".md")
        .tempfile()
        .map_err(failed)?;
    file.write_all(text.as_bytes()).map_err(failed)?;
    file.flush().map_err(failed)?;
    let path = file.path().to_path_buf();
    let editor = ["VISUAL", "EDITOR"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|value| !value.is_empty());
    #[cfg(unix)]
    let mut command = {
        // The variable may hold arguments, as in "code --wait".
        let editor = editor.unwrap_or_else(|| "vi".into());
        let mut command = Command::new("sh");
        command
            .arg("-c")
            .arg(format!("{} \"$1\"", editor.to_string_lossy()))
            .arg("sh")
            .arg(&path);
        command
    };
    #[cfg(windows)]
    let mut command = {
        let editor = editor.unwrap_or_else(|| "notepad".into());
        let mut command = Command::new("cmd");
        command.arg("/C").arg(format!(
            "{} \"{}\"",
            editor.to_string_lossy(),
            path.display()
        ));
        command
    };
    let status = command
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .status()
        .await
        .map_err(failed)?;
    if !status.success() {
        return Err(format!(
            "The editor ended with {status}; the draft is unchanged"
        ));
    }
    let text = std::fs::read(&path).map_err(failed)?;
    let text = String::from_utf8_lossy(&text);
    // Editors end the file with a newline that nobody typed.
    let text = text.strip_suffix('\n').unwrap_or(&text);
    Ok(text.strip_suffix('\r').unwrap_or(text).to_string())
}

#[cfg(unix)]
async fn suspend() {
    use rustix::process::{Signal, getpid, kill_process};
    use tokio::signal::unix::{SignalKind, signal};
    let Ok(mut resumed) = signal(SignalKind::from_raw(rustix::process::Signal::CONT.as_raw()))
    else {
        return;
    };
    // A newly forked agent can still be in our process group when the
    // signal is sent, but already in its own by the time it stops. The
    // shell's `fg` would then resume only us and leave the agent frozen.
    if kill_process(getpid(), Signal::TSTP).is_ok() {
        // Without a shell to come back to, the stop is ignored.
        let _ = tokio::time::timeout(std::time::Duration::from_millis(300), resumed.recv()).await;
    }
}

#[cfg(windows)]
async fn suspend() {}
