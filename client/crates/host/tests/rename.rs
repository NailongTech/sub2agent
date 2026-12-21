//! User-defined names belong to Host sessions. The harness remains free to
//! manage its own native history.
#![allow(clippy::unwrap_used, clippy::expect_used)]
mod common;

use common::*;
use serde_json::{Value, json};
use sub_host::Index;

const RENAME: &str = "_com.subagent/session/rename";

fn terminal(f: &Fixture) -> Client {
    let mut c = Client::dial(&f.paths, "1.0", "");
    c.init(true);
    c
}

fn command(c: &mut Client, id: &str, name: &str) -> Value {
    let st = c.ok("_com.subagent/session/status", json!({"sessionId":id}));
    json!({"sessionId":id, "generation":st["generation"],"title":name,"operationId":"rename1"})
}

fn load(c: &mut Client, f: &Fixture, id: &str) {
    c.ok(
        "session/load",
        json!({"sessionId":id,"cwd":f.ws,"mcpServers":[]}),
    );
}

fn title(c: &mut Client, f: &Fixture) -> Value {
    c.ok("session/list", json!({"cwd":f.ws}))["sessions"][0]["title"].clone()
}

fn notices(c: &Client, id: &str) -> Vec<Value> {
    c.seen
        .iter()
        .filter(|v| {
            v["method"] == "session/update"
                && v["params"]["sessionId"] == id
                && v["params"]["update"]["sessionUpdate"] == "session_info_update"
        })
        .map(|v| v["params"]["update"]["title"].clone())
        .collect()
}

#[test]
fn only_an_attached_negotiated_client_can_rename_a_live_generation() {
    let f = Fixture::new();
    let _r = Running::start(&f.paths, "1.0", f.mock_config(echo()), fast());
    let mut a = terminal(&f);
    let id = a.new_session(&f.ws);
    a.prompt(&id, "original");
    let change = command(&mut a, &id, "new");
    let mut stale = change.clone();
    stale["generation"] = json!("old");
    assert_eq!(a.err(RENAME, stale)["data"]["reason"], "staleGeneration");
    let mut b = terminal(&f);
    assert_eq!(b.err(RENAME, change.clone())["code"], -32002);

    let mut plain = Client::dial(&f.paths, "1.0", "");
    let init = plain.init(false);
    assert_eq!(
        init["agentCapabilities"]["_meta"]["com.subagent/rename"]["version"],
        1
    );
    load(&mut plain, &f, &id);
    assert_eq!(plain.err(RENAME, change.clone())["code"], -32601);
    for bad in [
        "",
        "   ",
        "line\nfeed",
        "\rhidden",
        "escape\u{1b}[2J",
        "a\u{202e}x",
        "\u{2028}",
        &"界".repeat(129),
    ] {
        let mut p = change.clone();
        p["title"] = json!(bad);
        assert_eq!(a.err(RENAME, p)["code"], -32602, "{bad:?}");
    }
    assert_eq!(title(&mut a, &f), "original");
    let mut ok = change;
    ok["title"] = json!("界".repeat(128));
    assert_eq!(a.ok(RENAME, ok.clone())["title"], ok["title"]);
}

#[test]
fn shared_rename_is_once_per_operation_and_survives_restart_and_native_updates() {
    let f = Fixture::new();
    let cfg = f.mock_config(json!({"turns":[{"match":"","steps":[
        {"update":{"sessionUpdate":"session_info_update","title":"automatic"}},
        {"text":"done"}
    ]}]}));
    let mut host = Running::start(&f.paths, "1.0", cfg.clone(), fast());
    let mut a = terminal(&f);
    let id = a.new_session(&f.ws);
    let mut b = terminal(&f);
    load(&mut b, &f, &id);
    let mut change = command(&mut a, &id, "  项目修复  ");
    let renamed = a.ok(RENAME, change.clone());
    assert_eq!(
        renamed,
        json!({"sessionId":id,"generation":change["generation"],"title":"项目修复"})
    );
    assert_eq!(b.ok(RENAME, change.clone()), renamed);
    assert_eq!(notices(&a, &id), [json!("项目修复")]);
    assert_eq!(notices(&b, &id), [json!("项目修复")]);
    change["title"] = json!("another");
    assert_eq!(b.err(RENAME, change)["data"]["reason"], "conflict");
    a.prompt(&id, "first turn");
    assert_eq!(title(&mut b, &f), "项目修复");
    assert!(!notices(&b, &id).contains(&json!("automatic")));
    host.shut();
    let _host = Running::start(&f.paths, "1.0", cfg, fast());
    let mut restored = terminal(&f);
    load(&mut restored, &f, &id);
    assert_eq!(notices(&restored, &id).last().unwrap(), "项目修复");
    restored.prompt(&id, "follow up");
    assert_eq!(title(&mut restored, &f), "项目修复");
    assert!(!notices(&restored, &id).contains(&json!("automatic")));
}

#[test]
fn renaming_during_an_approval_does_not_erase_the_interruption_marker() {
    let f = Fixture::new();
    let cfg = f.mock_config(json!({"turns":[{"match":"","steps":[
        {"permission":{"tool_call":{"toolCallId":"pending"}}}
    ]}]}));
    let _r = Running::start(&f.paths, "1.0", cfg, fast());
    let mut a = terminal(&f);
    let id = a.new_session(&f.ws);
    let task = a.send_prompt(&id, "question");
    let pending = a.take("approval", |v| is_request(v, "session/request_permission"));
    let change = command(&mut a, &id, "review");
    a.ok(RENAME, change);
    let on_disk = || {
        Index::open(&f.paths.index())
            .unwrap()
            .get(&id)
            .unwrap()
            .clone()
    };
    assert_eq!(on_disk().outcome, "interrupted");
    assert_eq!(on_disk().title, "review");
    a.answer(
        &pending["id"],
        json!({"outcome":{"outcome":"selected","optionId":"reject_once"}}),
    );
    a.reply(task).unwrap();
    assert_eq!(on_disk().outcome, "end_turn");
    assert_eq!(on_disk().title, "review");
}

#[test]
fn failed_index_write_does_not_announce_a_name_that_was_not_saved() {
    let f = Fixture::new();
    let _r = Running::start(&f.paths, "1.0", f.mock_config(echo()), fast());
    let mut a = terminal(&f);
    let id = a.new_session(&f.ws);
    a.prompt(&id, "original");
    let rename = command(&mut a, &id, "updated");
    let path = f.paths.index();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert_eq!(a.err(RENAME, rename.clone())["code"], -32603);
    assert_eq!(title(&mut a, &f), "original");
    assert!(notices(&a, &id).is_empty());
    std::fs::remove_dir(path).unwrap();
    a.ok(RENAME, rename);
    assert_eq!(notices(&a, &id), [json!("updated")]);
}
