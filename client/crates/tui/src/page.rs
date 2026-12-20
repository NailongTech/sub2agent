//! The pages that take the composer's place: `/settings` and `/account`.

use std::pin::Pin;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::text::Line;
use sub_api::ApiError;
use sub_wire::Secret;
use sub_wire::config::ConfigError;
use sub_wire::proto::{MeResponse, QuotaResponse, UsageResponse};

use crate::account::Account;
use crate::settings::Settings;

/// A request to the server, run outside the interface.
pub type Work = Pin<Box<dyn Future<Output = Reply> + Send>>;

pub enum Reply {
    /// The account after the change with this number.
    Checked(u64, Result<MeResponse, ApiError>),
    TranscriptKey(Result<Secret, ApiError>),
    Me(Result<MeResponse, ApiError>),
    /// Of so many days.
    Usage(u32, Result<UsageResponse, ApiError>),
    Quota(Result<QuotaResponse, ApiError>),
    QuotaRead(Result<QuotaResponse, ApiError>),
}

pub struct Page {
    /// Tells the answers for this page from those for an earlier one.
    pub id: u64,
    pub scroll: usize,
    kind: Kind,
}

enum Kind {
    Settings(Box<Settings>),
    Account(Box<Account>),
}

pub struct Panel {
    /// With the index of the item a line belongs to.
    pub lines: Vec<(Option<usize>, Line<'static>)>,
    /// The line that must be in view.
    pub focus: Option<usize>,
    /// The column of the cursor in that line.
    pub cursor: Option<u16>,
    /// Two lines.
    pub foot: Vec<Line<'static>>,
}

impl Page {
    pub fn settings(id: u64) -> Result<Self, ConfigError> {
        Ok(Self {
            id,
            scroll: 0,
            kind: Kind::Settings(Box::new(Settings::open()?)),
        })
    }

    pub fn account(id: u64) -> Result<Self, ConfigError> {
        Ok(Self {
            id,
            scroll: 0,
            kind: Kind::Account(Box::new(Account::open()?)),
        })
    }

    /// What the page wants from the server since the last call.
    pub fn work(&mut self) -> Vec<Work> {
        match &mut self.kind {
            Kind::Settings(settings) => std::mem::take(&mut settings.work),
            Kind::Account(account) => std::mem::take(&mut account.work),
        }
    }

    pub fn answer(&mut self, answer: Reply) {
        match &mut self.kind {
            Kind::Settings(settings) => settings.answer(answer),
            Kind::Account(account) => account.answer(answer),
        }
    }

    pub fn key(&mut self, key: &KeyEvent) {
        match &mut self.kind {
            Kind::Settings(settings) => settings.key(key),
            Kind::Account(_) if !matches!(key.modifiers, KeyModifiers::NONE) => {}
            Kind::Account(account) => match key.code {
                KeyCode::Up => self.wheel(-1),
                KeyCode::Down => self.wheel(1),
                KeyCode::PageUp => self.wheel(-10),
                KeyCode::PageDown => self.wheel(10),
                KeyCode::Home => self.scroll = 0,
                KeyCode::End => self.scroll = usize::MAX,
                _ => account.key(key),
            },
        }
    }

    /// Whether Esc leaves the page, and not just something on it.
    pub fn escape(&mut self) -> bool {
        match &mut self.kind {
            Kind::Settings(settings) => !settings.cancel_edit(),
            Kind::Account(_) => true,
        }
    }

    pub fn wheel(&mut self, rows: isize) {
        match &mut self.kind {
            Kind::Settings(settings) => settings.step(rows > 0),
            Kind::Account(_) => self.scroll = self.scroll.saturating_add_signed(rows),
        }
    }

    pub fn click(&mut self, index: usize) {
        if let Kind::Settings(settings) = &mut self.kind {
            settings.click(index);
        }
    }

    pub fn paste(&mut self, text: &str) {
        if let Kind::Settings(settings) = &mut self.kind {
            settings.paste(text);
        }
    }

    pub fn panel(&mut self, width: u16) -> Panel {
        match &mut self.kind {
            Kind::Settings(settings) => settings.panel(width),
            Kind::Account(account) => account.panel(width),
        }
    }
}
