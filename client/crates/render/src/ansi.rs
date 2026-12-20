//! Command output with its colours.

use ratatui::style::{Color, Modifier, Style};

use crate::Theme;
use crate::escape::{Piece, Scanner, TabStops};
use crate::row::Row;
use crate::text::{Prefix, Text, layout};

/// Renders command output, keeping SGR colours and dropping everything else.
/// A lone carriage return restarts the line, so of a progress bar only the
/// last state shows.
pub fn ansi_rows(output: &str, width: u16, theme: &Theme) -> Vec<Row> {
    let mut lines = Lines {
        rows: Vec::new(),
        text: Text::default(),
        width,
        tabs: TabStops::default(),
    };
    let mut style = Style::new();
    let mut after_cr = false;
    let mut buffer = String::new();
    Scanner::default().push(output, |piece| match piece {
        Piece::Sgr(params) => sgr(params, &mut style, theme.color),
        Piece::Char('\r') => after_cr = true,
        Piece::Char('\n') => {
            after_cr = false;
            lines.finish();
        }
        Piece::Char(c) => {
            if std::mem::take(&mut after_cr) {
                lines.text.truncate(0);
                lines.tabs.reset();
            }
            buffer.clear();
            lines.tabs.push(c, &mut buffer);
            lines.text.push(&buffer, style);
        }
    });
    if !lines.text.is_empty() {
        lines.finish();
    }
    lines.rows
}

struct Lines {
    rows: Vec<Row>,
    text: Text,
    width: u16,
    tabs: TabStops<8>,
}

impl Lines {
    fn finish(&mut self) {
        layout(
            &std::mem::take(&mut self.text),
            Prefix::default(),
            Prefix::default(),
            self.width,
            Style::new(),
            &mut self.rows,
        );
        self.tabs.reset();
    }
}

/// Applies the parameters of one SGR sequence.
fn sgr(params: &str, style: &mut Style, color: bool) {
    let mut params = params.split(';');
    while let Some(param) = params.next() {
        // "4:3" is a kind of underline; "38:2::r:g:b" a colour in one piece.
        let mut sub = param.split(':');
        let code = match sub.next() {
            Some("") | None => 0,
            Some(code) => code.parse::<u16>().unwrap_or(u16::MAX),
        };
        match code {
            0 => *style = Style::new(),
            1 => set(style, Modifier::BOLD),
            2 => set(style, Modifier::DIM),
            3 => set(style, Modifier::ITALIC),
            4 if sub.next() == Some("0") => unset(style, Modifier::UNDERLINED),
            4 => set(style, Modifier::UNDERLINED),
            7 => set(style, Modifier::REVERSED),
            9 => set(style, Modifier::CROSSED_OUT),
            22 => unset(style, Modifier::BOLD | Modifier::DIM),
            23 => unset(style, Modifier::ITALIC),
            24 => unset(style, Modifier::UNDERLINED),
            27 => unset(style, Modifier::REVERSED),
            29 => unset(style, Modifier::CROSSED_OUT),
            38 | 48 => {
                let value = if param.contains(':') {
                    colon_color(&mut sub)
                } else {
                    semicolon_color(&mut params)
                };
                if let Some(value) = value.filter(|_| color) {
                    if code == 38 {
                        style.fg = Some(value);
                    } else {
                        style.bg = Some(value);
                    }
                }
            }
            39 => style.fg = None,
            49 => style.bg = None,
            30..=37 if color => style.fg = Some(palette(code - 30)),
            90..=97 if color => style.fg = Some(palette(code - 90 + 8)),
            40..=47 if color => style.bg = Some(palette(code - 40)),
            100..=107 if color => style.bg = Some(palette(code - 100 + 8)),
            // Blinking and hidden text are ignored on purpose.
            _ => {}
        }
    }
}

// The styles here are not patched onto others, so removing a modifier only
// has to take it out again.
fn set(style: &mut Style, modifier: Modifier) {
    style.add_modifier |= modifier;
}

