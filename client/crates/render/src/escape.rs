//! Removal of terminal escape sequences and other characters that could
//! change or hide what the terminal shows.

use unicode_width::UnicodeWidthChar;

/// More combining marks than this on one character only serve to flood a cell.
const MAX_MARKS: u32 = 16;
/// Parameters longer than this belong to no real colour sequence.
const MAX_PARAMS: usize = 256;

/// Returns `text` without control characters or escape sequences. Newlines
/// stay and tabs become spaces. An unterminated sequence ends at the end of
/// its line, so it cannot hide the rest of the text.
pub fn sanitize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    Sanitizer::default().push(text, &mut out);
    out
}

/// [`sanitize`] for text that arrives in pieces.
#[derive(Debug, Default, Clone)]
pub(crate) struct Sanitizer {
    scanner: Scanner,
    tabs: TabStops<4>,
    after_cr: bool,
}

impl Sanitizer {
    pub fn push(&mut self, text: &str, out: &mut String) {
        let Self {
            scanner,
            tabs,
            after_cr,
        } = self;
        scanner.push(text, |piece| {
            let Piece::Char(c) = piece else { return };
            // "\r\n" and a lone "\r" both end a line.
            let skip = c == '\n' && *after_cr;
            *after_cr = c == '\r';
            if !skip {
                tabs.push(if c == '\r' { '\n' } else { c }, out);
            }
        });
    }
}

/// Expands tabs, which have no width of their own.
#[derive(Debug, Default, Clone)]
pub(crate) struct TabStops<const N: usize> {
    column: usize,
}

impl<const N: usize> TabStops<N> {
    pub fn push(&mut self, c: char, out: &mut String) {
        match c {
            '\n' => self.column = 0,
            '\t' => {
                let spaces = N - self.column % N;
                self.column += spaces;
                out.extend(std::iter::repeat_n(' ', spaces));
                return;
            }
            _ => self.column += c.width().unwrap_or(0),
        }
        out.push(c);
    }

    pub fn reset(&mut self) {
        self.column = 0;
    }
}

pub(crate) enum Piece<'a> {
    /// A visible character, `\n`, `\r` or `\t`.
    Char(char),
    /// The parameters of a colour sequence.
    Sgr(&'a str),
}

/// Splits terminal output into text and colour sequences, dropping the rest.
/// It keeps its state between calls, so the input may be cut anywhere.
#[derive(Debug, Default, Clone)]
pub(crate) struct Scanner {
    state: State,
    params: String,
    marks: u32,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum State {
    #[default]
    Text,
    /// After ESC and any intermediate characters.
    Escape,
    Csi,
    /// Inside OSC, DCS, APC, PM or SOS.
    Payload,
}

impl Scanner {
    pub fn push(&mut self, text: &str, mut sink: impl FnMut(Piece)) {
        for c in text.chars() {
            // These act the same in every state: a broken sequence ends at
            // the line end, and a new one replaces it.
            match c {
                '\n' | '\r' => {
                    self.state = State::Text;
                    self.marks = 0;
                    sink(Piece::Char(c));
                    continue;
                }
                '\x1b' => {
                    self.state = State::Escape;
                    continue;
                }
                // CAN and SUB cancel a sequence.
                '\x18' | '\x1a' => {
                    self.state = State::Text;
                    continue;
                }
                '\u{80}'..='\u{9f}' => {
                    self.state = self.introduce(c);
                    continue;
                }
                _ => {}
            }
            match self.state {
                State::Text => self.text(c, &mut sink),
                State::Escape => match c {
                    // ESC [ is the two-byte form of the C1 control CSI, etc.
                    '@'..='_' => {
                        let c1 = char::from_u32(c as u32 + 0x40).unwrap_or(c);
                        self.state = self.introduce(c1);
                    }
                    ' '..='/' => {}
                    '0'..='~' => self.state = State::Text,
                    _ => {
                        self.state = State::Text;
                        self.text(c, &mut sink);
                    }
                },
                State::Csi => match c {
                    ' '..='?' => {
                        if self.params.len() < MAX_PARAMS {
                            self.params.push(c);
                        }
                    }
                    '@'..='~' => {
                        let colour = |p: char| p.is_ascii_digit() || matches!(p, ';' | ':');
                        if c == 'm'
                            && self.params.len() < MAX_PARAMS
                            && self.params.chars().all(colour)
                        {
                            sink(Piece::Sgr(&self.params));
                        }
                        self.state = State::Text;
                    }
                    _ => {
                        self.state = State::Text;
                        self.text(c, &mut sink);
                    }
                },
                State::Payload => {
                    if c == '\x07' {
                        self.state = State::Text;
                    }
                }
            }
        }
    }

