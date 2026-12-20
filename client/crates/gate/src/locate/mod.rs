//! Finding out where a path really leads, and using exactly that place.
//!
//! [`locate`] follows the path one component at a time and keeps a handle on
//! every directory it passes. Files are then opened by name in the last of
//! those handles and never through a link, so swapping a directory for a link
//! after the check changes nothing.

use std::ffi::OsString;
use std::path::PathBuf;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{Dir, FileId, Located, locate};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{Dir, FileId, Located, locate};

/// The most links one path may go through.
#[cfg(unix)]
const MAX_LINKS: usize = 40;
/// The deepest directory a search enters, so a hostile tree cannot use up
/// the stack or the file handles.
const MAX_DEPTH: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Missing,
    File,
    Dir,
    /// A link, seen without following it.
    Link,
    /// A device, pipe or socket. Never opened: reading one can block forever,
    /// never end, or take the user's key presses from the terminal.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Last {
    Follow,
    /// Look at the last component itself, even if it is a link.
    Keep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
    ReadWrite,
}

/// Permissions for what a write creates (Unix only).
#[cfg_attr(windows, expect(dead_code))]
#[derive(Clone, Copy, Debug)]
pub struct Modes {
    pub dir: u32,
    pub file: u32,
}

pub struct Entry {
    pub name: OsString,
    pub kind: Kind,
}

/// What [`walk`] does after an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Continue,
    /// Do not enter this directory.
    Skip,
    Stop,
}

pub struct Visit<'a> {
    pub kind: Kind,
    pub name: &'a std::ffi::OsStr,
    /// The path below the start, e.g. `src/main.rs`.
    pub rel: PathBuf,
    /// The directory holding the entry.
    pub dir: &'a Dir,
}

/// Visits everything below `dir` in name order, without following links.
/// What cannot be read is left out.
pub fn walk(dir: &Dir, visit: &mut dyn FnMut(&Visit) -> Flow) {
    walk_below(dir, &PathBuf::new(), 0, visit);
}

fn walk_below(
    dir: &Dir,
    rel: &std::path::Path,
    depth: usize,
    visit: &mut dyn FnMut(&Visit) -> Flow,
) -> Flow {
    let Ok(entries) = dir.entries() else {
        return Flow::Continue;
    };
    for e in entries {
        let v = Visit {
            kind: e.kind,
            name: &e.name,
            rel: rel.join(&e.name),
            dir,
        };
        match visit(&v) {
            Flow::Stop => return Flow::Stop,
            Flow::Skip => continue,
            Flow::Continue => {}
        }
        if e.kind == Kind::Dir
            && depth < MAX_DEPTH
            && let Ok(child) = dir.child(&e.name)
            && walk_below(&child, &v.rel, depth + 1, visit) == Flow::Stop
        {
            return Flow::Stop;
        }
    }
    Flow::Continue
}
