//! Translates between ACP and the JSON-RPC of `codex app-server`, for the
//! user's own codex (spec §8.3 and §13.10). The bridge only keeps state; the
//! runtime delivers what it returns.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::{Value, json};

use crate::jsonrpc::{
    INTERNAL, INVALID_PARAMS, INVALID_REQUEST, METHOD_NOT_FOUND, Msg, Raw, RpcError, decode,
    id_key, raw,
};

/// What one message led to.
#[derive(Default)]
pub struct Out {
    pub agent: Vec<Msg>,
    pub client: Vec<Msg>,
}

/// An app-server request that waits for its response. The `Raw` is the id of
/// the ACP request behind it.
enum Call {
    Initialize(Raw),
    Start(Raw),
    Resume(Raw),
    Turn { thread: String },
    Interrupt,
}

struct Turn {
    /// The turn/start call, which tells this turn from a later one.
    call: u64,
    prompt: Raw,
    /// Empty until codex names the turn.
    id: String,
    cancel: bool,
    /// Streamed text per agent message. None once the item has completed.
    messages: HashMap<String, Option<String>>,
}

impl Turn {
    /// Codex may deliver some or all of a message only at item/completed.
    /// ACP chunks are append-only. Add only a verified continuation.
    fn message_chunk<'a>(&mut self, params: &'a Value, done: bool) -> Option<&'a str> {
        let (item, body) = if done {
            (text(params, "/item/id"), text(params, "/item/text"))
        } else {
            (text(params, "/itemId"), text(params, "/delta"))
        };
        if item.is_empty() || (!self.id.is_empty() && self.id != text(params, "/turnId")) {
            return None;
        }
        let prefix = self
            .messages
            .entry(item.into())
            .or_insert_with(|| Some(String::new()));
        if done {
            return body.strip_prefix(&prefix.take()?);
        }
        let prefix = prefix.as_mut()?;
        if prefix.len() < crate::jsonrpc::MAX_MESSAGE_BYTES {
            prefix.push_str(body);
        }
        Some(body)
    }
}

/// A question of codex that waits for the user.
enum Ask {
    /// A tool of the `remote` MCP server.
    Tool {
        request: Raw,
        tool: (String, String),
    },
    /// A command or a file change.
    Harness { request: Raw },
}

pub struct CodexBridge {
    version: String,
    next: u64,
    calls: HashMap<u64, Call>,
    /// Running turns by thread.
    turns: HashMap<String, Turn>,
    asks: HashMap<String, Ask>,
    /// Thread and tool pairs the user always allows.
    always: HashSet<(String, String)>,
}

/// The string at a JSON pointer, or an empty one.
fn text<'a>(value: &'a Value, pointer: &str) -> &'a str {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn params(msg: &Msg) -> Value {
    decode(msg.params.as_deref()).unwrap_or_default()
}

impl Out {
    fn reply(&mut self, id: Raw, result: Value) {
        self.client.push(Msg::answer(id, Ok(raw(&result))));
    }

    fn fail(&mut self, id: Raw, error: RpcError) {
        self.client.push(Msg::answer(id, Err(error)));
    }

    fn update(&mut self, thread: &str, update: Value) {
        let params = json!({ "sessionId": thread, "update": update });
        self.client
            .push(Msg::notification("session/update", raw(&params)));
    }

    fn answer_codex(&mut self, id: Raw, result: Value) {
        self.agent.push(Msg::answer(id, Ok(raw(&result))));
    }
}

impl CodexBridge {
    pub fn new(version: &str) -> Self {
        Self {
            version: version.into(),
            next: 0,
            calls: HashMap::new(),
            turns: HashMap::new(),
            asks: HashMap::new(),
            always: HashSet::new(),
        }
    }

    fn call(&mut self, out: &mut Out, method: &str, params: Value, call: Call) -> u64 {
        self.next += 1;
        self.calls.insert(self.next, call);
        out.agent
            .push(Msg::request(raw(&self.next), method, raw(&params)));
        self.next
    }

