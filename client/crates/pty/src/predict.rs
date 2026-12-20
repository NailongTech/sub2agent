//! Local echo prediction ("mosh mode", dev-docs/spec.md §8.4): draws the
//! glyphs a typed key will most likely produce before the remote terminal
//! echoes them, and takes the drawing back whenever the server's own output
//! arrives, so the terminal always ends up showing exactly what the server
//! drew. Ideas from mosh (no code: mosh is GPL-3.0).

#[cfg(test)]
mod dump;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::fmt::Write;
use std::time::{Duration, Instant};

use crate::vt::{Cell, Glyph, Model, Pen, char_width};

/// So many wrong predictions in a row end predicting until the next epoch.
const MISS_LIMIT: u32 = 3;
/// A longer chunk is a paste.
const MAX_CHUNK: usize = 64;
/// Adaptive mode shows predictions above the first, hides them below the second.
const DISPLAY: (Duration, Duration) = (Duration::from_millis(30), Duration::from_millis(20));
/// The same for underlining them.
const UNDERLINE: (Duration, Duration) = (Duration::from_millis(80), Duration::from_millis(50));

/// Every method that returns bytes returns what to write to the terminal.
pub struct Predictor {
    /// Show predictions whatever the round trip takes.
    always: bool,
    model: Model,

    pending: VecDeque<Prediction>,
    pub(crate) shown: Vec<Shown>,
    /// The real cursor is not at the server's cursor.
    moved: bool,

    epoch: Epoch,
    /// A typed key wasn't predicted, when the predicted cursor was here: where
    /// the next one goes is unknown until the server's cursor moves.
    blocked_at: Option<(usize, usize)>,

    /// The smoothed round trip time.
    round_trip: Option<Duration>,
    /// Adaptive mode: the round trip is long enough to show predictions.
    display: bool,
    /// It is long enough to mark them as predictions.
    underline: bool,
}

/// The time between two keys whose effect cannot be predicted.
#[derive(Default, Clone, Copy)]
struct Epoch {
    /// One prediction came true; until then none is shown.
    confirmed: bool,
    disabled: bool,
    misses: u32,
}

struct Prediction {
    row: usize,
    col: usize,
    width: usize,
    /// A space for an erased glyph.
    glyph: char,
    erase: bool,
    /// What the server's screen showed there.
    before: Cell,
    at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Shown {
    row: usize,
    col: usize,
    glyph: char,
    underline: bool,
}

impl Shown {
    /// The columns it covers.
    fn cols(self) -> std::ops::Range<usize> {
        self.col..self.col + char_width(self.glyph).0.max(1)
    }
}

impl Predictor {
    pub fn new(always: bool, cols: usize, rows: usize) -> Self {
        Self {
            always,
            model: Model::new(cols, rows),
            pending: VecDeque::new(),
            shown: Vec::new(),
            moved: false,
            epoch: Epoch::default(),
            blocked_at: None,
            round_trip: None,
            display: false,
            underline: false,
        }
    }

    /// How long a prediction may wait for its echo.
    fn timeout(&self) -> Duration {
        (self.round_trip.unwrap_or_default() * 4)
            .clamp(Duration::from_millis(1500), Duration::from_secs(5))
    }

    /// When the oldest pending prediction times out.
    pub fn deadline(&self) -> Option<Instant> {
        Some(self.pending.front()?.at + self.timeout())
    }

    /// Handles one chunk of remote output.
    pub fn server(&mut self, data: &[u8], now: Instant) -> Vec<u8> {
        let mut out = self.retract().into_bytes();
        out.extend_from_slice(data);
        self.model.feed(data);
        self.judge(now);
        out.extend_from_slice(self.render().as_bytes());
        out
    }

    /// Judges timeouts without new output.
    pub fn tick(&mut self, now: Instant) -> Vec<u8> {
        self.judge(now);
        self.render().into_bytes()
    }

