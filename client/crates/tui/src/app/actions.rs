//! `/help`, `/diff`, `/status`, `/context`, `/theme`, `/login`, `/logout`,
//! `/add-dir`, and what the terminal shows outside the screen.

use std::path::PathBuf;
use std::time::Instant;

use acp_client::schema as acp;
use ratatui::text::{Line, Span};
use sub_core::Phase;

use super::{App, HINT_TIME, OpenDialog, Stage, Task};
use crate::changes;
use crate::choices::one_line;
use crate::dialog::{Auth, Dialog};
use crate::look::{self, Look};
use crate::page::{Action, Page, Reply};
use crate::picker::{Item, Picker};
use crate::reader::{Reader, heading, pair};
use crate::theme;

impl App {
    pub fn show_help(&mut self) {
        let known = self.known();
        let mut lines = vec![heading("Commands")];
        let mut commands: Vec<(String, String)> = known
            .own()
            .map(|own| {
                let input = own.input.map(|i| format!(" {i}")).unwrap_or_default();
                (format!("/{}{input}", own.name), own.about.to_string())
            })
            .collect();
        if let Some(session) = &self.session {
            commands.extend(
                session
                    .commands()
                    .iter()
                    .filter(|c| known.find(&c.name).is_none())
                    .map(|c| (format!("/{}", one_line(&c.name)), one_line(&c.description))),
            );
        }
        commands.sort();
        lines.extend(commands.into_iter().map(|(name, about)| row(&name, about)));
        lines.push(Line::raw(""));
        lines.push(heading("Keys"));
        lines.extend(
            crate::view::SHORTCUTS
                .iter()
                .map(|(keys, what)| row(keys, *what)),
        );
        self.show_page(|id| Page::reader(id, Reader::fixed("Help", lines)));
    }

    pub fn show_status(&mut self) {
        let mut lines = vec![pair(
            "Version",
            option_env!("SUB2AGENT_VERSION").unwrap_or("dev"),
        )];
        let agent = match self
            .connection
            .as_ref()
            .and_then(|c| c.caps().init.agent_info.as_ref())
        {
            Some(info) => format!("{} {}", self.agent_name(), info.version),
            None => self.agent_name(),
        };
        if let Some((name, cloud)) = self.agent_label() {
            let location = if cloud { "cloud" } else { "local" };
            lines.push(pair("Agent", format!("{} · {location}", one_line(name))));
            lines.push(pair("Transport", one_line(&agent)));
        } else {
            lines.push(pair("Agent", one_line(&agent)));
        }
        lines.push(pair("Folder", self.cwd.display().to_string()));
        for dir in &self.dirs {
            lines.push(pair("Also", dir.display().to_string()));
        }
        if let Some(session) = &self.session {
            lines.push(pair(
                "Conversation",
                one_line(&session.session_id().to_string()),
            ));
            if let Some(title) = session.title() {
                lines.push(pair("Title", one_line(title)));
            }
            if let Some(mode) = session.current_mode() {
                let name = session.modes().iter().find(|m| m.id == *mode);
                let name = name.map_or_else(|| mode.to_string(), |m| m.name.clone());
                lines.push(pair("Mode", one_line(&name)));
            }
            for option in session.config_options() {
                if let Some(value) = crate::modes::value_name(option) {
                    lines.push(pair(&cut_name(&option.name), one_line(&value)));
                }
            }
            if let Some(usage) = session.usage() {
                lines.push(pair("Context", context_text(usage)));
            }
        }
        let mut colours = self.look.name().to_string();
        if look::no_color() {
            colours.push_str(" (NO_COLOR is set)");
        }
        lines.push(pair("Theme", colours));
        self.show_status_with_server(lines);
    }

    pub fn show_context(&mut self) {
        let usage = self.session.as_ref().and_then(|s| s.usage()).cloned();
        let write = move |width: u16| match &usage {
            Some(usage) if usage.size > 0 => {
                let room = usize::from(width.saturating_sub(4).min(60));
                let full = usize::try_from(usage.used.min(usage.size) * room as u64 / usage.size)
                    .unwrap_or(room);
                vec![
                    Line::from(vec![
                        Span::raw(" "),
                        Span::styled("█".repeat(full), theme::ACCENT),
                        Span::styled("░".repeat(room - full), theme::DIM),
                    ]),
                    Line::raw(format!(" {}", context_text(usage))),
                ]
            }
            _ => vec![Line::styled(
                " The agent has not said how full its context is yet.",
                theme::DIM,
            )],
        };
        self.show_page(|id| Page::reader(id, Reader::new("Context", Box::new(write))));
    }

    pub fn show_changes(&mut self) {
        let id = self.show_page(|id| Page::picker(id, changes::picker()));
        let cwd = self.cwd.clone();
        self.spawn(async move { Task::Page(id, Reply::Changes(changes::list(cwd).await)) });
    }

    pub fn show_change(&mut self, root: PathBuf, path: String) {
        self.spawn(async move {
            let sides = changes::sides(root, path.clone()).await;
            Task::Then(Box::new(move |app: &mut App, _| {
                // Only if the list is still there: Esc may have closed it.
                if app.page.is_some() {
                    let reader = changes::reader(&path, sides);
                    app.show_page(|id| Page::reader(id, reader));
                }
            }))
        });
    }

