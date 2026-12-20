//! A page with a list to choose from, narrowed down by typing.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::text::{Line, Span};

use crate::choices::one_line;
use crate::composer;
use crate::editor::{self, Editor};
use crate::page::{Action, Panel};
use crate::theme;
use crate::view::cut;

pub struct Item {
    /// From the agent in part: cleaned when drawn.
    pub label: String,
    /// At the right, such as a time.
    pub detail: String,
    /// Also found by the filter, but not shown.
    pub hidden: String,
    pub current: bool,
    pub action: Action,
}

pub struct Picker {
    title: String,
    /// What Enter does, for the help line.
    verb: &'static str,
    items: Vec<Item>,
    filter: Editor,
    /// Position among the items that match.
    selected: usize,
    /// Instead of items.
    note: Option<String>,
    error: Option<String>,
    /// What Delete does with an item.
    remove: Option<fn(&Item) -> Option<Action>>,
    /// Delete was pressed once.
    asked: bool,
    chosen: Option<Action>,
}

impl Picker {
    pub fn new(title: impl Into<String>, verb: &'static str, items: Vec<Item>) -> Self {
        let selected = items.iter().position(|item| item.current).unwrap_or(0);
        Self {
            title: title.into(),
            verb,
            items,
            filter: Editor::default(),
            selected,
            note: None,
            error: None,
            remove: None,
            asked: false,
            chosen: None,
        }
    }

    pub fn note(mut self, text: impl Into<String>) -> Self {
        self.note = Some(text.into());
        self
    }

    pub fn filtered(mut self, text: &str) -> Self {
        self.filter.set_text(text);
        self
    }

    pub fn removing(mut self, remove: fn(&Item) -> Option<Action>) -> Self {
        self.remove = Some(remove);
        self
    }

    /// Fills a list that was still being fetched.
    pub fn fill(&mut self, items: Vec<Item>, empty: &str) {
        self.note = items.is_empty().then(|| empty.to_string());
        self.items = items;
        self.selected = 0;
    }

    pub fn fail(&mut self, error: String) {
        if self.items.is_empty() {
            self.note = None;
        }
        self.error = Some(error);
    }

    /// Takes out the items that `gone` names.
    pub fn drop_items(&mut self, gone: impl Fn(&Action) -> bool) {
        self.items.retain(|item| !gone(&item.action));
        self.selected = self.selected.min(self.matching().len().saturating_sub(1));
    }

    pub fn take(&mut self) -> Option<Action> {
        self.chosen.take()
    }

    fn matching(&self) -> Vec<usize> {
        let words: Vec<_> = self
            .filter
            .text()
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let fits = |item: &Item| {
            let text = format!("{} {} {}", item.label, item.detail, item.hidden).to_lowercase();
            words.iter().all(|word| text.contains(word))
        };
        (0..self.items.len())
            .filter(|index| fits(&self.items[*index]))
            .collect()
    }

    pub fn step(&mut self, down: bool) {
        let count = self.matching().len();
        if count > 0 {
            self.asked = false;
            self.selected = (self.selected + if down { 1 } else { count - 1 }) % count;
        }
    }

    pub fn key(&mut self, key: &KeyEvent) {
        let ctrl = key.modifiers == KeyModifiers::CONTROL;
        self.error = None;
        match key.code {
            KeyCode::Up => self.step(false),
            KeyCode::Down => self.step(true),
            KeyCode::Char('p') if ctrl => self.step(false),
            KeyCode::Char('n') if ctrl => self.step(true),
            KeyCode::Enter if !self.asked => self.choose(self.selected),
            KeyCode::Delete | KeyCode::Char('x')
                if self.remove.is_some() && (ctrl || key.code == KeyCode::Delete) =>
            {
                self.delete();
            }
            _ => {
                let before = self.filter.text().to_string();
                composer::edit(&mut self.filter, key);
                if self.filter.text() != before {
                    self.selected = 0;
                }
                self.asked = false;
            }
        }
    }

