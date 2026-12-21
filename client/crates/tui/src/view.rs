//! Puts the state on the screen.

use std::time::Instant;

use acp_client::schema as acp;
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use sub_core::{Phase, Queued, Session};

use crate::app::{App, Places, Stage};
use crate::choices::one_line;
use crate::modes::{Modes, option_name};
use crate::{editor, menu, theme};

const SPINNER: [&str; 8] = ["·", "✢", "✶", "✻", "✽", "✻", "✶", "✢"];
const QUEUE_ROWS: usize = 3;
const MENU_ROWS: u16 = 8;
/// Rows of the conversation that stay visible above a long question.
const CONTEXT_ROWS: u16 = 4;

pub fn draw(app: &mut App, frame: &mut Frame<'_>, now: Instant) {
    let screen = frame.area();
    app.places = Places::default();
    if screen.is_empty() {
        return;
    }
    // Built from the bottom up; the conversation gets what is left.
    let mut rest = screen;
    if app.dialog.is_some() {
        draw_dialog(app, frame, &mut rest, now);
    } else if app.page.is_some() {
        draw_page(app, frame, &mut rest);
    } else if app.reading.is_some() {
        draw_reading(app, frame, &mut rest);
    } else {
        draw_footer(app, frame, &mut rest);
        draw_composer(app, frame, &mut rest);
        if app.search.is_some() {
            let lines = app.search_lines(rest.width, usize::from(MENU_ROWS) + 1);
            let area = take(&mut rest, u16::try_from(lines.len()).unwrap_or(0));
            put(frame, area, &lines);
        } else {
            draw_menu(app, frame, &mut rest);
        }
        draw_queue(app, frame, &mut rest);
        draw_plan(app, frame, &mut rest);
        draw_status(app, frame, &mut rest, now);
    }
    let header = header(app);
    let blocks = app.session.as_ref().unwrap_or(&app.lobby).blocks();
    app.transcript
        .draw(rest, frame.buffer_mut(), &header, blocks);
    app.screen.clone_from(frame.buffer_mut());
    app.selection.paint(frame.buffer_mut());
    crate::look::paint(app.look, frame.buffer_mut());
}

/// The footer of the transcript mode.
fn draw_reading(app: &App, frame: &mut Frame<'_>, rest: &mut Rect) {
    let Some(reading) = &app.reading else {
        return;
    };
    let area = take(rest, 1);
    let mark = one_line(&app.transcript.mark);
    let (text, style) = match (&reading.typing, reading.found) {
        (Some(query), _) => {
            let text = format!("/{}", one_line(query));
            let x = area.x + editor::columns(&text).min(area.width.saturating_sub(1));
            frame.set_cursor_position(Position { x, y: area.y });
            (text, Style::new())
        }
        (None, Some(false)) => (
            format!("Not found: \"{mark}\" · / search · q to go back"),
            theme::WARN,
        ),
        (None, Some(true)) => (
            format!("\"{mark}\" · n next · N previous · / search · q to go back"),
            theme::DIM,
        ),
        (None, None) => (
            "Transcript · / search · j/k scroll · g/G top/end · q to go back".to_string(),
            theme::DIM,
        ),
    };
    put(frame, area, &[Line::styled(cut(&text, area.width), style)]);
}

/// The newest checklist of the agent, while Ctrl+T shows it.
fn draw_plan(app: &App, frame: &mut Frame<'_>, rest: &mut Rect) {
    if !app.show_plan || rest.height < 8 {
        return;
    }
    let plan = app
        .blocks()
        .iter()
        .rev()
        .find(|block| matches!(block.kind, sub_core::BlockKind::Plan(_)));
    let lines = match plan {
        Some(block) => crate::blocks::render(&block.kind, rest.width, true),
        None => vec![Line::styled(
            "  No checklist yet (ctrl+t hides this)",
            theme::DIM,
        )],
    };
    let rows = u16::try_from(lines.len())
        .unwrap_or(u16::MAX)
        .min(rest.height / 3);
    let area = take(rest, rows);
    // The unfinished part matters most when it does not all fit.
    let skip = lines.len().saturating_sub(usize::from(rows));
    put(frame, area, &lines[skip..]);
}

