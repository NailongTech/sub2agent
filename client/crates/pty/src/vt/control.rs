//! What the control sequences (CSI) do to the screen.

use std::sync::Arc;

use super::args::Args;
use super::parser::{Intermediate, Private};
use super::{Charsets, Model, Modes};

impl Model {
    pub(super) fn csi(
        &mut self,
        private: Private,
        intermediate: Intermediate,
        last: u8,
        args: &Args<'_>,
    ) {
        match (private, intermediate) {
            (Private::Unknowable, _) => self.forget(),
            (_, Intermediate::One(b'!')) if last == b'p' => self.soft_reset(),
            // Rectangular area operations.
            (_, Intermediate::One(b'$')) if b"rtvxz{".contains(&last) => self.forget(),
            (_, Intermediate::One(_) | Intermediate::More(_)) => {}
            (Private::Marker(b'?'), _) => self.csi_private(last, args),
            // Keyboard and report modes: no effect on the screen.
            (Private::Marker(_), _) => {}
            (Private::No, _) => self.csi_plain(last, args),
        }
    }

    fn soft_reset(&mut self) {
        self.modes = Modes {
            side_margins: self.modes.side_margins,
            ..Modes::default()
        };
        (self.top, self.bottom) = (0, self.rows - 1);
        self.pen = Arc::default();
        self.charsets = Charsets::default();
        self.saved = None;
    }

    fn csi_plain(&mut self, last: u8, args: &Args<'_>) {
        let n = args.number(0, 1);
        match last {
            b'A' => self.cursor_up(n),
            b'B' | b'e' => self.cursor_down(n),
            b'C' | b'a' => self.go_to_column(self.cx + n),
            b'D' => self.go_to_column(self.cx.saturating_sub(n)),
            b'E' => {
                self.cursor_down(n);
                self.cx = 0;
            }
            b'F' => {
                self.cursor_up(n);
                self.cx = 0;
            }
            b'G' | b'`' => self.go_to_column(n - 1),
            b'H' | b'f' => {
                self.move_to(n - 1, args.number(1, 1) - 1);
                self.certain = !self.modes.side_margins;
            }
            b'd' => {
                let top = if self.modes.origin { self.top } else { 0 };
                self.cy = (top + n - 1).min(self.rows - 1);
                self.wrap_next = false;
            }
            b'J' => self.erase_display(args.number(0, 0)),
            b'K' => self.erase_line(args.number(0, 0)),
            b'X' | b'@' | b'P' | b'L' | b'M' if !self.certain => self.forget_cells(),
            b'X' => self.erase_cells(self.cx..self.cols.min(self.cx + n)),
            b'@' => {
                let n = n.min(self.cols - self.cx);
                self.grid[self.cy][self.cx..].rotate_right(n);
                self.erase_cells(self.cx..self.cx + n);
            }
            b'P' => {
                let n = n.min(self.cols - self.cx);
                self.grid[self.cy][self.cx..].rotate_left(n);
                self.erase_cells(self.cols - n..self.cols);
            }
            b'L' | b'M' => {
                if !(self.top..=self.bottom).contains(&self.cy) {
                    return;
                }
                let top = std::mem::replace(&mut self.top, self.cy);
                if last == b'L' {
                    self.scroll_down(n);
                } else {
                    self.scroll_up(n);
                }
                self.top = top;
                self.go_to_column(0);
            }
            b'S' => self.scroll_up(n),
            // With more arguments it is mouse highlight tracking.
            b'T' if args.len() > 1 => {}
            b'T' => self.scroll_down(n),
            b'b' => {
                if let Some((glyph, width)) = self.last {
                    for _ in 0..n.min(self.cols * self.rows) {
                        self.put(glyph, width);
                    }
                }
            }
            b'r' => {
                let bottom = (args.number(1, self.rows) - 1).min(self.rows - 1);
                if n - 1 < bottom {
                    (self.top, self.bottom) = (n - 1, bottom);
                    self.move_to(0, 0);
                    self.certain = !self.modes.side_margins;
                }
            }
            b's' if self.modes.side_margins => self.forget(),
            b's' => self.saved = Some(self.save()),
            b'u' => self.restore(self.saved.clone()),
            b'm' => Arc::make_mut(&mut self.pen).apply(args),
            b'h' | b'l' => {
                for i in 0..args.len() {
                    match args.number(i, 0) {
                        4 => self.modes.insert = last == b'h',
                        20 if last == b'h' => self.forget(),
                        _ => {}
                    }
                }
            }
            b'g' => match args.number(0, 0) {
                0 => self.tabs[self.cx] = false,
                3 => self.tabs.fill(false),
                _ => {}
            },
            b'I' => self.tab_forward(n),
            b'Z' => self.tab_backward(n),
            // Reports, window operations and printing.
            b'n' | b'c' | b't' | b'x' | b'q' | b'i' => {}
            _ => self.forget(),
        }
    }

    fn csi_private(&mut self, last: u8, args: &Args<'_>) {
        match last {
            b'h' | b'l' => {
                for i in 0..args.len() {
                    self.private_mode(args.number(i, 0), last == b'h');
                }
            }
            b'J' => self.erase_display(args.number(0, 0)),
            b'K' => self.erase_line(args.number(0, 0)),
            // Reports, saved modes and graphics attributes.
            b'n' | b'u' | b'p' | b's' | b'r' | b'S' | b'm' => {}
            _ => self.forget(),
        }
    }

    fn private_mode(&mut self, mode: usize, on: bool) {
        match mode {
            3 => self.forget(),
            6 => {
                self.modes.origin = on;
                self.move_to(0, 0);
            }
            7 => {
                self.modes.autowrap = on;
                self.wrap_next &= on;
            }
            25 => self.modes.cursor_visible = on,
            47 => {
                self.switch_screen(on);
            }
            1047 => {
                if !on && self.alt {
                    self.clear();
                }
                self.switch_screen(on);
            }
            1049 if on => {
                self.saved_1049 = Some(self.save());
                if self.switch_screen(true) {
                    self.clear();
                }
            }
            1049 => {
                self.switch_screen(false);
                self.restore(self.saved_1049.clone());
            }
            69 => {
                self.modes.side_margins = on;
                if on {
                    self.forget();
                }
            }
            _ => {}
        }
    }

    fn go_to_column(&mut self, col: usize) {
        self.cx = col.min(self.cols - 1);
        self.wrap_next = false;
    }

    fn erase_display(&mut self, mode: usize) {
        match mode {
            2 => self.clear(),
            0 | 1 if !self.certain => {
                self.forget_cells();
                return;
            }
            0 | 1 => {
                self.erase_line(mode);
                let blank = self.blank();
                let rows = if mode == 0 {
                    self.cy + 1..self.rows
                } else {
                    0..self.cy
                };
                self.fill(rows, &blank);
            }
            _ => {}
        }
        self.wrap_next = false;
    }

    fn erase_line(&mut self, mode: usize) {
        if !self.certain {
            self.forget_cells();
            return;
        }
        match mode {
            0 => self.erase_cells(self.cx..self.cols),
            1 => self.erase_cells(0..self.cx + 1),
            2 => self.erase_cells(0..self.cols),
            _ => {}
        }
    }
}
