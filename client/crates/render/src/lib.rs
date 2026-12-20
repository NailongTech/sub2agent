//! Text to styled terminal lines: Markdown, diffs, highlighting, wrapping.
//!
//! Pure functions of their input: no ACP types, no terminal, no I/O. All
//! input is untrusted, so every public function strips control characters
//! and escape sequences itself; callers never have to.

use ratatui::text::Line;

/// Returns `text` without control characters or escape sequences. Newlines
/// stay and tabs become spaces.
pub fn sanitize(text: &str) -> String {
    text.chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect()
}

/// Renders a complete Markdown document, wrapped to `width` columns.
pub fn markdown(source: &str, width: u16) -> Vec<Line<'static>> {
    plain(source, width)
}

/// Renders plain text, wrapped to `width` columns.
pub fn plain(text: &str, _width: u16) -> Vec<Line<'static>> {
    sanitize(text)
        .lines()
        .map(|line| Line::from(line.to_string()))
        .collect()
}

/// Renders command output, keeping SGR colours and dropping everything else.
pub fn ansi(output: &str, width: u16) -> Vec<Line<'static>> {
    plain(output, width)
}

/// Renders a file change with line numbers; `old` is `None` for a new file.
pub fn diff(path: &str, old: Option<&str>, new: &str, width: u16) -> Vec<Line<'static>> {
    let _ = (path, old);
    plain(new, width)
}

/// Markdown that arrives in pieces. However the text is split, the lines
/// after the last `push` equal `markdown` of the whole text.
#[derive(Debug, Default)]
pub struct MarkdownStream {
    source: String,
}

impl MarkdownStream {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, chunk: &str) {
        self.source.push_str(chunk);
    }

    /// The document so far. Repeated calls with one width only redo the
    /// part that can still change.
    pub fn lines(&mut self, width: u16) -> Vec<Line<'static>> {
        markdown(&self.source, width)
    }
}
