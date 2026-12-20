//! The message being written, with the history of sent ones.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::editor::Editor;

#[derive(Debug, Default)]
pub struct Composer {
    pub editor: Editor,
    history: Vec<String>,
    /// The entry shown, and the draft to return to.
    browsing: Option<(usize, String)>,
}

impl Composer {
    /// Takes the message out and remembers it.
    pub fn submit(&mut self) -> String {
        let text = self.editor.take();
        self.remember(&text);
        text
    }

    /// Empties the field; Up brings the text back.
    pub fn clear(&mut self) {
        self.submit();
    }

    fn remember(&mut self, text: &str) {
        self.browsing = None;
        if !text.trim().is_empty() && self.history.last().is_none_or(|last| last != text) {
            self.history.push(text.to_string());
        }
    }

    /// Whether the field shows an old message, as it was.
    pub fn recalled(&self) -> bool {
        self.browsing
            .as_ref()
            .and_then(|(index, _)| self.history.get(*index))
            .is_some_and(|text| text == self.editor.text())
    }

    /// Puts `text` before the current draft.
    pub fn take_back(&mut self, text: &str) {
        let draft = self.editor.text();
        let joined = if draft.is_empty() {
            text.to_string()
        } else {
            format!("{text}\n{draft}")
        };
        self.browsing = None;
        self.editor.set_text(&joined);
    }

    fn older(&mut self) {
        let index = match &self.browsing {
            Some((0, _)) => return,
            Some((index, _)) => index - 1,
            None => match self.history.len().checked_sub(1) {
                Some(index) => index,
                None => return,
            },
        };
        let draft = match self.browsing.take() {
            Some((_, draft)) => draft,
            None => self.editor.text().to_string(),
        };
        self.editor.set_text(&self.history[index]);
        self.browsing = Some((index, draft));
    }

    fn newer(&mut self) {
        let Some((index, draft)) = self.browsing.take() else {
            return;
        };
        match self.history.get(index + 1) {
            Some(text) => {
                self.editor.set_text(text);
                self.browsing = Some((index + 1, draft));
            }
            None => self.editor.set_text(&draft),
        }
    }

    /// Handles Up and Down; `width` is that of the text field.
    pub fn vertical(&mut self, key: KeyCode, width: u16) {
        match key {
            KeyCode::Up if !self.editor.up(width) => self.older(),
            KeyCode::Down if !self.editor.down(width) => self.newer(),
            _ => {}
        }
    }
}

/// Whether the key asks for a line break instead of sending.
pub fn is_newline(key: &KeyEvent) -> bool {
    match key.code {
        KeyCode::Enter => key
            .modifiers
            .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL),
        KeyCode::Char('j') => key.modifiers.contains(KeyModifiers::CONTROL),
        _ => false,
    }
}

/// Editing keys shared by the composer and form fields.
pub fn edit(editor: &mut Editor, key: &KeyEvent) -> bool {
    // Windows reports AltGr as Ctrl+Alt; those are ordinary characters.
    let alt_gr = key
        .modifiers
        .contains(KeyModifiers::CONTROL | KeyModifiers::ALT)
        && cfg!(windows);
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL) && !alt_gr;
    let alt = key.modifiers.contains(KeyModifiers::ALT) && !alt_gr;
    let word = ctrl || alt;
    match key.code {
        KeyCode::Char(c) if !ctrl && !alt => {
            editor.insert(c.encode_utf8(&mut [0; 4]));
        }
        KeyCode::Char('a') if ctrl => editor.home(),
        KeyCode::Char('e') if ctrl => editor.end(),
        KeyCode::Char('b') if ctrl => editor.left(),
        KeyCode::Char('f') if ctrl => editor.right(),
        KeyCode::Char('b') if alt => editor.word_left(),
        KeyCode::Char('f') if alt => editor.word_right(),
        KeyCode::Char('d') if alt => editor.kill_word_right(),
        KeyCode::Char('d') if ctrl => editor.delete(),
        KeyCode::Char('h') if ctrl => editor.backspace(),
        KeyCode::Char('w') if ctrl => editor.kill_word_left(),
        KeyCode::Char('u') if ctrl => editor.kill_to_line_start(),
        KeyCode::Char('k') if ctrl => editor.kill_to_line_end(),
        KeyCode::Char('y') if ctrl => editor.yank(),
        // Without the enhanced protocol Ctrl+_ arrives as Ctrl+7.
        KeyCode::Char('z' | '_' | '-' | '7' | '/') if ctrl => editor.undo(),
        KeyCode::Char('z' | 'Z') if alt => editor.redo(),
        KeyCode::Left if word => editor.word_left(),
        KeyCode::Right if word => editor.word_right(),
        KeyCode::Left => editor.left(),
        KeyCode::Right => editor.right(),
        KeyCode::Home => editor.home(),
        KeyCode::End => editor.end(),
        KeyCode::Backspace if word => editor.kill_word_left(),
        KeyCode::Backspace => editor.backspace(),
        KeyCode::Delete if word => editor.kill_word_right(),
        KeyCode::Delete => editor.delete(),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_returns_to_the_draft() {
        let mut c = Composer::default();
        for text in ["one", "two"] {
            c.editor.insert(text);
            c.submit();
        }
        c.editor.insert("draft");
        c.vertical(KeyCode::Up, 80);
        assert_eq!(c.editor.text(), "two");
        c.vertical(KeyCode::Up, 80);
        c.vertical(KeyCode::Up, 80);
        assert_eq!(c.editor.text(), "one");
        c.vertical(KeyCode::Down, 80);
        c.vertical(KeyCode::Down, 80);
        assert_eq!(c.editor.text(), "draft");
    }
}
