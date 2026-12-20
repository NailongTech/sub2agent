//! One or more Markdown blocks to rows.

use pulldown_cmark::{
    Alignment, CodeBlockKind, CowStr, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};
use ratatui::style::Style;

use crate::Theme;
use crate::highlight::Highlighter;
use crate::row::Row;
use crate::text::{Prefix, Text, layout, str_width, text_width};

/// Deeper nesting is drawn as if it were this deep.
const MAX_NESTING: usize = 32;
/// A table whose columns would get narrower than this is drawn as a list.
const MIN_COLUMN: usize = 6;

fn options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS
}

/// A top-level block of a document.
pub(crate) struct Block {
    pub start: usize,
    pub fence: Option<Fence>,
}

/// The opening line of a fenced code block.
#[derive(Debug, Clone)]
pub(crate) struct Fence {
    marker: char,
    length: usize,
    indent: usize,
    pub language: String,
}

impl Fence {
    fn parse(line: &str, info: &str) -> Option<Self> {
        let rest = line.trim_start_matches(' ');
        let marker = rest.chars().next().filter(|c| matches!(c, '`' | '~'))?;
        Some(Self {
            marker,
            length: rest.chars().take_while(|c| *c == marker).count(),
            indent: line.len() - rest.len(),
            language: language(info),
        })
    }

    pub fn is_closed_by(&self, line: &str) -> bool {
        let rest = line.trim_start_matches(' ');
        let tail = rest.trim_start_matches(self.marker);
        line.len() - rest.len() < 4
            && rest.len() - tail.len() >= self.length
            && tail.trim_matches(' ').is_empty()
    }

    /// A line of code without the indentation of the fence.
    pub fn strip<'a>(&self, line: &'a str) -> &'a str {
        let spaces = line.len() - line.trim_start_matches(' ').len();
        &line[spaces.min(self.indent)..]
    }
}

fn language(info: &str) -> String {
    let end = info.find([' ', ',', '{', ':']).unwrap_or(info.len());
    info[..end].to_ascii_lowercase()
}

/// Cuts a document into its top-level blocks. All blocks but the last one
/// stay the same whatever lines follow, so they can be rendered for good.
pub(crate) fn blocks(source: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut depth = 0usize;
    let mut previous_end = 0;
    for (event, range) in Parser::new_ext(source, options()).into_offset_iter() {
        let starts = depth == 0 && !matches!(event, Event::End(_));
        match event {
            Event::Start(_) => depth += 1,
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
        if !starts {
            continue;
        }
        let start = source[..range.start].rfind('\n').map_or(0, |at| at + 1);
        // Text between two blocks is a link definition. A line right after
        // it can still turn out to be its title, so do not cut there.
        let between = source.get(previous_end..start).unwrap_or("");
        let cut = between.trim().is_empty() || between.ends_with("\n\n");
        previous_end = range.end;
        if blocks.is_empty() || (cut && blocks.last().is_some_and(|b| b.start < start)) {
            let fence = match &event {
                Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) if cut => {
                    Fence::parse(source[start..].lines().next().unwrap_or(""), info)
                }
                _ => None,
            };
            // A definition before the first block goes with that block.
            let has_definition = blocks.is_empty() && !between.trim().is_empty();
            blocks.push(Block {
                start: if blocks.is_empty() { 0 } else { start },
                fence: fence.filter(|_| !has_definition),
            });
        }
    }
    blocks
}

