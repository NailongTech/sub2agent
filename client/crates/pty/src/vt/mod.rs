//! A minimal model of the remote terminal: enough to know where the server's
//! cursor is, what each cell holds and with which pen, so that local echo
//! prediction can draw on top of it and take its drawing back exactly. It
//! never guesses: anything it can't follow marks the cursor uncertain (until
//! the next absolute position) and the affected cells unknown (until the
//! server draws or erases them again).

mod args;
mod cell;
mod control;
#[cfg(test)]
pub(crate) mod dump;
mod parser;
#[cfg(test)]
mod tests;
mod width;

use std::sync::Arc;

pub use cell::{Cell, Glyph, Pen};
pub use width::char_width;

type Grid = Vec<Vec<Cell>>;

pub struct Model {
    pub(crate) cols: usize,
    pub(crate) rows: usize,
    grid: Grid,
    /// The inactive buffer: the primary one while the alternate is shown.
    other: Grid,
    alt: bool,
    /// Some cell of `grid` may be known.
    any_known: bool,

    pub(crate) cx: usize,
    pub(crate) cy: usize,
    wrap_next: bool,
    /// `cx` and `cy` are exactly where the real terminal's cursor is.
    pub(crate) certain: bool,
    pub(crate) pen: Arc<Pen>,

    modes: Modes,
    /// The first and last row of the scroll region.
    top: usize,
    bottom: usize,
    tabs: Vec<bool>,

    charsets: Charsets,
    /// SS2 or SS3: the next glyph comes from G2 or G3.
    single_shift: bool,
    saved: Option<Saved>,
    /// The cursor that mode 1049 saves when it enters the alternate screen.
    saved_1049: Option<Saved>,
    last: Option<(Glyph, usize)>,
    parser: parser::Parser,
}

#[derive(Clone, Copy)]
struct Modes {
    cursor_visible: bool,
    autowrap: bool,
    origin: bool,
    insert: bool,
    side_margins: bool,
}

impl Default for Modes {
    fn default() -> Self {
        Self {
            cursor_visible: true,
            autowrap: true,
            origin: false,
            insert: false,
            side_margins: false,
        }
    }
}

#[derive(Clone, Copy)]
struct Charsets {
    g0: u8,
    g1: u8,
    /// G1 is in use (after SO).
    shifted: bool,
}

impl Default for Charsets {
    fn default() -> Self {
        Self {
            g0: b'B',
            g1: b'B',
            shifted: false,
        }
    }
}

#[derive(Clone)]
struct Saved {
    cx: usize,
    cy: usize,
    wrap_next: bool,
    certain: bool,
    pen: Arc<Pen>,
    origin: bool,
    charsets: Charsets,
}

fn new_grid(cols: usize, rows: usize) -> Grid {
    vec![vec![Cell::default(); cols]; rows]
}

impl Model {
    /// Nothing is known yet about the content and the cursor.
    pub fn new(cols: usize, rows: usize) -> Self {
        let (cols, rows) = (cols.max(1), rows.max(1));
        Self {
            cols,
            rows,
            grid: new_grid(cols, rows),
            other: new_grid(cols, rows),
            alt: false,
            any_known: false,
            cx: 0,
            cy: 0,
            wrap_next: false,
            certain: false,
            pen: Arc::default(),
            modes: Modes::default(),
            top: 0,
            bottom: rows - 1,
            tabs: (0..cols).map(|i| i > 0 && i % 8 == 0).collect(),
            charsets: Charsets::default(),
            single_shift: false,
            saved: None,
            saved_1049: None,
            last: None,
            parser: parser::Parser::default(),
        }
    }

