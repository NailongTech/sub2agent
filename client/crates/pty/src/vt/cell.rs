//! What one cell of the screen holds.

use std::sync::Arc;

use super::args::Args;

/// The most bytes of one glyph with its combining marks.
const GLYPH_BYTES: usize = 31;

/// A character with its combining marks; empty is the right half of a wide
/// glyph.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Glyph {
    len: u8,
    bytes: [u8; GLYPH_BYTES],
}

impl Glyph {
    pub fn new(c: char) -> Self {
        Self::default().with(c).unwrap_or_default()
    }

    /// This glyph and one more character, or `None` when that is too long.
    pub fn with(mut self, c: char) -> Option<Self> {
        let start = usize::from(self.len);
        let end = start + c.len_utf8();
        c.encode_utf8(self.bytes.get_mut(start..end)?);
        self.len = u8::try_from(end).ok()?;
        Some(self)
    }

    pub fn as_str(&self) -> &str {
        str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

#[derive(Debug, Clone, Default)]
pub struct Cell {
    pub glyph: Glyph,
    pub width: usize,
    pub pen: Arc<Pen>,
    /// False until the server draws or erases the cell.
    pub known: bool,
}

impl Cell {
    pub fn is_blank(&self) -> bool {
        self.known && self.glyph.as_str() == " "
    }

    /// The right half of a wide glyph that the server drew.
    pub(super) fn is_tail(&self) -> bool {
        self.known && self.glyph.is_empty()
    }
}

/// The SGR state, kept as canonical parameter strings so that a cell can be
/// repainted with exactly the attributes the server gave it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pen {
    bold: bool,
    faint: bool,
    italic: bool,
    blink: bool,
    inverse: bool,
    invisible: bool,
    strike: bool,
    overline: bool,
    /// "", "4", "21", "4:3", …
    underline: String,
    /// "", "31", "38;5;174", "38:2::1:2:3", …
    foreground: String,
    background: String,
    underline_color: String,
}

impl Pen {
    /// The pen an erased cell gets.
    pub(super) fn of_blank(&self) -> Self {
        Self {
            background: self.background.clone(),
            ..Self::default()
        }
    }

    /// The sequence that sets exactly this pen.
    pub fn sgr(&self) -> String {
        let mut out = String::from("\x1b[0");
        for code in [
            if self.bold { "1" } else { "" },
            if self.faint { "2" } else { "" },
            if self.italic { "3" } else { "" },
            &self.underline,
            if self.blink { "5" } else { "" },
            if self.inverse { "7" } else { "" },
            if self.invisible { "8" } else { "" },
            if self.strike { "9" } else { "" },
            if self.overline { "53" } else { "" },
            &self.foreground,
            &self.background,
            &self.underline_color,
        ] {
            if !code.is_empty() {
                out.push(';');
                out.push_str(code);
            }
        }
        out.push('m');
        out
    }

    pub(super) fn apply(&mut self, args: &Args<'_>) {
        if args.len() == 0 {
            *self = Self::default();
        }
        let mut i = 0;
        while i < args.len() {
            let code = args.number(i, 0);
            match code {
                0 => *self = Self::default(),
                1 => self.bold = true,
                2 => self.faint = true,
                3 => self.italic = true,
                4 => {
                    self.underline = match args.part(i, 1) {
                        None => "4".into(),
                        Some("0") => String::new(),
                        Some(style) => format!("4:{style}"),
                    }
                }
                5 | 6 => self.blink = true,
                7 => self.inverse = true,
                8 => self.invisible = true,
                9 => self.strike = true,
                21 => self.underline = "21".into(),
                22 => (self.bold, self.faint) = (false, false),
                23 => self.italic = false,
                24 => self.underline.clear(),
                25 => self.blink = false,
                27 => self.inverse = false,
                28 => self.invisible = false,
                29 => self.strike = false,
                30..=37 | 90..=97 => self.foreground = code.to_string(),
                39 => self.foreground.clear(),
                40..=47 | 100..=107 => self.background = code.to_string(),
                49 => self.background.clear(),
                53 => self.overline = true,
                55 => self.overline = false,
                59 => self.underline_color.clear(),
                38 | 48 | 58 => {
                    let Some((color, used)) = color(args, i, code) else {
                        return; // malformed: the rest can't be split reliably
                    };
                    i += used;
                    match code {
                        38 => self.foreground = color,
                        48 => self.background = color,
                        _ => self.underline_color = color,
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
}

/// The color that starts at argument `i`, and how many more it takes.
fn color(args: &Args<'_>, i: usize, code: usize) -> Option<(String, usize)> {
    if args.part(i, 1).is_some() {
        return Some((args.text(i).to_string(), 0));
    }
    let used = match args.number(i + 1, 0) {
        5 => 2,
        2 => 4,
        _ => return None,
    };
    if i + used >= args.len() {
        return None;
    }
    let mut color = code.to_string();
    for at in i + 1..=i + used {
        color.push(';');
        color.push_str(&args.number(at, 0).to_string());
    }
    Some((color, used))
}
