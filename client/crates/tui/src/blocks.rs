//! One conversation block as styled lines.

use acp_client::schema as acp;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use sub_core::{BlockKind, NoticeLevel, Shell, ShellState, ToolCall, ToolContent};

use crate::theme;

const OUTPUT_PREVIEW: usize = 4;
const DIFF_PREVIEW: usize = 24;
/// Enough to fill the preview rows on any screen.
const PREVIEW_LINE_CHARS: usize = 2000;

pub fn render(kind: &BlockKind, width: u16, expanded: bool) -> Vec<Line<'static>> {
    let inner = width.saturating_sub(2).max(1);
    match kind {
        BlockKind::User(text) => hang(
            sub_render::plain(text, inner)
                .into_iter()
                .map(|line| line.patch_style(theme::BOLD))
                .collect(),
            Span::styled("❯ ", theme::ACCENT),
            "  ",
        ),
        BlockKind::Agent { text, .. } => agent(sub_render::markdown(text, inner)),
        BlockKind::Thought { text, open } => thought(text, *open, inner, expanded),
        BlockKind::Tool(call) => tool(call, width, expanded),
        BlockKind::Shell(shell) => command(shell, width, expanded),
        BlockKind::Plan(entries) => plan(entries, width, None),
        BlockKind::Notice { level, text } => {
            let (mark, style) = match level {
                NoticeLevel::Info => ("· ", theme::DIM),
                NoticeLevel::Warning => ("! ", theme::WARN),
                NoticeLevel::Error => ("✗ ", theme::ERROR),
            };
            hang(
                styled(sub_render::plain(text, inner), style),
                Span::styled(mark, style),
                "  ",
            )
        }
    }
}

pub fn agent(mut lines: Vec<Line<'static>>) -> Vec<Line<'static>> {
    // Agents like to start with empty lines; the marker belongs to the text.
    let text = lines.iter().position(|line| line.width() > 0);
    lines.drain(..text.unwrap_or(lines.len()));
    hang(lines, Span::styled("● ", theme::ASK), "  ")
}

/// True when the block has more to show than its folded form.
pub fn foldable(kind: &BlockKind) -> bool {
    matches!(
        kind,
        BlockKind::Tool(_) | BlockKind::Shell(_) | BlockKind::Thought { .. }
    )
}

fn thought(text: &str, open: bool, width: u16, expanded: bool) -> Vec<Line<'static>> {
    let label = if open { "Thinking…" } else { "Thought" };
    let mut head = vec![Span::styled(format!("◇ {label}"), theme::THOUGHT)];
    if !expanded {
        if !open {
            head.push(Span::styled(" (ctrl+o to expand)", theme::DIM));
        }
        return vec![Line::from(head)];
    }
    let mut lines = vec![Line::from(head)];
    let body = styled(sub_render::plain(text, width), theme::THOUGHT);
    lines.extend(hang(body, Span::raw("  "), "  "));
    lines
}

fn tool(call: &ToolCall, width: u16, expanded: bool) -> Vec<Line<'static>> {
    let mark = match call.status {
        acp::ToolCallStatus::Completed => Span::styled("✓ ", theme::OK),
        acp::ToolCallStatus::Failed => Span::styled("✗ ", theme::ERROR),
        acp::ToolCallStatus::InProgress => Span::styled("◌ ", theme::WARN),
        _ => Span::styled("○ ", theme::DIM),
    };
    let title = if call.title.trim().is_empty() {
        "Tool call"
    } else {
        &call.title
    };
    let mut title = styled(
        sub_render::plain(title, width.saturating_sub(2).max(1)),
        theme::BOLD,
    );
    if !expanded && title.len() > 3 {
        title.truncate(3);
        title.push(Line::styled("…", theme::DIM));
    }
    let mut lines = hang(title, mark, "  ");
    if !call.children.is_empty() {
        let count = call.children.len();
        let failed = call
            .children
            .iter()
            .filter(|child| child.status == acp::ToolCallStatus::Failed)
            .count();
        let label = if count == 1 { "tool" } else { "tools" };
        let failures = if failed == 0 {
            String::new()
        } else {
            format!(" · {failed} failed")
        };
        let hint = if expanded { "" } else { " · ctrl+o to expand" };
        lines.push(Line::from(vec![
            Span::styled(format!("  {count} {label}"), theme::DIM),
            Span::styled(failures, theme::ERROR),
            Span::styled(hint, theme::DIM),
        ]));
        if expanded {
            for child in &call.children {
                let details = tool(child, width.saturating_sub(4), true);
                lines.extend(hang(details, Span::raw("    "), "    "));
            }
        }
    }

    let inner = width.saturating_sub(5).max(1);
    let mut body = tool_body(call, inner, expanded);
    if body.is_empty() {
        if !call.children.is_empty() && call.status == acp::ToolCallStatus::Completed {
            return lines;
        }
        let note = match call.status {
            acp::ToolCallStatus::Completed => "Done",
            acp::ToolCallStatus::Failed => "Failed",
            acp::ToolCallStatus::InProgress => "Running…",
            _ => "Waiting…",
        };
        body.push(Line::styled(note, theme::DIM));
    }
    lines.extend(hang(body, Span::styled("  └─ ", theme::DIM), "     "));
    lines
}

