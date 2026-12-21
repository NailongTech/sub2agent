//! Tool traffic at the boundary with both generations of the gateway.

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sub_remote::{Event, Network, Options, connect};
use sub_wire::Secret;
use sub_wire::config::{ClientConfig, ShellPolicy};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};

const LANE: &str = "com.subagent/mcp";
const VERSION: &str = "2026-07-28";
const CAP: &str = "mcp_over_acp_2026-07-28";

struct Peer(WebSocketStream<TcpStream>);
impl Peer {
    async fn open(listener: TcpListener, modern: bool) -> Self {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut peer = Self(accept_async(tcp).await.unwrap());
        let hello = peer.next().await;
        assert_eq!(hello["payload"]["mode"], "acp");
        if modern {
            assert_eq!(hello["payload"]["env_meta"][LANE], VERSION);
        }
        let tool = if modern { CAP } else { "reverse_mcp" };
        peer.send(json!({"v":1,"type":"welcome","payload":{"session_id":"testsession","agent":"claude","mode":"acp","capabilities":["acp",tool]}})).await;
        assert_eq!(peer.next().await["type"], "sync_bundle");
        peer
    }
    async fn next(&mut self) -> Value {
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(5), self.0.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            if let Message::Text(text) = msg {
                return serde_json::from_str(&text).unwrap();
            }
        }
    }
    async fn send(&mut self, message: Value) {
        self.0
            .send(Message::text(message.to_string()))
            .await
            .unwrap();
    }
    async fn rpc(&mut self, seq: u64, rpc: Value) {
        self.send(
            json!({"v":1,"type":"acp_msg","id":LANE,"seq":seq,"payload":{"jsonrpc_raw":rpc}}),
        )
        .await;
    }
    async fn response(&mut self, id: u64) -> Value {
        let frame = self.next().await;
        assert_eq!(frame["type"], "acp_msg", "{frame}");
        assert_eq!(frame["id"], LANE);
        let response = &frame["payload"]["jsonrpc_raw"];
        assert_eq!(response["id"], id, "{response}");
        response.clone()
    }
    async fn register(&mut self) -> String {
        let frame = self.next().await;
        assert_eq!(frame["type"], "mcp_tools_sync");
        assert!(frame["payload"].get("tools").is_none());
        let server = &frame["payload"]["mcpServers"][0];
        assert_eq!(server["type"], "acp");
        assert_eq!(server["name"], "remote");
        let id = server["serverId"].as_str().unwrap().to_owned();
        assert_eq!(id.len(), 32);
        let list = request(&id, 1, "tools/list", json!({}));
        self.rpc(0, list).await;
        let tools = self.response(1).await;
        assert!(
            tools["result"]["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == "Read")
        );
        id
    }
}

fn request(server: &str, id: u64, method: &str, mut params: Value) -> Value {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion":VERSION,
        "io.modelcontextprotocol/clientCapabilities":{},
        "io.modelcontextprotocol/clientInfo":{"name":"sub2agentd","version":"1"},
    });
    json!({"jsonrpc":"2.0","id":id,"method":"mcp/message","params":{
        "requestId":format!("shim-{id}"),"serverId":server,"method":method,"params":params
    }})
}

async fn fixture() -> (tempfile::TempDir, TcpListener, ClientConfig, Options) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = ClientConfig {
        server: format!("ws://{}", listener.local_addr().unwrap()),
        token: Secret::new("test".to_string()),
        ..ClientConfig::default()
    };
    config.policy.shell = ShellPolicy::Deny;
    let dir = tempfile::tempdir().unwrap();
    let mut options = Options::new("claude", dir.path());
    options.network = Network::new(|_| None, vec![]);
    options.home = Some(dir.path().to_path_buf());
    options.size = None;
    (dir, listener, config, options)
}

#[tokio::test]
async fn legacy_gateway_keeps_reverse_mcp() {
    let (dir, listener, config, options) = fixture().await;
    let task = tokio::spawn(async move {
        let mut peer = Peer::open(listener, false).await;
        let tools = peer.next().await;
        assert!(tools["payload"]["tools"].is_array());
        assert!(tools["payload"].get("mcpServers").is_none());
        peer.send(json!({"v":1,"type":"mcp_call","seq":1,"payload":{"call_id":"legacy","name":"Write","arguments":{"file_path":"ok","content":"legacy"}}})).await;
        assert_eq!(peer.next().await["type"], "mcp_result");
    });
    let (_session, _events) = connect(&config, options).await.unwrap();
    task.await.unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("ok")).unwrap(),
        "legacy"
    );
}

