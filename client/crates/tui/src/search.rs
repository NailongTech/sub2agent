//! Ctrl+R: finding an earlier prompt by what it says.

use ratatui::text::{Line, Span};

use crate::choices::one_line;
use crate::history::Entry;
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Sent since this program started.
    Session,
    /// Sent in this folder.
    Project,
    All,
}

impl Scope {
    fn next(self) -> Self {
        match self {
            Self::Session => Self::Project,
            Self::Project => Self::All,
            Self::All => Self::Session,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Session => "this session",
            Self::Project => "this folder",
            Self::All => "all folders",
        }
    }
}

#[derive(Debug)]
pub struct Search {
    pub query: String,
    pub scope: Scope,
    /// The selected match, counted from the newest.
    pub at: usize,
    /// The draft before the search, for Esc.
    pub draft: String,
}

impl Search {
    pub fn new(draft: String) -> Self {
        Self {
            query: String::new(),
            scope: Scope::Project,
            at: 0,
            draft,
        }
    }

    pub fn cycle(&mut self) {
        self.scope = self.scope.next();
        self.at = 0;
    }

    pub fn type_char(&mut self, c: char) {
        if !c.is_control() {
            self.query.push(c);
            self.at = 0;
        }
    }

    pub fn back(&mut self) {
        self.query.pop();
        self.at = 0;
    }

    /// Indexes into `history` that match, newest first, without repeats.
    pub fn matches(&self, history: &[Entry], cwd: &std::path::Path) -> Vec<usize> {
        let query = self.query.to_lowercase();
        let mut seen = std::collections::HashSet::new();
        (0..history.len())
            .rev()
            .filter(|&index| {
                let entry = &history[index];
                match self.scope {
                    Scope::Session => entry.fresh,
                    Scope::Project => entry.cwd == cwd,
                    Scope::All => true,
                }
            })
            .filter(|&index| history[index].text.to_lowercase().contains(&query))
            .filter(|&index| seen.insert(history[index].text.as_str()))
            .collect()
    }

    /// The rows above the composer: the matches and a title.
    pub fn lines(
        &self,
        history: &[Entry],
        matches: &[usize],
        width: u16,
        rows: usize,
    ) -> Vec<Line<'static>> {
        let room = usize::from(width.saturating_sub(4));
        let shown = rows.saturating_sub(2).max(1);
        let first = (self.at + 1).saturating_sub(shown);
        let mut lines: Vec<_> = matches
            .iter()
            .enumerate()
            .skip(first)
            .take(shown)
            .map(|(row, &index)| {
                let text: String = one_line(&history[index].text).chars().take(room).collect();
                let style = if row == self.at {
                    theme::SELECTED
                } else {
                    theme::DIM
                };
                Line::styled(format!("  {text}"), style)
            })
            .collect();
        if matches.is_empty() {
            lines.push(Line::styled("  No match", theme::DIM));
        }
        lines.reverse();
        lines.push(Line::from(vec![
            Span::styled("  Search ", theme::ACCENT),
            Span::raw(one_line(&self.query)),
            Span::styled(
                format!(
                    "  · {} · ctrl+s changes · enter uses · esc cancels",
                    self.scope.name()
                ),
                theme::DIM,
            ),
        ]));
        lines
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn entry(cwd: &str, text: &str, fresh: bool) -> Entry {
        Entry {
            cwd: PathBuf::from(cwd),
            text: text.to_string(),
            fresh,
            ..Entry::default()
        }
    }

    #[test]
    fn the_scope_decides_which_prompts_are_searched() {
        let history = [
            entry("/w", "fix the tests", false),
            entry("/x", "fix the build", false),
            entry("/w", "Fix the tests", true),
            entry("/w", "fix the tests", true),
        ];
        let mut search = Search::new(String::new());
        search.type_char('F');
        assert_eq!(search.matches(&history, "/w".as_ref()), [3, 2]);
        search.cycle();
        assert_eq!(search.matches(&history, "/w".as_ref()), [3, 2, 1]);
        search.cycle();
        assert_eq!(search.matches(&history, "/w".as_ref()), [3, 2]);
        search.type_char('z');
        assert!(search.matches(&history, "/w".as_ref()).is_empty());
    }
}
