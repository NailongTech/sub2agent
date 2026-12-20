//! The native terminal mode: the vendor's program runs on the server and its
//! terminal is shown here.
//!
//! - [`Screen`] writes the remote output, with typed keys drawn ahead of their
//!   echo ([`Predictor`] on top of a [`vt::Model`] of the screen).
//! - [`Terminal`] takes the local terminal over and gives it back, whatever
//!   ends the session; [`Input`] reads its keys.
//! - [`find_attachment`] spots a pasted path of a picture or PDF, and
//!   [`read_clipboard`] answers the server's clipboard requests.

pub mod cli;
mod clipboard;
#[cfg(test)]
mod compare;
mod input;
mod modes;
mod paste;
mod predict;
mod run;
mod screen;
mod terminal;
pub mod vt;

pub use clipboard::{Clip, read_clipboard};
pub use input::Input;
pub use modes::Modes;
pub use paste::{Attachment, find_attachment};
pub use predict::Predictor;
pub use run::{RunOptions, run};
pub use screen::Screen;
pub use terminal::{Terminal, background_panic, restore, restore_and_exit};

/// The largest file or clipboard content sent to the server. It closes a
/// connection that sends a frame over 32 MiB, and base64 adds a third.
pub const MAX_ATTACHMENT_BYTES: u64 = 20 << 20;
