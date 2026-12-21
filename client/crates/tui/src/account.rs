//! The page behind `/account`: what the server says about the API key. It
//! only informs; what may run is decided by the server.

use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use sub_api::{Api, ApiError};
use sub_wire::config::{self, ConfigError};
use sub_wire::proto::{AccountQuota, MeResponse, QuotaResponse, UsageDay, UsageResponse};

use crate::choices::one_line;
use crate::editor;
use crate::page::{Panel, Reply, Work};
use crate::theme;
use crate::view::cut;

const RANGES: [u32; 3] = [7, 30, 90];
const MODELS: usize = 8;

pub struct Account {
    server: String,
    api: Result<Api, ApiError>,
    me: Loaded<MeResponse>,
    quota: Loaded<QuotaResponse>,
    usage: Loaded<UsageResponse>,
    range: usize,
    /// The server is reading the quotas anew.
    reading: bool,
    pub work: Vec<Work>,
}

struct Loaded<T> {
    value: Option<T>,
    error: Option<ApiError>,
    loading: bool,
}

impl<T> Loaded<T> {
    fn new() -> Self {
        Self {
            value: None,
            error: None,
            loading: false,
        }
    }

    /// An error leaves the last good answer in place.
    fn set(&mut self, result: Result<T, ApiError>) {
        self.loading = false;
        self.error = None;
        match result {
            Ok(value) => self.value = Some(value),
            Err(error) => self.error = Some(error),
        }
    }
}

impl Account {
    pub fn open() -> Result<Self, ConfigError> {
        let config = config::load_client(&config::default_client_path()?)?;
        let mut account = Self {
            server: config.server.clone(),
            api: Api::new(&config),
            me: Loaded::new(),
            quota: Loaded::new(),
            usage: Loaded::new(),
            range: 0,
            reading: false,
            work: Vec::new(),
        };
        account.load();
        Ok(account)
    }

    fn load(&mut self) {
        let Ok(api) = &self.api else {
            return;
        };
        if !self.me.loading {
            self.me.loading = true;
            let api = api.clone();
            self.work
                .push(Box::pin(async move { Reply::Me(api.me().await) }));
        }
        if !self.quota.loading {
            self.quota.loading = true;
            let api = api.clone();
            self.work
                .push(Box::pin(async move { Reply::Quota(api.quota().await) }));
        }
        self.load_usage();
    }

    fn load_usage(&mut self) {
        if let Ok(api) = &self.api {
            self.usage.loading = true;
            let (api, days) = (api.clone(), RANGES[self.range]);
            self.work.push(Box::pin(async move {
                Reply::Usage(days, api.usage(days).await)
            }));
        }
    }

    fn admin(&self) -> bool {
        self.me.value.as_ref().is_some_and(|me| me.admin)
    }

    pub fn key(&mut self, key: &KeyEvent) {
        match key.code {
            KeyCode::Char('r') => self.load(),
            KeyCode::Char('u') if self.admin() && !self.reading => {
                if let Ok(api) = &self.api {
                    self.reading = true;
                    let api = api.clone();
                    self.work.push(Box::pin(async move {
                        Reply::QuotaRead(api.refresh_quota().await)
                    }));
                }
            }
            KeyCode::Left => self.step_range(RANGES.len() - 1),
            KeyCode::Right => self.step_range(1),
            _ => {}
        }
    }

    fn step_range(&mut self, by: usize) {
        self.range = (self.range + by) % RANGES.len();
        self.usage.value = None;
        self.load_usage();
    }

    pub fn answer(&mut self, answer: Reply) {
        match answer {
            Reply::Me(result) => self.me.set(result),
            Reply::Usage(days, result) if days == RANGES[self.range] => self.usage.set(result),
            Reply::Quota(result) => self.quota.set(result),
            Reply::QuotaRead(result) => {
                self.reading = false;
                let loading = self.quota.loading;
                self.quota.set(result);
                self.quota.loading = loading;
            }
            _ => {}
        }
    }