    /// Handles one ACP message.
    pub fn from_client(&mut self, msg: Msg) -> Out {
        let mut out = Out::default();
        let p = params(&msg);
        let Some(id) = msg.id.clone() else {
            if msg.method == "session/cancel" {
                self.cancel(text(&p, "/sessionId"), &mut out);
            }
            return out;
        };
        let session = text(&p, "/sessionId").to_string();
        match msg.method.as_str() {
            "" => {
                if let Some(ask) = self.asks.remove(&id_key(&id)) {
                    self.answered(ask, msg, &mut out);
                }
            }
            "initialize" => {
                let params = json!({
                    "clientInfo": { "name": "sub2agent", "title": "sub2agent", "version": self.version },
                    "capabilities": { "experimentalApi": false },
                });
                self.call(&mut out, "initialize", params, Call::Initialize(id));
            }
            "session/new" => match thread_folder(&p) {
                Ok(params) => {
                    self.call(&mut out, "thread/start", params, Call::Start(id));
                }
                Err(error) => out.fail(id, error),
            },
            "session/load" | "session/resume" => match thread_folder(&p) {
                _ if session.is_empty() => {
                    out.fail(id, RpcError::new(INVALID_PARAMS, "sessionId is required"));
                }
                Ok(mut params) => {
                    params["threadId"] = session.into();
                    self.call(&mut out, "thread/resume", params, Call::Resume(id));
                }
                Err(error) => out.fail(id, error),
            },
            "session/prompt" => {
                let input = codex_input(p.get("prompt").and_then(Value::as_array));
                if input.is_empty() {
                    out.fail(id, RpcError::new(INVALID_PARAMS, "prompt has no text"));
                } else if self.turns.contains_key(&session) {
                    let why = "a prompt is already running in this session";
                    out.fail(id, RpcError::new(INVALID_REQUEST, why));
                } else {
                    let params = json!({ "threadId": session, "input": input });
                    let thread = session.clone();
                    let call = self.call(&mut out, "turn/start", params, Call::Turn { thread });
                    let turn = Turn {
                        call,
                        prompt: id,
                        id: String::new(),
                        cancel: false,
                        messages: HashMap::new(),
                    };
                    self.turns.insert(session, turn);
                }
            }
            "session/close" => out.reply(id, json!({})),
            method => {
                let why = format!("codex over ACP: {method} is not supported");
                out.fail(id, RpcError::new(METHOD_NOT_FOUND, why));
            }
        }
        out
    }

    /// Interrupts the running turn, or marks it until codex has named it.
    fn cancel(&mut self, thread: &str, out: &mut Out) {
        let Some(turn) = self.turns.get_mut(thread) else {
            return;
        };
        turn.cancel = true;
        if !turn.id.is_empty() {
            let params = json!({ "threadId": thread, "turnId": turn.id });
            self.call(out, "turn/interrupt", params, Call::Interrupt);
        }
    }

    /// Handles one line from app-server.
    pub fn from_agent(&mut self, line: &[u8]) -> Result<Out, String> {
        let mut out = Out::default();
        let msg = parse(line)?;
        let Some(id) = msg.id.clone() else {
            self.notification(&msg, &mut out);
            return Ok(out);
        };
        if msg.method.is_empty() {
            let call = id.get().parse().ok().and_then(|n: u64| {
                let call = self.calls.remove(&n)?;
                Some((n, call))
            });
            if let Some((n, call)) = call {
                self.response(n, call, msg, &mut out);
            }
        } else if !self.ask_tool(&id, &msg, &mut out) && !self.ask_harness(&id, &msg, &mut out) {
            out.agent.push(refusal(id, &msg.method));
        }
        Ok(out)
    }

    fn response(&mut self, n: u64, call: Call, msg: Msg, out: &mut Out) {
        let outcome = msg.outcome();
        let result = |r: &Raw| decode::<Value>(Some(r)).unwrap_or_default();
        match (call, outcome) {
            (Call::Interrupt, _) => {}
            (Call::Turn { thread }, outcome) => {
                let this = self.turns.get_mut(&thread).filter(|t| t.call == n);
                let Some(turn) = this else {
                    return; // it has ended already
                };
                match outcome {
                    Ok(r) => {
                        turn.id = text(&result(&r), "/turn/id").into();
                        if turn.cancel {
                            self.cancel(&thread, out);
                        }
                    }
                    Err(error) => {
                        if let Some(turn) = self.turns.remove(&thread) {
                            out.fail(turn.prompt, error);
                        }
                    }
                }
            }
            (Call::Initialize(id) | Call::Start(id) | Call::Resume(id), Err(error)) => {
                out.fail(id, error);
            }
            (Call::Initialize(id), Ok(_)) => {
                out.agent
                    .push(Msg::notification("initialized", raw(&json!({}))));
                let caps = json!({
                    "loadSession": true,
                    "promptCapabilities": { "image": true, "audio": false, "embeddedContext": true },
                });
                out.reply(
                    id,
                    json!({
                        "protocolVersion": 1,
                        "agentCapabilities": caps,
                        "agentInfo": { "name": "codex (sub2agent)", "version": self.version },
                        "authMethods": [],
                    }),
                );
            }
            (Call::Start(id), Ok(r)) => match text(&result(&r), "/thread/id") {
                "" => {
                    let why = "codex: thread/start returned no thread";
                    out.fail(id, RpcError::new(INTERNAL, why));
                }
                thread => out.reply(id, json!({ "sessionId": thread })),
            },
            (Call::Resume(id), Ok(_)) => out.reply(id, json!({})),
        }
    }

