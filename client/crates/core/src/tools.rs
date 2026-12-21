//! Merging of tool calls and their partial updates.

use acp_client::schema as acp;

use crate::ToolCall;
use crate::content::tool_content;

/// Where a tool call is shown, and what is known about it so far.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ToolSlot {
    /// Index into the session's blocks.
    pub index: usize,
    /// The `tool_call` itself arrived, not only updates of it.
    pub announced: bool,
    /// The agent gave a title; until then the block shows a stand-in.
    pub titled: bool,
    /// A subagent's call: its place among the children of the block's call.
    pub child: Option<usize>,
}

/// What Claude's ACP adapter says of a call or a text chunk in `_meta`:
/// the call of the subagent it belongs to, and the tool's name.
#[derive(Debug, Default)]
pub(crate) struct Claude {
    pub parent: Option<acp::ToolCallId>,
    pub subagent: bool,
}

impl Claude {
    pub fn read(meta: Option<&acp::Meta>) -> Self {
        let claude = meta.and_then(|meta| meta.get("claudeCode"));
        let text = |key: &str| claude.and_then(|c| c.get(key)).and_then(|v| v.as_str());
        Self {
            parent: text("parentToolUseId")
                .filter(|id| !id.is_empty())
                .map(|id| acp::ToolCallId::new(id.to_string())),
            subagent: matches!(text("toolName"), Some("Agent" | "Task")),
        }
    }
}

pub(crate) fn is_finished(status: acp::ToolCallStatus) -> bool {
    matches!(
        status,
        acp::ToolCallStatus::Completed | acp::ToolCallStatus::Failed
    )
}

/// A call known only by its id.
pub(crate) fn unknown(id: &acp::ToolCallId) -> ToolCall {
    ToolCall {
        id: id.0.to_string(),
        title: "Tool call".to_string(),
        kind: acp::ToolKind::Other,
        status: acp::ToolCallStatus::Pending,
        content: Vec::new(),
        locations: Vec::new(),
        raw_input: None,
        raw_output: None,
        subagent: false,
        children: Vec::new(),
    }
}

/// Applies a partial update: fields it does not mention keep their value.
pub(crate) fn merge_update(
    tool: &mut ToolCall,
    titled: &mut bool,
    fields: acp::ToolCallUpdateFields,
) -> bool {
    let mut changed = false;
    if let Some(title) = fields.title.filter(|title| !title.is_empty()) {
        *titled = true;
        changed |= set(&mut tool.title, title);
    }
    if let Some(kind) = fields.kind {
        changed |= set(&mut tool.kind, kind);
    }
    if let Some(status) = fields.status {
        changed |= set(&mut tool.status, status);
    }
    if let Some(content) = fields.content {
        let content = content.into_iter().map(tool_content).collect();
        changed |= set(&mut tool.content, content);
    }
    if let Some(locations) = fields.locations {
        changed |= set(&mut tool.locations, paths(locations));
    }
    if fields.raw_input.is_some() {
        changed |= set(&mut tool.raw_input, fields.raw_input);
    }
    if fields.raw_output.is_some() {
        changed |= set(&mut tool.raw_output, fields.raw_output);
    }
    changed
}

/// Applies a full `tool_call` to a call that is already shown.
///
/// Its first arrival is older than the updates that overtook it, so it only
/// fills gaps. A repeated one replaces what it mentions. It cannot say "not
/// given", so default values count as that, and the status never goes back.
pub(crate) fn merge_call(tool: &mut ToolCall, slot: &mut ToolSlot, call: acp::ToolCall) -> bool {
    let repeated = slot.announced;
    slot.announced = true;
    let mut changed = false;
    if !call.title.is_empty() && (repeated || !slot.titled) {
        slot.titled = true;
        changed |= set(&mut tool.title, call.title);
    }
    if call.kind != acp::ToolKind::Other && (repeated || tool.kind == acp::ToolKind::Other) {
        changed |= set(&mut tool.kind, call.kind);
    }
    if progress(call.status) > progress(tool.status) {
        changed |= set(&mut tool.status, call.status);
    }
    if !call.content.is_empty() && (repeated || tool.content.is_empty()) {
        let content = call.content.into_iter().map(tool_content).collect();
        changed |= set(&mut tool.content, content);
    }
    if !call.locations.is_empty() && (repeated || tool.locations.is_empty()) {
        changed |= set(&mut tool.locations, paths(call.locations));
    }
    if call.raw_input.is_some() && (repeated || tool.raw_input.is_none()) {
        changed |= set(&mut tool.raw_input, call.raw_input);
    }
    if call.raw_output.is_some() && (repeated || tool.raw_output.is_none()) {
        changed |= set(&mut tool.raw_output, call.raw_output);
    }
    changed
}

fn progress(status: acp::ToolCallStatus) -> u8 {
    match status {
        acp::ToolCallStatus::InProgress => 1,
        acp::ToolCallStatus::Completed | acp::ToolCallStatus::Failed => 2,
        _ => 0,
    }
}

fn paths(locations: Vec<acp::ToolCallLocation>) -> Vec<(String, Option<u32>)> {
    locations
        .into_iter()
        .map(|location| (location.path.display().to_string(), location.line))
        .collect()
}

fn set<T: PartialEq>(slot: &mut T, value: T) -> bool {
    let changed = *slot != value;
    if changed {
        *slot = value;
    }
    changed
}
