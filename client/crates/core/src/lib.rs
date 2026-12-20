//! The state of one conversation, as a pure function of what happened.
//!
//! The UI feeds every [`AgentEvent`] and user action in, executes the
//! returned [`Effect`]s on the connection, and draws [`Session::blocks`].
//! No terminal, clock or I/O here: equal inputs give equal states.

use acp_client::{AgentEvent, PendingRequestId, PromptId, schema as acp};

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
    Prompt(String),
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

#[derive(Debug)]
pub struct Session {
    session_id: acp::SessionId,
    blocks: Vec<Block>,
    phase: Phase,
    interactions: Vec<Interaction>,
    queue: Vec<String>,
}

impl Session {
    pub fn new(session_id: acp::SessionId) -> Self {
        Self {
            session_id,
            blocks: Vec::new(),
            phase: Phase::Idle,
            interactions: Vec::new(),
            queue: Vec::new(),
        }
    }

    pub fn session_id(&self) -> &acp::SessionId {
        &self.session_id
    }

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The question to show now; the next one follows once it is answered.
    pub fn interaction(&self) -> Option<&Interaction> {
        self.interactions.first()
    }

    /// Messages waiting for the running turn to end.
    pub fn queue(&self) -> &[String] {
        &self.queue
    }

    /// Takes the newest queued message back for editing.
    pub fn unqueue(&mut self) -> Option<String> {
        self.queue.pop()
    }

    /// Applies one agent event. Events of other sessions change nothing.
    #[must_use]
    pub fn apply(&mut self, event: AgentEvent) -> Vec<Effect> {
        let _ = event;
        Vec::new()
    }

    /// Sends `text`, or queues it while a turn runs.
    #[must_use]
    pub fn submit(&mut self, text: String) -> Vec<Effect> {
        let _ = text;
        Vec::new()
    }

    pub fn prompt_sent(&mut self, id: PromptId) {
        let _ = id;
    }

    pub fn prompt_failed(&mut self, message: &str) {
        let _ = message;
    }

    /// Cancels the running turn; a second call changes nothing.
    #[must_use]
    pub fn cancel(&mut self) -> Vec<Effect> {
        Vec::new()
    }

    /// Answers the permission request `id`; `None` cancels it. An option the
    /// agent did not offer, or a request already gone, sends nothing.
    #[must_use]
    pub fn answer_permission(
        &mut self,
        id: PendingRequestId,
        option: Option<&acp::PermissionOptionId>,
    ) -> Vec<Effect> {
        let _ = (id, option);
        Vec::new()
    }

    #[must_use]
    pub fn answer_elicitation(
        &mut self,
        id: PendingRequestId,
        response: acp::CreateElicitationResponse,
    ) -> Vec<Effect> {
        let _ = (id, response);
        Vec::new()
    }
}