/// Cuts `rows` off the bottom of `rest`.
fn take(rest: &mut Rect, rows: u16) -> Rect {
    let rows = rows.min(rest.height);
    rest.height -= rows;
    Rect {
        y: rest.bottom(),
        height: rows,
        ..*rest
    }
}

fn put(frame: &mut Frame<'_>, area: Rect, lines: &[Line<'static>]) {
    for (y, line) in (area.y..area.bottom()).zip(lines) {
        frame.buffer_mut().set_line(area.x, y, line, area.width);
    }
}

fn rule(width: u16) -> String {
    "─".repeat(usize::from(width))
}

/// `text` cut to `width` columns, with an ellipsis if something is missing.
pub fn cut(text: &str, width: u16) -> String {
    if editor::columns(text) <= width {
        return text.to_string();
    }
    let mut kept = String::new();
    for c in text.chars() {
        kept.push(c);
        if editor::columns(&kept) >= width {
            kept.pop();
            break;
        }
    }
    if width > 0 {
        kept.push('…');
    }
    kept
}

/// A rule with the conversation's title near its right end.
fn titled_rule(app: &App, width: u16) -> Line<'static> {
    let title = app.session.as_ref().and_then(Session::title);
    let title = cut(&one_line(title.unwrap_or("")), width / 2);
    if title.is_empty() {
        return Line::styled(rule(width), theme::DIM);
    }
    let left = width.saturating_sub(editor::columns(&title) + 4);
    Line::styled(format!("{} {title} ──", rule(left)), theme::DIM)
}

fn header(app: &App) -> Vec<Line<'static>> {
    let home = std::env::home_dir();
    let cwd = match home.and_then(|home| app.cwd.strip_prefix(home).ok()) {
        Some(path) if path.as_os_str().is_empty() => "~".to_string(),
        Some(path) => format!("~{}{}", std::path::MAIN_SEPARATOR, path.display()),
        None => app.cwd.display().to_string(),
    };
    vec![
        Line::from(vec![
            Span::styled("✻ ", theme::ACCENT),
            Span::styled("sub", theme::BOLD),
            Span::styled(
                format!(
                    " v{} · {}",
                    env!("CARGO_PKG_VERSION"),
                    one_line(&app.agent_name())
                ),
                theme::DIM,
            ),
        ]),
        Line::styled(format!("  {}", one_line(&cwd)), theme::DIM),
    ]
}

fn draw_status(app: &App, frame: &mut Frame<'_>, rest: &mut Rect, now: Instant) {
    let seconds = now.saturating_duration_since(app.since).as_secs();
    let time = if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}m {}s", seconds / 60, seconds % 60)
    };
    let (text, note) = match (app.stage, app.phase()) {
        _ if app.shell_running() => (
            "Running command…".to_string(),
            format!("{time} · esc to stop"),
        ),
        (Stage::Connecting, _) => {
            let name = cut(&one_line(&app.agent_name()), 40);
            (format!("Starting {name}…"), time)
        }
        (Stage::Opening, _) => ("Opening a session…".to_string(), time),
        (_, Phase::Running) => ("Working…".to_string(), format!("{time} · esc to interrupt")),
        (_, Phase::Cancelling) => ("Stopping…".to_string(), time),
        _ => return,
    };
    let line = Line::from(vec![
        Span::styled(
            format!("{} {text}", SPINNER[app.spinner_frame(now) % SPINNER.len()]),
            theme::ACCENT,
        ),
        Span::styled(format!(" ({note})"), theme::DIM),
    ]);
    // A blank row keeps it apart from the composer, if there is room.
    let rows = if rest.height > 6 { 2 } else { 1 };
    let area = take(rest, rows);
    put(frame, area, &[line]);
}