    /// Predicts what typing `chunk` will draw.
    pub fn key(&mut self, chunk: &[u8], now: Instant) -> Vec<u8> {
        if chunk.len() > MAX_CHUNK || !self.predict(chunk, now) {
            self.new_epoch();
        }
        self.render().into_bytes()
    }

    /// False at the first key that is neither a glyph nor a backspace: Enter,
    /// a control key, an escape sequence, a paste.
    fn predict(&mut self, chunk: &[u8], now: Instant) -> bool {
        for part in chunk.utf8_chunks() {
            for c in part.valid().chars() {
                match c {
                    '\x7f' | '\x08' => self.predict_erase(now),
                    _ if c.is_control() => return false,
                    _ => self.predict_glyph(c, now),
                }
            }
            if !part.invalid().is_empty() {
                return false;
            }
        }
        true
    }

    /// Drops every pending prediction: after a control key the next screen is
    /// anyone's guess.
    fn new_epoch(&mut self) {
        self.pending.clear();
        self.epoch = Epoch::default();
        self.blocked_at = None;
    }

    /// Where the next typed glyph is predicted to go.
    fn cursor(&self) -> (usize, usize) {
        match self.pending.back() {
            Some(last) if last.erase => (last.row, last.col),
            Some(last) => (last.row, last.col + last.width),
            None => (self.model.cy, self.model.cx),
        }
    }

    fn may_predict(&self) -> bool {
        !self.epoch.disabled && self.blocked_at.is_none() && self.model.drawable()
    }

    fn block(&mut self) {
        let at = self.cursor();
        self.blocked_at.get_or_insert(at);
    }

    fn blank(&self, row: usize, mut cols: std::ops::Range<usize>) -> bool {
        cols.all(|col| self.model.cell(row, col).is_blank())
    }

    fn predict_glyph(&mut self, glyph: char, now: Instant) {
        let (width, sure) = char_width(glyph);
        let (row, col) = self.cursor();
        let fits = col + width <= self.model.cols && self.blank(row, col..col + width);
        if !self.may_predict() || !sure || width == 0 || !fits {
            return self.block();
        }
        self.pending.push_back(Prediction {
            row,
            col,
            width,
            glyph,
            erase: false,
            before: self.model.cell(row, col),
            at: now,
        });
    }

    fn predict_erase(&mut self, now: Instant) {
        if !self.may_predict() {
            return self.block();
        }
        if self.pending.back().is_some_and(|last| !last.erase) {
            self.pending.pop_back();
            return;
        }
        let (row, col) = self.cursor();
        // Only at the end of the text: everything from the cursor on is blank.
        if col == 0 || !self.blank(row, col..self.model.cols) {
            return self.block();
        }
        let mut head = col - 1;
        let mut before = self.model.cell(row, head);
        if before.glyph.is_empty() && head > 0 {
            head -= 1;
            before = self.model.cell(row, head);
        }
        if !before.known || before.is_blank() || before.glyph.is_empty() {
            return self.block();
        }
        self.pending.push_back(Prediction {
            row,
            col: head,
            width: before.width.max(1),
            glyph: ' ',
            erase: true,
            before,
            at: now,
        });
    }

    /// Compares the pending predictions with the server's screen.
    fn judge(&mut self, now: Instant) {
        if !self.model.certain {
            // A chunk may end in the middle of a frame, with the cursor hidden
            // or parked: that only pauses showing. Losing track of the cursor
            // ends the predictions.
            self.pending.clear();
        }
        while let Some(first) = self.pending.front() {
            let cell = self.model.cell(first.row, first.col);
            let waited = now.saturating_duration_since(first.at);
            let came_true = cell.known
                && cell.glyph == Glyph::new(first.glyph)
                && (first.erase || cell.width == first.width);
            if came_true {
                self.sample(waited);
                self.epoch.confirmed = true;
                self.epoch.misses = 0;
                self.pending.pop_front();
                continue;
            }
            if !cell.known || cell.glyph != first.before.glyph || waited > self.timeout() {
                self.pending.clear();
                self.epoch.misses += 1;
                self.epoch.disabled |= self.epoch.misses >= MISS_LIMIT;
            }
            break;
        }
        let server = (self.model.cy, self.model.cx);
        if self.pending.is_empty()
            && self.model.drawable()
            && self.blocked_at.is_some_and(|at| at != server)
        {
            self.blocked_at = None;
        }
    }

