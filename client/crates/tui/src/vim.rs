//! Vim keys for the composer: insert and normal mode with the common
//! motions and operators. The switch is kept in `ui.json` in the state
//! folder, never in config.toml.

use std::io::{Read, Seek, Write};
use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};

use crate::editor::Editor;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Insert,
    Normal,
}

#[derive(Debug, Default)]
pub struct Vim {
    pub mode: Mode,
    /// An operator (`d`, `c`) or `g` waiting for its second key.
    pending: Option<char>,
}

/// What became of a key.
#[derive(Debug, PartialEq, Eq)]
pub enum Done {
    /// Vim used it.
    Taken,
    /// The usual handling goes on with it.
    Pass,
    /// Handle it as this key instead, e.g. `k` as Up for the history.
    As(KeyCode),
}

impl Vim {
    pub fn key(&mut self, editor: &mut Editor, key: &KeyEvent) -> Done {
        let plain = key.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        if self.mode == Mode::Insert {
            if key.code == KeyCode::Esc {
                self.mode = Mode::Normal;
                editor.left();
                return Done::Taken;
            }
            return Done::Pass;
        }
        if key.code == KeyCode::Char('r') && key.modifiers == KeyModifiers::CONTROL {
            editor.redo();
            return Done::Taken;
        }
        let KeyCode::Char(c) = key.code else {
            self.pending = None;
            return Done::Pass;
        };
        if !plain {
            return Done::Pass;
        }
        if let Some(op) = self.pending.take() {
            self.operate(editor, op, c);
            return Done::Taken;
        }
        match c {
            'h' => editor.left(),
            'l' => editor.right(),
            'j' => return Done::As(KeyCode::Down),
            'k' => return Done::As(KeyCode::Up),
            'w' | 'W' => next_word(editor),
            'e' | 'E' => editor.word_right(),
            'b' | 'B' => editor.word_left(),
            '0' | '^' => editor.home(),
            // Normal mode rests on the last letter, not after it.
            '$' => {
                editor.end();
                if !editor.text()[..editor.position()].ends_with('\n') {
                    editor.left();
                }
            }
            'x' => editor.delete(),
            'X' => editor.backspace(),
            'D' => editor.kill_to_line_end(),
            'C' => {
                editor.kill_to_line_end();
                self.mode = Mode::Insert;
            }
            'u' => editor.undo(),
            'p' => {
                editor.right();
                editor.yank();
            }
            'P' => editor.yank(),
            'i' => self.mode = Mode::Insert,
            'a' => {
                editor.right();
                self.mode = Mode::Insert;
            }
            'I' => {
                editor.home();
                self.mode = Mode::Insert;
            }
            'A' => {
                editor.end();
                self.mode = Mode::Insert;
            }
            'o' => {
                editor.end();
                editor.insert("\n");
                self.mode = Mode::Insert;
            }
            'O' => {
                editor.home();
                editor.insert("\n");
                editor.left();
                self.mode = Mode::Insert;
            }
            'd' | 'c' | 'g' => self.pending = Some(c),
            'G' => editor.set_position(editor.text().len()),
            // Other letters must not end up in the text.
            _ => {}
        }
        Done::Taken
    }

    /// The second key of `dd`, `dw`, `cw`, `gg` and the like.
    fn operate(&mut self, editor: &mut Editor, op: char, motion: char) {
        if op == 'g' {
            if motion == 'g' {
                editor.set_position(0);
            }
            return;
        }
        let start = editor.position();
        let range = if motion == op {
            line(editor.text(), start)
        } else {
            match motion {
                // As in vim, `cw` stops at the end of the word.
                'w' | 'W' if op == 'd' => next_word(editor),
                'w' | 'W' | 'e' | 'E' => editor.word_right(),
                'b' | 'B' => editor.word_left(),
                '0' | '^' => editor.home(),
                '$' => editor.end(),
                'h' => editor.left(),
                'l' => editor.right(),
                _ => return,
            }
            let end = editor.position();
            start.min(end)..start.max(end)
        };
        editor.kill(range);
        if op == 'c' {
            self.mode = Mode::Insert;
        }
    }
}

/// To the start of the next word: past this one and the spaces after it.
fn next_word(editor: &mut Editor) {
    editor.word_right();
    while editor.text()[editor.position()..].starts_with(char::is_whitespace) {
        editor.right();
    }
}

/// The line around `at` with its line break, as `dd` takes it.
fn line(text: &str, at: usize) -> std::ops::Range<usize> {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = text[at..].find('\n').map_or(text.len(), |i| at + i + 1);
    // The last line takes the break before it instead.
    if end == text.len() && !text[start..].contains('\n') && start > 0 {
        return start - 1..end;
    }
    start..end
}

/// What the interface remembers between runs that is not configuration.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Ui {
    #[serde(default)]
    pub vim: bool,
}

fn ui_path() -> Option<PathBuf> {
    Some(crate::history::state_dir()?.join("ui.json"))
}

impl Ui {
    /// A missing or unreadable file means the defaults.
    pub fn load() -> Self {
        ui_path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = ui_path().ok_or_else(|| std::io::Error::other("no state folder"))?;
        let mut file = crate::history::open_private(&path)?;
        let mut old = String::new();
        file.read_to_string(&mut old)?;
        // Keep fields a newer version may have written.
        let mut value: serde_json::Value =
            serde_json::from_str(&old).unwrap_or_else(|_| serde_json::json!({}));
        if let Some(object) = value.as_object_mut() {
            object.insert("vim".into(), self.vim.into());
        } else {
            value = serde_json::json!({ "vim": self.vim });
        }
        file.set_len(0)?;
        file.rewind()?;
        file.write_all(value.to_string().as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str, at: usize, keys: &str) -> (String, usize, Mode) {
        let mut editor = Editor::default();
        editor.insert(text);
        editor.set_position(at);
        let mut vim = Vim {
            mode: Mode::Normal,
            pending: None,
        };
        for c in keys.chars() {
            let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
            if vim.key(&mut editor, &key) == Done::Pass {
                editor.insert(&c.to_string());
            }
        }
        (editor.text().to_string(), editor.position(), vim.mode)
    }

    #[test]
    fn operators_take_words_and_lines() {
        assert_eq!(run("one two", 0, "dw").0, "two");
        assert_eq!(run("one two", 0, "cwnew").0, "new two");
        assert_eq!(run("a\nb\nc", 2, "dd").0, "a\nc");
        assert_eq!(run("a\nb", 2, "dd").0, "a");
        assert_eq!(run("abc", 1, "x").0, "ac");
        assert_eq!(run("abc", 0, "$iZ").0, "abZc");
        assert_eq!(run("abc", 0, "AZ").2, Mode::Insert);
        assert_eq!(run("abc", 0, "q").0, "abc", "unbound letters are not typed");
    }

    #[test]
    fn j_and_k_go_through_the_history_like_the_arrows() {
        let mut vim = Vim {
            mode: Mode::Normal,
            pending: None,
        };
        let key = KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE);
        assert_eq!(vim.key(&mut Editor::default(), &key), Done::As(KeyCode::Up));
    }
}
