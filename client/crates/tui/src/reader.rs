//! A page of text to read: `/help`, `/status`, `/context` and one file of
//! `/diff`.

use ratatui::text::{Line, Span};

use crate::page::Panel;
use crate::theme;

/// Draws the text for a width.
pub type Write = Box<dyn Fn(u16) -> Vec<Line<'static>> + Send>;

pub struct Reader {
    title: String,
    write: Write,
}

impl Reader {
    pub fn new(title: impl Into<String>, write: Write) -> Self {
        Self {
            title: title.into(),
            write,
        }
    }

    /// Text that does not depend on the width.
    pub fn fixed(title: impl Into<String>, lines: Vec<Line<'static>>) -> Self {
        Self::new(title, Box::new(move |_| lines.clone()))
    }

    pub fn panel(&self, width: u16) -> Panel {
        let head = vec![Line::styled(format!(" {}", self.title), theme::BOLD)];
        let lines = (self.write)(width.saturating_sub(1).max(1));
        Panel {
            head,
            lines: lines.into_iter().map(|line| (None, line)).collect(),
            focus: None,
            cursor: None,
            foot: vec![
                Line::raw(""),
                Line::styled(" ↑↓ pgup pgdn scroll · esc close", theme::DIM),
            ],
        }
    }
}

/// A line of a name and its value, as `/status` shows them.
pub fn pair(name: &str, value: impl Into<String>) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!(" {name:<16}"), theme::DIM),
        Span::raw(value.into()),
    ])
}

pub fn heading(text: &str) -> Line<'static> {
    Line::styled(format!(" {text}"), theme::BOLD)
}
