//! Copying text for the user: through the terminal (OSC 52), which also
//! works over SSH, and through the system's own tool where there is one.
//! Only ever called for something the user did.

use std::io::{self, Write};
use std::process::{Command, Stdio};

use base64::Engine;

/// Terminals refuse longer OSC 52 sequences, some even hang.
const OSC_LIMIT: usize = 100_000;

pub fn copy(text: &str) {
    if text.len() <= OSC_LIMIT {
        let _ = osc52(text);
    }
    if let Some((program, args)) = tool() {
        let text = text.to_string();
        // Some tools stay until the clipboard is taken over: never wait here.
        std::thread::spawn(move || {
            let child = Command::new(program)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            if let Ok(mut child) = child {
                if let Some(mut input) = child.stdin.take() {
                    let _ = input.write_all(text.as_bytes());
                }
                let _ = child.wait();
            }
        });
    }
}

fn osc52(text: &str) -> io::Result<()> {
    let data = base64::engine::general_purpose::STANDARD.encode(text);
    let sequence = format!("\x1b]52;c;{data}\x07");
    let mut out = io::stdout().lock();
    if std::env::var_os("TMUX").is_some() {
        // tmux passes it on only when wrapped, with each ESC doubled.
        write!(
            out,
            "\x1bPtmux;{}\x1b\\",
            sequence.replace('\x1b', "\x1b\x1b")
        )?;
    } else {
        out.write_all(sequence.as_bytes())?;
    }
    out.flush()
}

/// The clipboard tool of this desktop, if it is known.
fn tool() -> Option<(&'static str, &'static [&'static str])> {
    let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if cfg!(target_os = "macos") {
        Some(("pbcopy", &[]))
    } else if cfg!(windows) {
        Some(("clip", &[]))
    } else if set("WAYLAND_DISPLAY") {
        Some(("wl-copy", &[]))
    } else if set("DISPLAY") {
        Some(("xclip", &["-selection", "clipboard"]))
    } else {
        None
    }
}
