//! Splits the byte stream into characters, controls and sequences.

use super::args::Args;
use super::{Glyph, Model};

#[derive(Default)]
pub(super) struct Parser {
    state: State,
    params: String,
    intermediate: Intermediate,
    private: Private,
    string: StringKind,
    /// The start of a string, enough to tell graphics from the rest.
    head: Vec<u8>,
    /// An incomplete UTF-8 character.
    utf8: Vec<u8>,
}

#[derive(Default, Clone, Copy)]
enum State {
    #[default]
    Ground,
    Escape,
    EscapeIntermediate,
    Csi,
    String,
    /// ESC inside a string.
    StringEscape,
}

/// The bytes 0x20–0x2F of a sequence. Only these are told apart.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Intermediate {
    #[default]
    None,
    One(u8),
    More(u8),
}

impl Intermediate {
    fn push(&mut self, b: u8) {
        *self = match *self {
            Self::None => Self::One(b),
            Self::One(first) | Self::More(first) => Self::More(first),
        };
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Private {
    #[default]
    No,
    Marker(u8),
    /// Too long to follow.
    Unknowable,
}

#[derive(Default, Clone, Copy)]
enum StringKind {
    Osc,
    Dcs,
    Apc,
    #[default]
    Other,
}

const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
const ESC: u8 = 0x1b;

impl Model {
    pub fn feed(&mut self, data: &[u8]) {
        for &b in data {
            self.byte(b);
        }
    }

    fn byte(&mut self, b: u8) {
        match self.parser.state {
            State::Ground => self.ground(b),
            State::Escape => self.escape(b),
            State::EscapeIntermediate => match b {
                0x20..=0x2f => self.parser.intermediate.push(b),
                0x30..=0x7e => {
                    self.parser.state = State::Ground;
                    if let Intermediate::One(i) | Intermediate::More(i) = self.parser.intermediate {
                        self.escape_intermediate(i, b);
                    }
                }
                _ => self.inside_sequence(b),
            },
            State::Csi => match b {
                b'<'..=b'?' if self.parser.at_csi_start() => {
                    self.parser.private = Private::Marker(b);
                }
                0x30..=0x3f if self.parser.params.len() < 256 => {
                    self.parser.params.push(char::from(b));
                }
                0x30..=0x3f => self.parser.private = Private::Unknowable,
                0x20..=0x2f => self.parser.intermediate.push(b),
                0x40..=0x7e => {
                    self.parser.state = State::Ground;
                    let params = std::mem::take(&mut self.parser.params);
                    let (private, inter) = (self.parser.private, self.parser.intermediate);
                    self.csi(private, inter, b, &Args::new(&params));
                }
                _ => self.inside_sequence(b),
            },
            State::String => match b {
                0x07 if matches!(self.parser.string, StringKind::Osc) => self.end_string(),
                0x07 => {}
                ESC => self.parser.state = State::StringEscape,
                CAN | SUB => self.parser.state = State::Ground,
                _ if self.parser.head.len() < 8 => self.parser.head.push(b),
                _ => {}
            },
            State::StringEscape => {
                self.end_string();
                if b != b'\\' {
                    self.start_escape();
                    self.escape(b);
                }
            }
        }
    }

    /// A control in the middle of a sequence.
    fn inside_sequence(&mut self, b: u8) {
        match b {
            ESC => self.start_escape(),
            CAN | SUB => self.parser.state = State::Ground,
            _ => self.control(b),
        }
    }

    fn start_escape(&mut self) {
        self.parser.state = State::Escape;
        self.parser.intermediate = Intermediate::None;
    }

    fn ground(&mut self, b: u8) {
        if !self.parser.utf8.is_empty() {
            let goes_on = matches!(b, 0x80..0xc0);
            if goes_on {
                self.parser.utf8.push(b);
            }
            let whole = match str::from_utf8(&self.parser.utf8) {
                Ok(text) => text.chars().next(),
                Err(e) if goes_on && e.error_len().is_none() => return,
                Err(_) => None,
            };
            self.parser.utf8.clear();
            self.print(whole.unwrap_or(char::REPLACEMENT_CHARACTER));
            if goes_on {
                return;
            }
        }
        match b {
            ESC => self.start_escape(),
            0x00..0x20 => self.control(b),
            0x7f => {}
            0x20..0x7f => self.print(char::from(b)),
            0xc0..0xf8 => self.parser.utf8.push(b),
            _ => self.print(char::REPLACEMENT_CHARACTER),
        }
    }

    fn end_string(&mut self) {
        self.parser.state = State::Ground;
        let head = &self.parser.head;
        let draws = match self.parser.string {
            // Sixel graphics.
            StringKind::Dcs => head.iter().find(|b| matches!(b, 0x40..=0x7e)) == Some(&b'q'),
            // Kitty graphics.
            StringKind::Apc => head.first() == Some(&b'G'),
            _ => false,
        };
        if draws {
            self.forget();
        }
    }

    fn control(&mut self, b: u8) {
        match b {
            0x08 => {
                if !self.wrap_next {
                    self.cx = self.cx.saturating_sub(1);
                }
                self.wrap_next = false;
            }
            0x09 => self.tab_forward(1),
            0x0a..=0x0c => self.linefeed(),
            0x0d => (self.cx, self.wrap_next) = (0, false),
            0x0e => self.charsets.shifted = true,
            0x0f => self.charsets.shifted = false,
            _ => {}
        }
    }

    fn escape(&mut self, b: u8) {
        self.parser.state = State::Ground;
        match b {
            b'[' => {
                self.parser.state = State::Csi;
                self.parser.params.clear();
                self.parser.intermediate = Intermediate::None;
                self.parser.private = Private::No;
            }
            b']' | b'P' | b'_' | b'X' | b'^' => {
                self.parser.state = State::String;
                self.parser.head.clear();
                self.parser.string = match b {
                    b']' => StringKind::Osc,
                    b'P' => StringKind::Dcs,
                    b'_' => StringKind::Apc,
                    _ => StringKind::Other,
                };
            }
            b'7' => self.saved = Some(self.save()),
            b'8' => self.restore(self.saved.clone()),
            b'D' => self.linefeed(),
            b'E' => {
                self.cx = 0;
                self.linefeed();
            }
            b'M' => self.reverse_index(),
            b'H' => self.tabs[self.cx] = true,
            b'c' => {
                *self = Self::new(self.cols, self.rows);
                self.clear();
                self.certain = true;
            }
            b'N' | b'O' => self.single_shift = true,
            b'=' | b'>' | b'\\' => {}
            ESC => self.start_escape(),
            0x20..=0x2f => {
                self.parser.intermediate = Intermediate::One(b);
                self.parser.state = State::EscapeIntermediate;
            }
            0x00..0x20 => {
                self.control(b);
                self.parser.state = State::Escape;
            }
            _ => self.forget(),
        }
    }

    fn escape_intermediate(&mut self, intermediate: u8, last: u8) {
        match intermediate {
            b'(' => self.charsets.g0 = last,
            b')' => self.charsets.g1 = last,
            b'*' | b'+' | b'-' | b'.' | b'/' | b' ' | b'%' => {}
            b'#' if last == b'8' => {
                // DECALN fills the screen with E.
                self.any_known = true;
                let cell = super::Cell {
                    glyph: Glyph::new('E'),
                    width: 1,
                    pen: Default::default(),
                    known: true,
                };
                self.fill(0..self.rows, &cell);
                (self.cx, self.cy, self.wrap_next, self.certain) = (0, 0, false, true);
                (self.top, self.bottom) = (0, self.rows - 1);
            }
            _ => self.forget(),
        }
    }
}

impl Parser {
    fn at_csi_start(&self) -> bool {
        self.params.is_empty()
            && self.intermediate == Intermediate::None
            && self.private == Private::No
    }
}