fn draw_queue(app: &App, frame: &mut Frame<'_>, rest: &mut Rect) {
    let queued = app.queued();
    if queued.is_empty() || rest.height < 4 {
        return;
    }
    let width = rest.width.saturating_sub(4);
    let mut lines: Vec<_> = queued
        .iter()
        .take(QUEUE_ROWS)
        .map(|entry| {
            let (mark, text) = match entry {
                Queued::Message(message) => ('❯', message.text.as_str()),
                Queued::Shell(command) => ('!', command.as_str()),
            };
            Line::styled(
                format!("  {mark} {}", cut(&one_line(text), width)),
                theme::DIM,
            )
        })
        .collect();
    let more = queued.len().saturating_sub(QUEUE_ROWS);
    let paused = app
        .session
        .as_ref()
        .is_some_and(|session| session.queue_paused());
    let mut note = if app.stage == Stage::Failed {
        "    not sent · ↑ to edit".to_string()
    } else if paused {
        "    not sent · enter to send · ↑ to edit".to_string()
    } else {
        "    queued · ↑ to edit".to_string()
    };
    if more > 0 {
        note.insert_str(4, &format!("+{more} more · "));
    }
    lines.push(Line::styled(
        note,
        if paused { theme::WARN } else { theme::DIM },
    ));
    let area = take(rest, u16::try_from(lines.len()).unwrap_or(u16::MAX));
    put(frame, area, &lines);
}

fn draw_composer(app: &mut App, frame: &mut Frame<'_>, rest: &mut Rect) {
    let width = rest.width.saturating_sub(2).max(1);
    let total = app.composer.editor.rows(width).len().max(1);
    let (row, column) = app.composer.editor.cursor(width);
    let most = usize::from(rest.height.saturating_sub(2) / 2).max(1);
    let height = total.min(most);
    let with_rules = rest.height >= 4;
    let line = [Line::styled(rule(rest.width), theme::DIM)];
    if with_rules {
        let area = take(rest, 1);
        put(frame, area, &line);
    }
    let area = take(rest, u16::try_from(height).unwrap_or(1));
    if with_rules {
        let top = take(rest, 1);
        put(frame, top, &[titled_rule(app, rest.width)]);
    }
    if area.is_empty() {
        return;
    }
    // The cursor row stays in view; the last rows fill the field.
    let scroll = app
        .composer_scroll
        .min(total - height)
        .clamp((row + 1).saturating_sub(height), row);
    app.composer_scroll = scroll;

    let ranges: Vec<_> = app
        .composer
        .editor
        .rows(width)
        .iter()
        .skip(scroll)
        .take(height)
        .cloned()
        .collect();
    let text = app.composer.editor.text();
    let shell = app.composer.shell;
    let (mark, mark_style) = if shell {
        ("! ", theme::SHELL)
    } else {
        ("❯ ", theme::ACCENT)
    };
    let known = if shell {
        None
    } else {
        menu::highlight(app.known(), text)
    };
    let name = known.as_ref().map_or(0, |(length, _)| *length);
    let mut lines: Vec<_> = ranges
        .into_iter()
        .enumerate()
        .map(|(index, range)| {
            let lead = if scroll + index == 0 { mark } else { "  " };
            let split = name.clamp(range.start, range.end);
            Line::from(vec![
                Span::styled(lead, mark_style),
                Span::styled(text[range.start..split].to_string(), theme::ASK),
                Span::raw(text[split..range.end].to_string()),
            ])
        })
        .collect();
    if let Some((_, Some(hint))) = known
        && let Some(line) = lines.last_mut()
    {
        let used = u16::try_from(line.width()).unwrap_or(u16::MAX);
        // One column stays free for the cursor at the end of the text.
        let room = area.width.saturating_sub(used);
        line.push_span(Span::styled(cut(&one_line(&hint), room), theme::DIM));
    }
    if text.is_empty() && shell {
        lines = vec![Line::from(vec![
            Span::styled(mark, mark_style),
            Span::styled("Run a command in this folder", theme::DIM),
        ])];
    } else if text.is_empty() && app.blocks().is_empty() && app.stage != Stage::Failed {
        lines = vec![Line::from(vec![
            Span::styled("❯ ", theme::ACCENT),
            Span::styled("Type a message and press enter", theme::DIM),
        ])];
    }
    put(frame, area, &lines);
    app.places = Places {
        composer: Rect {
            x: area.x + 2.min(area.width),
            width: area.width.saturating_sub(2),
            ..area
        },
        composer_scroll: scroll,
        ..Places::default()
    };
    let x = (area.x + 2 + column).min(area.right() - 1);
    let y = area.y + u16::try_from(row - scroll).unwrap_or(0);
    frame.set_cursor_position(Position { x, y });
}

