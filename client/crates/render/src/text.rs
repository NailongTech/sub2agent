//! Styled text before wrapping, and the wrapping itself.

use std::ops::Range;

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::Theme;
use crate::escape::{sanitize, visible};
use crate::row::{Join, Row};

/// Text with styles. A `\n` in it is a real line break.
#[derive(Debug, Default, Clone)]
pub(crate) struct Text {
    text: String,
    /// Where each style starts; it lasts until the next one.
    runs: Vec<(usize, Style)>,
}

impl Text {
    pub fn new(text: &str, style: Style) -> Self {
        let mut new = Self::default();
        new.push(text, style);
        new
    }

    /// Appends text of one line. Everything shown passes through here, so
    /// this also drops what a parser decoded after the input was sanitized,
    /// such as the Markdown entity `&#27;`.
    pub fn push(&mut self, text: &str, style: Style) {
        self.style(style);
        self.text.extend(text.chars().filter_map(|c| match c {
            '\n' | '\t' => Some(' '),
            c => visible(c),
        }));
    }

    pub fn append(&mut self, other: &Text) {
        for (range, style) in other.spans() {
            self.style(style);
            self.text.push_str(&other.text[range]);
        }
    }

    pub fn newline(&mut self) {
        self.text.push('\n');
    }

    /// The style of what is appended next.
    fn style(&mut self, style: Style) {
        match self.runs.last_mut() {
            Some((_, last)) if *last == style => {}
            Some((start, last)) if *start == self.text.len() => *last = style,
            _ => self.runs.push((self.text.len(), style)),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn truncate(&mut self, len: usize) {
        self.text.truncate(len);
        self.runs.retain(|(start, _)| *start < len);
    }

    /// The style runs, as ranges that cover the whole text.
    fn spans(&self) -> impl Iterator<Item = (Range<usize>, Style)> {
        let ends = self.runs.iter().skip(1).map(|(start, _)| *start);
        self.runs
            .iter()
            .zip(ends.chain([self.text.len()]))
            .map(|((start, style), end)| (*start..end, *style))
    }

    pub fn map_styles(&mut self, change: impl Fn(Style) -> Style) {
        for (_, style) in &mut self.runs {
            *style = change(*style);
        }
    }

    /// Adds `style` on top of the styles of the given ranges, which must be
    /// in order and must not overlap.
    pub fn patch(&mut self, ranges: &[Range<usize>], style: Style) {
        let mut out: Vec<(usize, Style)> = Vec::new();
        let mut ranges = ranges.iter().filter(|r| !r.is_empty()).peekable();
        for (run, base) in self.spans() {
            let mut at = run.start;
            while at < run.end {
                while ranges.next_if(|r| r.end <= at).is_some() {}
                let (end, style) = match ranges.peek() {
                    Some(r) if r.start <= at => (r.end.min(run.end), base.patch(style)),
                    Some(r) => (r.start.min(run.end), base),
                    None => (run.end, base),
                };
                out.push((at, style));
                at = end;
            }
        }
        self.runs = out;
    }

    /// Width of the widest line.
    pub fn width(&self) -> usize {
        self.text.split('\n').map(str_width).max().unwrap_or(0)
    }
}

/// Columns that `text` takes when drawn, counted the way ratatui does.
pub(crate) fn str_width(text: &str) -> usize {
    if text.is_ascii() {
        return text.len();
    }
    text.graphemes(true).map(UnicodeWidthStr::width).sum()
}

/// What stands before the text of a row.
#[derive(Debug, Default, Clone)]
pub(crate) struct Prefix {
    pub spans: Vec<Span<'static>>,
    /// How many of its columns are decoration that is not copied.
    pub skip: usize,
}

impl Prefix {
    pub fn push(&mut self, text: &str, style: Style, decoration: bool) {
        // Decoration behind a list marker is copied along with the marker.
        if decoration && self.skip == self.width() {
            self.skip += str_width(text);
        }
        self.spans.push(Span::styled(text.to_string(), style));
    }

    pub fn width(&self) -> usize {
        self.spans.iter().map(|s| str_width(&s.content)).sum()
    }

    /// Cuts columns off the left until at most `max` remain, so that deep
    /// nesting always leaves room for the text.
    fn fit(mut self, max: usize) -> Self {
        let mut excess = self.width().saturating_sub(max);
        self.skip = self.skip.saturating_sub(excess);
        while excess > 0 && !self.spans.is_empty() {
            let content = self.spans[0].content.to_string();
            let width = str_width(&content);
            if width <= excess {
                self.spans.remove(0);
                excess -= width;
                continue;
            }
            let mut cut = 0;
            let rest = content.graphemes(true).skip_while(|g| {
                let skip = cut < excess;
                cut += g.width();
                skip
            });
            self.spans[0].content = rest.collect::<String>().into();
            break;
        }
        self
    }
}

/// The columns left for text behind a prefix.
pub(crate) fn text_width(width: u16, prefix: usize) -> usize {
    let width = usize::from(width).max(1);
    width - prefix.min(max_prefix(width))
}

/// Half the width, but a wide character must still fit next to it.
fn max_prefix(width: usize) -> usize {
    (width / 2).min(width.saturating_sub(2))
}

/// Wraps `text` and appends it to `rows`. The first row starts with `first`,
/// the others with `rest`; both are equally wide.
pub(crate) fn layout(
    text: &Text,
    first: Prefix,
    rest: Prefix,
    width: u16,
    line_style: Style,
    rows: &mut Vec<Row>,
) {
    let width = usize::from(width).max(1);
    let first = first.fit(max_prefix(width));
    let rest = rest.fit(max_prefix(width));
    let columns = width - first.width().max(rest.width());
    let mut spans = text.spans().peekable();
    let mut prefix = first;
    for piece in wrap(&text.text, columns) {
        let mut line = prefix.spans.clone();
        let mut at = piece.range.start;
        while at < piece.range.end {
            let Some((run, style)) = spans.peek() else {
                break;
            };
            let end = run.end.min(piece.range.end);
            if at < end {
                line.push(Span::styled(text.text[at..end].to_string(), *style));
                at = end;
            }
            if run.end <= at {
                spans.next();
            }
        }
        rows.push(Row {
            line: Line::from(line).style(line_style),
            join: piece.join,
            skip: prefix.skip,
        });
        prefix = Prefix {
            // What stands before a continued row is never part of the text.
            skip: if piece.continues {
                rest.width()
            } else {
                rest.skip
            },
            spans: rest.spans.clone(),
        };
    }
}

/// One row of wrapped text.
#[derive(Debug, PartialEq)]
pub(crate) struct Piece {
    pub range: Range<usize>,
    pub join: Join,
    /// The next row belongs to the same line.
    pub continues: bool,
}

/// A place where the current row may end.
struct Break {
    end: usize,
    next: usize,
    spaces: usize,
    /// Width of the row up to `next`.
    width: usize,
}

/// Breaks text into rows of at most `width` columns: between words, next to
/// wide characters, and inside a word only if it does not fit on a row.
/// Takes linear time. A character wider than `width` gets a row of its own.
pub(crate) fn wrap(text: &str, width: usize) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    let mut join = Join::Break;
    let mut start = 0;
    let mut used = 0;
    let mut space_from: Option<(usize, usize)> = None; // start, width before
    let mut brk: Option<Break> = None;
    let mut previous = "";
    let mut emit = |range: Range<usize>, next: Join| {
        out.push(Piece {
            range,
            join: std::mem::replace(&mut join, next),
            continues: next != Join::Break,
        });
    };
    // Spaces that do not fit at the end of a line are dropped.
    let line_end = |end: usize, used: usize, space: Option<(usize, usize)>| match space {
        Some((from, _)) if used > width => from,
        _ => end,
    };
    for (at, g) in text.grapheme_indices(true) {
        if g == "\n" {
            emit(start..line_end(at, used, space_from), Join::Break);
            (start, used, space_from, brk, previous) = (at + 1, 0, None, None, "");
            continue;
        }
        let columns = g.width();
        if g == " " && at > start && (previous != " " || space_from.is_some()) {
            let (from, _) = *space_from.get_or_insert((at, used));
            used += 1;
            brk = Some(Break {
                end: from,
                next: at + 1,
                spaces: at + 1 - from,
                width: used,
            });
            previous = g;
            continue;
        }
        space_from = None;
        if at > start && may_break(previous, g) {
            brk = Some(Break {
                end: at,
                next: at,
                spaces: 0,
                width: used,
            });
        }
        if used + columns > width
            && let Some(b) = brk.take()
        {
            emit(start..b.end, Join::Wrap { spaces: b.spaces });
            start = b.next;
            used -= b.width;
        }
        if used + columns > width && at > start {
            emit(start..at, Join::Wrap { spaces: 0 });
            start = at;
            used = 0;
        }
        used += columns;
        previous = g;
    }
    emit(start..line_end(text.len(), used, space_from), Join::Break);
    out
}

/// Whether a row may end between two characters that are not spaces. Chinese
/// and Japanese text has no spaces, so it breaks at any character, but
/// closing punctuation stays with what it closes, and opening with what
/// follows.
fn may_break(before: &str, after: &str) -> bool {
    const CLOSING: &str = "，。、；：？！）】》〉」』〕〗”’…—·,.;:?!)]}%>»";
    const OPENING: &str = "（【《〈「『〔〖“‘([{<«$#@";
    const GLUE: [&str; 2] = ["\u{a0}", "\u{202f}"];
    if before.is_empty() || (before.width() < 2 && after.width() < 2) {
        return false;
    }
    let is_in = |set: &str, g: &str| g.chars().next().is_some_and(|c| set.contains(c));
    before != " "
        && !is_in(CLOSING, after)
        && !is_in(OPENING, before)
        && !GLUE.contains(&before)
        && !GLUE.contains(&after)
}

/// Renders plain text, wrapped to `width` columns.
pub fn plain_rows(text: &str, width: u16, _theme: &Theme) -> Vec<Row> {
    let mut rows = Vec::new();
    for line in sanitize(text).lines() {
        layout(
            &Text::new(line, Style::new()),
            Prefix::default(),
            Prefix::default(),
            width,
            Style::new(),
            &mut rows,
        );
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn rows(text: &str, width: usize) -> Vec<&str> {
        wrap(text, width)
            .into_iter()
            .map(|p| &text[p.range])
            .collect()
    }

    #[test]
    fn wraps_words_and_long_words() {
        assert_eq!(rows("the quick brown fox", 10), ["the quick", "brown fox"]);
        assert_eq!(
            rows("ab abcdefghijkl x", 5),
            ["ab", "abcde", "fghij", "kl x"]
        );
        assert_eq!(rows("abcde fghij", 5), ["abcde", "fghij"]);
        assert_eq!(rows("    indented code", 10), ["    indent", "ed code"]);
        assert_eq!(rows("a   \nb", 2), ["a", "b"]);
        assert_eq!(rows("", 5), [""]);
        assert_eq!(rows("a\n\nb", 5), ["a", "", "b"]);
    }

    #[test]
    fn wraps_chinese_without_orphaned_punctuation() {
        assert_eq!(rows("你好世界再见", 5), ["你好", "世界", "再见"]);
        assert_eq!(rows("你好，世界", 5), ["你", "好，", "世界"]);
        assert_eq!(rows("他说「你好」了", 6), ["他说", "「你", "好」了"]);
        assert_eq!(rows("使用cargo构建", 8), ["使用", "cargo构", "建"]);
    }

    #[test]
    fn keeps_emoji_and_combining_characters_whole() {
        assert_eq!(rows("👩‍💻👩‍💻👩‍💻", 4), ["👩‍💻👩‍💻", "👩‍💻"]);
        assert_eq!(
            rows("e\u{301}e\u{301}e\u{301}", 2),
            ["e\u{301}e\u{301}", "e\u{301}"]
        );
        assert_eq!(rows("🇨🇳🇫🇷", 2), ["🇨🇳", "🇫🇷"]);
    }

    #[test]
    fn very_narrow_widths_end() {
        assert_eq!(rows("中a文", 1), ["中", "a", "文"]);
        assert_eq!(rows("中a 文", 0), ["中", "a", "文"]);
        assert_eq!(rows("   a", 1), [" ", " ", " ", "a"]);
    }

    #[test]
    fn patch_splits_styles() {
        let mut text = Text::new("abc", Style::new());
        text.push("def", Style::new().red());
        text.patch(&[1..2, 2..4], Style::new().bold());
        let got: Vec<_> = text.spans().map(|(r, s)| (&text.text[r], s)).collect();
        assert_eq!(
            got,
            [
                ("a", Style::new()),
                ("b", Style::new().bold()),
                ("c", Style::new().bold()),
                ("d", Style::new().red().bold()),
                ("ef", Style::new().red()),
            ]
        );
    }
}
