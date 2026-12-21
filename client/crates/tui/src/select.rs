//! Selecting text on the screen with the mouse, and what is under it.

use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::layout::Position;
use ratatui::style::Modifier;

/// Clicks closer than this count as a double or triple click.
const MULTI_CLICK: Duration = Duration::from_millis(500);

#[derive(Debug, Default)]
pub struct Selection {
    anchor: Position,
    head: Position,
    pressed: bool,
    /// Drawn while it is not empty.
    shown: bool,
    clicks: u8,
    last: Option<(Instant, Position)>,
}

/// What a press of the left button started.
#[derive(Debug, PartialEq, Eq)]
pub enum Press {
    Single,
    Word,
    Line,
}

impl Selection {
    pub fn down(&mut self, at: Position, now: Instant) -> Press {
        let again = self
            .last
            .is_some_and(|(when, place)| place == at && now.duration_since(when) < MULTI_CLICK);
        self.clicks = if again { self.clicks % 3 + 1 } else { 1 };
        self.last = Some((now, at));
        self.anchor = at;
        self.head = at;
        self.pressed = true;
        self.shown = false;
        match self.clicks {
            2 => Press::Word,
            3 => Press::Line,
            _ => Press::Single,
        }
    }

    /// True if the mouse moved with the button down.
    pub fn drag(&mut self, at: Position) -> bool {
        if !self.pressed {
            return false;
        }
        self.head = at;
        self.shown |= at != self.anchor;
        self.shown
    }

    /// Ends a press; true if text was selected, false for a plain click.
    pub fn up(&mut self) -> bool {
        std::mem::take(&mut self.pressed) && self.shown
    }

    pub fn is_pressed(&self) -> bool {
        self.pressed
    }

    pub fn clear(&mut self) {
        self.shown = false;
        self.pressed = false;
    }

    /// Selects the word or the line around the press, in `screen`.
    pub fn widen(&mut self, screen: &Buffer, press: &Press) {
        let area = screen.area;
        let at = self.anchor;
        let (start, end) = match press {
            Press::Single => return,
            Press::Line => (area.x, area.right().saturating_sub(1)),
            Press::Word => {
                let word = |x: u16| !screen[(x, at.y)].symbol().trim().is_empty();
                if !area.contains(at) || !word(at.x) {
                    return;
                }
                let mut start = at.x;
                while start > area.x && word(start - 1) {
                    start -= 1;
                }
                let mut end = at.x;
                while end + 1 < area.right() && word(end + 1) {
                    end += 1;
                }
                (start, end)
            }
        };
        self.anchor = Position::new(start, at.y);
        self.head = Position::new(end, at.y);
        self.shown = true;
    }

    /// First and last cell, in reading order.
    fn range(&self) -> Option<(Position, Position)> {
        if !self.shown {
            return None;
        }
        let (a, b) = (self.anchor, self.head);
        Some(if (a.y, a.x) <= (b.y, b.x) {
            (a, b)
        } else {
            (b, a)
        })
    }

    fn covers(&self, start: Position, end: Position, x: u16, y: u16) -> bool {
        (start.y..=end.y).contains(&y)
            && (y != start.y || x >= start.x)
            && (y != end.y || x <= end.x)
    }

    /// Shows the selection on a drawn frame.
    pub fn paint(&self, buf: &mut Buffer) {
        let Some((start, end)) = self.range() else {
            return;
        };
        let area = buf.area;
        for y in start.y..=end.y.min(area.bottom().saturating_sub(1)) {
            for x in area.x..area.right() {
                if self.covers(start, end, x, y) {
                    let cell = &mut buf[(x, y)];
                    cell.modifier.insert(Modifier::REVERSED);
                }
            }
        }
    }

    /// The selected text of `screen`, one line per row.
    pub fn text(&self, screen: &Buffer) -> String {
        let Some((start, end)) = self.range() else {
            return String::new();
        };
        let area = screen.area;
        let mut lines = Vec::new();
        for y in start.y..=end.y.min(area.bottom().saturating_sub(1)) {
            let from = if y == start.y { start.x } else { area.x };
            let to = if y == end.y { end.x } else { area.right() - 1 };
            lines.push(row(screen, y, from, to));
        }
        lines.join("\n")
    }
}

/// The text of one row from column `from` to `to`, without trailing spaces.
pub fn row(screen: &Buffer, y: u16, from: u16, to: u16) -> String {
    let area = screen.area;
    if !(area.y..area.bottom()).contains(&y) {
        return String::new();
    }
    let mut text = String::new();
    let mut skip = 0;
    for x in from.max(area.x)..=to.min(area.right().saturating_sub(1)) {
        if skip > 0 {
            skip -= 1;
            continue;
        }
        let symbol = screen[(x, y)].symbol();
        // A wide character covers the cell after it.
        skip = unicode_width::UnicodeWidthStr::width(symbol).saturating_sub(1);
        text.push_str(symbol);
    }
    text.trim_end().to_string()
}

/// The web address under a cell, if there is one.
pub fn link_at(screen: &Buffer, at: Position) -> Option<String> {
    let line = row(screen, at.y, screen.area.x, screen.area.right());
    // Cells to characters: wide ones take two columns.
    let mut column = screen.area.x;
    let mut index = None;
    for (byte, c) in line.char_indices() {
        let width = u16::try_from(unicode_width::UnicodeWidthChar::width(c).unwrap_or(0))
            .unwrap_or(1)
            .max(1);
        if at.x < column + width {
            index = Some(byte);
            break;
        }
        column += width;
    }
    let index = index?;
    let start = line[..index]
        .rfind(char::is_whitespace)
        .map_or(0, |space| space + 1);
    let end = line[index..]
        .find(char::is_whitespace)
        .map_or(line.len(), |space| index + space);
    let word = line[start..end]
        .trim_start_matches(['(', '<', '[', '"', '\''])
        .trim_end_matches(['.', ',', ';', ':', ')', ']', '>', '"', '\'', '!', '?']);
    let word = word.get(word.find("http")?..)?;
    crate::dialog::is_web_address(word).then(|| word.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(lines: &[&str]) -> Buffer {
        Buffer::with_lines(lines.iter().copied())
    }

    #[test]
    fn a_selection_spans_rows_in_reading_order() {
        let buf = screen(&["hello world", "second line", "third"]);
        let mut selection = Selection::default();
        let now = Instant::now();
        selection.down(Position::new(4, 2), now);
        selection.drag(Position::new(6, 0));
        assert!(selection.up());
        assert_eq!(selection.text(&buf), "world\nsecond line\nthird");
    }

    #[test]
    fn a_double_click_takes_a_word_and_a_third_the_line() {
        let buf = screen(&["say hello there"]);
        let mut selection = Selection::default();
        let now = Instant::now();
        let at = Position::new(6, 0);
        selection.down(at, now);
        assert_eq!(selection.down(at, now), Press::Word);
        selection.widen(&buf, &Press::Word);
        assert_eq!(selection.text(&buf), "hello");
        assert_eq!(selection.down(at, now), Press::Line);
        selection.widen(&buf, &Press::Line);
        assert_eq!(selection.text(&buf), "say hello there");
    }

    #[test]
    fn only_web_addresses_are_links() {
        let buf = screen(&["see (https://example.com/a?b=1). or javascript:x"]);
        let at = |x| link_at(&buf, Position::new(x, 0));
        assert_eq!(at(10).as_deref(), Some("https://example.com/a?b=1"));
        assert_eq!(at(40), None);
        assert_eq!(at(0), None);
    }
}
