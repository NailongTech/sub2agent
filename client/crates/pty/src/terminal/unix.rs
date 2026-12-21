use std::io;

use rustix::termios::{OptionalActions, Termios, isatty, tcgetattr, tcgetwinsize, tcsetattr};
use tokio::signal::unix::{Signal, SignalKind, signal};

pub type Settings = Termios;

pub fn is_terminal() -> bool {
    isatty(io::stdin())
}

/// Switches to raw mode and returns the settings before.
pub fn make_raw() -> io::Result<Settings> {
    let old = tcgetattr(io::stdin())?;
    let mut raw = old.clone();
    raw.make_raw();
    tcsetattr(io::stdin(), OptionalActions::Now, &raw)?;
    Ok(old)
}

pub fn restore(settings: &Settings) -> io::Result<()> {
    Ok(tcsetattr(io::stdin(), OptionalActions::Now, settings)?)
}

pub fn size() -> Option<(u16, u16)> {
    let size = tcgetwinsize(io::stdin()).ok()?;
    (size.ws_col > 0 && size.ws_row > 0).then_some((size.ws_col, size.ws_row))
}

pub struct Resizes(Signal);

impl Resizes {
    pub fn new() -> io::Result<Self> {
        Ok(Self(signal(SignalKind::window_change())?))
    }

    pub async fn next(&mut self) {
        self.0.recv().await;
    }
}
