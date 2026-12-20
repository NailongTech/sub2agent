//! The text field behind the composer and form inputs: editing, undo,
//! wrapping and the cursor position. It knows nothing about the terminal.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const MAX_UNDO: usize = 200;
const TAB: &str = "    ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edit {
    Type,
    Erase,
    Other,
}

#[derive(Debug, Default)]
pub struct Editor {
    text: String,
    /// Byte offset, always on a grapheme boundary.
    cursor: usize,
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
    last_edit: Option<Edit>,
    killed: String,
    /// The column Up and Down try to keep.
    goal_col: Option<u16>,
    layout: Option<(u16, Vec<Range<usize>>)>,
}

impl Editor {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Replaces everything and puts the cursor at the end. Can be undone.
    pub fn set_text(&mut self, text: &str) {
        self.checkpoint(Edit::Other);
        self.text = clean(text);
        self.cursor = self.text.len();
        self.changed();
    }

    /// Takes the text out and forgets the undo steps that led to it.
    pub fn take(&mut self) -> String {
        let text = std::mem::take(&mut self.text);
        let killed = std::mem::take(&mut self.killed);
        *self = Self {
            killed,
            ..Self::default()
        };
        text
    }

    pub fn insert(&mut self, text: &str) {
        let text = clean(text);
        if text.is_empty() {
            return;
        }
        // Undo steps back word by word, not letter by letter.
        let word = text.graphemes(true).count() == 1 && !text.trim().is_empty();
        self.checkpoint(if word { Edit::Type } else { Edit::Other });
        self.text.insert_str(self.cursor, &text);
        self.cursor += text.len();
        // Joining marks can merge with what follows; stay on a boundary.
        self.cursor = self.snap_forward(self.cursor);
        self.changed();
    }

    /// Enter after a trailing backslash means "new line", as in a shell.
    pub fn backslash_newline(&mut self) -> bool {
        if !self.text[..self.cursor].ends_with('\\') {
            return false;
        }
        self.checkpoint(Edit::Other);
        self.text.replace_range(self.cursor - 1..self.cursor, "\n");
        self.changed();
        true
    }

    pub fn backspace(&mut self) {
        self.erase(self.prev(self.cursor)..self.cursor, Edit::Erase);
    }

    pub fn delete(&mut self) {
        self.erase(self.cursor..self.next(self.cursor), Edit::Erase);
    }

    pub fn kill_word_left(&mut self) {
        self.kill(self.word_left_of(self.cursor)..self.cursor);
    }

    pub fn kill_word_right(&mut self) {
        self.kill(self.cursor..self.word_right_of(self.cursor));
    }

    pub fn kill_to_line_start(&mut self) {
        let start = self.line_start();
        // At the start of a line, join it with the one before.
        let start = if start == self.cursor {
            self.prev(start)
        } else {
            start
        };
        self.kill(start..self.cursor);
    }

    pub fn kill_to_line_end(&mut self) {
        let end = self.line_end();
        let end = if end == self.cursor {
            self.next(end)
        } else {
            end
        };
        self.kill(self.cursor..end);
    }

    pub fn yank(&mut self) {
        let killed = self.killed.clone();
        self.insert(&killed);
    }

    pub fn undo(&mut self) {
        if let Some(state) = self.undo.pop() {
            let now = std::mem::replace(&mut self.text, state.0);
            self.redo.push((now, self.cursor));
            self.cursor = state.1;
            self.last_edit = None;
            self.changed();
        }
    }

    pub fn redo(&mut self) {
        if let Some(state) = self.redo.pop() {
            let now = std::mem::replace(&mut self.text, state.0);
            self.undo.push((now, self.cursor));
            self.cursor = state.1;
            self.last_edit = None;
            self.changed();
        }
    }

    pub fn left(&mut self) {
        self.move_to(self.prev(self.cursor));
    }

    pub fn right(&mut self) {
        self.move_to(self.next(self.cursor));
    }

    pub fn word_left(&mut self) {
        self.move_to(self.word_left_of(self.cursor));
    }

    pub fn word_right(&mut self) {
        self.move_to(self.word_right_of(self.cursor));
    }

    pub fn home(&mut self) {
        self.move_to(self.line_start());
    }

    pub fn end(&mut self) {
        self.move_to(self.line_end());
    }

    /// Moves one displayed row up; false when already on the first.
    pub fn up(&mut self, width: u16) -> bool {
        self.vertical(width, -1)
    }

    /// Moves one displayed row down; false when already on the last.
    pub fn down(&mut self, width: u16) -> bool {
        self.vertical(width, 1)
    }

    /// The displayed rows as byte ranges. A row never exceeds `width`, and
    /// the last row always leaves a free column for the cursor.
    pub fn rows(&mut self, width: u16) -> &[Range<usize>] {
        let width = width.max(2);
        if self.layout.as_ref().is_none_or(|(w, _)| *w != width) {
            self.layout = Some((width, wrap(&self.text, width)));
        }
        self.layout.as_ref().map_or(&[], |(_, rows)| rows)
    }

