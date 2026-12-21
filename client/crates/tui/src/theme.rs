//! Styles. Terminal palette colours, so light and dark themes both work.

use ratatui::style::{Color, Modifier, Style};

pub const ACCENT: Style = Style::new().fg(Color::Indexed(173));
pub const DIM: Style = Style::new().add_modifier(Modifier::DIM);
pub const BOLD: Style = Style::new().add_modifier(Modifier::BOLD);
pub const THOUGHT: Style = Style::new()
    .add_modifier(Modifier::DIM)
    .add_modifier(Modifier::ITALIC);
pub const OK: Style = Style::new().fg(Color::Green);
pub const WARN: Style = Style::new().fg(Color::Yellow);
pub const ERROR: Style = Style::new().fg(Color::Red);
pub const ASK: Style = Style::new().fg(Color::Blue);
pub const SELECTED: Style = Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD);
pub const FOUND: Style = Style::new().add_modifier(Modifier::REVERSED);
pub const SHELL: Style = Style::new().fg(Color::Magenta);