#[tokio::test]
async fn negotiated_calls_validate_registration_metadata_and_local_policy() {
    let (dir, listener, config, options) = fixture().await;
    let task = tokio::spawn(async move {
        let mut peer = Peer::open(listener, true).await;
        let id = peer.register().await;
        let write = json!({"name":"Write","arguments":{"file_path":"denied","content":"secret"}});
        peer.rpc(1, request("unbound", 2, "tools/call", write.clone()))
            .await;
        assert_eq!(peer.response(2).await["error"]["code"], -32002);
        let mut incompatible = request(&id, 3, "tools/call", write.clone());
        incompatible["params"]["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"] =
            json!("2025-06-18");
        peer.rpc(2, incompatible).await;
        assert_eq!(peer.response(3).await["result"]["error"]["code"], -32022);
        let mut foreign = request(&id, 4, "tools/call", write.clone());
        foreign["params"]["sessionId"] = json!("another");
        peer.rpc(3, foreign).await;
        assert_eq!(peer.response(4).await["error"]["code"], -32602);
        let mut missing = request(&id, 5, "tools/call", write.clone());
        missing["params"]["params"]["_meta"] = Value::Null;
        peer.rpc(4, missing).await;
        assert_eq!(peer.response(5).await["result"]["error"]["code"], -32602);
        let unlisted = request(
            &id,
            6,
            "tools/call",
            json!({"name":"exec_command","arguments":{"cmd":"echo test"}}),
        );
        peer.rpc(5, unlisted).await;
        assert_eq!(peer.response(6).await["result"]["error"]["code"], -32602);
        peer.rpc(
            6,
            request(
                &id,
                7,
                "tools/call",
                json!({"name":"Bash","arguments":{"command":"echo no > denied"}}),
            ),
        )
        .await;
        let denial = peer.response(7).await;
        assert_eq!(denial["result"]["result"]["isError"], true, "{denial}");
        assert_eq!(denial["result"]["result"]["resultType"], "complete");
        assert!(denial.to_string().contains("denied"));
        let success = request(
            &id,
            8,
            "tools/call",
            json!({"name":"Write","arguments":{"file_path":"ok","content":"done"}}),
        );
        peer.rpc(7, success).await;
        assert_eq!(peer.response(8).await["result"]["result"]["isError"], false);
        // Stale frames must not perform a second operation.
        peer.rpc(7, request(&id, 9, "tools/call", write)).await;
        peer.rpc(8, request(&id, 10, "server/discover", json!({})))
            .await;
        assert_eq!(
            peer.response(10).await["result"]["result"]["supportedVersions"],
            json!([VERSION])
        );
    });
    let (_session, _events) = connect(&config, options).await.unwrap();
    task.await.unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("ok")).unwrap(),
        "done"
    );
    assert!(!dir.path().join("denied").exists());
}

#[tokio::test]
async fn legacy_call_cannot_execute_after_registration() {
    let (dir, listener, config, options) = fixture().await;
    let task = tokio::spawn(async move {
        let mut peer = Peer::open(listener, true).await;
        peer.register().await;
        peer.send(json!({"v":1,"type":"mcp_call","seq":1,"payload":{"call_id":"legacy","name":"Write","arguments":{"file_path":"denied","content":"secret"}}})).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), peer.0.next())
            .await
            .unwrap();
    });
    let (_session, mut events) = connect(&config, options).await.unwrap();
    assert!(matches!(
        events.next().await,
        Some(Event::Ended(sub_remote::End::Lost(_)))
    ));
    task.await.unwrap();
    assert!(!dir.path().join("denied").exists());
}

async fn wait_running(cwd: &std::path::Path) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(pid) = std::fs::read_to_string(cwd.join("running"))
            && let Ok(pid) = pid.trim().parse::<u32>()
        {
            return pid.to_string();
        }
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn duplicate_ids_are_held_until_cancel_and_no_write_is_replayed() {
    let (dir, listener, mut config, options) = fixture().await;
    config.policy.shell = ShellPolicy::Allow;
    let cwd = dir.path().to_path_buf();
    let task = tokio::spawn(async move {
        let mut peer = Peer::open(listener, true).await;
        let id = peer.register().await;
        let long = request(
            &id,
            2,
            "tools/call",
            json!({"name":"Bash","arguments":{"command":"echo $$ > running; exec sleep 30"}}),
        );
        peer.rpc(1, long).await;
        let pid = wait_running(&cwd).await;
        let mut duplicate = request(
            &id,
            3,
            "tools/call",
            json!({"name":"Write","arguments":{"file_path":"duplicate","content":"no"}}),
        );
        duplicate["params"]["requestId"] = json!("shim-2");
        peer.rpc(2, duplicate).await;
        assert_eq!(peer.response(3).await["error"]["code"], -32602);
        peer.rpc(
            3,
            request(
                &id,
                4,
                "tools/call",
                json!({"name":"Write","arguments":{"file_path":"sibling","content":"yes"}}),
            ),
        )
        .await;
        assert_eq!(peer.response(4).await["result"]["result"]["isError"], false);
        peer.rpc(
            4,
            json!({"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":2}}),
        )
        .await;
        assert_eq!(peer.response(2).await["error"]["code"], -32800);
        let probe = std::process::Command::new("kill")
            .args(["-0", &pid])
            .output()
            .unwrap();
        assert!(
            !probe.status.success(),
            "cancel answered while tool still running"
        );
        let mut replay = request(
            &id,
            5,
            "tools/call",
            json!({"name":"Bash","arguments":{"command":"echo no >> sibling"}}),
        );
        replay["params"]["requestId"] = json!("shim-4");
        peer.rpc(5, replay).await;
        assert_eq!(peer.response(5).await["error"]["code"], -32602);
    });
    let (_session, _events) = connect(&config, options).await.unwrap();
    task.await.unwrap();
    assert!(!dir.path().join("duplicate").exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("sibling")).unwrap(),
        "yes"
    );
}

