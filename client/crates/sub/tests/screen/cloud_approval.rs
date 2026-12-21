//! Two sandboxed cloud turns share a directory. The only synthetic part
//! is the agent, which uses the server's real stdio MCP shim to write.

use std::process::Command;
use std::sync::atomic::Ordering;

use crate::harness::Setup;
use crate::server::{Agent, Server};

#[allow(dead_code, clippy::unwrap_used)]
#[path = "../native/relay.rs"]
mod relay;

// Deliberately reuse the same request and tool IDs on
// both processes. Only the Host knows which session owns each approval.
const ASK: &str = r#"
import json, subprocess, sys, uuid
sid = str(uuid.uuid4())

def send(o):
    print(json.dumps(dict(o, jsonrpc="2.0")), flush=True)

for line in sys.stdin:
    m = json.loads(line)
    method, mid = m.get("method"), m.get("id")
    if method == "initialize":
        send({"id":mid,"result":{"protocolVersion":1,"agentCapabilities":{}}})
    elif method == "session/new":
        shim = m["params"]["mcpServers"][0]
        run = [shim["command"]] + shim["args"]
        send({"id":mid,"result":{"sessionId":sid}})
    elif method == "session/prompt":
        job = m["params"]["prompt"][0]["text"]
        assert job in ("first","second")
        send({"id":"ask","method":"session/request_permission","params":{
            "sessionId":sid,"toolCall":{"toolCallId":"t","title":"Write "+job+".txt","kind":"edit"},
            "options":[{"optionId":"yes","kind":"allow_once","name":"Allow once"},
                       {"optionId":"no","kind":"reject_once","name":"Deny"}]}})
        reply = json.loads(sys.stdin.readline())
        outcome = reply["result"]["outcome"]["optionId"]
        if outcome == "yes":
            with subprocess.Popen(run, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as p:
                def rpc(i, method, params):
                    print(json.dumps({"jsonrpc":"2.0","id":i,"method":method,"params":params}),
                          file=p.stdin, flush=True)
                    return json.loads(p.stdout.readline())["result"]
                rpc(1, "initialize", {})
                result = rpc(2, "tools/call", {"name":"Write","arguments":{
                    "file_path":job+".txt", "content":job}})
                assert not result.get("isError"),result
        send({"method":"session/update","params":{"sessionId":sid,"update":
            {"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":job+" chose "+outcome}}}})
        send({"id":mid,"result":{"stopReason":"end_turn"}})
"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_cloud_sessions_keep_approval_scope_after_exit_and_reattach() {
    let ready = Command::new("bwrap")
        .args([
            "--unshare-all",
            "--die-with-parent",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/bin",
            "/bin",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "/bin/true",
        ])
        .status();
    if !ready.is_ok_and(|s| s.success()) {
        eprintln!("bwrap unavailable, skipping sandboxed cloud PTY exercise");
        return;
    }
    let agent = Agent {
        name: "claude",
        script: ASK,
        acp: true,
    };
    let Some(server) = Server::start_with_engine(&[agent], "8m", "2s", "bwrap") else {
        return;
    };
    let (relay, ca) = relay::Relay::start_tls(&server.address).await;
    let dir = tempfile::tempdir().expect("home");
    let mut config = server.config();
    let port = relay.address.split(':').nth(1).expect("port");
    config.server = format!("wss://localhost:{port}");
    sub_wire::config::write_client(&dir.path().join("config/config.toml"), &config)
        .expect("config");
    let ca_path = dir.path().join("ca.pem");
    std::fs::write(&ca_path, ca).expect("test CA");
    let start = |dir: tempfile::TempDir| {
        let mut setup = Setup::new(serde_json::Value::Null).args(&["--agent", "claude"]);
        setup.env = vec![
            ("HOME".into(), dir.path().display().to_string()),
            (
                "XDG_RUNTIME_DIR".into(),
                dir.path().join("run").display().to_string(),
            ),
            ("NO_PROXY".into(), "*".into()),
            ("SSL_CERT_FILE".into(), ca_path.display().to_string()),
        ];
        setup.start_bare(dir)
    };
    let mut first = start(dir);
    first.see("claude · cloud");
    first.send("first");
    first.question("Write first.txt");
    first.keys(&crate::CTRL_D.repeat(2));
    first.see("Continue in background");
    first.keys("background\r");
    assert!(first.ended(), "{}", first.text());
    first.assert_restored();
    let dir = first.take_dir();
    drop(first);
    let mut second = start(dir);
    second.see("claude · cloud");
    second.send("second");
    second.question("Write second.txt");
    assert!(
        !second.text().contains("Write first.txt"),
        "{}",
        second.text()
    );
    second.keys("1");
    second.see("second chose yes");
    assert_eq!(
        std::fs::read_to_string(second.dir.path().join("second.txt")).expect("approved file"),
        "second"
    );
    assert!(!second.dir.path().join("first.txt").exists());
    second.gone("esc to interrupt");
    second.send("/attach");
    second.see("waiting");
    second.see("cloud:claude");
    second.keys("\r");
    second.question("Write first.txt");
    second.keys("2");
    second.see("first chose no");
    assert!(!second.dir.path().join("first.txt").exists());
    assert_eq!(
        relay.connections.load(Ordering::SeqCst),
        2,
        "reattach must not restart the cloud harness"
    );
    second.gone("esc to interrupt");
    second.send("/exit");
    assert!(second.ended());
    second.assert_restored();
    crate::host::stop_host(second.dir.path());
}
