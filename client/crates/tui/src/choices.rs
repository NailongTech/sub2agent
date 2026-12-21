//! A numbered list where nothing is selected until the user picks.

use std::ops::Range;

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
    /// Rows in the answer panel occupied by each label, including wraps.
    rows: Vec<Range<usize>>,
    /// Which choices were completely visible on the last frame.
    visible: Range<usize>,
}

impl Choices {
    pub fn new(items: Vec<Choice>) -> Self {
        Self {
            items,
            selected: None,
            rows: Vec::new(),
            visible: 0..0,
        }
    }

    /// Returns the confirmed item.
    pub fn key(&mut self, key: &KeyEvent) -> Option<usize> {
        match key.code {
            KeyCode::Up => self.step(-1),
            KeyCode::Down => self.step(1),
            KeyCode::Char('p') if key.modifiers == KeyModifiers::CONTROL => self.step(-1),
            KeyCode::Char('n') if key.modifiers == KeyModifiers::CONTROL => self.step(1),
            KeyCode::Enter if key.modifiers.is_empty() => {
                return self.selected.filter(|i| self.visible.contains(i));
            }
            KeyCode::Char(c @ '1'..='9') if key.modifiers.is_empty() => {
                let index = usize::from(c as u8 - b'1');
                return (self.visible.contains(&index) && !self.items[index].disabled)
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

    /// Append to the answer panel and keep the exact rows of each option.
    /// Focus its last row so that a wrapped option scrolls fully into view.
    pub fn append(
        &mut self,
        lines: &mut Vec<Line<'static>>,
        width: u16,
        muted: bool,
    ) -> Option<usize> {
        self.rows.clear();
        self.visible = 0..0;
        for (index, item) in self.items.iter().enumerate() {
            let selected = self.selected == Some(index);
            let start = lines.len();
            let style = if muted || item.disabled {
                theme::DIM
            } else if selected {
                theme::SELECTED
            } else {
                ratatui::style::Style::new()
            };
            let lead = format!("{} {}. ", if selected { "❯" } else { " " }, index + 1);
            let room = width.saturating_sub(crate::editor::columns(&lead)).max(1);
            let label = blocks::styled(sub_render::plain(&one_line(&item.label), room), style);
            lines.extend(blocks::hang(label, Span::styled(lead, style), "     "));
            self.rows.push(start..lines.len());
        }
        self.selected.map(|index| self.rows[index].end - 1)
    }

    /// A click on any visible row of a choice is its own number. Do not
    /// infer that number from text supplied by an agent.
    pub fn show(&mut self, rows: Range<usize>) -> impl Iterator<Item = (usize, char)> + '_ {
        let first = self.rows.partition_point(|r| r.start < rows.start);
        let end = self.rows.partition_point(|r| r.end <= rows.end);
        self.visible = first..end;
        self.visible.clone().take_while(|i| *i < 9).flat_map(|i| {
            let digit = char::from(b'1' + i as u8);
            self.rows[i].clone().map(move |row| (row, digit))
        })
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
        let mut panel = Vec::new();
        c.append(&mut panel, 20, false);
        assert_eq!(
            c.show(0..panel.len()).collect::<Vec<_>>(),
            [(0, '1'), (1, '2')]
        );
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