    /// Puts codex's approval of a `remote` MCP tool to the user. False for
    /// any other request.
    fn ask_tool(&mut self, request: &Raw, msg: &Msg, out: &mut Out) -> bool {
        let p = params(msg);
        let (thread, name) = (text(&p, "/threadId"), text(&p, "/_meta/tool_name"));
        if msg.method != "mcpServer/elicitation/request"
            || text(&p, "/serverName") != "remote"
            || text(&p, "/_meta/codex_approval_kind") != "mcp_tool_call"
            || name.is_empty()
            || thread.is_empty()
        {
            return false;
        }
        let tool = (thread.to_string(), name.to_string());
        if self.always.contains(&tool) {
            out.answer_codex(request.clone(), elicited("accept"));
            return true;
        }
        let input = p.pointer("/_meta/tool_params").filter(|v| !v.is_null());
        let call = json!({
            "title": format!("Run {name} on your machine"),
            "kind": tool_kind(name),
            "rawInput": input.cloned().unwrap_or_else(|| json!({})),
        });
        let always = format!("Always allow {name} in this session");
        let ask = Ask::Tool {
            request: request.clone(),
            tool,
        };
        self.ask(thread, call, &always, ask, out);
        true
    }

    /// Puts codex's own question about a command or a file change to the
    /// user: the harness decides when to ask, sub only carries it.
    fn ask_harness(&mut self, request: &Raw, msg: &Msg, out: &mut Out) -> bool {
        let p = params(msg);
        let (thread, item) = (text(&p, "/threadId"), text(&p, "/itemId"));
        if thread.is_empty() || item.is_empty() {
            return false;
        }
        let command = text(&p, "/command");
        let (title, kind, fields): (String, _, &[&str]) = match msg.method.as_str() {
            "item/commandExecution/requestApproval" => {
                let title = match command {
                    "" => "Run a command".into(),
                    command => format!("Run {command}"),
                };
                (title, "execute", &["command", "cwd", "reason"])
            }
            "item/fileChange/requestApproval" => (
                "Apply file changes".into(),
                "edit",
                &["grantRoot", "reason"],
            ),
            _ => return false,
        };
        let input: serde_json::Map<_, _> = fields
            .iter()
            .filter_map(|f| {
                let value = p.get(f)?.as_str().filter(|v| !v.is_empty())?;
                Some((f.to_string(), value.into()))
            })
            .collect();
        let call = json!({ "toolCallId": item, "title": title, "kind": kind, "rawInput": input });
        let ask = Ask::Harness {
            request: request.clone(),
        };
        self.ask(thread, call, "Allow for this session", ask, out);
        true
    }

    fn ask(&mut self, thread: &str, mut call: Value, always: &str, ask: Ask, out: &mut Out) {
        self.next += 1;
        let id = format!("codex-approval-{}", self.next);
        if call.get("toolCallId").is_none() {
            call["toolCallId"] = id.clone().into();
        }
        call["status"] = "pending".into();
        let params = json!({
            "sessionId": thread,
            "toolCall": call,
            "options": [
                { "optionId": "allow_once", "name": "Allow once", "kind": "allow_once" },
                { "optionId": "allow_always", "name": always, "kind": "allow_always" },
                { "optionId": "reject", "name": "Reject", "kind": "reject_once" },
            ],
        });
        let id = raw(&id);
        self.asks.insert(id_key(&id), ask);
        out.client
            .push(Msg::request(id, "session/request_permission", raw(&params)));
    }

