//! Markdown that arrives in pieces.

use ratatui::text::Line;

use crate::Theme;
use crate::escape::Sanitizer;
use crate::highlight::Highlighter;
use crate::markdown::{Fence, blocks, code_row, render};
use crate::row::Row;
use crate::text::{Prefix, Text};

/// Markdown that arrives in pieces. However the text is split, the lines
/// after the last `push` equal `markdown` of the whole text.
///
/// Finished blocks are rendered once. Only the last block can still change,
/// and of a top-level code block only its last line.
#[derive(Debug, Default)]
pub struct MarkdownStream {
    theme: Theme,
    sanitizer: Sanitizer,
    /// Everything so far, sanitized.
    source: String,
    /// How much of `source` the finished rows cover.
    done: usize,
    /// The code block at `done`, if its opening line is done but not its end.
    fence: Option<OpenFence>,
    /// Finished rows, then the rows of the unfinished tail.
    rows: Vec<Row>,
    finished: usize,
    /// The width and source length that `rows` was made for.
    rendered: Option<(u16, usize)>,
}

#[derive(Debug)]
struct OpenFence {
    fence: Fence,
    highlighter: Highlighter,
    empty: bool,
}

impl MarkdownStream {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_theme(theme: Theme) -> Self {
        Self {
            theme,
            ..Self::default()
        }
    }

    pub fn push(&mut self, chunk: &str) {
        self.sanitizer.push(chunk, &mut self.source);
    }

    /// The document so far. Repeated calls with one width only redo the
    /// part that can still change. This copies every line; a caller that
    /// draws a few of them should use [`rows`](Self::rows).
    pub fn lines(&mut self, width: u16) -> Vec<Line<'static>> {
        self.rows(width)
            .iter()
            .map(|row| row.line.clone())
            .collect()
    }

    /// Like [`lines`](Self::lines), without the copy.
    pub fn rows(&mut self, width: u16) -> &[Row] {
        match self.rendered {
            Some(now) if now == (width, self.source.len()) => return &self.rows,
            Some((old, _)) if old != width => {
                self.done = 0;
                self.finished = 0;
                self.fence = None;
            }
            _ => {}
        }
        self.rendered = Some((width, self.source.len()));
        self.rows.truncate(self.finished);
        self.finish_blocks(width);
        self.finished = self.rows.len();
        self.draw_tail(width);
        &self.rows
    }

    pub(crate) fn into_rows(mut self, width: u16) -> Vec<Row> {
        self.rows(width);
        self.rows
    }

    /// Renders all blocks that cannot change any more.
    fn finish_blocks(&mut self, width: u16) {
        // A line decides about the block before it only once it is complete.
        let complete = self.source.rfind('\n').map_or(0, |at| at + 1);
        while self.done < complete {
            if let Some(open) = &mut self.fence {
                let line = &self.source[self.done..complete];
                let line = &line[..line.find('\n').unwrap_or(line.len())];
                self.done += line.len() + 1;
                if open.fence.is_closed_by(line) {
                    self.fence = None;
                } else {
                    open.line(line, width, &self.theme, &mut self.rows);
                }
                continue;
            }
            let text = &self.source[self.done..complete];
            let mut blocks = blocks(text);
            let Some(last) = blocks.pop() else { return };
            let ends = blocks.iter().skip(1).map(|b| b.start).chain([last.start]);
            for (block, end) in blocks.iter().zip(ends) {
                render(&text[block.start..end], width, &self.theme, &mut self.rows);
            }
            self.done += last.start;
            let Some(fence) = last.fence else { return };
            let opening = &text[last.start..];
            self.done += opening.find('\n').map_or(opening.len(), |at| at + 1);
            self.fence = Some(OpenFence {
                highlighter: Highlighter::for_language(&fence.language, &self.theme),
                fence,
                empty: true,
            });
        }
    }

    /// Renders what comes after the finished blocks as if the text ended here.
    fn draw_tail(&mut self, width: u16) {
        let tail = &self.source[self.done..];
        if tail.is_empty() {
            return;
        }
        if let Some(open) = &self.fence {
            if !open.fence.is_closed_by(tail) {
                let mut open = OpenFence {
                    fence: open.fence.clone(),
                    highlighter: open.highlighter.clone(),
                    empty: open.empty,
                };
                open.line(tail, width, &self.theme, &mut self.rows);
            }
            return;
        }
        let mut starts: Vec<usize> = blocks(tail).iter().map(|b| b.start).collect();
        if starts.is_empty() {
            // Without any block it can still be a link definition.
            starts.push(0);
        }
        let ends = starts.iter().skip(1).copied().chain([tail.len()]);
        for (start, end) in starts.iter().zip(ends) {
            render(&tail[*start..end], width, &self.theme, &mut self.rows);
        }
    }
}

impl OpenFence {
    fn line(&mut self, line: &str, width: u16, theme: &Theme, rows: &mut Vec<Row>) {
        if std::mem::take(&mut self.empty) && !rows.is_empty() {
            rows.push(Row::blank());
        }
        let mut text = Text::default();
        self.highlighter
            .line(self.fence.strip(line), theme, &mut text);
        code_row(&text, Prefix::default(), Prefix::default(), width, rows);
    }
}
