use std::io::{self, IsTerminal};
use std::time::Duration;

use crossterm_winapi::{ConsoleMode, Handle, ScreenBuffer};

const ENABLE_PROCESSED_INPUT: u32 = 0x1;
const ENABLE_LINE_INPUT: u32 = 0x2;
const ENABLE_ECHO_INPUT: u32 = 0x4;
const ENABLE_VIRTUAL_TERMINAL_INPUT: u32 = 0x200;
const ENABLE_PROCESSED_OUTPUT: u32 = 0x1;
const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x4;

/// The modes of the console's input and output.
pub struct Settings {
    input: u32,
    output: u32,
}

pub fn is_terminal() -> bool {
    io::stdin().is_terminal()
}

/// Switches to raw mode, where keys arrive and output is shown as on Unix.
/// Returns the settings before.
pub fn make_raw() -> io::Result<Settings> {
    let (input, output) = modes()?;
    let old = Settings {
        input: input.mode()?,
        output: output.mode()?,
    };
    let cooked = ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT;
    input.set_mode(old.input & !cooked | ENABLE_VIRTUAL_TERMINAL_INPUT)?;
    let vt = ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
    if let Err(e) = output.set_mode(old.output | vt) {
        let _ = restore(&old);
        return Err(e);
    }
    Ok(old)
}

pub fn restore(settings: &Settings) -> io::Result<()> {
    let (input, output) = modes()?;
    // Each on its own: one failing must not skip the other.
    let first = input.set_mode(settings.input);
    output.set_mode(settings.output).and(first)
}

fn modes() -> io::Result<(ConsoleMode, ConsoleMode)> {
    Ok((
        ConsoleMode::from(Handle::current_in_handle()?),
        ConsoleMode::from(Handle::current_out_handle()?),
    ))
}

pub fn size() -> Option<(u16, u16)> {
    let window = ScreenBuffer::current().ok()?.info().ok()?.terminal_window();
    let cells = |from: i16, to: i16| u16::try_from(i32::from(to) - i32::from(from) + 1).ok();
    let size = (
        cells(window.left, window.right)?,
        cells(window.top, window.bottom)?,
    );
    (size.0 > 0 && size.1 > 0).then_some(size)
}

/// The console does not report a new size in a way that leaves the keys alone,
/// so the size is asked for now and then.
pub struct Resizes;

impl Resizes {
    pub fn new() -> io::Result<Self> {
        Ok(Self)
    }

    pub async fn next(&mut self) {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}