    pub fn panel(&mut self, width: u16) -> Panel {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
        let mut lines = vec![
            heading("Account", false),
            row("server", vec![Span::raw(one_line(&self.server))]),
        ];
        let mut keys = "r reload · ←→ range · ↑↓ scroll · esc close";
        if let Err(error) = &self.api {
            lines.push(Line::styled(format!(" ✗ {error}"), theme::ERROR));
            lines.push(Line::raw(" /settings has the server and the API key."));
            keys = "esc close";
        } else {
            self.me_lines(&mut lines);
            self.quota_lines(&mut lines, now);
            self.usage_lines(&mut lines, width);
            if self.admin() {
                keys = "r reload · u read quotas now · ←→ range · ↑↓ scroll · esc close";
            }
        }
        Panel {
            head: Vec::new(),
            lines: lines.into_iter().map(|line| (None, line)).collect(),
            focus: None,
            cursor: None,
            foot: vec![Line::raw(""), Line::styled(format!(" {keys}"), theme::DIM)],
        }
    }

    fn me_lines(&self, lines: &mut Vec<Line<'static>>) {
        failed(lines, self.me.error.as_ref());
        let Some(me) = &self.me.value else {
            if self.me.loading {
                lines.push(Line::styled(" asking the server…", theme::DIM));
            }
            return;
        };
        let mut user = vec![Span::styled(one_line(&me.user), theme::BOLD)];
        if me.admin {
            user.push(Span::styled(" (admin)", theme::DIM));
        }
        lines.push(row("user", user));
        let mut today = vec![Span::raw(money(me.spent_today_usd))];
        if me.daily_budget_usd > 0.0 {
            let share = me.spent_today_usd / me.daily_budget_usd;
            today.push(Span::styled(
                format!(" of {}  ", money(me.daily_budget_usd)),
                theme::DIM,
            ));
            today.push(Span::styled(bar(share, 20), filled(share)));
            today.push(Span::raw(format!(" {:.0}%", 100.0 * share)));
            today.push(Span::styled("  resets at 00:00 UTC", theme::DIM));
        } else {
            today.push(Span::styled("  no daily limit", theme::DIM));
        }
        lines.push(row("today", today));
        for (index, agent) in me.agents.iter().enumerate() {
            let (text, style) = match (agent.allowed, agent.ready) {
                (false, _) => ("✗ not allowed", theme::DIM),
                (true, false) => ("○ no account ready", theme::WARN),
                (true, true) => ("✔ ready", theme::OK),
            };
            lines.push(row(
                if index == 0 { "agents" } else { "" },
                vec![
                    Span::raw(column(&agent.name, 12)),
                    Span::styled(text, style),
                ],
            ));
        }
    }

    fn quota_lines(&self, lines: &mut Vec<Line<'static>>, now: i64) {
        let none = self.quota.value.is_none();
        if none && matches!(self.quota.error, None | Some(ApiError::NotOffered)) && !self.reading {
            return;
        }
        lines.push(Line::raw(""));
        lines.push(heading("Quota", self.quota.loading));
        if self.reading {
            lines.push(Line::styled(
                " reading each account with its agent's CLI…",
                theme::DIM,
            ));
        }
        failed(lines, self.quota.error.as_ref());
        let Some(quota) = &self.quota.value else {
            return;
        };
        if quota.accounts.is_empty() {
            lines.push(Line::styled(" no account of your agents", theme::DIM));
        }
        for account in &quota.accounts {
            account_lines(lines, account, now);
        }
    }