    /// Gives codex the user's choice. Anything but a clear yes is a no.
    fn answered(&mut self, ask: Ask, msg: Msg, out: &mut Out) {
        let result: Value = msg
            .outcome()
            .ok()
            .and_then(|r| decode(Some(&r)))
            .unwrap_or_default();
        let choice = match text(&result, "/outcome/outcome") {
            "selected" => text(&result, "/outcome/optionId"),
            _ => "",
        };
        match ask {
            Ask::Tool { request, tool } => {
                if choice == "allow_always" {
                    self.always.insert(tool);
                }
                let action = match choice {
                    "allow_once" | "allow_always" => "accept",
                    _ => "decline",
                };
                out.answer_codex(request, elicited(action));
            }
            Ask::Harness { request } => {
                let decision = match choice {
                    "allow_once" => "accept",
                    "allow_always" => "acceptForSession",
                    _ => "decline",
                };
                out.answer_codex(request, json!({ "decision": decision }));
            }
        }
    }

    fn notification(&mut self, msg: &Msg, out: &mut Out) {
        let p = params(msg);
        let thread = text(&p, "/threadId");
        if thread.is_empty() {
            return;
        }
        let chunk = |kind: &str, body: &str| {
            let content = json!({ "type": "text", "text": body });
            json!({ "sessionUpdate": kind, "content": content })
        };
        let completed_message =
            msg.method == "item/completed" && text(&p, "/item/type") == "agentMessage";
        if completed_message || msg.method == "item/agentMessage/delta" {
            if let Some(body) = self
                .turns
                .get_mut(thread)
                .and_then(|turn| turn.message_chunk(&p, completed_message))
                .filter(|s| !s.is_empty())
            {
                out.update(thread, chunk("agent_message_chunk", body));
            }
            return;
        }
        match msg.method.as_str() {
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                out.update(thread, chunk("agent_thought_chunk", text(&p, "/delta")));
            }
            "item/started" | "item/completed" => {
                let done = msg.method == "item/completed";
                if let Some(update) = p.get("item").and_then(|i| tool_update(i, done)) {
                    out.update(thread, update);
                }
            }
            "turn/plan/updated" => {
                let steps = p.get("plan").and_then(Value::as_array);
                let entries: Vec<_> = steps.into_iter().flatten().map(plan_entry).collect();
                out.update(
                    thread,
                    json!({ "sessionUpdate": "plan", "entries": entries }),
                );
            }
            "turn/completed" => {
                let turn = text(&p, "/turn/id");
                if self
                    .turns
                    .get(thread)
                    .is_none_or(|t| !t.id.is_empty() && t.id != turn)
                {
                    return;
                }
                let Some(ended) = self.turns.remove(thread) else {
                    return;
                };
                match text(&p, "/turn/status") {
                    "interrupted" => out.reply(ended.prompt, json!({ "stopReason": "cancelled" })),
                    "failed" => {
                        let why = match text(&p, "/turn/error/message") {
                            "" => "codex turn failed",
                            why => why,
                        };
                        out.fail(ended.prompt, RpcError::new(INTERNAL, why));
                    }
                    _ => out.reply(ended.prompt, json!({ "stopReason": "end_turn" })),
                }
            }
            _ => {}
        }
    }
}

/// app-server leaves out the `jsonrpc` member that ACP requires; everything
/// else is checked as usual.
fn parse(line: &[u8]) -> Result<Msg, String> {
    let mut object: crate::jsonrpc::Object =
        serde_json::from_slice(line).map_err(|e| e.to_string())?;
    object
        .entry("jsonrpc".into())
        .or_insert_with(|| raw(&"2.0"));
    Msg::parse(&crate::jsonrpc::encode(&object))
}

/// The folder of a thread. The sandbox stays the one the user set for codex.
fn thread_folder(p: &Value) -> Result<Value, RpcError> {
    let cwd = text(p, "/cwd");
    if Path::new(cwd).is_absolute() {
        Ok(json!({ "cwd": cwd }))
    } else {
        Err(RpcError::new(
            INVALID_PARAMS,
            "cwd must be an absolute path",
        ))
    }
}

fn elicited(action: &str) -> Value {
    json!({ "action": action, "content": null })
}

