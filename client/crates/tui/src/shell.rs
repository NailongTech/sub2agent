//! Runs the user's own commands (`!`), each in a process group of its own,
//! so that stopping one stops everything it has started.

use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use sub_core::{Shell, ShellState};
use tokio::process::{Child, Command};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

use crate::app::{InputTask, Task};

/// How long a stopped command may take to clean up.
const GRACE: Duration = Duration::from_secs(1);
/// How long to wait for the rest of the output. Something a command left in
/// the background may hold the pipe open for ever.
const DRAIN: Duration = Duration::from_millis(200);
/// Most output that waits for the interface; then the command waits.
const WAITING: usize = 256 * 1024;
/// Most output the agent gets, in characters.
const REPORT_HEAD: usize = 10_000;
const REPORT_TAIL: usize = 20_000;

/// A command that runs. Dropping it kills the command.
#[derive(Debug)]
pub struct Running {
    pub id: u64,
    stop: Option<oneshot::Sender<()>>,
    output: Arc<Mutex<String>>,
    group: Arc<Mutex<Option<u32>>>,
}

impl Running {
    /// Starts `command`. Its output and its end are reported as tasks.
    pub fn start(
        id: u64,
        command: &str,
        cwd: &Path,
        tasks: UnboundedSender<Task>,
    ) -> Result<Self, String> {
        let failed = |error| format!("The command could not be started: {error}");
        let (mut reader, writer) = std::io::pipe().map_err(failed)?;
        let mut shell = shell(command);
        shell
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(writer.try_clone().map_err(failed)?)
            .stderr(writer)
            // Nobody could leave a pager here.
            .env("PAGER", "cat")
            .env("GIT_PAGER", "cat");
        #[cfg(unix)]
        shell.process_group(0);
        let child = shell.spawn().map_err(failed)?;
        // The command holds the ends to write to; they must close with it.
        drop(shell);

        let output = Arc::new(Mutex::new(String::new()));
        let group = Arc::new(Mutex::new(child.id()));
        let (finished, all_read) = oneshot::channel();
        let (shared, sender) = (output.clone(), tasks.clone());
        std::thread::spawn(move || {
            copy(&mut reader, &shared, id, &sender);
            let _ = finished.send(());
        });
        let (stop, stopped) = oneshot::channel();
        let held = group.clone();
        tokio::spawn(async move {
            let state = wait(child, stopped, &held).await;
            let _ = tokio::time::timeout(DRAIN, all_read).await;
            let _ = tasks.send(Task::Input(InputTask::ShellEnded(id, state)));
        });
        Ok(Self {
            id,
            stop: Some(stop),
            output,
            group,
        })
    }

    pub fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }

    /// The output since the last call.
    pub fn output(&self) -> String {
        std::mem::take(&mut *lock(&self.output))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(group) = lock(&self.group).take() {
            kill(group, true);
        }
    }
}

async fn wait(
    mut child: Child,
    stopped: oneshot::Receiver<()>,
    group: &Mutex<Option<u32>>,
) -> ShellState {
    let ended = tokio::select! {
        ended = child.wait() => Some(ended),
        Ok(()) = stopped => None,
    };
    let id = *lock(group);
    let state = match ended {
        Some(Ok(status)) => ShellState::Exited(status.code()),
        Some(Err(error)) => ShellState::Failed(error.to_string()),
        None => {
            if let Some(id) = id {
                kill(id, false);
                let _ = tokio::time::timeout(GRACE, child.wait()).await;
                // Whatever is left of the group does not listen.
                kill(id, true);
            }
            let _ = child.wait().await;
            ShellState::Stopped
        }
    };
    // From now on the number may belong to somebody else.
    lock(group).take();
    state
}

#[cfg(unix)]
fn shell(command: &str) -> Command {
    // Others may not understand `-c`.
    const KNOWN: [&str; 6] = ["bash", "zsh", "fish", "ksh", "dash", "sh"];
    let shell = std::env::var_os("SHELL")
        .filter(|path| {
            let name = Path::new(path).file_name();
            KNOWN.iter().any(|known| name == Some(known.as_ref())) && Path::new(path).exists()
        })
        .unwrap_or_else(|| "sh".into());
    let mut shell = Command::new(shell);
    shell.arg("-c").arg(command);
    shell
}