    fn choose(&mut self, at: usize) {
        if let Some(index) = self.matching().get(at) {
            self.chosen = Some(self.items[*index].action.clone());
        }
    }

    fn delete(&mut self) {
        let Some(index) = self.matching().get(self.selected).copied() else {
            return;
        };
        let item = &self.items[index];
        let Some(action) = self.remove.and_then(|remove| remove(item)) else {
            self.error = Some("This one is open and cannot be deleted".to_string());
            return;
        };
        if std::mem::replace(&mut self.asked, true) {
            self.asked = false;
            self.chosen = Some(action);
        }
    }

    pub fn click(&mut self, at: usize) {
        self.asked = false;
        self.selected = at;
        self.choose(at);
    }

    pub fn paste(&mut self, text: &str) {
        self.filter.insert(&one_line(text));
        self.selected = 0;
    }

    /// Whether Esc had something to undo here.
    pub fn cancel(&mut self) -> bool {
        if std::mem::take(&mut self.asked) {
            return true;
        }
        let filtered = !self.filter.is_empty();
        self.filter.set_text("");
        filtered
    }

    pub fn panel(&mut self, width: u16) -> Panel {
        let matching = self.matching();
        let count = match self.items.len() {
            0 => String::new(),
            all => format!("  {} of {all}", matching.len()),
        };
        let mut head = vec![Line::from(vec![
            Span::styled(format!(" {}", one_line(&self.title)), theme::BOLD),
            Span::styled(count, theme::DIM),
        ])];
        let mut cursor = None;
        if !self.items.is_empty() {
            let field = " search: ";
            let typed = cut(self.filter.text(), width.saturating_sub(11));
            cursor = Some(editor::columns(field) + self.filter.cursor(u16::MAX).1);
            head.push(Line::from(vec![
                Span::styled(field, theme::DIM),
                Span::raw(typed),
            ]));
        }
        let mut lines = Vec::new();
        for (at, index) in matching.iter().enumerate() {
            let item = &self.items[*index];
            let selected = at == self.selected;
            let lead = if selected { " ❯ " } else { "   " };
            let mark = if item.current { " ✔" } else { "" };
            let detail = one_line(&item.detail);
            let room = width.saturating_sub(editor::columns(&detail) + 6);
            let label = cut(&format!("{}{mark}", one_line(&item.label)), room);
            let used = 3 + editor::columns(&label) + editor::columns(&detail) + 1;
            let gap = " ".repeat(usize::from(width.saturating_sub(used)));
            let style = if selected {
                theme::SELECTED
            } else {
                ratatui::style::Style::new()
            };
            lines.push((
                Some(at),
                Line::from(vec![
                    Span::styled(format!("{lead}{label}{gap}"), style),
                    Span::styled(detail, theme::DIM),
                ]),
            ));
        }
        let note = match &self.note {
            Some(note) => Some(note.as_str()),
            None if matching.is_empty() && !self.items.is_empty() => Some("Nothing matches"),
            None => None,
        };
        if let Some(note) = note {
            lines.push((None, Line::styled(format!("   {note}"), theme::DIM)));
        }
        let status = if self.asked {
            Line::styled(
                " Delete this for good? Press delete again, or esc to keep it",
                theme::WARN,
            )
        } else {
            let error = self.error.as_ref().map(|error| one_line(error));
            Line::styled(format!(" {}", error.unwrap_or_default()), theme::ERROR)
        };
        let delete = if self.remove.is_some() {
            " · del delete"
        } else {
            ""
        };
        let help = format!(" enter {} · type to search{delete} · esc close", self.verb);
        Panel {
            head,
            lines,
            focus: (!matching.is_empty()).then_some(self.selected),
            cursor,
            foot: vec![status, Line::styled(help, theme::DIM)],
        }
    }
}
