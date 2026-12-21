//! The agent's mode: finding it among the session's settings, changing it.

use acp_client::schema as acp;
use sub_core::Session;

/// Modes of known agents that run everything without asking. Shift+Tab must
/// not switch one on in passing, with a turn running.
const WITHOUT_APPROVALS: &[&str] = &[
    "bypassPermissions",
    "full-access",
    "agent-full-access",
    "yolo",
];

/// How the agent wants its mode to be set.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Modes,
    Config(acp::SessionConfigId),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Modes {
    pub source: Source,
    /// Id and name.
    pub options: Vec<(String, String)>,
    pub current: String,
}

impl Modes {
    /// The modes a session offers, if there is anything to choose.
    pub fn of(session: &Session) -> Option<Self> {
        // ACP prefers the config option over the older `modes`.
        let option = session
            .config_options()
            .iter()
            .find(|option| option.category == Some(acp::SessionConfigOptionCategory::Mode));
        let modes = if let Some(option) = option
            && let acp::SessionConfigKind::Select(select) = &option.kind
        {
            Self {
                source: Source::Config(option.id.clone()),
                options: choices(select),
                current: select.current_value.to_string(),
            }
        } else {
            Self {
                source: Source::Modes,
                options: session
                    .modes()
                    .iter()
                    .map(|mode| (mode.id.to_string(), mode.name.clone()))
                    .collect(),
                current: session.current_mode()?.to_string(),
            }
        };
        (modes.options.len() > 1).then_some(modes)
    }

    fn name(&self, id: &str) -> Option<&str> {
        self.options
            .iter()
            .find(|(option, _)| option == id)
            .map(|(_, name)| name.as_str())
    }
}

/// A change the agent has not confirmed yet.
#[derive(Debug, Default)]
pub struct Switch {
    wanted: Option<String>,
    in_flight: Option<String>,
}

impl Switch {
    /// Moves on to the next mode; [`Self::request`] then says what to send.
    pub fn cycle(&mut self, modes: &Modes) {
        let shown = self.wanted.as_ref().unwrap_or(&modes.current);
        let at = modes.options.iter().position(|(id, _)| id == shown);
        let (before, after) = modes.options.split_at(at.map_or(0, |at| at + 1));
        self.wanted = after
            .iter()
            .chain(before)
            .map(|(id, _)| id)
            .find(|id| !WITHOUT_APPROVALS.contains(&id.as_str()))
            .cloned();
    }

    /// Wants a mode the user has picked by name.
    pub fn choose(&mut self, mode: String) {
        self.wanted = Some(mode);
    }

    /// The change to ask the agent for now. One at a time, so that quick
    /// presses cannot arrive out of order.
    pub fn request(&mut self, modes: &Modes) -> Option<String> {
        if self.in_flight.is_some() {
            return None;
        }
        self.wanted.take_if(|wanted| *wanted == modes.current);
        self.in_flight.clone_from(&self.wanted);
        self.in_flight.clone()
    }

    /// The agent answered; returns the mode it was asked for.
    pub fn answered(&mut self, accepted: bool) -> Option<String> {
        let sent = self.in_flight.take();
        if !accepted || self.wanted == sent {
            self.wanted = None;
        }
        sent
    }

    /// The mode's name, and whether the agent has confirmed it.
    pub fn shown<'a>(&self, modes: &'a Modes) -> Option<(&'a str, bool)> {
        let id = self.wanted.as_ref().unwrap_or(&modes.current);
        Some((modes.name(id)?, self.wanted.is_none()))
    }
}

/// The name of the current value of the option in `category`.
pub fn option_name(
    session: &Session,
    category: &acp::SessionConfigOptionCategory,
) -> Option<String> {
    let option = session
        .config_options()
        .iter()
        .find(|option| option.category.as_ref() == Some(category))?;
    value_name(option)
}

/// The name of an option's current value.
pub fn value_name(option: &acp::SessionConfigOption) -> Option<String> {
    let acp::SessionConfigKind::Select(select) = &option.kind else {
        return None;
    };
    let current = select.current_value.to_string();
    choices(select)
        .into_iter()
        .find(|(id, _)| *id == current)
        .map(|(_, name)| name)
}

fn choices(select: &acp::SessionConfigSelect) -> Vec<(String, String)> {
    values(select)
        .into_iter()
        .map(|option| (option.value.to_string(), option.name.clone()))
        .collect()
}

/// All values of an option, whatever group they are in.
pub fn values(select: &acp::SessionConfigSelect) -> Vec<&acp::SessionConfigSelectOption> {
    match &select.options {
        acp::SessionConfigSelectOptions::Ungrouped(options) => options.iter().collect(),
        acp::SessionConfigSelectOptions::Grouped(groups) => {
            groups.iter().flat_map(|group| &group.options).collect()
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modes(current: &str) -> Modes {
        Modes {
            source: Source::Modes,
            options: ["a", "b", "c"]
                .map(|id| (id.to_string(), id.to_uppercase()))
                .to_vec(),
            current: current.to_string(),
        }
    }

    #[test]
    fn quick_presses_send_one_change_at_a_time() {
        let mut s = Switch::default();
        s.cycle(&modes("a"));
        assert_eq!(s.request(&modes("a")).as_deref(), Some("b"));
        s.cycle(&modes("a"));
        assert_eq!(s.request(&modes("a")), None);
        assert_eq!(s.shown(&modes("a")), Some(("C", false)));
        assert_eq!(s.answered(true).as_deref(), Some("b"));
        assert_eq!(s.request(&modes("b")).as_deref(), Some("c"));
        s.answered(true);
        assert_eq!(s.shown(&modes("c")), Some(("C", true)));
        assert_eq!(s.request(&modes("c")), None);
    }

    #[test]
    fn cycling_never_passes_a_mode_without_approvals() {
        for id in [
            "bypassPermissions",
            "full-access",
            "agent-full-access",
            "yolo",
        ] {
            let mut modes = modes("a");
            modes.options[1].0 = id.to_string();
            let mut s = Switch::default();
            s.cycle(&modes);
            assert_eq!(s.request(&modes).as_deref(), Some("c"), "{id}");
            // An agent already in such a mode can be taken out of it.
            modes.current = id.to_string();
            let mut s = Switch::default();
            s.cycle(&modes);
            assert_eq!(s.request(&modes).as_deref(), Some("c"), "{id}");
        }
        // Nothing else to go to.
        let mut modes = modes("a");
        modes.options.truncate(2);
        modes.options[1].0 = "yolo".to_string();
        let mut s = Switch::default();
        s.cycle(&modes);
        assert_eq!(s.request(&modes), None);
    }

    #[test]
    fn a_refused_change_shows_the_real_mode_again() {
        let mut s = Switch::default();
        s.cycle(&modes("a"));
        s.request(&modes("a"));
        s.answered(false);
        assert_eq!(s.shown(&modes("a")), Some(("A", true)));
    }
}