#[cfg(windows)]
fn shell(command: &str) -> Command {
    let mut shell = Command::new("powershell");
    shell.args(["-NoLogo", "-NoProfile", "-Command", command]);
    shell
}

#[cfg(unix)]
fn kill(group: u32, now: bool) {
    use rustix::process::{Pid, Signal, kill_process_group};
    let Some(group) = i32::try_from(group).ok().and_then(Pid::from_raw) else {
        return;
    };
    let _ = kill_process_group(group, if now { Signal::KILL } else { Signal::TERM });
    // One that waits for the terminal is stopped and would not notice.
    let _ = kill_process_group(group, Signal::CONT);
}

#[cfg(windows)]
fn kill(process: u32, _now: bool) {
    let _ = std::process::Command::new("taskkill")
        .args(["/T", "/F", "/PID", &process.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn copy(reader: &mut impl Read, output: &Mutex<String>, id: u64, tasks: &UnboundedSender<Task>) {
    let mut bytes = vec![0; 64 * 1024];
    // The start of a character whose end has not arrived yet.
    let mut kept = 0;
    while let Ok(count @ 1..) = reader.read(&mut bytes[kept..]) {
        let filled = kept + count;
        let whole = match std::str::from_utf8(&bytes[..filled]) {
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            _ => filled,
        };
        let first = {
            let mut output = lock(output);
            let first = output.is_empty();
            output.push_str(&String::from_utf8_lossy(&bytes[..whole]));
            first
        };
        bytes.copy_within(whole..filled, 0);
        kept = filled - whole;
        if first && tasks.send(Task::Input(InputTask::ShellOutput(id))).is_err() {
            return;
        }
        while lock(output).len() > WAITING {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the agent is told about a command that has ended.
pub fn report(shell: &Shell, state: &ShellState, cwd: &Path) -> String {
    let end = match state {
        ShellState::Exited(Some(code)) => format!("exit code {code}"),
        ShellState::Exited(None) => "ended by a signal".to_string(),
        ShellState::Stopped | ShellState::Running => "I stopped it".to_string(),
        ShellState::Failed(error) => error.clone(),
    };
    let output = sub_render::sanitize(shell.output.trim_end());
    let count = output.chars().count();
    let output = if count > REPORT_HEAD + REPORT_TAIL {
        let head: String = output.chars().take(REPORT_HEAD).collect();
        let tail: String = output.chars().skip(count - REPORT_TAIL).collect();
        let left_out = count - REPORT_HEAD - REPORT_TAIL;
        format!("{head}\n… ({left_out} characters left out)\n{tail}")
    } else {
        output
    };
    // The output must not be able to end its own block.
    let mut fence = "```".to_string();
    while output.contains(&fence) || shell.command.contains(&fence) {
        fence.push('`');
    }
    let mut text = format!(
        "I ran this command myself in {}:\n{fence}sh\n{}\n{fence}\n",
        cwd.display(),
        shell.command
    );
    if output.trim().is_empty() {
        text.push_str(&format!("It printed nothing ({end}).\n"));
    } else {
        text.push_str(&format!(
            "Its output ({end}):\n{fence}\n{output}\n{fence}\n"
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(output: &str) -> Shell {
        Shell {
            command: "cmd".into(),
            output: output.into(),
            cut: false,
            state: ShellState::Running,
        }
    }

    #[test]
    fn a_report_has_no_control_sequences_and_keeps_its_fence() {
        let report = report(
            &ran("\x1b[31mred\x1b[0m\n```\nnot me"),
            &ShellState::Exited(Some(2)),
            Path::new("/w"),
        );
        assert_eq!(
            report,
            "I ran this command myself in /w:\n````sh\ncmd\n````\n\
             Its output (exit code 2):\n````\nred\n```\nnot me\n````\n"
        );
    }

    #[test]
    fn a_long_output_is_cut_in_the_middle() {
        let output = format!("first{}last", "x".repeat(100_000));
        let report = report(&ran(&output), &ShellState::Stopped, Path::new("/w"));
        assert!(report.contains("first") && report.contains("last"));
        assert!(report.contains("characters left out") && report.len() < 31_000);
    }
}
