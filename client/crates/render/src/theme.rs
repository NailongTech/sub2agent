//! Colours. They come from the terminal's own palette where possible, so the
//! user's terminal theme keeps working.

use ratatui::style::{Color, Modifier, Style};

/// How rendered text looks. `Theme::default()` is the dark one.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    /// `false` means no colours at all, also not those in command output.
    pub(crate) color: bool,
    pub(crate) light: bool,
    pub title: Style,
    pub heading: Style,
    pub strong: Style,
    pub emphasis: Style,
    pub strikethrough: Style,
    /// Inline code. Without colours it keeps its backticks instead.
    pub code: Style,
    pub link: Style,
    /// Quote bars, table borders, rules, line numbers, notes.
    pub muted: Style,
    /// The whole row of an added or removed line.
    pub added: Style,
    pub removed: Style,
    /// The words that changed within such a line.
    pub added_word: Style,
    pub removed_word: Style,
    /// The `+` and `-` signs.
    pub added_sign: Style,
    pub removed_sign: Style,
    pub syntax_comment: Style,
    pub syntax_string: Style,
    pub syntax_constant: Style,
    pub syntax_keyword: Style,
    pub syntax_function: Style,
    pub syntax_type: Style,
    pub syntax_attribute: Style,
}

impl Theme {
    /// For terminals with a dark background.
    pub fn dark() -> Self {
        let fg = |color| Style::new().fg(color);
        Self {
            color: true,
            code: fg(Color::Cyan),
            link: fg(Color::Cyan).add_modifier(Modifier::UNDERLINED),
            muted: fg(Color::DarkGray),
            // The 16 palette colours are too strong as a background, so these
            // come from the fixed 256-colour cube.
            added: Style::new().bg(Color::Indexed(22)),
            removed: Style::new().bg(Color::Indexed(52)),
            added_word: Style::new().bg(Color::Indexed(28)),
            removed_word: Style::new().bg(Color::Indexed(88)),
            added_sign: fg(Color::Green),
            removed_sign: fg(Color::Red),
            syntax_comment: fg(Color::DarkGray),
            syntax_string: fg(Color::Green),
            syntax_constant: fg(Color::Yellow),
            syntax_keyword: fg(Color::Magenta),
            syntax_function: fg(Color::Blue),
            syntax_type: fg(Color::Cyan),
            syntax_attribute: fg(Color::Yellow),
            ..Self::no_color()
        }
    }

    /// For terminals with a light background.
    pub fn light() -> Self {
        let fg = |color| Style::new().fg(color);
        Self {
            light: true,
            code: fg(Color::Blue),
            link: fg(Color::Blue).add_modifier(Modifier::UNDERLINED),
            added: Style::new().bg(Color::Indexed(194)),
            removed: Style::new().bg(Color::Indexed(224)),
            added_word: Style::new().bg(Color::Indexed(157)),
            removed_word: Style::new().bg(Color::Indexed(217)),
            syntax_constant: fg(Color::Red),
            syntax_attribute: fg(Color::Red),
            ..Self::dark()
        }
    }

    /// Bold, underline and the like only, for `NO_COLOR`.
    pub fn no_color() -> Self {
        let with = |modifier| Style::new().add_modifier(modifier);
        let none = Style::new();
        Self {
            color: false,
            light: false,
            title: with(Modifier::BOLD | Modifier::UNDERLINED),
            heading: with(Modifier::BOLD),
            strong: with(Modifier::BOLD),
            emphasis: with(Modifier::ITALIC),
            strikethrough: with(Modifier::CROSSED_OUT),
            code: none,
            link: with(Modifier::UNDERLINED),
            muted: with(Modifier::DIM),
            added: none,
            removed: none,
            added_word: with(Modifier::UNDERLINED),
            removed_word: with(Modifier::UNDERLINED),
            added_sign: with(Modifier::BOLD),
            removed_sign: with(Modifier::BOLD),
            syntax_comment: none,
            syntax_string: none,
            syntax_constant: none,
            syntax_keyword: none,
            syntax_function: none,
            syntax_type: none,
            syntax_attribute: none,
        }
    }

    /// `style` for use on a changed diff line: colours that are hard to read
    /// on its background give way to the normal text colour.
    pub(crate) fn on_change(&self, style: Style) -> Style {
        let readable = match style.fg {
            Some(Color::DarkGray) => false,
            Some(Color::Green | Color::Cyan | Color::Yellow) => !self.light,
            _ => true,
        };
        if readable {
            style
        } else {
            Style { fg: None, ..style }
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}