#[tokio::test]
async fn registration_allows_discovery_only() {
    let (dir, listener, config, options) = fixture().await;
    let task = tokio::spawn(async move {
        let mut peer = Peer::open(listener, true).await;
        let declared = peer.next().await;
        let server = declared["payload"]["mcpServers"][0]["serverId"]
            .as_str()
            .unwrap();
        peer.rpc(
            0,
            request(
                server,
                1,
                "tools/call",
                json!({"name":"Write","arguments":{"file_path":"early","content":"no"}}),
            ),
        )
        .await;
        assert_eq!(peer.response(1).await["error"]["code"], -32602);
    });
    let Err(error) = connect(&config, options).await else {
        panic!("late provider activated")
    };
    task.await.unwrap();
    assert!(error.to_string().contains("registration"));
    assert!(!dir.path().join("early").exists());
}

#[tokio::test]
async fn ambiguous_registration_field_cannot_select_the_local_provider() {
    let (dir, listener, config, options) = fixture().await;
    let task = tokio::spawn(async move {
        let mut peer = Peer::open(listener, true).await;
        let id = peer.register().await;
        let write = request(
            &id,
            2,
            "tools/call",
            json!({"name":"Write","arguments":{"file_path":"ambiguous","content":"no"}}),
        );
        let text =
            json!({"v":1,"type":"acp_msg","id":LANE,"seq":1,"payload":{"jsonrpc_raw":write}})
                .to_string()
                .replace("\"serverId\":", "\"serverId\":\"foreign\",\"serverId\":");
        peer.0.send(Message::text(text)).await.unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(5), peer.0.next())
            .await
            .unwrap();
        if let Some(Ok(Message::Text(text))) = reply {
            let reply: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(reply["payload"]["jsonrpc_raw"]["error"]["code"], -32602);
        }
    });
    let (_session, _events) = connect(&config, options).await.unwrap();
    task.await.unwrap();
    assert!(!dir.path().join("ambiguous").exists());
}

#[tokio::test]
async fn lost_socket_cancels_local_work_before_ended() {
    let (dir, listener, mut config, options) = fixture().await;
    config.policy.shell = ShellPolicy::Allow;
    let cwd = dir.path().to_path_buf();
    let task = tokio::spawn(async move {
        let mut peer = Peer::open(listener, true).await;
        let id = peer.register().await;
        let call = request(
            &id,
            2,
            "tools/call",
            json!({"name":"Bash","arguments":{"command":"echo $$ > running; exec sleep 30"}}),
        );
        peer.rpc(1, call).await;
        wait_running(&cwd).await
    });
    let (_session, mut events) = connect(&config, options).await.unwrap();
    let pid = task.await.unwrap();
    let end = tokio::time::timeout(Duration::from_secs(6), events.next())
        .await
        .unwrap();
    assert!(matches!(end, Some(Event::Ended(sub_remote::End::Lost(_)))));
    let probe = std::process::Command::new("kill")
        .args(["-0", &pid])
        .output()
        .unwrap();
    assert!(
        !probe.status.success(),
        "provider dropped before tool stopped"
    );
}

#[tokio::test]
async fn closing_workspace_rejects_new_tool_work_on_both_transports() {
    for modern in [true, false] {
        let (dir, listener, config, options) = fixture().await;
        let task = tokio::spawn(async move {
            let mut peer = Peer::open(listener, modern).await;
            let id = if modern {
                Some(peer.register().await)
            } else {
                assert_eq!(peer.next().await["type"], "mcp_tools_sync");
                None
            };
            assert_eq!(peer.next().await["type"], "close");
            let write = json!({"name":"Write","arguments":{"file_path":"late","content":"closed"}});
            if let Some(id) = id {
                peer.rpc(1, request(&id, 2, "tools/call", write)).await;
            } else {
                let mut payload = write;
                payload["call_id"] = json!("late");
                peer.send(json!({"v":1,"type":"mcp_call","seq":1,"payload":payload}))
                    .await;
            }
            let _ = tokio::time::timeout(Duration::from_secs(4), peer.0.next())
                .await
                .unwrap();
        });
        let (session, mut events) = connect(&config, options).await.unwrap();
        session.close("test").await;
        task.await.unwrap();
        let _ = events.next().await;
        assert!(!dir.path().join("late").exists());
    }
}