    fn usage_lines(&self, lines: &mut Vec<Line<'static>>, width: u16) {
        lines.push(Line::raw(""));
        let title = format!("Last {} days", RANGES[self.range]);
        lines.push(heading(&title, self.usage.loading));
        failed(lines, self.usage.error.as_ref());
        let Some(usage) = &self.usage.value else {
            return;
        };
        // By week for the longer ranges, counted back from today.
        let size = if usage.days.len() > 14 { 7 } else { 1 };
        let rows: Vec<_> = usage
            .days
            .rchunks(size)
            .rev()
            .map(|days| {
                let date = days.first().map(|day| one_line(&day.date));
                let date = date.as_deref().unwrap_or_default();
                let label = date.get(5..).unwrap_or(date);
                let week = if size > 1 { "wk " } else { "" };
                (format!("{week}{label}"), total(days))
            })
            .collect();
        let most = rows.iter().map(|(_, sum)| sum.cost_usd).fold(0.0, f64::max);
        let room = usize::from(width.saturating_sub(36)).clamp(4, 40);
        for (label, sum) in &rows {
            let share = if most > 0.0 { sum.cost_usd / most } else { 0.0 };
            lines.push(Line::from(vec![
                Span::raw(format!(" {}", column(label, 10))),
                Span::styled(bar(share, room).replace('░', " "), theme::ACCENT),
                Span::raw(format!(" {:>9}", money(sum.cost_usd))),
                Span::styled(format!(" {:>6} turns", sum.turns), theme::DIM),
            ]));
        }
        let sum = total(&usage.days);
        lines.push(Line::from(vec![
            Span::styled(format!(" {}", column("total", 10)), theme::DIM),
            Span::styled(money(sum.cost_usd), theme::BOLD),
            Span::styled(
                format!(
                    " · {} turns · {} in · {} out · {} cached",
                    sum.turns,
                    tokens(sum.input_tokens),
                    tokens(sum.output_tokens),
                    tokens(sum.cache_read)
                ),
                theme::DIM,
            ),
        ]));
        if usage.models.is_empty() {
            return;
        }
        lines.push(Line::raw(""));
        lines.push(heading("By model", false));
        lines.push(Line::styled(
            format!(
                " {} {:>6} {:>8} {:>8} {:>9}",
                column("agent / model", 34),
                "turns",
                "in",
                "out",
                "cost"
            ),
            theme::DIM,
        ));
        for model in usage.models.iter().take(MODELS) {
            let name = match model.model.as_str() {
                "" => "(default)",
                name => name,
            };
            lines.push(Line::raw(format!(
                " {} {:>6} {:>8} {:>8} {:>9}",
                column(&format!("{} / {name}", model.agent), 34),
                model.turns,
                tokens(model.input_tokens),
                tokens(model.output_tokens),
                money(model.cost_usd)
            )));
        }
        if let Some(more @ 1..) = usage.models.len().checked_sub(MODELS) {
            lines.push(Line::styled(format!(" … {more} more"), theme::DIM));
        }
    }
}

fn account_lines(lines: &mut Vec<Line<'static>>, account: &AccountQuota, now: i64) {
    let read = match account.read_at {
        0 if account.error.is_empty() => "  not read yet".to_string(),
        0 => String::new(),
        at if now - at < 60 => "  read just now".to_string(),
        at => format!("  read {} ago", span(now - at)),
    };
    lines.push(Line::from(vec![
        Span::styled(format!(" {} ", one_line(&account.agent)), theme::BOLD),
        Span::raw(one_line(&account.account)),
        Span::styled(read, theme::DIM),
    ]));
    if !account.error.is_empty() && account.tried_at >= account.read_at {
        let error = account.error.lines().next().unwrap_or_default();
        lines.push(Line::styled(
            format!("   ✗ {}", one_line(error)),
            theme::ERROR,
        ));
    }
    for window in &account.windows {
        let name = match window.group.as_str() {
            "" => window.name.clone(),
            "Gemini Models" => format!("gemini {}", window.name),
            "Claude and GPT models" => format!("claude/gpt {}", window.name),
            group => format!("{group} {}", window.name),
        };
        let share = window.used_percent / 100.0;
        let mut spans = vec![
            Span::raw(format!("   {}", column(&name, 20))),
            Span::styled(bar(share, 16), filled(share)),
            Span::raw(format!(" {:>3.0}%", window.used_percent)),
        ];
        if window.resets_at > now {
            spans.push(Span::styled(
                format!("  resets in {}", span(window.resets_at - now)),
                theme::DIM,
            ));
        }
        lines.push(Line::from(spans));
    }
}

