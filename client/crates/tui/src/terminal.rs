//! Taking over the terminal and giving it back, whatever happens.

use std::cell::RefCell;
use std::io::{self, Write};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread::ThreadId;

use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, EnableBracketedPaste, EnableFocusChange,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{
    BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen,
    disable_raw_mode, enable_raw_mode,
};
use crossterm::{cursor, execute, queue};
use ratatui::backend::CrosstermBackend;

/// Set while the terminal is in our hands.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static UI_THREAD: OnceLock<ThreadId> = OnceLock::new();
/// Panics of background tasks, shown after the screen is restored.
static BACKGROUND_PANIC: Mutex<Option<String>> = Mutex::new(None);

type Terminal = ratatui::Terminal<CrosstermBackend<Batch>>;

/// Collects a frame so that it reaches the terminal in one write, wrapped in
/// a synchronized update. Terminals that lack the mode ignore it.
#[derive(Clone, Default)]
struct Batch(Rc<RefCell<Vec<u8>>>);

impl Write for Batch {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The terminal in full-screen mode; dropping it restores the old state.
pub struct Screen {
    terminal: Terminal,
    batch: Batch,
}

impl Screen {
    pub fn open() -> io::Result<Self> {
        install_panic_hook();
        // Marked first: a failure half way must also be undone.
        ACTIVE.store(true, Ordering::SeqCst);
        let opened = Self::enter();
        if opened.is_err() {
            restore();
        }
        opened
    }

    fn enter() -> io::Result<Self> {
        take_over()?;
        let batch = Batch::default();
        let terminal = Terminal::new(CrosstermBackend::new(batch.clone()))?;
        let mut screen = Self { terminal, batch };
        screen.clear()?;
        Ok(screen)
    }

    pub fn draw(&mut self, render: impl FnOnce(&mut ratatui::Frame<'_>)) -> io::Result<()> {
        let mut batch = self.batch.clone();
        queue!(batch, BeginSynchronizedUpdate)?;
        self.terminal.draw(render)?;
        queue!(batch, EndSynchronizedUpdate)?;
        let frame = std::mem::take(&mut *self.batch.0.borrow_mut());
        let mut out = io::stdout().lock();
        out.write_all(&frame)?;
        out.flush()
    }

    /// Repaints everything at the next draw.
    pub fn clear(&mut self) -> io::Result<()> {
        // `Terminal::clear` asks the terminal where the cursor is and fails
        // when no answer comes; resizing clears without asking.
        let size = self.terminal.size()?;
        self.terminal.resize(size.into())
    }
}

impl Screen {
    /// Gives the terminal to another program for a while.
    pub fn leave(&mut self) {
        restore();
    }

    pub fn come_back(&mut self) -> io::Result<()> {
        ACTIVE.store(true, Ordering::SeqCst);
        take_over()?;
        self.clear()
    }
}

fn take_over() -> io::Result<()> {
    enable_raw_mode()?;
    let mut out = io::stdout();
    execute!(
        out,
        EnterAlternateScreen,
        EnableBracketedPaste,
        EnableFocusChange
    )?;
    // Keeps the title of before, to give it back.
    let _ = out.write_all(b"\x1b[22;0t");
    // Lets Shift+Enter differ from Enter. Old Windows consoles refuse.
    let _ = execute!(
        out,
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    );
    mouse(&mut out, true)
}

impl Drop for Screen {
    fn drop(&mut self) {
        restore();
    }
}

/// Buttons, wheel and moves with a button down, to select text; plain
/// motion reports would wake us for nothing.
fn mouse(out: &mut impl Write, on: bool) -> io::Result<()> {
    #[cfg(unix)]
    {
        out.write_all(if on {
            b"\x1b[?1002h\x1b[?1006h"
        } else {
            b"\x1b[?1006l\x1b[?1002l"
        })?;
        out.flush()
    }
    #[cfg(not(unix))]
    {
        use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
        if on {
            execute!(out, EnableMouseCapture)
        } else {
            execute!(out, DisableMouseCapture)
        }
    }
}

/// Gives the terminal back. Safe to call more than once and from a panic.
pub fn restore() {
    if !ACTIVE.swap(false, Ordering::SeqCst) {
        return;
    }
    let mut out = io::stdout();
    // Each step on its own: one failing must not skip the others.
    let _ = execute!(out, EndSynchronizedUpdate);
    let _ = mouse(&mut out, false);
    let _ = execute!(out, PopKeyboardEnhancementFlags);
    let _ = execute!(out, DisableBracketedPaste, DisableFocusChange);
    let _ = out.write_all(b"\x1b[23;0t");
    let _ = execute!(out, LeaveAlternateScreen, cursor::Show);
    let _ = disable_raw_mode();
}

/// A panic message must land on the normal screen, not under the interface.
fn install_panic_hook() {
    if UI_THREAD.set(std::thread::current().id()).is_err() {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if UI_THREAD.get() == Some(&std::thread::current().id()) {
            restore();
        } else if ACTIVE.load(Ordering::SeqCst) {
            *BACKGROUND_PANIC
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(info.to_string());
            return;
        }
        previous(info);
    }));
}

pub fn background_panic() -> Option<String> {
    BACKGROUND_PANIC
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
}