/// Commands or values to choose from, with the selected one in view.
fn draw_menu(app: &mut App, frame: &mut Frame<'_>, rest: &mut Rect) {
    let Some((entries, at)) = app.menu_entries() else {
        return;
    };
    let count = u16::try_from(entries.len()).unwrap_or(u16::MAX);
    // Something of the conversation stays visible, if there is room.
    let area = take(
        rest,
        count
            .min(MENU_ROWS)
            .min(rest.height.saturating_sub(2).max(1)),
    );
    if area.is_empty() {
        return;
    }
    let rows = usize::from(area.height);
    let scroll = app.menu.scroll.min(entries.len() - rows).clamp(
        (at.min(entries.len() - 1) + 1).saturating_sub(rows),
        at.min(entries.len() - 1),
    );
    app.menu.scroll = scroll;
    app.places.menu = area;

    let label = |entry: &menu::Entry| {
        let mark = if entry.current { " ✔" } else { "" };
        format!("{}{mark}", one_line(&entry.label))
    };
    let widest = entries.iter().map(|e| editor::columns(&label(e))).max();
    let column = widest.unwrap_or(0).min(area.width / 2);
    let lines: Vec<_> = entries
        .iter()
        .enumerate()
        .skip(scroll)
        .take(rows)
        .map(|(index, entry)| {
            let name = cut(&label(entry), column);
            let gap = usize::from(column.saturating_sub(editor::columns(&name))) + 2;
            let about = cut(
                &one_line(&entry.about),
                area.width.saturating_sub(column + 6),
            );
            let style = if index == at {
                theme::SELECTED
            } else {
                theme::DIM
            };
            Line::styled(format!("  {name}{}{about}", " ".repeat(gap)), style)
        })
        .collect();
    put(frame, area, &lines);
}

pub const SHORTCUTS: [(&str, &str); 25] = [
    ("enter", "send, or queue while the agent works"),
    (
        "ctrl+enter, ctrl+x ctrl+s",
        "send now, interrupting the agent",
    ),
    ("shift+enter, ctrl+j, \\ enter", "new line"),
    ("/", "commands; ↑ / ↓ and enter choose, tab completes"),
    ("!", "shell mode: run a command here"),
    ("esc", "stop the agent; twice: clear the text"),
    ("↑ / ↓", "take back queued messages; history"),
    ("ctrl+r", "search the history"),
    ("ctrl+s", "stash the prompt, or bring it back"),
    ("ctrl+g, ctrl+x ctrl+e", "edit the prompt in $EDITOR"),
    ("ctrl+v", "paste an image"),
    ("alt+p", "choose a model, keeping the prompt"),
    ("shift+tab", "change the mode"),
    ("ctrl+o", "transcript: all details, / to search"),
    ("ctrl+t", "show or hide the checklist"),
    ("pgup / pgdn, wheel", "scroll; click a block to fold it"),
    ("ctrl+home / ctrl+end", "top / newest output"),
    ("ctrl+_ / alt+z", "undo / redo"),
    ("ctrl+z", "suspend; fg comes back"),
    (
        "ctrl+w / ctrl+u / ctrl+k",
        "delete word / to start / to end",
    ),
    ("ctrl+y, alt+y", "insert what was deleted; older"),
    ("ctrl+l", "redraw"),
    (
        "drag, double click",
        "select and copy; shift+drag: the terminal's own",
    ),
    ("ctrl+click", "open a link"),
    ("ctrl+c or ctrl+d twice", "quit"),
];