fn heading(title: &str, loading: bool) -> Line<'static> {
    let mut spans = vec![Span::styled(format!(" {title}"), theme::BOLD)];
    if loading {
        spans.push(Span::styled("  loading…", theme::DIM));
    }
    Line::from(spans)
}

fn row(label: &str, mut value: Vec<Span<'static>>) -> Line<'static> {
    value.insert(0, Span::styled(format!(" {label:<8}"), theme::DIM));
    Line::from(value)
}

fn failed(lines: &mut Vec<Line<'static>>, error: Option<&ApiError>) {
    if let Some(error) = error {
        let text = format!(" ✗ {}", one_line(&error.to_string()));
        lines.push(Line::styled(text, theme::ERROR));
    }
}

/// Exactly `width` columns.
fn column(text: &str, width: u16) -> String {
    let mut text = cut(&one_line(text), width);
    let used = editor::columns(&text);
    text.push_str(&" ".repeat(usize::from(width.saturating_sub(used))));
    text
}

fn filled(share: f64) -> Style {
    if share >= 0.9 {
        theme::ERROR
    } else {
        theme::OK
    }
}

/// Anything above zero shows.
fn bar(share: f64, width: usize) -> String {
    let full = (0..width)
        .filter(|cell| share * width as f64 >= *cell as f64 + 0.5)
        .count()
        .max(usize::from(share > 0.0))
        .min(width);
    format!("{}{}", "█".repeat(full), "░".repeat(width - full))
}

fn money(usd: f64) -> String {
    if usd >= 100.0 {
        format!("${usd:.0}")
    } else {
        format!("${usd:.2}")
    }
}

fn tokens(count: i64) -> String {
    match count {
        1_000_000.. => format!("{:.1}M", count as f64 / 1e6),
        1_000.. => format!("{:.1}k", count as f64 / 1e3),
        _ => count.to_string(),
    }
}

/// 3d4h, 2h05m or 7m.
fn span(seconds: i64) -> String {
    let minutes = (seconds.saturating_add(30) / 60).max(1);
    let (days, hours) = (minutes / (24 * 60), minutes / 60);
    if days > 0 {
        format!("{days}d{}h", hours % 24)
    } else if hours > 0 {
        format!("{hours}h{:02}m", minutes % 60)
    } else {
        format!("{minutes}m")
    }
}

fn total(days: &[UsageDay]) -> UsageDay {
    days.iter().fold(UsageDay::default(), |mut sum, day| {
        sum.turns = sum.turns.saturating_add(day.turns);
        sum.input_tokens = sum.input_tokens.saturating_add(day.input_tokens);
        sum.output_tokens = sum.output_tokens.saturating_add(day.output_tokens);
        sum.cache_read = sum.cache_read.saturating_add(day.cache_read);
        sum.cost_usd += day.cost_usd;
        sum
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_and_bars() {
        assert_eq!(span(5), "1m");
        assert_eq!(span(2 * 3600 + 5 * 60), "2h05m");
        assert_eq!(span(3 * 86400 + 4 * 3600), "3d4h");
        assert_eq!(bar(0.0, 4), "░░░░");
        assert_eq!(bar(0.001, 4), "█░░░");
        assert_eq!(bar(0.5, 4), "██░░");
        assert_eq!(bar(7.0, 4), "████");
        assert_eq!(column("模型名称", 5), "模型…");
        assert_eq!(column("ab", 4), "ab  ");
    }
}