/// Renders Markdown blocks and appends them to `rows`.
pub(crate) fn render(source: &str, width: u16, theme: &Theme, rows: &mut Vec<Row>) {
    let parser = Parser::new_ext(source, options());
    // A document that uses reference links shows where they go.
    let mut definitions: Vec<_> = parser
        .reference_definitions()
        .iter()
        .map(|(label, def)| {
            let title = def.title.as_ref().map(|t| format!(" \"{t}\""));
            let title = title.unwrap_or_default();
            (def.span.start, format!("[{label}]: {}{title}", def.dest))
        })
        .collect();
    definitions.sort();
    let mut definitions = definitions.into_iter().peekable();

    let mut renderer = Renderer {
        source,
        theme,
        width,
        gap: false,
        rows,
        text: Text::default(),
        styles: vec![Style::new()],
        nesting: Vec::new(),
        too_deep: 0,
        lists: Vec::new(),
        links: Vec::new(),
        single_tilde: Vec::new(),
        table: None,
        code: None,
    };
    let mut depth = 0usize;
    for (event, range) in parser.into_offset_iter() {
        if depth == 0 {
            while let Some((_, text)) = definitions.next_if(|(at, _)| *at < range.start) {
                renderer.definition(&text);
            }
            renderer.gap = true;
        }
        match event {
            Event::Start(tag) => {
                depth += 1;
                renderer.start(tag, range.start);
            }
            Event::End(tag) => {
                depth = depth.saturating_sub(1);
                renderer.end(tag);
            }
            other => renderer.inline(other),
        }
    }
    renderer.flush_text();
    for (_, text) in definitions {
        renderer.definition(&text);
    }
}

/// Appends one line of a code block.
pub(crate) fn code_row(
    text: &Text,
    mut first: Prefix,
    mut rest: Prefix,
    width: u16,
    rows: &mut Vec<Row>,
) {
    for prefix in [&mut first, &mut rest] {
        prefix.push("  ", Style::new(), false);
        prefix.skip = prefix.width();
    }
    layout(text, first, rest, width, Style::new(), rows);
}

/// A list item or quote around the current block.
struct Nesting {
    /// The list marker, until the first row of the item is drawn.
    marker: Option<String>,
    rest: String,
    quote: bool,
}

struct List {
    /// The next number of an ordered list.
    number: Option<u64>,
    /// Its items are separated by blank rows.
    loose: bool,
}

struct Link {
    destination: String,
    /// Where its label starts in the text.
    label: usize,
    image: bool,
}

struct Table {
    alignments: Vec<Alignment>,
    /// The first row is the header.
    rows: Vec<Vec<Text>>,
}

struct Renderer<'a> {
    source: &'a str,
    theme: &'a Theme,
    width: u16,
    rows: &'a mut Vec<Row>,
    /// The next row must be separated from the last one.
    gap: bool,
    /// The paragraph, heading or table cell being read.
    text: Text,
    styles: Vec<Style>,
    nesting: Vec<Nesting>,
    too_deep: usize,
    lists: Vec<List>,
    links: Vec<Link>,
    /// For each open strikethrough, whether it is not really one.
    single_tilde: Vec<bool>,
    table: Option<Table>,
    code: Option<(Highlighter, String)>,
}