    /// Row and column of the insertion point.
    pub fn cursor(&mut self, width: u16) -> (usize, u16) {
        let cursor = self.cursor;
        let rows = self.rows(width);
        let row = rows.partition_point(|r| r.start <= cursor).max(1) - 1;
        let start = rows.get(row).map_or(0, |r| r.start);
        (row, columns(&self.text[start..cursor]))
    }

    /// Puts the cursor on the displayed cell, as a mouse click does.
    pub fn click(&mut self, width: u16, row: usize, col: u16) {
        let target = self.offset_at(width, row, col);
        self.move_to(target);
    }

    fn vertical(&mut self, width: u16, step: isize) -> bool {
        let (row, col) = self.cursor(width);
        let Some(target) = row.checked_add_signed(step) else {
            return false;
        };
        if target >= self.rows(width).len() {
            return false;
        }
        let col = self.goal_col.unwrap_or(col);
        let offset = self.offset_at(width, target, col);
        self.move_to(offset);
        self.goal_col = Some(col);
        true
    }

    fn offset_at(&mut self, width: u16, row: usize, col: u16) -> usize {
        let rows = self.rows(width);
        let last = rows.len().saturating_sub(1);
        let Some(range) = rows.get(row.min(last)).cloned() else {
            return 0;
        };
        // The end of a soft-wrapped row is the start of the next one.
        let soft = rows
            .get(row + 1)
            .is_some_and(|next| next.start == range.end);
        let mut offset = range.start;
        let mut used = 0;
        for g in self.text[range.clone()].graphemes(true) {
            let w = grapheme_width(g);
            if used + w > col || (soft && offset + g.len() == range.end) {
                break;
            }
            used += w;
            offset += g.len();
        }
        offset
    }

    fn move_to(&mut self, offset: usize) {
        self.cursor = offset;
        self.goal_col = None;
        self.last_edit = None;
    }

    fn kill(&mut self, range: Range<usize>) {
        if !range.is_empty() {
            self.killed = self.text[range.clone()].to_string();
        }
        self.erase(range, Edit::Other);
    }

    fn erase(&mut self, range: Range<usize>, edit: Edit) {
        if range.is_empty() {
            return;
        }
        self.checkpoint(edit);
        self.cursor = range.start;
        self.text.replace_range(range, "");
        self.cursor = self.snap_forward(self.cursor);
        self.changed();
    }

    fn checkpoint(&mut self, edit: Edit) {
        self.redo.clear();
        if edit != Edit::Other && self.last_edit == Some(edit) {
            return;
        }
        self.undo.push((self.text.clone(), self.cursor));
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.last_edit = Some(edit);
    }

    fn changed(&mut self) {
        self.layout = None;
        self.goal_col = None;
    }

    fn line_start(&self) -> usize {
        self.text[..self.cursor].rfind('\n').map_or(0, |at| at + 1)
    }

    fn line_end(&self) -> usize {
        self.text[self.cursor..]
            .find('\n')
            .map_or(self.text.len(), |at| self.cursor + at)
    }

    // Graphemes never span a line break, so looking at one line suffices.
    fn prev(&self, at: usize) -> usize {
        let line = self.text[..at].rfind('\n').unwrap_or(0);
        self.text[line..at]
            .graphemes(true)
            .next_back()
            .map_or(at, |g| at - g.len())
    }

    fn next(&self, at: usize) -> usize {
        self.text[at..]
            .graphemes(true)
            .next()
            .map_or(at, |g| at + g.len())
    }

    fn snap_forward(&self, at: usize) -> usize {
        let line = self.text[..at].rfind('\n').map_or(0, |nl| nl + 1);
        let mut offset = line;
        for g in self.text[line..].graphemes(true) {
            if offset >= at {
                break;
            }
            offset += g.len();
        }
        offset
    }

    fn word_left_of(&self, at: usize) -> usize {
        self.text[..at]
            .split_word_bound_indices()
            .rev()
            .find(|(_, word)| is_word(word))
            .map_or(0, |(start, _)| start)
    }

    fn word_right_of(&self, at: usize) -> usize {
        self.text[at..]
            .split_word_bound_indices()
            .find(|(_, word)| is_word(word))
            .map_or(self.text.len(), |(start, word)| at + start + word.len())
    }
}

fn is_word(word: &str) -> bool {
    word.chars().any(|c| c.is_alphanumeric() || c == '_')
}

/// Control characters typed or pasted must never reach the screen.
fn clean(text: &str) -> String {
    sub_render::sanitize(
        &text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\t', TAB),
    )
}

pub fn grapheme_width(g: &str) -> u16 {
    u16::try_from(g.width()).unwrap_or(u16::MAX)
}

pub fn columns(text: &str) -> u16 {
    u16::try_from(
        text.graphemes(true)
            .map(UnicodeWidthStr::width)
            .sum::<usize>(),
    )
    .unwrap_or(u16::MAX)
}