fn draw_footer(app: &App, frame: &mut Frame<'_>, rest: &mut Rect) {
    if rest.height < 3 {
        return;
    }
    if app.help {
        let lines: Vec<_> = SHORTCUTS
            .iter()
            .map(|(keys, what)| Line::styled(format!("  {keys:<30}{what}"), theme::DIM))
            .collect();
        let rows = u16::try_from(lines.len()).unwrap_or(0);
        let area = take(rest, rows.min(rest.height.saturating_sub(4)));
        put(frame, area, &lines);
        return;
    }
    let area = take(rest, 1);
    let modes = app.session.as_ref().and_then(Modes::of);
    let left = if let Some(hint) = &app.hint {
        Span::styled(one_line(&hint.text), hint.style)
    } else if let Some((name, confirmed)) = modes.as_ref().and_then(|m| app.switch.shown(m)) {
        let wait = if confirmed { "" } else { "…" };
        Span::styled(
            format!(
                "{}{wait} (shift+tab to cycle) · ? for shortcuts",
                one_line(name)
            ),
            theme::DIM,
        )
    } else if app.composer.shell {
        Span::styled("! for shell mode · esc to leave", theme::SHELL)
    } else {
        Span::styled("? for shortcuts", theme::DIM)
    };
    let vim = match app.vim.as_ref().map(|vim| vim.mode) {
        _ if app.composer.shell || app.hint.is_some() => "",
        Some(crate::vim::Mode::Insert) => "-- INSERT -- ",
        Some(crate::vim::Mode::Normal) => "-- NORMAL -- ",
        None => "",
    };
    let used = editor::columns(vim) + editor::columns(&left.content) + 2;
    let vim = Span::styled(vim, theme::DIM);
    put(frame, area, &[Line::from(vec![Span::raw("  "), vim, left])]);

    // What does not fit beside the left part is left out.
    let mut right = settings(app);
    while !right.is_empty() {
        let text = right.join(" · ");
        let width = editor::columns(&text);
        if used + 2 + width + 2 <= area.width {
            let x = area.right() - width - 2;
            frame.buffer_mut().set_string(x, area.y, text, theme::DIM);
            return;
        }
        right.remove(0);
    }
}

/// Model, effort and how full the context is.
fn settings(app: &App) -> Vec<String> {
    let Some(session) = &app.session else {
        return Vec::new();
    };
    let mut parts: Vec<_> = [
        acp::SessionConfigOptionCategory::Model,
        acp::SessionConfigOptionCategory::ThoughtLevel,
    ]
    .iter()
    .filter_map(|category| option_name(session, category))
    .map(|name| one_line(&name))
    .collect();
    if let Some(usage) = session.usage()
        && usage.size > 0
    {
        let percent = usage.used.saturating_mul(100) / usage.size;
        parts.push(format!("{percent}% context used"));
    }
    parts
}

fn draw_page(app: &mut App, frame: &mut Frame<'_>, rest: &mut Rect) {
    let Some(page) = &mut app.page else {
        return;
    };
    let mut panel = page.panel(rest.width);
    if let Some(hint) = &app.hint {
        panel.foot[0] = Line::styled(format!(" {}", one_line(&hint.text)), hint.style);
    }
    let foot = take(rest, 2);
    put(frame, foot, &panel.foot);
    let wanted = u16::try_from(panel.lines.len()).unwrap_or(u16::MAX);
    let fixed = u16::try_from(panel.head.len()).unwrap_or(0) + 1;
    let area = take(rest, wanted.min(rest.height.saturating_sub(fixed)));
    let head = take(rest, fixed - 1);
    put(frame, head, &panel.head);
    let top = take(rest, 1);
    put(frame, top, &[Line::styled(rule(top.width), theme::ASK)]);
    if let Some(column) = panel.cursor
        && !head.is_empty()
    {
        let x = (head.x + column).min(head.right() - 1);
        frame.set_cursor_position(Position {
            x,
            y: head.bottom() - 1,
        });
    }
    if area.is_empty() {
        return;
    }
    let rows = usize::from(area.height);
    page.scroll = page.scroll.min(panel.lines.len() - rows);
    if let Some(focus) = panel.focus {
        // The heading above the first item of a section comes along.
        let lead = if rows > 1 {
            focus.saturating_sub(1)
        } else {
            focus
        };
        page.scroll = page.scroll.min(lead).max((focus + 1).saturating_sub(rows));
    }
    let visible = panel.lines.iter().skip(page.scroll).take(rows);
    for (y, (index, line)) in (area.y..).zip(visible) {
        frame.buffer_mut().set_line(area.x, y, line, area.width);
        app.places.page.extend(index.map(|index| (y, index)));
    }
    if let (Some(column), Some(focus)) = (panel.cursor, panel.focus)
        && panel.head.is_empty()
    {
        let y = area.y + u16::try_from(focus - page.scroll).unwrap_or(0);
        let x = (area.x + column).min(area.right() - 1);
        frame.set_cursor_position(Position { x, y });
    }
}