impl Renderer<'_> {
    fn start(&mut self, tag: Tag, at: usize) {
        match tag {
            Tag::Paragraph => {
                self.flush_text();
                if let Some(list) = self.lists.last_mut() {
                    list.loose = true;
                }
            }
            Tag::Heading { level, .. } => {
                self.flush_text();
                self.push_style(if level == HeadingLevel::H1 {
                    self.theme.title
                } else {
                    self.theme.heading
                });
            }
            Tag::BlockQuote(_) => {
                self.flush_text();
                self.flush_gap();
                self.nest(Nesting {
                    marker: None,
                    rest: "│ ".into(),
                    quote: true,
                });
            }
            Tag::CodeBlock(kind) => {
                self.flush_text();
                let language = match kind {
                    CodeBlockKind::Fenced(info) => language(&info),
                    CodeBlockKind::Indented => String::new(),
                };
                let highlighter = Highlighter::for_language(&language, self.theme);
                self.code = Some((highlighter, String::new()));
            }
            Tag::List(number) => {
                self.flush_text();
                self.lists.push(List {
                    number,
                    loose: false,
                });
            }
            Tag::Item => {
                self.flush_gap();
                let marker = match self.lists.last_mut().and_then(|l| l.number.as_mut()) {
                    Some(number) => {
                        let marker = format!("{number}. ");
                        *number = number.saturating_add(1);
                        marker
                    }
                    None => "- ".into(),
                };
                self.nest(Nesting {
                    rest: " ".repeat(marker.len()),
                    marker: Some(marker),
                    quote: false,
                });
            }
            Tag::Table(alignments) => {
                self.flush_text();
                self.table = Some(Table {
                    alignments,
                    rows: Vec::new(),
                });
            }
            Tag::TableHead => {
                self.push_style(self.theme.strong);
                self.table_row();
            }
            Tag::TableRow => self.table_row(),
            Tag::Emphasis => self.push_style(self.theme.emphasis),
            Tag::Strong => self.push_style(self.theme.strong),
            // "~5 to ~10" means "about", so a single tilde stays as it is.
            Tag::Strikethrough if self.source[at..].starts_with("~~") => {
                self.push_style(self.theme.strikethrough);
                self.single_tilde.push(false);
            }
            Tag::Strikethrough => {
                self.push("~");
                self.push_style(Style::new());
                self.single_tilde.push(true);
            }
            Tag::Link { dest_url, .. } => self.link(&dest_url, false),
            Tag::Image { dest_url, .. } => {
                self.push("[image: ");
                self.link(&dest_url, true);
            }
            Tag::HtmlBlock => self.flush_text(),
            Tag::TableCell => {}
            // Not enabled in `options`.
            Tag::FootnoteDefinition(_)
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition
            | Tag::Superscript
            | Tag::Subscript
            | Tag::MetadataBlock(_) => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::HtmlBlock => self.end_block(),
            TagEnd::Heading(_) => {
                self.styles.pop();
                self.end_block();
            }
            TagEnd::BlockQuote(_) => {
                self.end_block();
                self.unnest();
            }
            TagEnd::CodeBlock => self.end_code(),
            TagEnd::List(_) => {
                self.lists.pop();
            }
            TagEnd::Item => {
                self.flush_text();
                if self.nesting.last().is_some_and(|n| n.marker.is_some()) {
                    self.emit(&Text::default());
                }
                self.unnest();
                self.gap |= self.lists.last().is_some_and(|list| list.loose);
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    self.draw_table(&table);
                }
                self.gap = true;
            }
            TagEnd::TableHead => {
                self.styles.pop();
            }
            TagEnd::TableCell => {
                let cell = std::mem::take(&mut self.text);
                if let Some(row) = self.table.as_mut().and_then(|t| t.rows.last_mut()) {
                    row.push(cell);
                }
            }
            TagEnd::Strikethrough => {
                self.styles.pop();
                if self.single_tilde.pop() == Some(true) {
                    self.push("~");
                }
            }
            TagEnd::Emphasis | TagEnd::Strong => {
                self.styles.pop();
            }
            TagEnd::Link | TagEnd::Image => self.end_link(),
            _ => {}
        }
    }

    fn inline(&mut self, event: Event) {
        match event {
            Event::Text(text) => self.push_text(&text),
            Event::Code(text) if self.theme.color => {
                self.text.push(&text, self.style().patch(self.theme.code));
            }
            Event::Code(text) => self.push(&format!("`{text}`")),
            // Line breaks in the source stay: joining lines with a space
            // would be wrong for Chinese.
            Event::SoftBreak | Event::HardBreak => self.text.newline(),
            Event::InlineHtml(html) if is_line_break(&html) => self.text.newline(),
            // HTML is shown as it is, so that nothing in it stays hidden.
            Event::Html(html) | Event::InlineHtml(html) => {
                for (index, line) in html.split('\n').enumerate() {
                    if index > 0 {
                        self.text.newline();
                    }
                    self.push(line);
                }
            }
            Event::TaskListMarker(done) => self.push(if done { "[x] " } else { "[ ] " }),
            Event::Rule => {
                self.flush_text();
                let rule = "─".repeat(text_width(self.width, self.prefix_width()));
                self.emit(&Text::new(&rule, self.theme.muted));
                self.gap = true;
            }
            _ => {}
        }
    }

    fn push_text(&mut self, text: &CowStr) {
        match &mut self.code {
            Some((_, code)) => code.push_str(text),
            None => self.push(text),
        }
    }

    fn push(&mut self, text: &str) {
        self.text.push(text, self.style());
    }

    fn style(&self) -> Style {
        self.styles.last().copied().unwrap_or_default()
    }

    fn push_style(&mut self, style: Style) {
        self.styles.push(self.style().patch(style));
    }

    fn link(&mut self, destination: &str, image: bool) {
        self.links.push(Link {
            destination: destination.to_string(),
            label: self.text.as_str().len(),
            image,
        });
    }

    /// Writes the address behind the label, unless the label is the address.
    fn end_link(&mut self) {
        let Some(link) = self.links.pop() else { return };
        if link.image {
            self.push("]");
        }
        let style = self.style().patch(self.theme.link);
        let label = self.text.as_str().get(link.label..).unwrap_or("");
        let mail = link.destination.strip_prefix("mailto:");
        if label == link.destination || Some(label) == mail {
            let label = label.to_string();
            self.text.truncate(link.label);
            self.text.push(&label, style);
        } else if !link.destination.is_empty() {
            self.push(" (");
            self.text.push(&link.destination, style);
            self.push(")");
        }
    }

    fn nest(&mut self, nesting: Nesting) {
        if self.nesting.len() < MAX_NESTING {
            self.nesting.push(nesting);
        } else {
            self.too_deep += 1;
        }
    }

    fn unnest(&mut self) {
        if self.too_deep > 0 {
            self.too_deep -= 1;
        } else {
            self.nesting.pop();
        }
    }

    fn prefix_width(&self) -> usize {
        self.nesting.iter().map(|n| str_width(&n.rest)).sum()
    }

    /// What stands before the next row, and before the rows after it.
    fn prefixes(&mut self) -> (Prefix, Prefix) {
        let (mut first, mut rest) = (Prefix::default(), Prefix::default());
        for nesting in &mut self.nesting {
            let marker = nesting.marker.take();
            let marker = marker.as_deref().unwrap_or(&nesting.rest);
            first.push(marker, self.theme.muted, nesting.quote);
            rest.push(&nesting.rest, self.theme.muted, nesting.quote);
        }
        (first, rest)
    }

    /// Draws the pending blank row between two blocks.
    fn flush_gap(&mut self) {
        if std::mem::take(&mut self.gap) && !self.rows.is_empty() {
            let mut prefix = Prefix::default();
            for nesting in self.nesting.iter().take_while(|n| n.quote) {
                prefix.push(&nesting.rest, self.theme.muted, true);
            }
            let rest = prefix.clone();
            let text = Text::default();
            layout(&text, prefix, rest, self.width, Style::new(), self.rows);
        }
    }

    fn emit(&mut self, text: &Text) {
        self.flush_gap();
        let (first, rest) = self.prefixes();
        layout(text, first, rest, self.width, Style::new(), self.rows);
    }

    fn flush_text(&mut self) {
        let text = std::mem::take(&mut self.text);
        if !text.is_empty() {
            self.emit(&text);
        }
    }

    fn end_block(&mut self) {
        // The last line of an HTML block ends with a line break.
        let end = self.text.as_str().trim_end_matches('\n').len();
        self.text.truncate(end);
        self.flush_text();
        self.gap = true;
    }

    fn definition(&mut self, text: &str) {
        self.emit(&Text::new(text, self.theme.muted));
    }

    fn end_code(&mut self) {
        let Some((mut highlighter, code)) = self.code.take() else {
            return;
        };
        for line in code.lines() {
            let mut text = Text::default();
            highlighter.line(line, self.theme, &mut text);
            self.flush_gap();
            let (first, rest) = self.prefixes();
            code_row(&text, first, rest, self.width, self.rows);
        }
        self.gap = true;
    }

    fn table_row(&mut self) {
        if let Some(table) = &mut self.table {
            table.rows.push(Vec::new());
        }
    }

    fn draw_table(&mut self, table: &Table) {
        let available = text_width(self.width, self.prefix_width());
        let Some(widths) = column_widths(table, available) else {
            self.draw_records(table, available);
            return;
        };
        let border = self.theme.muted;
        let rule = |left: &str, middle: &str, right: &str| {
            let dashes: Vec<_> = widths.iter().map(|w| "─".repeat(w + 2)).collect();
            Text::new(&format!("{left}{}{right}", dashes.join(middle)), border)
        };
        let cells: Vec<Vec<Vec<Row>>> = table
            .rows
            .iter()
            .map(|row| {
                let cells = row.iter().zip(&widths);
                cells.map(|(cell, width)| wrap_cell(cell, *width)).collect()
            })
            .collect();
        // Rules between the rows help only if some row has several lines.
        let ruled = cells.iter().flatten().any(|cell| cell.len() > 1);
        self.emit(&rule("┌", "┬", "┐"));
        for (index, row) in cells.iter().enumerate() {
            if index == 1 || (index > 1 && ruled) {
                self.emit(&rule("├", "┼", "┤"));
            }
            let height = row.iter().map(Vec::len).max().unwrap_or(0);
            for line in 0..height {
                let mut text = Text::default();
                for (column, width) in widths.iter().enumerate() {
                    text.push(if column == 0 { "│ " } else { " │ " }, border);
                    let cell = row.get(column).and_then(|cell| cell.get(line));
                    let spans = cell.map_or(&[][..], |row| &row.line.spans);
                    let used: usize = spans.iter().map(|s| str_width(&s.content)).sum();
                    let space = width.saturating_sub(used);
                    let left = match table.alignments.get(column) {
                        Some(Alignment::Right) => space,
                        Some(Alignment::Center) => space / 2,
                        _ => 0,
                    };
                    text.push(&" ".repeat(left), Style::new());
                    for span in spans {
                        text.push(&span.content, span.style);
                    }
                    text.push(&" ".repeat(space - left), Style::new());
                }
                text.push(" │", border);
                self.emit(&text);
            }
        }
        self.emit(&rule("└", "┴", "┘"));
    }

    /// Draws a table that is too wide as one "header: value" list per row.
    fn draw_records(&mut self, table: &Table, available: usize) {
        let Some((header, body)) = table.rows.split_first() else {
            return;
        };
        if body.is_empty() {
            for cell in header {
                self.emit(cell);
            }
        }
        for (index, row) in body.iter().enumerate() {
            if index > 0 {
                self.emit(&Text::new(&"─".repeat(available.min(20)), self.theme.muted));
            }
            for (name, cell) in header.iter().zip(row) {
                if cell.is_empty() {
                    continue;
                }
                let mut text = name.clone();
                text.push(": ", self.theme.strong);
                text.append(cell);
                self.emit(&text);
            }
        }
    }
}