/// A command of the user. While it runs, the end of its output shows.
fn command(shell: &Shell, width: u16, expanded: bool) -> Vec<Line<'static>> {
    let inner = width.saturating_sub(2).max(1);
    let mut lines = hang(
        sub_render::plain(&shell.command, inner),
        Span::styled("! ", theme::SHELL),
        "  ",
    );
    let running = shell.state == ShellState::Running;
    let inner = width.saturating_sub(5).max(1);
    let mut body = Vec::new();
    let note = match &shell.state {
        ShellState::Running => Some(("Running… · esc to stop".to_string(), theme::DIM)),
        ShellState::Exited(Some(0)) if shell.output.trim().is_empty() => {
            Some(("No output".to_string(), theme::DIM))
        }
        ShellState::Exited(Some(0)) => None,
        ShellState::Exited(Some(code)) => Some((format!("Exit code {code}"), theme::ERROR)),
        ShellState::Exited(None) => Some(("Ended by a signal".to_string(), theme::ERROR)),
        ShellState::Stopped => Some(("Stopped".to_string(), theme::WARN)),
        ShellState::Failed(error) => Some((error.clone(), theme::ERROR)),
    };
    if running && !expanded {
        let text = shell.output.trim_end();
        let from = text
            .rmatch_indices('\n')
            .nth(OUTPUT_PREVIEW - 1)
            .map_or(0, |(at, _)| at + 1);
        let tail: Vec<String> = text[from..]
            .lines()
            .map(|line| line.chars().take(PREVIEW_LINE_CHARS).collect())
            .collect();
        let mut rows = match tail.is_empty() {
            true => Vec::new(),
            false => sub_render::ansi(&tail.join("\n"), inner),
        };
        rows.drain(..rows.len().saturating_sub(OUTPUT_PREVIEW));
        body = rows;
    } else {
        if shell.cut && expanded {
            body.push(Line::styled("… (the start is not kept)", theme::DIM));
        }
        output(&shell.output, inner, expanded, &mut body);
    }
    if let Some((text, style)) = note {
        body.extend(styled(sub_render::plain(&text, inner), style));
    }
    if !body.is_empty() {
        lines.extend(hang(body, Span::styled("  └─ ", theme::DIM), "     "));
    }
    lines
}

fn tool_body(call: &ToolCall, width: u16, expanded: bool) -> Vec<Line<'static>> {
    let mut body = Vec::new();
    if expanded {
        for (path, line) in &call.locations {
            let at = line.map_or(String::new(), |line| format!(":{line}"));
            body.extend(styled(
                sub_render::plain(&format!("{path}{at}"), width),
                theme::DIM,
            ));
        }
        if let Some(input) = &call.raw_input {
            body.extend(section("Input", &value_text(input), width));
        }
    }
    let read = matches!(call.kind, acp::ToolKind::Read) && !expanded;
    for content in &call.content {
        match content {
            ToolContent::Text(text) if read => {
                let count = text.lines().count();
                body.push(Line::styled(
                    format!("Read {count} {} (ctrl+o to expand)", plural(count)),
                    theme::DIM,
                ));
            }
            ToolContent::Text(text) => output(text, width, expanded, &mut body),
            ToolContent::Diff { path, old, new } => {
                let lines = sub_render::diff(path, old.as_deref(), new, width);
                let keep = if expanded { usize::MAX } else { DIFF_PREVIEW };
                fold(lines, keep, &mut body);
            }
            ToolContent::Other(text) => {
                body.extend(styled(sub_render::plain(text, width), theme::DIM));
            }
        }
    }
    // Some agents report only raw output; failures must never look empty.
    let failed = call.status == acp::ToolCallStatus::Failed;
    if (expanded || failed)
        && call.content.is_empty()
        && let Some(raw) = &call.raw_output
    {
        output(&value_text(raw), width, expanded, &mut body);
    }
    body
}

