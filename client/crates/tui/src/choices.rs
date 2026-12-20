//! A numbered list where nothing is selected until the user picks.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::text::{Line, Span};

use crate::{blocks, theme};

#[derive(Debug)]
pub struct Choice {
    pub label: String,
    /// Shown but not selectable.
    pub disabled: bool,
}

impl Choice {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            disabled: false,
        }
    }
}

#[derive(Debug)]
pub struct Choices {
    items: Vec<Choice>,
    /// Starts empty, so that a stray Enter approves nothing.
    selected: Option<usize>,
}

impl Choices {
    pub fn new(items: Vec<Choice>) -> Self {
        Self {
            items,
            selected: None,
        }
    }

    /// Returns the confirmed item.
    pub fn key(&mut self, key: &KeyEvent) -> Option<usize> {
        match key.code {
            KeyCode::Up => self.step(-1),
            KeyCode::Down => self.step(1),
            KeyCode::Char('p') if key.modifiers == KeyModifiers::CONTROL => self.step(-1),
            KeyCode::Char('n') if key.modifiers == KeyModifiers::CONTROL => self.step(1),
            KeyCode::Enter if key.modifiers.is_empty() => return self.selected,
            KeyCode::Char(c @ '1'..='9') if key.modifiers.is_empty() => {
                let index = usize::from(c as u8 - b'1');
                return self
                    .items
                    .get(index)
                    .is_some_and(|item| !item.disabled)
                    .then_some(index);
            }
            _ => {}
        }
        None
    }

    fn step(&mut self, step: isize) {
        let count = self.items.len();
        let mut at = match self.selected {
            Some(at) => at,
            None if step > 0 => count.saturating_sub(1),
            None => 0,
        };
        for _ in 0..count {
            at = (at + count).saturating_add_signed(step) % count;
            if !self.items[at].disabled {
                self.selected = Some(at);
                return;
            }
        }
    }

    /// The lines, and the row of the selected item.
    pub fn lines(&self, width: u16, muted: bool) -> (Vec<Line<'static>>, Option<usize>) {
        let mut lines = Vec::new();
        let mut focus = None;
        for (index, item) in self.items.iter().enumerate() {
            let selected = self.selected == Some(index);
            if selected {
                focus = Some(lines.len());
            }
            let style = if muted || item.disabled {
                theme::DIM
            } else if selected {
                theme::SELECTED
            } else {
                ratatui::style::Style::new()
            };
            let lead = format!("{} {}. ", if selected { "❯" } else { " " }, index + 1);
            let label = blocks::styled(
                sub_render::plain(&one_line(&item.label), width.saturating_sub(5).max(1)),
                style,
            );
            lines.extend(blocks::hang(label, Span::styled(lead, style), "     "));
        }
        (lines, focus)
    }
}

/// Labels from the agent must not fake extra rows.
pub fn one_line(text: &str) -> String {
    sub_render::sanitize(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_confirms_nothing_until_something_is_selected() {
        let mut c = Choices::new(vec![Choice::new("yes"), Choice::new("no")]);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert_eq!(c.key(&key(KeyCode::Enter)), None);
        assert_eq!(c.key(&key(KeyCode::Down)), None);
        assert_eq!(c.key(&key(KeyCode::Enter)), Some(0));
        c.key(&key(KeyCode::Up));
        assert_eq!(c.key(&key(KeyCode::Enter)), Some(1));
        assert_eq!(c.key(&key(KeyCode::Char('3'))), None);
        assert_eq!(c.key(&key(KeyCode::Char('1'))), Some(0));
    }
}
