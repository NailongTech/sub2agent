//! Follows what the remote program switched on in the terminal, so that the
//! reset at the end touches only a terminal that was drawn on, and leaves the
//! alternate screen only if it was entered (otherwise the terminal restores a
//! cursor nobody saved, and the screen jumps).

const ALT_ON: [&[u8]; 3] = [b"\x1b[?1049h", b"\x1b[?1047h", b"\x1b[?47h"];
const ALT_OFF: [&[u8]; 3] = [b"\x1b[?1049l", b"\x1b[?1047l", b"\x1b[?47l"];
/// A sequence may be split between two chunks.
const CARRY: usize = 12;

/// What cooked mode does not undo: kitty keys, modifyOtherKeys, bracketed
/// paste, focus events, mouse reports, a hidden cursor, colors.
const RESET: &str = "\x1b[<u\x1b[>4;0m\x1b[?2004l\x1b[?1004l\
    \x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?25h\x1b[0m";

#[derive(Debug, Default)]
pub struct Modes {
    drew: bool,
    alt_screen: bool,
    carry: Vec<u8>,
}

impl Modes {
    pub const fn new() -> Self {
        Self {
            drew: false,
            alt_screen: false,
            carry: Vec::new(),
        }
    }

    pub fn observe(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        self.drew = true;
        let mut seen = std::mem::take(&mut self.carry);
        seen.extend_from_slice(data);
        let (on, off) = (last_of(&seen, &ALT_ON), last_of(&seen, &ALT_OFF));
        if on != off {
            self.alt_screen = on > off;
        }
        self.carry = seen.split_off(seen.len().saturating_sub(CARRY));
    }

    /// What to write at the end; empty when the session never drew.
    pub fn reset(&self) -> String {
        match (self.drew, self.alt_screen) {
            (false, _) => String::new(),
            (true, false) => RESET.to_string(),
            (true, true) => format!("{RESET}\x1b[?1049l"),
        }
    }
}

/// Where the last of `sequences` starts.
fn last_of(data: &[u8], sequences: &[&[u8]]) -> Option<usize> {
    (0..data.len())
        .rev()
        .filter(|&i| data[i] == 0x1b)
        .find(|&i| sequences.iter().any(|s| data[i..].starts_with(s)))
}

#[cfg(test)]
mod tests {
    use super::Modes;

    fn reset_after(chunks: &[&str]) -> String {
        let mut modes = Modes::new();
        for chunk in chunks {
            modes.observe(chunk.as_bytes());
        }
        modes.reset()
    }

    #[test]
    fn nothing_is_reset_before_the_session_drew() {
        assert_eq!(reset_after(&[]), "");
        assert_eq!(reset_after(&[""]), "");
    }

    /// Go: TestExitResetsTerminalModes.
    #[test]
    fn exit_resets_terminal_modes() {
        let reset = reset_after(&["hello"]);
        for sequence in [
            "\x1b[<u",
            "\x1b[>4;0m",
            "\x1b[?2004l",
            "\x1b[?1004l",
            "\x1b[?1000l",
            "\x1b[?1006l",
            "\x1b[?25h",
            "\x1b[0m",
        ] {
            assert!(reset.contains(sequence), "{sequence:?}");
        }
    }

    /// Go: TestResetLeavesAltScreenOnlyIfAgentEnteredIt.
    #[test]
    fn reset_leaves_alt_screen_only_if_agent_entered_it() {
        for (chunks, leaves) in [
            (&["hello"][..], false),
            (&["\x1b[?1049h"], true),
            (&["\x1b[?1049h", "x", "\x1b[?1049l"], false),
            (&["\x1b[?10", "49h and text"], true),
            (&["\x1b[?1049h", "long enough text\x1b[?47", "l"], false),
            (&["\x1b[?1049l\x1b[?1047h"], true),
        ] {
            let reset = reset_after(chunks);
            assert_eq!(reset.ends_with("\x1b[?1049l"), leaves, "{chunks:?}");
        }
    }
}
