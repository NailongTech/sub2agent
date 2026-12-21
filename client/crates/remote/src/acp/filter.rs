//! The client's own rules for ACP, as Go's `internal/acp/filter.go`: the
//! editor's file system and terminal are switched off before anything leaves
//! the machine, and the remote agent may only send what an editor needs.

use serde_json::Value;
use sub_wire::acp::DisplayCaps;
use sub_wire::json::{self as gojson, RawJson};

use super::rpc::{self, METHOD_NOT_FOUND, Msg};

/// The agent requests an editor gets to see.
const AGENT_REQUESTS: [&str; 2] = ["session/request_permission", "elicitation/create"];
const AGENT_NOTIFICATIONS: [&str; 2] = ["session/update", "elicitation/complete"];

/// Pass only display capabilities. Direct stdio can route both the form
/// and URL flows (unlike a shared session, which handles forms only).
pub fn locked_capabilities(raw: Option<&RawJson>) -> Value {
    let caps = raw.and_then(|r| r.decode().ok()).unwrap_or_default();
    DisplayCaps::read(&caps).locked()
}

/// Rewrites an editor's `initialize` request; any other message passes as
/// it is.
pub fn lock_initialize(raw: &[u8]) -> Vec<u8> {
    let Ok(mut m) = Msg::parse(raw) else {
        return raw.to_vec();
    };
    if m.method != "initialize" || !m.is_request() {
        return raw.to_vec();
    }
    let Ok(mut params) = rpc::object(&m.params) else {
        return raw.to_vec();
    };
    let caps = locked_capabilities(params.get("clientCapabilities"));
    params.insert("clientCapabilities".into(), rpc::raw(&caps));
    m.params = rpc::Field(Some(rpc::raw(&params)));
    m.encode()
}

/// Applies the client's allowlist to a message from the remote agent,
/// whatever the server did. `forward` goes to the editor; `reply` is the
/// refusal sent back to the agent.
pub fn filter_agent(raw: &[u8]) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    let Ok(m) = Msg::parse(raw) else {
        return (None, None);
    };
    if m.is_response() {
        return (Some(raw.to_vec()), None);
    }
    if m.is_notification() {
        if AGENT_NOTIFICATIONS.contains(&m.method.as_str()) {
            return (Some(raw.to_vec()), None);
        }
        return (None, None);
    }
    if AGENT_REQUESTS.contains(&m.method.as_str()) {
        return (Some(raw.to_vec()), None);
    }
    let what = if m.method.starts_with("fs/") || m.method.starts_with("terminal/") {
        format!(
            "{} (files and commands run through the sub2agent tools)",
            m.method
        )
    } else {
        format!("method {}", m.method)
    };
    let reply = rpc::error_response(
        m.id.0.as_ref(),
        METHOD_NOT_FOUND,
        &format!("sub2agent: {what} is not available"),
    );
    (None, Some(reply))
}