fn wrap(text: &str, width: u16) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    let mut line_start = 0;
    for line in text.split('\n') {
        let mut start = line_start;
        let mut used = 0;
        // Where the row may break: after the last space, or around a wide
        // character, which Chinese and Japanese allow anywhere.
        let mut break_at = None;
        let mut offset = line_start;
        for g in line.graphemes(true) {
            let w = grapheme_width(g);
            if w > 1 {
                break_at = Some(offset);
            }
            if used + w > width {
                let end = break_at.filter(|at| *at > start).unwrap_or(offset);
                rows.push(start..end);
                start = end;
                used = columns(&text[start..offset]);
                break_at = None;
            }
            used += w;
            offset += g.len();
            if g == " " || w > 1 {
                break_at = Some(offset);
            }
        }
        rows.push(start..offset);
        // A full row has no cell left for the cursor.
        if used >= width {
            rows.push(offset..offset);
        }
        line_start = offset + 1;
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(text: &str) -> Editor {
        let mut editor = Editor::default();
        editor.insert(text);
        editor
    }

    fn shown(editor: &mut Editor, width: u16) -> Vec<String> {
        let rows = editor.rows(width).to_vec();
        rows.into_iter()
            .map(|r| editor.text()[r].to_string())
            .collect()
    }

    #[test]
    fn chinese_text_puts_the_cursor_at_twice_the_characters() {
        let mut e = editor("你好ab");
        assert_eq!(e.cursor(80), (0, 6));
        e.left();
        e.left();
        e.left();
        assert_eq!(e.cursor(80), (0, 2));
        e.insert("，");
        assert_eq!(e.text(), "你，好ab");
        assert_eq!(e.cursor(80), (0, 4));
    }

    #[test]
    fn a_wide_character_never_straddles_the_edge() {
        let mut e = editor("a你好吗");
        assert_eq!(shown(&mut e, 4), ["a你", "好吗", ""]);
        assert_eq!(e.cursor(4), (2, 0));
    }

    #[test]
    fn words_wrap_and_a_full_row_leaves_room_for_the_cursor() {
        let mut e = editor("hello world");
        assert_eq!(shown(&mut e, 8), ["hello ", "world"]);
        assert_eq!(e.cursor(8), (1, 5));
        assert_eq!(shown(&mut e, 5), ["hello", " ", "world", ""]);
    }

    #[test]
    fn graphemes_move_and_delete_as_one() {
        let mut e = editor("a👨‍👩‍👧e\u{301}");
        e.backspace();
        assert_eq!(e.text(), "a👨‍👩‍👧");
        e.left();
        assert_eq!(e.cursor(80), (0, 1));
        e.delete();
        assert_eq!(e.text(), "a");
    }

    #[test]
    fn up_and_down_follow_displayed_rows_and_keep_the_column() {
        let mut e = editor("abcdef\nx\n你好吗");
        assert_eq!(e.cursor(20), (2, 6));
        assert!(e.up(20));
        assert_eq!(e.cursor(20), (1, 1));
        assert!(e.up(20));
        assert_eq!(e.cursor(20), (0, 6));
        assert!(!e.up(20));
        assert!(e.down(20) && e.down(20));
        assert_eq!(e.cursor(20), (2, 6));
        assert!(!e.down(20));
    }

    #[test]
    fn moving_down_onto_a_wrapped_row_stays_on_that_row() {
        let mut e = editor("abcdefghijkl");
        assert_eq!(shown(&mut e, 4), ["abcd", "efgh", "ijkl", ""]);
        e.click(4, 1, 99);
        assert_eq!(e.cursor(4).0, 1);
    }

    #[test]
    fn undo_steps_over_typed_words_and_redo_returns() {
        let mut e = Editor::default();
        for g in ["h", "i", " ", "y", "o"] {
            e.insert(g);
        }
        e.undo();
        assert_eq!(e.text(), "hi ");
        e.undo();
        e.undo();
        assert_eq!(e.text(), "");
        e.redo();
        assert_eq!(e.text(), "hi");
    }

    #[test]
    fn killed_text_can_be_put_back() {
        let mut e = editor("one two");
        e.kill_word_left();
        assert_eq!(e.text(), "one ");
        e.home();
        e.yank();
        assert_eq!(e.text(), "twoone ");
        e.end();
        e.kill_to_line_start();
        assert!(e.is_empty());
    }

    #[test]
    fn pasted_control_sequences_are_dropped() {
        let e = editor("a\x1b[31m\r\nb\tc\u{7}");
        assert!(!e.text().contains('\x1b'));
        assert!(e.text().ends_with("\nb    c"));
    }

    #[test]
    fn backslash_before_enter_becomes_a_line_break() {
        let mut e = editor("one\\");
        assert!(e.backslash_newline());
        assert_eq!(e.text(), "one\n");
        assert!(!e.backslash_newline());
    }
}