/// Command output; folded, only its first rows are laid out.
fn output(text: &str, width: u16, expanded: bool, body: &mut Vec<Line<'static>>) {
    let text = text.trim_end_matches(['\n', '\r']);
    if text.is_empty() {
        return;
    }
    if expanded {
        body.extend(sub_render::ansi(text, width));
        return;
    }
    let total = text.lines().count();
    let head: Vec<String> = text
        .lines()
        .take(OUTPUT_PREVIEW)
        .map(|line| line.chars().take(PREVIEW_LINE_CHARS).collect())
        .collect();
    let mut rows = sub_render::ansi(&head.join("\n"), width);
    let cut = rows.len() > OUTPUT_PREVIEW;
    rows.truncate(OUTPUT_PREVIEW);
    body.extend(rows);
    if total > OUTPUT_PREVIEW {
        body.push(more(total - OUTPUT_PREVIEW));
    } else if cut {
        body.push(Line::styled("… (ctrl+o to expand)", theme::DIM));
    }
}

fn fold(mut lines: Vec<Line<'static>>, keep: usize, body: &mut Vec<Line<'static>>) {
    let hidden = lines.len().saturating_sub(keep);
    // A hint that hides a single line wastes the line it takes.
    if hidden > 1 {
        lines.truncate(keep);
        lines.push(more(hidden));
    }
    body.extend(lines);
}

fn more(hidden: usize) -> Line<'static> {
    Line::styled(
        format!("… +{hidden} {} (ctrl+o to expand)", plural(hidden)),
        theme::DIM,
    )
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "line" } else { "lines" }
}

/// Transcript checklists show every item. A pinned checklist starts near
/// the active step, retaining its heading and progress even when cropped.
pub fn plan(entries: &[acp::PlanEntry], width: u16, limit: Option<usize>) -> Vec<Line<'static>> {
    use acp::PlanEntryStatus::{Completed, InProgress};
    let completed = entries
        .iter()
        .filter(|entry| entry.status == Completed)
        .count();
    let mut lines = vec![Line::from(vec![
        Span::styled("◇ ", theme::ACCENT),
        Span::styled("Plan", theme::BOLD),
        Span::styled(format!("  {completed}/{} done", entries.len()), theme::DIM),
    ])];
    let mut start = 0;
    if let Some(limit) = limit {
        let active = entries
            .iter()
            .position(|e| e.status == InProgress)
            .or_else(|| entries.iter().position(|e| e.status != Completed))
            .unwrap_or(entries.len());
        let room = limit.saturating_sub(1);
        start = active
            .saturating_sub(room / 3)
            .min(entries.len().saturating_sub(room));
    }
    for entry in &entries[start..] {
        let (mark, style) = match entry.status {
            Completed => ("  ✓ ", theme::DIM),
            InProgress => ("  ❯ ", theme::SELECTED),
            _ => ("  ○ ", Style::new()),
        };
        let room = width.saturating_sub(4);
        if let Some(limit) = limit {
            if lines.len() == limit {
                break;
            }
            let text = crate::view::cut(&crate::choices::one_line(&entry.content), room);
            lines.push(Line::styled(format!("{mark}{text}"), style));
        } else {
            lines.extend(hang(
                styled(sub_render::plain(&entry.content, room.max(1)), style),
                Span::styled(mark, style),
                "    ",
            ));
        }
    }
    lines
}

/// A labelled part of a tool call, e.g. its input.
pub fn section(label: &'static str, text: &str, width: u16) -> Vec<Line<'static>> {
    let mut lines = vec![Line::styled(label, theme::DIM)];
    let inner = width.saturating_sub(2).max(1);
    lines.extend(hang(sub_render::plain(text, inner), Span::raw("  "), "  "));
    lines
}

/// JSON for people: `key: value` lines for an object, strings unquoted.
pub fn value_text(value: &serde_json::Value) -> String {
    use serde_json::Value;
    let one = |value: &Value| match value {
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    };
    match value {
        Value::Object(map) if !map.is_empty() => map
            .iter()
            .map(|(key, value)| {
                let text = one(value);
                if text.contains('\n') {
                    format!("{key}:\n{text}")
                } else {
                    format!("{key}: {text}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => one(other),
    }
}

pub fn styled(lines: Vec<Line<'static>>, style: Style) -> Vec<Line<'static>> {
    lines
        .into_iter()
        .map(|line| line.patch_style(style))
        .collect()
}

/// Puts `first` before the first line and `rest` before the others.
pub fn hang(
    lines: Vec<Line<'static>>,
    first: Span<'static>,
    rest: &'static str,
) -> Vec<Line<'static>> {
    if lines.is_empty() {
        return vec![Line::from(first)];
    }
    lines
        .into_iter()
        .enumerate()
        .map(|(index, mut line)| {
            let lead = if index == 0 {
                first.clone()
            } else {
                Span::raw(rest)
            };
            // The line's own style must not colour the marker.
            let style = line.style;
            for span in &mut line.spans {
                span.style = style.patch(span.style);
            }
            line.style = Style::new();
            line.spans.insert(0, lead);
            line
        })
        .collect()
}
