//! The typed event stream consumed by the TUI, over a real stdio relay
//! and IPC socket. A joiner receives no response to someone else's prompt,
//! so the status snapshots must say when the shared turn ends.
#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used)]

#[path = "../../host/tests/common/mod.rs"]
mod common;

use acp_client::{AgentCommand, AgentConnection, AgentEvent, ClientOptions, schema as acp};
use common::{Fixture, Running, STEP, fast};
use serde_json::json;
use sub_host::VERSION;

#[tokio::test]
async fn reattached_sdk_client_observes_waiting_then_idle_without_owning_the_prompt() {
    let fixture = Fixture::new();
    let cfg = fixture.mock_config(json!({"turns":[{"match":"", "steps":[
        {"permission":{"tool_call":{"toolCallId":"choice","title":"Edit","kind":"edit"},
         "on":{"reject_once":[{"text":"denied"}]}}}
    ]}]}));
    let _host = Running::start(&fixture.paths, VERSION, cfg, fast());
    let cmd = AgentCommand {
        command: env!("CARGO_BIN_EXE_sub-next").into(),
        args: vec![
            "acp".into(),
            "local:mock".into(),
            "--config".into(),
            fixture.config.display().to_string(),
        ],
        env: vec![
            ("HOME".into(), fixture.dir.path().display().to_string()),
            (
                "XDG_RUNTIME_DIR".into(),
                fixture.dir.path().join("run").display().to_string(),
            ),
        ],
        env_remove: ["SUB2AGENT_SERVER", "SUB2AGENT_TOKEN", "SUB2AGENT_CONFIG"]
            .map(String::from)
            .into(),
        ..AgentCommand::default()
    };
    let options = ClientOptions {
        name: "sub-test".into(),
        title: None,
        version: VERSION.into(),
        terminal_auth: false,
    };
    tokio::time::timeout(STEP, exercise(cmd, options, &fixture))
        .await
        .expect("Host event sequence timed out");
}

async fn exercise(cmd: AgentCommand, options: ClientOptions, fixture: &Fixture) {
    let (a, mut left) = AgentConnection::connect(cmd.clone(), &options)
        .await
        .expect("connect");
    assert!(a.caps().host_stop() && a.caps().host_background());
    let id = a
        .new_session(acp::NewSessionRequest::new(&fixture.ws))
        .await
        .unwrap()
        .session_id;
    a.prompt(acp::PromptRequest::new(id.clone(), vec!["review".into()]))
        .unwrap();
    let mut ask = None;
    let waiting = loop {
        match left.recv().await.expect("waiting") {
            AgentEvent::PermissionRequested { id, .. } => ask = Some(id),
            AgentEvent::HostStatus(st) if st.activity == "waiting" => break st,
            _ => {}
        }
    };
    assert!(waiting.running());
    assert_eq!(waiting.session_id, id);
    let grant = a
        .ext_request(
            "_com.subagent/session/background",
            json!({
                "sessionId": id, "generation": waiting.generation,
                "taskId": waiting.active_task_id,"operationId":"keep"
            }),
        )
        .await
        .expect("continue");
    assert_eq!(grant["disposition"], "background");
    loop {
        if let AgentEvent::PendingRequestResolved { id } = left.recv().await.expect("withdrawn") {
            assert_eq!(Some(id), ask);
            break;
        }
    }
    a.shutdown().await;

    let (b, mut back) = AgentConnection::connect(cmd, &options)
        .await
        .expect("reconnect");
    let listed = b
        .list_sessions(acp::ListSessionsRequest::new())
        .await
        .unwrap();
    let info = listed.sessions[0].meta.as_ref().unwrap();
    let snapshot = &info["com.subagent/status"];
    assert_eq!(snapshot["activity"], "waiting");
    assert_eq!(snapshot["background"], true);
    let mut meta = serde_json::Map::new();
    meta.insert(
        "com.subagent/generation".into(),
        snapshot["generation"].clone(),
    );
    b.load_session(acp::LoadSessionRequest::new(id.clone(), &fixture.ws).meta(meta))
        .unwrap();
    let (mut replayed, mut live, mut loaded, mut denied) = (false, false, false, false);
    loop {
        match back.recv().await.expect("reattached") {
            AgentEvent::SessionUpdate(note) => match note.update {
                acp::SessionUpdate::UserMessageChunk(_) => replayed = true,
                acp::SessionUpdate::AgentMessageChunk(chunk) => {
                    denied = matches!(chunk.content, acp::ContentBlock::Text(text) if text.text == "denied");
                }
                _ => {}
            },
            AgentEvent::HostStatus(st) if st.activity == "waiting" => {
                assert_eq!(st.active_task_id, waiting.active_task_id);
                live = st.background;
            }
            AgentEvent::LoadFinished { result, .. } => {
                result.expect("load");
                assert!(replayed && live);
                loaded = true;
            }
            AgentEvent::PermissionRequested { id, .. } => {
                assert!(loaded);
                let selection = acp::SelectedPermissionOutcome::new("reject_once");
                assert!(
                    b.respond_permission(id, acp::RequestPermissionOutcome::Selected(selection))
                );
            }
            AgentEvent::PromptFinished { .. } => panic!("not this connection's turn"),
            AgentEvent::HostStatus(st) if !st.running() => {
                assert!(loaded && denied && !st.background);
                assert_eq!(st.last_outcome.as_deref(), Some("end_turn"));
                break;
            }
            _ => {}
        }
    }
    b.shutdown().await;
}