    fn sample(&mut self, took: Duration) {
        let mean = match self.round_trip {
            Some(mean) => mean * 7 / 8 + took / 8,
            None => took,
        };
        self.round_trip = Some(mean);
        for (flag, (on, off)) in [
            (&mut self.display, DISPLAY),
            (&mut self.underline, UNDERLINE),
        ] {
            *flag = mean > on || (*flag && mean >= off);
        }
    }

    fn showing(&self) -> bool {
        self.epoch.confirmed
            && !self.epoch.disabled
            && self.model.drawable()
            && (self.always || self.display)
    }

    /// Draws the server's cell again.
    fn repaint(&self, out: &mut String, row: usize, mut col: usize) {
        let mut cell = self.model.cell(row, col);
        if cell.glyph.is_empty() && col > 0 {
            col -= 1;
            cell = self.model.cell(row, col);
        }
        move_to(out, row, col);
        out.push_str(&cell.pen.sgr());
        out.push_str(if cell.glyph.is_empty() {
            " "
        } else {
            cell.glyph.as_str()
        });
    }

    fn pen(&self) -> &Pen {
        &self.model.pen
    }

    /// Takes every shown prediction back, leaving the terminal exactly as the
    /// server drew it: cells, cursor and pen.
    fn retract(&mut self) -> String {
        let mut out = String::new();
        let shown = std::mem::take(&mut self.shown);
        if shown.is_empty() && !self.moved {
            return out;
        }
        for was in shown {
            for col in was.cols() {
                self.repaint(&mut out, was.row, col);
            }
        }
        move_to(&mut out, self.model.cy, self.model.cx);
        out.push_str(&self.pen().sgr());
        self.moved = false;
        out
    }

    /// Brings the terminal from what is shown to what should be shown.
    fn render(&mut self) -> String {
        let mut want = Vec::new();
        if self.showing() {
            want.extend(self.pending.iter().map(|p| Shown {
                row: p.row,
                col: p.col,
                glyph: p.glyph,
                underline: self.underline,
            }));
        }
        let mut out = String::new();
        for was in self.shown.iter().filter(|s| !want.contains(s)) {
            for col in was.cols() {
                self.repaint(&mut out, was.row, col);
            }
        }
        for new in want.iter().filter(|s| !self.shown.contains(s)) {
            move_to(&mut out, new.row, new.col);
            out.push_str(if new.underline {
                "\x1b[0;4m"
            } else {
                "\x1b[0m"
            });
            out.push(new.glyph);
        }
        self.shown = want;
        if out.is_empty() {
            return out;
        }
        let server = (self.model.cy, self.model.cx);
        let cursor = if self.shown.is_empty() {
            server
        } else {
            self.cursor()
        };
        move_to(&mut out, cursor.0, cursor.1.min(self.model.cols - 1));
        self.moved = cursor != server;
        out.push_str(&self.pen().sgr());
        out
    }

    /// Something else is about to write to the terminal: takes the drawing back
    /// and trusts nothing until the server repaints.
    pub fn lose_track(&mut self) -> Vec<u8> {
        let out = self.retract();
        self.new_epoch();
        self.model.forget();
        out.into_bytes()
    }

    /// The terminal changed size: whatever was drawn can't be taken back
    /// reliably, and the server repaints anyway.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.model.resize(cols, rows);
        self.new_epoch();
        self.shown.clear();
        self.moved = false;
    }
}

fn move_to(out: &mut String, row: usize, col: usize) {
    let _ = write!(out, "\x1b[{};{}H", row + 1, col + 1);
}
