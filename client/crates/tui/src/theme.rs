//! Styles. Give sub a small palette for navigation and leave the terminal's
//! own foreground and background in control of long stretches of text.
//! `look::paint` adapts these accents to a light or monochrome terminal.

use ratatui::style::{Color, Modifier, Style};

pub const ACCENT: Style = Style::new().fg(Color::Indexed(79));
pub const RULE: Style = Style::new().fg(Color::Indexed(240));
pub const DIM: Style = Style::new().add_modifier(Modifier::DIM);
pub const BOLD: Style = Style::new().add_modifier(Modifier::BOLD);
pub const THOUGHT: Style = Style::new()
    .add_modifier(Modifier::DIM)
    .add_modifier(Modifier::ITALIC);
pub const OK: Style = Style::new().fg(Color::Green);
pub const WARN: Style = Style::new().fg(Color::Yellow);
pub const ERROR: Style = Style::new().fg(Color::Red);
pub const ASK: Style = Style::new().fg(Color::Indexed(111));
pub const SELECTED: Style = ACCENT.add_modifier(Modifier::BOLD);
/// A focused row keeps a visible cursor and weight even with NO_COLOR.
pub const FOCUS: Style = SELECTED.bg(Color::Indexed(235));
pub const FOUND: Style = Style::new().add_modifier(Modifier::REVERSED);
pub const SHELL: Style = Style::new().fg(Color::Magenta);
