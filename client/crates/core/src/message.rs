//! What the user sends: messages for the agent and commands for the shell.

use acp_client::schema as acp;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Message {
    /// As the conversation shows it; long pastes and images are placeholders.
    pub text: String,
    /// What the agent gets.
    pub content: Vec<acp::ContentBlock>,
}

impl From<String> for Message {
    fn from(text: String) -> Self {
        Self {
            content: vec![text.clone().into()],
            text,
        }
    }
}

impl From<&str> for Message {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

/// Something that waits for its turn.
#[derive(Debug, Clone, PartialEq)]
pub enum Queued {
    Message(Message),
    /// A command the user runs on this machine.
    Shell(String),
}

impl Queued {
    /// The text as the user typed it.
    pub fn typed(&self) -> String {
        match self {
            Self::Message(message) => message.text.clone(),
            Self::Shell(command) => format!("!{command}"),
        }
    }
}

/// A command of the user, with its output so far.
#[derive(Debug, Clone, PartialEq)]
pub struct Shell {
    pub command: String,
    /// Raw; at most [`Shell::KEEP`] bytes of its end.
    pub output: String,
    pub cut: bool,
    pub state: ShellState,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ShellState {
    Running,
    /// The exit code; none if a signal ended it.
    Exited(Option<i32>),
    /// The user stopped it.
    Stopped,
    /// It could not be started.
    Failed(String),
}

impl Shell {
    pub const KEEP: usize = 200_000;

    pub fn push(&mut self, text: &str) {
        self.output.push_str(text);
        // Cutting seldom keeps a flood of output cheap.
        if self.output.len() > 2 * Self::KEEP {
            let from = self.output.len() - Self::KEEP;
            let from = self.output.as_bytes()[from..]
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or_else(|| self.output.ceil_char_boundary(from), |at| from + at + 1);
            self.output.drain(..from);
            self.cut = true;
        }
    }
}
