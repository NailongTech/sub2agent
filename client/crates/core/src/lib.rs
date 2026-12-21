//! The state of one conversation, as a pure function of what happened.
//!
//! The UI feeds every [`AgentEvent`] and user action in, executes the
//! returned [`Effect`]s on the connection, and draws [`Session::blocks`].
//! No terminal, clock or I/O here: equal inputs give equal states.
//!
//! Calling order the UI must keep:
//! - execute the effects of one call before making the next one;
//! - report [`Session::prompt_sent`] or [`Session::prompt_failed`] before
//!   applying another event, as the finish of an unreported prompt is ignored;
//! - for `session/load`, call [`Session::load_started`] before applying the
//!   replayed events.
//!
//! Text is kept exactly as the agent sent it; making it safe for a terminal
//! is the renderer's job.

mod content;
mod message;
mod session;
mod tools;

use acp_client::{PendingRequestId, schema as acp};

pub use message::{Message, Queued, Shell, ShellState};
pub use session::Session;

/// Stable for the life of the session; the UI keys its layout cache on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(pub u64);

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub id: BlockId,
    /// Grows with every change to the block, so (id, rev) names its content.
    pub rev: u64,
    pub kind: BlockKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BlockKind {
    User(String),
    /// Agent Markdown; `open` while more text may still be appended.
    Agent {
        text: String,
        open: bool,
    },
    Thought {
        text: String,
        open: bool,
    },
    Tool(Box<ToolCall>),
    Shell(Box<Shell>),
    Plan(Vec<acp::PlanEntry>),
    Notice {
        level: NoticeLevel,
        text: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub title: String,
    pub kind: acp::ToolKind,
    pub status: acp::ToolCallStatus,
    pub content: Vec<ToolContent>,
    /// Paths with an optional 1-based line.
    pub locations: Vec<(String, Option<u32>)>,
    pub raw_input: Option<serde_json::Value>,
    pub raw_output: Option<serde_json::Value>,
    /// Starts a subagent (Claude's Agent or Task tool); its result is this
    /// call's content.
    pub subagent: bool,
    /// The calls of the subagent this call started, in order.
    pub children: Vec<ToolCall>,
}

impl ToolCall {
    /// This call or one of its subagent's.
    pub fn find(&self, id: &str) -> Option<&ToolCall> {
        if self.id == id {
            return Some(self);
        }
        self.children.iter().find(|child| child.id == id)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ToolContent {
    Text(String),
    Diff {
        path: String,
        old: Option<String>,
        new: String,
    },
    /// Content this client cannot show, described in words.
    Other(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Running,
    /// `session/cancel` was sent; the turn has not ended yet.
    Cancelling,
    /// The agent is gone. Nothing can be sent any more.
    Exited,
}

/// A question the agent is waiting on, oldest first.
#[derive(Debug, Clone, PartialEq)]
pub enum Interaction {
    Permission {
        id: PendingRequestId,
        request: acp::RequestPermissionRequest,
    },
    Elicitation {
        id: PendingRequestId,
        request: acp::CreateElicitationRequest,
    },
}

/// What the UI must now do on the connection.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Send `session/prompt`, then report [`Session::prompt_sent`] or
    /// [`Session::prompt_failed`].
    Prompt(Message),
    /// Run the user's command, then report [`Session::shell_finished`].
    Shell(String),
    Cancel,
    AnswerPermission {
        id: PendingRequestId,
        outcome: acp::RequestPermissionOutcome,
    },
    AnswerElicitation {
        id: PendingRequestId,
        response: acp::CreateElicitationResponse,
    },
}
