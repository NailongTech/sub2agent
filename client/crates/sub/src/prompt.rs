//! Questions on the terminal, as the Go client asks them: the prompt on
//! stderr, the answer one line of stdin; secrets without echo.

use std::io::{self, BufRead as _, IsTerminal as _, Write as _};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal;

/// Asks on stderr and reads one line from stdin, without its line end. The
/// end of input with nothing typed is an error.
pub fn line(prompt: &str) -> io::Result<String> {
    eprint!("{prompt}");
    io::stderr().flush()?;
    read_line()
}

fn read_line() -> io::Result<String> {
    let mut line = String::new();
    if io::stdin().lock().read_line(&mut line)? == 0 {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "EOF"));
    }
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

/// [`line`] without echo when stdin is a terminal.
pub fn secret(prompt: &str) -> io::Result<String> {
    if !io::stdin().is_terminal() {
        return line(prompt);
    }
    eprint!("{prompt}");
    io::stderr().flush()?;
    hidden()
}

/// One line typed on the terminal, not shown; a line end follows on
/// stderr. Without a terminal: one line of stdin.
pub fn hidden() -> io::Result<String> {
    if !io::stdin().is_terminal() {
        return read_line();
    }
    terminal::enable_raw_mode()?;
    let typed = hidden_keys();
    let restored = terminal::disable_raw_mode();
    eprintln!();
    restored?;
    typed
}

fn hidden_keys() -> io::Result<String> {
    let mut text = String::new();
    loop {
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Enter => return Ok(text),
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Char('c') if ctrl => {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "interrupted"));
            }
            KeyCode::Char('d') if ctrl && text.is_empty() => {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "EOF"));
            }
            KeyCode::Char('u') if ctrl => text.clear(),
            KeyCode::Char(c) if !ctrl => text.push(c),
            _ => {}
        }
    }
}