fn draw_dialog(app: &mut App, frame: &mut Frame<'_>, rest: &mut Rect, now: Instant) {
    let Some(open) = &mut app.dialog else {
        return;
    };
    let width = rest.width.saturating_sub(2).max(1);
    let muted = !open.guard.open(now);
    let panel = open.dialog.panel(width, muted);

    // Border and help row, then the answers; the detail gets the rest.
    let space = usize::from(rest.height.saturating_sub(2));
    let answers_height = if panel.detail.len() + panel.answers.len() <= space {
        panel.answers.len()
    } else {
        // The detail always keeps some rows, or it could not be read at all.
        let detail_floor = panel.detail.len().min(4).min(space / 2);
        panel.answers.len().min(space - detail_floor)
    };
    let detail_space = space - answers_height;
    let roomy = detail_space
        .saturating_sub(usize::from(CONTEXT_ROWS.min(rest.height / 5)))
        .max(detail_space.min(2));
    let cropped = panel.detail.len() > roomy;
    let detail_height = panel.detail.len().min(roomy);
    // One row of a cropped detail says how to see more.
    let window = detail_height.saturating_sub(usize::from(cropped));
    open.scroll = open.scroll.min(panel.detail.len() - window);

    let mut lines = vec![Line::styled(rule(rest.width), theme::ASK)];
    let pad = |line: &Line<'static>| {
        let mut line = line.clone();
        line.spans.insert(0, Span::raw(" "));
        line
    };
    lines.extend(panel.detail.iter().skip(open.scroll).take(window).map(pad));
    if cropped && detail_height > 0 {
        let below = panel.detail.len() - open.scroll - window;
        let text = if below > 0 {
            format!(" ↓ {below} more lines · pgdn/pgup to read")
        } else {
            " end · pgup to read again".to_string()
        };
        lines.push(Line::styled(text, theme::WARN));
    }
    let first = panel
        .focus
        .map_or(0, |focus| (focus + 1).saturating_sub(answers_height));
    let answers_top = lines.len();
    lines.extend(
        panel
            .answers
            .iter()
            .skip(first)
            .take(answers_height)
            .map(pad),
    );
    let help = if let Some(hint) = &app.hint {
        one_line(&hint.text)
    } else if muted {
        "one moment… (keys typed now answer nothing)".to_string()
    } else {
        panel.help
    };
    lines.push(Line::styled(format!(" {help}"), theme::DIM));

    let area = take(rest, u16::try_from(lines.len()).unwrap_or(u16::MAX));
    put(frame, area, &lines);
    // Rows that answer when clicked; a long answer's wrapped rows too.
    let mut digit = None;
    for (y, line) in (area.y..)
        .zip(&lines)
        .skip(answers_top)
        .take(answers_height)
    {
        let text = crate::transcript::text_of(line);
        let mut chars = text
            .trim_start()
            .trim_start_matches('❯')
            .trim_start()
            .chars();
        if let (Some(c @ '1'..='9'), Some('.')) = (chars.next(), chars.next()) {
            digit = Some(c);
        }
        app.places.answers.extend(digit.map(|digit| (y, digit)));
    }
    if let Some((row, column)) = panel.cursor
        && (first..first + answers_height).contains(&row)
    {
        let y = area.y + u16::try_from(answers_top + row - first).unwrap_or(0);
        let x = (area.x + 1 + column).min(area.right() - 1);
        if y < area.bottom() {
            frame.set_cursor_position(Position { x, y });
        }
    }
    open.guard.painted(now);
}