fn unset(style: &mut Style, modifier: Modifier) {
    style.add_modifier -= modifier;
}

fn semicolon_color<'a>(params: &mut impl Iterator<Item = &'a str>) -> Option<Color> {
    let mut byte = || params.next()?.parse::<u8>().ok();
    match byte()? {
        5 => Some(Color::Indexed(byte()?)),
        2 => Some(Color::Rgb(byte()?, byte()?, byte()?)),
        _ => None,
    }
}

fn colon_color<'a>(sub: &mut impl Iterator<Item = &'a str>) -> Option<Color> {
    let parts: Vec<&str> = sub.collect();
    let byte = |s: &str| s.parse::<u8>().ok();
    match parts[..] {
        ["5", index] => Some(Color::Indexed(byte(index)?)),
        ["2", r, g, b] | ["2", _, r, g, b, ..] => Some(Color::Rgb(byte(r)?, byte(g)?, byte(b)?)),
        _ => None,
    }
}

fn palette(index: u16) -> Color {
    match index {
        0 => Color::Black,
        1 => Color::Red,
        2 => Color::Green,
        3 => Color::Yellow,
        4 => Color::Blue,
        5 => Color::Magenta,
        6 => Color::Cyan,
        7 => Color::Gray,
        8 => Color::DarkGray,
        9 => Color::LightRed,
        10 => Color::LightGreen,
        11 => Color::LightYellow,
        12 => Color::LightBlue,
        13 => Color::LightMagenta,
        14 => Color::LightCyan,
        _ => Color::White,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use ratatui::text::Line;

    fn lines(output: &str) -> Vec<Line<'static>> {
        crate::into_lines(ansi_rows(output, 20, &Theme::dark()))
    }

    fn text(output: &str) -> Vec<String> {
        lines(output).iter().map(Line::to_string).collect()
    }

    fn style(params: &str) -> Style {
        let mut style = Style::new();
        sgr(params, &mut style, true);
        style
    }

    #[test]
    fn keeps_colours_and_drops_the_rest() {
        let got = lines("\x1b[1;31merr\x1b[0m ok\x1b]0;t\x07\x1b[2J\x1b[?25l\x1b[31 m");
        assert_eq!(
            got,
            [
                Line::from(vec!["err".to_string().into(), " ok".to_string().into(),])
                    .patch_style(Style::new())
            ]
            .map(|mut l| {
                l.spans[0].style = Style::new().fg(Color::Red).add_modifier(Modifier::BOLD);
                l
            })
        );
        // Colours last over line ends.
        assert_eq!(
            lines("\x1b[32ma\nb")[1].spans[0].style.fg,
            Some(Color::Green)
        );
    }

    #[test]
    fn reads_all_colour_forms() {
        let rgb = Some(Color::Rgb(1, 2, 3));
        assert_eq!(style("38;5;200").fg, Some(Color::Indexed(200)));
        assert_eq!(style("38;2;1;2;3").fg, rgb);
        assert_eq!(style("48:2::1:2:3").bg, rgb);
        assert_eq!(style("38:2:1:2:3").fg, rgb);
        assert_eq!(style("94").fg, Some(Color::LightBlue));
        assert_eq!(style("31;"), Style::new());
        assert_eq!(style("1;4;22;24"), Style::new());
        assert_eq!(style("38;2;1"), Style::new());
        assert_eq!(style("38;5;999;;99999999"), Style::new());
    }

    #[test]
    fn carriage_return_keeps_the_last_state() {
        assert_eq!(text("10%\r50%\r100%\r\ndone\r\n"), ["100%", "done"]);
    }

    #[test]
    fn expands_tabs_to_terminal_stops() {
        assert_eq!(text("a\tb\n\n\tc"), ["a       b", "", "        c"]);
    }

    #[test]
    fn no_color_drops_colours_only() {
        let rows = ansi_rows("\x1b[1;31;44ma", 9, &Theme::no_color());
        assert_eq!(
            rows[0].line.spans[0].style,
            Style::new().add_modifier(Modifier::BOLD)
        );
    }
}