    /// The local terminal changed size and may have moved its lines. Nothing
    /// on it can be trusted until the server repaints and positions the
    /// cursor. Its modes, pen and saved cursors stay.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        if cols == self.cols && rows == self.rows {
            return;
        }
        let Self {
            cols,
            rows,
            grid,
            other,
            any_known,
            cx,
            cy,
            wrap_next,
            certain,
            top,
            bottom,
            tabs,
            ..
        } = Self::new(cols, rows);
        (self.cols, self.rows, self.grid, self.other) = (cols, rows, grid, other);
        (self.cx, self.cy, self.wrap_next) = (cx, cy, wrap_next);
        (self.top, self.bottom, self.tabs) = (top, bottom, tabs);
        (self.certain, self.any_known) = (certain, any_known);
        // The terminal may have moved what they point at.
        for saved in [&mut self.saved, &mut self.saved_1049]
            .into_iter()
            .flatten()
        {
            saved.certain = false;
        }
    }

    /// Marks the whole screen unknown and the cursor uncertain.
    pub fn forget(&mut self) {
        self.forget_cells();
        self.certain = false;
    }

    fn forget_cells(&mut self) {
        if std::mem::take(&mut self.any_known) {
            for cell in self.grid.iter_mut().flatten() {
                cell.known = false;
            }
        }
    }

    /// Glyphs print as themselves: no line-drawing charset.
    pub(crate) fn plain(&self) -> bool {
        let active = if self.charsets.shifted {
            self.charsets.g1
        } else {
            self.charsets.g0
        };
        matches!(active, b'B' | b'U') && !self.single_shift
    }

    /// The state allows drawing on this screen and taking it back exactly.
    pub(crate) fn drawable(&self) -> bool {
        self.certain
            && self.modes.cursor_visible
            && !self.wrap_next
            && self.plain()
            && !self.modes.insert
            && !self.modes.origin
            && !self.modes.side_margins
    }

    /// An unknown cell when it is outside the screen.
    pub fn cell(&self, row: usize, col: usize) -> Cell {
        let cell = self.grid.get(row).and_then(|r| r.get(col));
        cell.cloned().unwrap_or_default()
    }

    /// An erased cell. The caller puts it on the screen.
    fn blank(&mut self) -> Cell {
        self.any_known = true;
        Cell {
            glyph: Glyph::new(' '),
            width: 1,
            pen: Arc::new(self.pen.of_blank()),
            known: true,
        }
    }

    fn fill(&mut self, rows: std::ops::Range<usize>, with: &Cell) {
        for row in &mut self.grid[rows] {
            row.fill(with.clone());
        }
    }

    fn clear(&mut self) {
        let blank = self.blank();
        self.fill(0..self.rows, &blank);
    }

    fn save(&self) -> Saved {
        Saved {
            cx: self.cx,
            cy: self.cy,
            wrap_next: self.wrap_next,
            certain: self.certain,
            pen: self.pen.clone(),
            origin: self.modes.origin,
            charsets: self.charsets,
        }
    }

    fn restore(&mut self, saved: Option<Saved>) {
        let saved = saved.unwrap_or_else(|| Saved {
            cx: 0,
            cy: 0,
            wrap_next: false,
            certain: true,
            pen: Arc::default(),
            origin: false,
            charsets: Charsets::default(),
        });
        self.cx = saved.cx.min(self.cols - 1);
        self.cy = saved.cy.min(self.rows - 1);
        self.wrap_next = saved.wrap_next;
        self.certain = saved.certain;
        self.pen = saved.pen;
        self.modes.origin = saved.origin;
        self.charsets = saved.charsets;
    }

    fn linefeed(&mut self) {
        self.wrap_next = false;
        if !self.certain {
            self.forget_cells();
        }
        if self.cy == self.bottom {
            self.scroll_up(1);
        } else if self.cy < self.rows - 1 {
            self.cy += 1;
        }
    }

    fn reverse_index(&mut self) {
        self.wrap_next = false;
        if !self.certain {
            self.forget_cells();
        }
        if self.cy == self.top {
            self.scroll_down(1);
        } else {
            self.cy = self.cy.saturating_sub(1);
        }
    }

    fn scroll_up(&mut self, n: usize) {
        let n = n.min(self.bottom - self.top + 1);
        self.grid[self.top..=self.bottom].rotate_left(n);
        let blank = self.blank();
        self.fill(self.bottom + 1 - n..self.bottom + 1, &blank);
    }

    fn scroll_down(&mut self, n: usize) {
        let n = n.min(self.bottom - self.top + 1);
        self.grid[self.top..=self.bottom].rotate_right(n);
        let blank = self.blank();
        self.fill(self.top..self.top + n, &blank);
    }

    fn tab_forward(&mut self, n: usize) {
        for _ in 0..n.min(self.cols) {
            let next = (self.cx + 1..self.cols).find(|&i| self.tabs[i]);
            self.cx = next.unwrap_or(self.cols - 1);
        }
        self.wrap_next = false;
    }

    fn tab_backward(&mut self, n: usize) {
        for _ in 0..n.min(self.cols) {
            self.cx = (0..self.cx).rev().find(|&i| self.tabs[i]).unwrap_or(0);
        }
        self.wrap_next = false;
    }

    fn print(&mut self, c: char) {
        let (width, sure) = char_width(c);
        if !sure {
            // The real terminal may advance by a different amount; from here
            // the cursor is followed only roughly.
            self.forget();
            self.cx = (self.cx + width).min(self.cols - 1);
        } else if width > 0 {
            self.put(Glyph::new(c), width);
        } else if self.certain {
            self.combine(c);
        }
    }

    /// A combining mark joins the glyph before the cursor.
    fn combine(&mut self, mark: char) {
        let mut col = if self.wrap_next {
            self.cx
        } else if self.cx > 0 {
            self.cx - 1
        } else {
            return;
        };
        let row = &mut self.grid[self.cy];
        if row[col].glyph.is_empty() && col > 0 {
            col -= 1;
        }
        // Terminals keep only so many marks.
        let Some(glyph) = row[col].glyph.with(mark) else {
            row[col].known = false;
            return;
        };
        row[col].glyph = glyph;
        if let Some(last) = &mut self.last {
            last.0 = glyph;
        }
    }

    fn put(&mut self, glyph: Glyph, width: usize) {
        let known = self.plain() && self.certain;
        self.single_shift = false;
        if !self.certain {
            self.forget_cells();
        }
        if self.wrap_next && self.modes.autowrap {
            self.cx = 0;
            self.linefeed();
        }
        self.wrap_next = false;
        if width == 2 && self.cx == self.cols - 1 {
            if !self.modes.autowrap || self.cols < 2 {
                self.forget();
                return;
            }
            self.grid[self.cy][self.cx] = self.blank();
            self.cx = 0;
            self.linefeed();
        }
        let (cx, end) = (self.cx, self.cx + width);
        // Overwriting half of a wide glyph clears its other half.
        let splits_left = cx > 0 && self.grid[self.cy][cx].is_tail();
        if self.modes.insert {
            self.grid[self.cy][cx..].rotate_right(width);
        }
        if splits_left {
            self.grid[self.cy][cx - 1] = self.blank();
        }
        if end < self.cols && self.grid[self.cy][end].is_tail() {
            self.grid[self.cy][end] = self.blank();
        }
        let row = &mut self.grid[self.cy];
        row[cx] = Cell {
            glyph,
            width,
            pen: self.pen.clone(),
            known,
        };
        if width == 2 {
            row[cx + 1] = Cell {
                glyph: Glyph::default(),
                width: 0,
                pen: self.pen.clone(),
                known,
            };
        }
        self.any_known |= known;
        self.last = Some((glyph, width));
        self.cx = end;
        if self.cx >= self.cols {
            self.cx = self.cols - 1;
            self.wrap_next = self.modes.autowrap;
        }
    }

    fn move_to(&mut self, row: usize, col: usize) {
        self.cy = if self.modes.origin {
            (row + self.top).min(self.bottom)
        } else {
            row.min(self.rows - 1)
        };
        self.cx = col.min(self.cols - 1);
        self.wrap_next = false;
    }

    fn cursor_up(&mut self, n: usize) {
        let stop = if self.cy >= self.top { self.top } else { 0 };
        self.cy = self.cy.saturating_sub(n).max(stop);
        self.wrap_next = false;
    }

    fn cursor_down(&mut self, n: usize) {
        let stop = if self.cy <= self.bottom {
            self.bottom
        } else {
            self.rows - 1
        };
        self.cy = (self.cy + n).min(stop);
        self.wrap_next = false;
    }

    /// Blanks `cols` of the cursor's row.
    fn erase_cells(&mut self, cols: std::ops::Range<usize>) {
        let blank = self.blank();
        self.grid[self.cy][cols].fill(blank);
        self.wrap_next = false;
        self.fix_wide();
    }

    /// Blanks the halves of wide glyphs that an edit of the cursor's row
    /// split apart.
    fn fix_wide(&mut self) {
        let blank = self.blank();
        let row = &mut self.grid[self.cy];
        for i in 0..row.len() {
            if row[i].is_tail() && (i == 0 || row[i - 1].width != 2) {
                row[i] = blank.clone();
            }
            if row[i].width == 2 && row.get(i + 1).is_none_or(|next| !next.glyph.is_empty()) {
                row[i] = blank.clone();
            }
        }
    }

    /// Flips between the primary and the alternate buffer.
    fn switch_screen(&mut self, to_alt: bool) -> bool {
        let flips = to_alt != self.alt;
        if flips {
            std::mem::swap(&mut self.grid, &mut self.other);
            self.alt = to_alt;
            self.any_known = true;
        }
        flips
    }
}