fn is_line_break(html: &str) -> bool {
    let name = html
        .trim_start_matches('<')
        .trim_end_matches(['>', '/', ' ']);
    name.eq_ignore_ascii_case("br")
}

fn wrap_cell(cell: &Text, width: usize) -> Vec<Row> {
    let mut rows = Vec::new();
    let width = u16::try_from(width).unwrap_or(u16::MAX);
    layout(
        cell,
        Prefix::default(),
        Prefix::default(),
        width,
        Style::new(),
        &mut rows,
    );
    rows
}

/// Column widths that fit, taking from the widest columns first. `None` if
/// the columns would get too narrow to read.
fn column_widths(table: &Table, available: usize) -> Option<Vec<usize>> {
    let columns = table.rows.first()?.len();
    let available = available.checked_sub(3 * columns + 1)?;
    let mut widths = vec![1; columns];
    for row in &table.rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = cell.width().max(*width);
        }
    }
    let total = |limit: usize| widths.iter().map(|w| (*w).min(limit)).sum::<usize>();
    if total(usize::MAX) <= available {
        return Some(widths);
    }
    let limit = (MIN_COLUMN..=available)
        .take_while(|limit| total(*limit) <= available)
        .last()?;
    Some(widths.iter().map(|w| (*w).min(limit)).collect())
}