    /// The state after a C1 control character.
    fn introduce(&mut self, c1: char) -> State {
        match c1 {
            '\u{9b}' => {
                self.params.clear();
                State::Csi
            }
            '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}' => State::Payload,
            _ => State::Text,
        }
    }

    fn text(&mut self, c: char, sink: &mut impl FnMut(Piece)) {
        let Some(c) = visible(c) else { return };
        if c.width() == Some(0) {
            self.marks += 1;
            if self.marks > MAX_MARKS {
                return;
            }
        } else {
            self.marks = 0;
        }
        sink(Piece::Char(c));
    }
}

/// How many characters [`sanitize`] drops although nobody could see them.
pub fn count_hidden(text: &str) -> usize {
    text.chars()
        .filter(|c| !c.is_control() && visible(*c).is_none())
        .count()
}

/// `None` for characters that must never reach the terminal: controls (but
/// not tab), and invisible ones that reorder text or hide content in it.
pub(crate) fn visible(c: char) -> Option<char> {
    match c {
        '\t' => Some(c),
        '\u{2028}' | '\u{2029}' => Some(' '),
        c if c.is_control() => None,
        // Bidirectional marks, embeddings, overrides and isolates.
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' => None,
        '\u{2066}'..='\u{206f}' => None,
        // Zero-width spaces, invisible operators, annotations, tag characters.
        // The joiners U+200C and U+200D stay: emoji and some scripts need them.
        '\u{200b}' | '\u{2060}'..='\u{2065}' | '\u{feff}' | '\u{00ad}' => None,
        '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}' => None,
        _ => Some(c),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn removes_every_kind_of_escape_sequence() {
        for (input, want) in [
            ("a\x1b[31mb\x1b[0m", "ab"),
            ("a\x1b[2J\x1b[1;1Hb", "ab"),
            ("a\x1b]0;title\x07b", "ab"),
            ("a\x1b]8;;http://x\x1b\\b\x1b]8;;\x1b\\", "ab"),
            ("a\x1b]52;c;aGk=\u{9c}b", "ab"),
            ("a\x1bPq#0\x1b\\b", "ab"),
            ("a\x1b_Gf=100;AAAA\x1b\\b", "ab"),
            ("a\x1b^x\x1b\\b\x1bXy\x1b\\c", "abc"),
            ("a\x1b(0b\x1bcc\x1b7d", "abcd"),
            ("a\u{9b}31mb\u{9d}0;t\x07c\u{85}d", "abcd"),
            ("a\x08\x07\x00\x7fb", "ab"),
            // A sequence inside another one starts over.
            ("a\x1b[3\x1b[1mb", "ab"),
            ("a\x1bPtmux;\x1b\x1b]52;c;x\x07\x1b\\b", "ab"),
            ("a\x1b[12\x18b", "ab"),
            ("a\x1b[3中", "a中"),
        ] {
            assert_eq!(sanitize(input), want, "{input:?}");
        }
    }

    #[test]
    fn unterminated_sequence_hides_at_most_its_line() {
        for start in [
            "\x1b", "\x1b[", "\x1b[31", "\x1b]0;x", "\x1bPx", "\x1b_x", "\u{9d}x",
        ] {
            assert_eq!(sanitize(&format!("a{start}\nnext")), "a\nnext", "{start:?}");
            assert_eq!(sanitize(&format!("a{start}")), "a", "{start:?}");
        }
    }

    #[test]
    fn removes_invisible_and_reordering_characters() {
        assert_eq!(
            sanitize("a\u{202e}b\u{2066}c\u{200b}d\u{feff}e\u{e0041}\u{200f}f"),
            "abcdef"
        );
        assert_eq!(sanitize("👩‍💻 ❤️ e\u{301}"), "👩‍💻 ❤️ e\u{301}");
        let zalgo = format!("a{}b", "\u{301}".repeat(5000));
        assert_eq!(sanitize(&zalgo).chars().count(), 18);
    }

    #[test]
    fn normalises_line_ends_and_tabs() {
        assert_eq!(sanitize("a\r\nb\rc\n"), "a\nb\nc\n");
        assert_eq!(sanitize("\ta\tb\n中\tc"), "    a   b\n中  c");
    }
}