/// Reads `initialize` params for `clientCapabilities.auth.terminal`.
pub fn wants_terminal_auth(params: &rpc::Field) -> bool {
    #[derive(serde::Deserialize, Default)]
    #[serde(default)]
    struct Auth {
        terminal: bool,
    }
    #[derive(serde::Deserialize, Default)]
    #[serde(default)]
    struct Caps {
        auth: Auth,
    }
    #[derive(serde::Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct Params {
        client_capabilities: Caps,
    }
    match params.text() {
        Some(text) => gojson::from_str::<Params>(text)
            .map(|p| p.client_capabilities.auth.terminal)
            .unwrap_or(false),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use serde_json::json;

    fn text(bytes: Option<Vec<u8>>) -> String {
        String::from_utf8(bytes.unwrap()).unwrap()
    }

    /// Go: TestEditorCapabilitiesAreLocked.
    #[test]
    fn editor_capabilities_are_locked() {
        let raw = br#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{"fs":{"readTextFile":true,"writeTextFile":true},"terminal":true,"elicitation":{"form":{},"other":1}},"_meta":{"x":1}}}"#;
        let out: Value = serde_json::from_slice(&lock_initialize(raw)).unwrap();
        assert_eq!(
            out["params"]["clientCapabilities"],
            json!({"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false,"elicitation":{"form":{}}})
        );
        assert_eq!(out["params"]["protocolVersion"], 1);
        // Other messages are left exactly as they were.
        let prompt = br#"{"jsonrpc":"2.0","id":1,"method":"session/prompt","params":{}}"#;
        assert_eq!(lock_initialize(prompt), prompt.to_vec());
    }

    #[test]
    fn only_object_valued_display_capabilities_reach_the_remote_agent() {
        let raw = RawJson::parse(r#"{
            "fs":{"readTextFile":true},"terminal":true,"auth":{"terminal":true},
            "elicitation":{"form":{"_meta":{"private":1}},"url":{},"other":{}},
            "session":{"compaction":{},"notices":{"untrusted":true},"configOptions":{"boolean":{},"write":{}}}
        }"#).unwrap();
        assert_eq!(
            locked_capabilities(Some(&raw)),
            json!({
                "fs":{"readTextFile":false,"writeTextFile":false},"terminal":false,
                "elicitation":{"form":{},"url":{}},
                "session":{"compaction":{},"notices":{},"configOptions":{"boolean":{}}}
            })
        );
        let bad =
            RawJson::parse(r#"{"session":{"notices":true},"elicitation":{"form":true,"url":42}}"#)
                .unwrap();
        assert_eq!(locked_capabilities(Some(&bad)), locked_capabilities(None));
    }

    /// Go: TestAgentCannotUseEditorFilesOrTerminal.
    #[test]
    fn agent_cannot_use_editor_files_or_terminal() {
        for method in ["fs/read_text_file", "terminal/create", "fs/write_text_file"] {
            let raw = format!(r#"{{"jsonrpc":"2.0","id":5,"method":"{method}","params":{{}}}}"#);
            let (forward, reply) = filter_agent(raw.as_bytes());
            assert!(forward.is_none(), "{method} reached the editor");
            let reply = text(reply);
            assert!(reply.contains("-32601"), "{reply}");
            assert!(reply.contains("run through the sub2agent tools"), "{reply}");
        }
        let (forward, reply) = filter_agent(br#"{"jsonrpc":"2.0","id":5,"method":"x/y"}"#);
        assert!(forward.is_none());
        assert!(text(reply).contains("sub2agent: method x/y is not available"));
        // Unknown notifications are dropped silently.
        assert_eq!(
            filter_agent(br#"{"jsonrpc":"2.0","method":"x/y"}"#),
            (None, None)
        );
        // A method that only differs in case is read as Go reads it.
        let sneaky = br#"{"jsonrpc":"2.0","id":1,"method":"session/request_permission","Method":"fs/read_text_file"}"#;
        assert!(filter_agent(sneaky).0.is_none());
        for allowed in [
            r#"{"jsonrpc":"2.0","id":1,"method":"session/request_permission","params":{}}"#,
            r#"{"jsonrpc":"2.0","method":"session/update","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":1,"result":{}}"#,
        ] {
            assert_eq!(text(filter_agent(allowed.as_bytes()).0), allowed);
        }
    }

    #[test]
    fn terminal_auth_is_read_from_initialize() {
        let yes = rpc::Field(Some(
            RawJson::parse(r#"{"clientCapabilities":{"auth":{"terminal":true}}}"#).unwrap(),
        ));
        assert!(wants_terminal_auth(&yes));
        let no = rpc::Field(Some(
            RawJson::parse(r#"{"clientCapabilities":{"auth":{"terminal":"yes"}}}"#).unwrap(),
        ));
        assert!(!wants_terminal_auth(&no));
        assert!(!wants_terminal_auth(&rpc::Field::default()));
    }
}