    pub fn choose_theme(&mut self) {
        let items = Look::ALL
            .into_iter()
            .map(|choice| Item {
                label: choice.name().to_string(),
                detail: String::new(),
                hidden: String::new(),
                current: choice == self.chosen_look,
                action: Action::Theme(choice),
            })
            .collect();
        let mut picker = Picker::new("Theme", "use", items);
        if look::no_color() {
            picker = picker.note("NO_COLOR is set: colours stay off whatever is chosen");
        }
        self.show_page(|id| Page::picker(id, picker));
    }

    pub fn set_theme(&mut self, choice: Look, now: Instant) {
        self.page = None;
        self.chosen_look = choice;
        self.look = look::current(choice);
        let save = || -> Result<(), String> {
            use sub_wire::config::{self, TuiTheme};
            let path = config::default_client_path().map_err(|e| e.to_string())?;
            let prefs = config::read_client_file(&path)
                .map_err(|e| e.to_string())?
                .tui;
            if prefs.theme.is_some() {
                let theme = match choice {
                    Look::Dark => TuiTheme::Dark,
                    Look::Light => TuiTheme::Light,
                    Look::Plain => TuiTheme::Plain,
                };
                config::update_client(&path, |cfg| cfg.tui.theme = Some(theme))
                    .map_err(|e| e.to_string())
            } else {
                look::save(choice).map_err(|e| e.to_string())
            }
        };
        match save() {
            Ok(()) => self.say(
                format!("Theme: {}", choice.name()),
                theme::OK,
                now,
                HINT_TIME,
            ),
            Err(error) => self.warn(format!("Theme {} not kept: {error}", choice.name()), now),
        }
    }

    pub fn login(&mut self, now: Instant) {
        let Some(connection) = &self.connection else {
            return self.warn("The agent is not running", now);
        };
        let auth = Auth::new(self.agent_name(), connection.caps().auth_methods(), None);
        self.dialog = Some(OpenDialog::new(Dialog::Auth(auth)));
    }

    pub fn logout(&mut self, now: Instant) {
        let Some(connection) = self.connection.clone() else {
            return self.warn("The agent is not running", now);
        };
        self.spawn(async move {
            let result = connection.logout().await;
            Task::Then(Box::new(move |app: &mut App, now| match result {
                Ok(()) => app.say(
                    "Logged out. /login logs in again",
                    theme::OK,
                    now,
                    HINT_TIME,
                ),
                Err(error) => app.warn(format!("Not logged out: {error}"), now),
            }))
        });
    }

    /// Lets the agent work in one more folder, from now on.
    pub fn add_dir(&mut self, input: &str, now: Instant) {
        let input = input.trim();
        if input.is_empty() {
            return self.warn("Which folder? /add-dir <path>", now);
        }
        let path = match input.strip_prefix("~/") {
            Some(rest) => std::env::var_os("HOME")
                .map_or_else(|| PathBuf::from(input), |h| PathBuf::from(h).join(rest)),
            None => self.cwd.join(input),
        };
        let dir = match std::fs::canonicalize(&path) {
            Ok(dir) if dir.is_dir() => dir,
            Ok(_) => return self.warn(format!("Not a folder: {}", path.display()), now),
            Err(error) => return self.warn(format!("{}: {error}", path.display()), now),
        };
        if dir == self.cwd || self.dirs.contains(&dir) {
            return self.say(
                "The agent can work there already",
                theme::DIM,
                now,
                HINT_TIME,
            );
        }
        if self.phase() != Phase::Idle || self.stage != Stage::Open {
            return self.warn("Wait until the agent has finished", now);
        }
        self.dirs.push(dir.clone());
        self.say(
            format!("Added {}", dir.display()),
            theme::OK,
            now,
            HINT_TIME,
        );
        // The agent learns of the folder when the conversation is opened.
        if let Some(session) = &self.session {
            let info = acp::SessionInfo::new(session.session_id().clone(), self.cwd.clone());
            self.reopen_again(info, now);
        }
    }

    /// The terminal's title: the conversation's, else the agent's name.
    pub fn title(&self) -> String {
        let title = self.session.as_ref().and_then(|s| s.title());
        format!(
            "✻ {}",
            title.map_or_else(|| self.agent_name(), str::to_string)
        )
    }

    /// What to tell a user who looks elsewhere, once each time it happens.
    pub fn news(&mut self) -> Option<String> {
        let busy = matches!(self.phase(), Phase::Running | Phase::Cancelling);
        let asking = self
            .dialog
            .as_ref()
            .is_some_and(|open| open.dialog.request().is_some());
        let (was_busy, was_asking) = std::mem::replace(&mut self.watched, (busy, asking));
        if asking && !was_asking {
            return Some(format!("{} needs your answer", self.agent_name()));
        }
        (was_busy && !busy && !asking).then(|| format!("{} has finished", self.agent_name()))
    }
}

/// A name and what it does, lined up; a long name moves the text along.
fn row(name: &str, about: impl Into<String>) -> Line<'static> {
    Line::from(vec![
        Span::raw(format!("   {name:<24} ")),
        Span::styled(about.into(), theme::DIM),
    ])
}

fn cut_name(name: &str) -> String {
    one_line(name).chars().take(15).collect()
}

fn context_text(usage: &acp::UsageUpdate) -> String {
    let mut text = format!(
        "{} of {} tokens",
        thousands(usage.used),
        thousands(usage.size)
    );
    if let Some(share) = usage.used.saturating_mul(100).checked_div(usage.size) {
        text = format!("{share}% · {text}");
    }
    if let Some(cost) = &usage.cost {
        text.push_str(&format!(
            " · {:.2} {}",
            cost.amount,
            one_line(&cost.currency)
        ));
    }
    text
}

fn thousands(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}k", n as f64 / 1e3),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}
