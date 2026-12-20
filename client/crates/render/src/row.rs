//! Rendered rows that remember how to become text again.

use ratatui::text::Line;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// One row on the screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub line: Line<'static>,
    /// How the row continues the one before it.
    pub join: Join,
    /// Columns at the left that are decoration, such as quote bars, line
    /// numbers and the indentation of a wrapped line. They are not copied.
    pub skip: usize,
}

impl Row {
    pub(crate) fn blank() -> Self {
        Self {
            line: Line::default(),
            join: Join::Break,
            skip: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    /// A new line of the text.
    Break,
    /// The same line, wrapped. `spaces` were dropped at the wrap.
    Wrap { spaces: usize },
}

/// Keeps only the lines.
pub fn into_lines(rows: Vec<Row>) -> Vec<Line<'static>> {
    rows.into_iter().map(|row| row.line).collect()
}

/// The text of `rows` without wrap breaks and decoration.
pub fn copy_text(rows: &[Row]) -> String {
    copy_range(rows, (0, 0), (rows.len(), 0))
}

/// The text between two screen positions, each a row and a column; `end` is
/// not included. A wide character counts as selected if any part of it is.
pub fn copy_range(rows: &[Row], start: (usize, usize), end: (usize, usize)) -> String {
    let mut out = String::new();
    // An end at column 0 of the row after the last adds no line break.
    let last = if end.1 == 0 && end.0 >= rows.len() {
        rows.len()
    } else {
        end.0.saturating_add(1)
    };
    for (index, row) in rows.iter().enumerate().take(last).skip(start.0) {
        if index > start.0 {
            match row.join {
                Join::Break => out.push('\n'),
                Join::Wrap { spaces } => out.extend(std::iter::repeat_n(' ', spaces)),
            }
        }
        let from = if index == start.0 { start.1 } else { 0 }.max(row.skip);
        let to = if index == end.0 { end.1 } else { usize::MAX };
        let mut column = 0;
        for g in row
            .line
            .spans
            .iter()
            .flat_map(|s| s.content.graphemes(true))
        {
            let next = column + g.width();
            if next > from && column < to {
                out.push_str(g);
            }
            column = next;
        }
    }
    out
}
