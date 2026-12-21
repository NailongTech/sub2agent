//! Takes the local terminal over and gives it back, however the session ends.

#[cfg_attr(unix, path = "unix.rs")]
#[cfg_attr(windows, path = "windows.rs")]
mod os;

use std::io::{self, Write};
use std::sync::mpsc;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::ThreadId;
use std::time::Duration;

use crate::modes::Modes;

/// When there is no terminal to ask.
const DEFAULT_SIZE: (u16, u16) = (120, 40);

/// What to undo. It is global so that a panic and a signal can reach it.
static TAKEN: Mutex<Option<Taken>> = Mutex::new(None);
static MAIN_THREAD: OnceLock<ThreadId> = OnceLock::new();
/// Panics of other threads, shown after the terminal is restored.
static BACKGROUND_PANIC: Mutex<Option<String>> = Mutex::new(None);

struct Taken {
    settings: os::Settings,
    modes: Modes,
}

/// The local terminal in raw mode; dropping it restores the old state.
pub struct Terminal {
    /// `None` without a terminal, for example when stdin is a pipe.
    resizes: Option<os::Resizes>,
    size: (u16, u16),
}

impl Terminal {
    /// Needs a Tokio runtime. Without a terminal it does nothing.
    pub fn open() -> io::Result<Self> {
        if !os::is_terminal() {
            return Ok(Self {
                resizes: None,
                size: DEFAULT_SIZE,
            });
        }
        install_panic_hook();
        let resizes = os::Resizes::new()?;
        let settings = os::make_raw()?;
        *lock(&TAKEN) = Some(Taken {
            settings,
            modes: Modes::new(),
        });
        Ok(Self {
            resizes: Some(resizes),
            size: os::size().unwrap_or(DEFAULT_SIZE),
        })
    }

    /// Columns and rows.
    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    /// Waits until the size changes.
    pub async fn resized(&mut self) -> (u16, u16) {
        let Some(resizes) = &mut self.resizes else {
            return std::future::pending().await;
        };
        loop {
            resizes.next().await;
            if let Some(size) = os::size()
                && size != self.size
            {
                self.size = size;
                return size;
            }
        }
    }

    /// Notes what remote output switches on. Call it before writing `data`.
    pub fn observe(&self, data: &[u8]) {
        if let Some(taken) = &mut *lock(&TAKEN) {
            taken.modes.observe(data);
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        restore();
    }
}

/// Gives the terminal back. Safe to call more than once and from a panic.
pub fn restore() {
    if let Some(reset) = restore_settings() {
        write(&reset);
    }
}

/// For a session that does not end by itself after a signal. The terminal may
/// be stuck, so this does not wait for it.
pub fn restore_and_exit(code: i32) -> ! {
    if let Some(reset) = restore_settings() {
        let (done, wait) = mpsc::channel();
        std::thread::spawn(move || {
            write(&reset);
            let _ = done.send(());
        });
        let _ = wait.recv_timeout(Duration::from_millis(500));
    }
    std::process::exit(code)
}

/// The settings come first: unlike writing, changing them cannot block.
fn restore_settings() -> Option<String> {
    let taken = lock(&TAKEN).take()?;
    let _ = os::restore(&taken.settings);
    Some(taken.modes.reset())
}

fn write(reset: &str) {
    let mut out = io::stdout();
    let _ = out.write_all(reset.as_bytes());
    let _ = out.flush();
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A panic message must land on the restored terminal.
fn install_panic_hook() {
    if MAIN_THREAD.set(std::thread::current().id()).is_err() {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if MAIN_THREAD.get() == Some(&std::thread::current().id()) {
            restore();
        } else if lock(&TAKEN).is_some() {
            *lock(&BACKGROUND_PANIC) = Some(info.to_string());
            return;
        }
        previous(info);
    }));
}

/// The panic of another thread while the terminal was taken.
pub fn background_panic() -> Option<String> {
    lock(&BACKGROUND_PANIC).take()
}