/// Turns down what is never offered to codex.
fn refusal(id: Raw, method: &str) -> Msg {
    let result = match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            json!({ "decision": "decline" })
        }
        "applyPatchApproval" | "execCommandApproval" => json!({ "decision": "denied" }),
        "mcpServer/elicitation/request" => elicited("decline"),
        _ => {
            let why = format!("sub2agent: {method} is not available");
            return Msg::answer(id, Err(RpcError::new(METHOD_NOT_FOUND, why)));
        }
    };
    Msg::answer(id, Ok(raw(&result)))
}

/// ACP content blocks as app-server input: all text as one item, then images.
fn codex_input(blocks: Option<&Vec<Value>>) -> Vec<Value> {
    let mut words = String::new();
    let mut images = Vec::new();
    for block in blocks.into_iter().flatten() {
        match text(block, "/type") {
            "text" => words.push_str(text(block, "/text")),
            "resource_link" => words.push_str(&format!("\n@{}\n", text(block, "/uri"))),
            "resource" => {
                let uri = text(block, "/resource/uri");
                match text(block, "/resource/text") {
                    "" => words.push_str(&format!("\n@{uri}\n")),
                    body => {
                        words.push_str(&format!("\n<context uri={uri:?}>\n{body}\n</context>\n"))
                    }
                }
            }
            "image" => {
                let (mime, data) = (text(block, "/mimeType"), text(block, "/data"));
                if mime.starts_with("image/") && !data.is_empty() {
                    let url = format!("data:{mime};base64,{data}");
                    images.push(json!({ "type": "image", "url": url }));
                }
            }
            _ => {}
        }
    }
    let words = (!words.trim().is_empty())
        .then(|| json!({ "type": "text", "text": words, "text_elements": [] }));
    words.into_iter().chain(images).collect()
}

fn plan_entry(step: &Value) -> Value {
    let status = match text(step, "/status") {
        "inProgress" | "in_progress" => "in_progress",
        "completed" => "completed",
        _ => "pending",
    };
    json!({ "content": text(step, "/step"), "priority": "medium", "status": status })
}

/// A tool-like thread item as an ACP tool call.
fn tool_update(item: &Value, done: bool) -> Option<Value> {
    let id = text(item, "/id");
    if id.is_empty() {
        return None;
    }
    let given = |name: &str| item.get(name).filter(|v| !v.is_null());
    let command = text(item, "/command");
    let query = text(item, "/query");
    let (title, kind, input) = match text(item, "/type") {
        "mcpToolCall" | "dynamicToolCall" => {
            let tool = text(item, "/tool");
            let title = match text(item, "/server") {
                "" | "remote" => tool.to_string(),
                server => format!("{server}/{tool}"),
            };
            (title, tool_kind(tool), given("arguments").cloned())
        }
        "webSearch" => {
            let input = json!({ "query": query });
            (format!("Web search: {query}"), "fetch", Some(input))
        }
        "commandExecution" => {
            let input = json!({ "command": command });
            (command.to_string(), "execute", Some(input))
        }
        "fileChange" => ("Edit files".to_string(), "edit", None),
        _ => return None,
    };
    if !done {
        let mut update = json!({
            "sessionUpdate": "tool_call", "toolCallId": id,
            "title": title, "kind": kind, "status": "in_progress",
        });
        if let Some(input) = input {
            update["rawInput"] = input;
        }
        return Some(update);
    }
    let error = given("error");
    let failed = matches!(text(item, "/status"), "failed" | "declined") || error.is_some();
    let status = if failed { "failed" } else { "completed" };
    let mut update =
        json!({ "sessionUpdate": "tool_call_update", "toolCallId": id, "status": status });
    if let Some(output) = given("result").or(error) {
        update["rawOutput"] = output.clone();
    }
    Some(update)
}

fn tool_kind(name: &str) -> &'static str {
    let name = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    if has(&["read"]) || name == "bashoutput" {
        "read"
    } else if has(&["edit", "write", "patch"]) {
        "edit"
    } else if has(&["exec"]) || name == "bash" || name == "powershell" {
        "execute"
    } else if has(&["grep", "glob", "list", "search"]) {
        "search"
    } else if has(&["fetch"]) {
        "fetch"
    } else {
        "other"
    }
}

#[cfg(test)]
#[path = "codex_tests.rs"]
mod tests;
