//! `/agent`: another configured agent takes over, with this conversation if
//! the user wants.

use std::time::Instant;

use acp_client::AgentCommand;

use super::{App, HINT_TIME, Stage};
use crate::export;
use crate::page::{Action, Page};
use crate::picker::{Item, Picker};
use crate::theme;

/// The most of a conversation handed over, from its end: agents read the
/// newest part first and have a context limit.
const HANDOVER_MAX: usize = 64 * 1024;

/// An agent `/agent` can switch to.
#[derive(Debug, Clone)]
pub struct AgentChoice {
    pub name: String,
    pub command: AgentCommand,
}

impl App {
    pub fn choose_agent(&mut self) {
        let items = self
            .agents
            .iter()
            .enumerate()
            .map(|(at, choice)| Item {
                label: choice.name.clone(),
                detail: String::new(),
                hidden: String::new(),
                current: choice.command == self.command,
                action: Action::Agent(at, None),
            })
            .collect();
        let picker = Picker::new("Agent", "switch", items);
        self.show_page(|id| Page::picker(id, picker));
    }

    /// Asks whether the conversation goes along, when there is one and
    /// `handover` is not yet known.
    pub fn agent_chosen(&mut self, at: usize, handover: Option<bool>, now: Instant) {
        let Some(choice) = self.agents.get(at).cloned() else {
            return;
        };
        if choice.command == self.command && self.connection.is_some() {
            self.page = None;
            return self.say(
                format!("Already on {}", choice.name),
                theme::DIM,
                now,
                HINT_TIME,
            );
        }
        let written = self
            .blocks()
            .iter()
            .any(|block| matches!(block.kind, sub_core::BlockKind::User(_)));
        let handover = match handover {
            Some(handover) => handover,
            None if !written => false,
            None => {
                let items = [
                    ("Start fresh", false),
                    ("Hand over this conversation", true),
                ]
                .into_iter()
                .map(|(label, handover)| Item {
                    label: label.to_string(),
                    detail: String::new(),
                    hidden: String::new(),
                    current: false,
                    action: Action::Agent(at, Some(handover)),
                })
                .collect();
                let picker = Picker::new(format!("Switch to {}", choice.name), "choose", items);
                self.show_page(|id| Page::picker(id, picker));
                return;
            }
        };
        self.page = None;
        self.handover = handover.then(|| self.handover_text());
        self.switch_agent(choice, now);
    }

    fn handover_text(&self) -> String {
        let session = self.session.as_ref();
        let title = session.and_then(sub_core::Session::title);
        let mut text = export::markdown(title, &self.agent_name(), self.blocks());
        if text.len() > HANDOVER_MAX {
            let mut cut = text.len() - HANDOVER_MAX;
            while !text.is_char_boundary(cut) {
                cut += 1;
            }
            text = format!("(earlier part left out)\n{}", &text[cut..]);
        }
        format!(
            "This conversation was started with {}. Here it is so far:\n\n{text}\n\n---\n\n",
            self.agent_name()
        )
    }

    fn switch_agent(&mut self, choice: AgentChoice, now: Instant) {
        self.set_aside(now);
        // That conversation belongs to the other agent.
        self.previous = None;
        self.abort();
        self.command = choice.command;
        self.start = crate::Start::New;
        self.stage = Stage::Connecting;
        self.since = now;
        // The old agent stops once the new one is there (see `task`).
        self.connect();
        let note = if self.handover.is_some() {
            format!(
                "Switching to {}; this conversation goes with your next message",
                choice.name
            )
        } else {
            format!("Switching to {}", choice.name)
        };
        self.say(note, theme::OK, now, HINT_TIME);
    }
}
