//! Each attachment advertises its own display capabilities. The real ACP
//! agent receives only the Host's supported subset.
#![allow(clippy::unwrap_used, clippy::expect_used)]
mod common;

use common::*;
use serde_json::{Value, json};

fn launch() -> (Fixture, Running) {
    let f = Fixture::new();
    let cfg = f.mock_config(json!({"turns":[
        {"match":"ask","steps":[{
            "elicitation":{"mode":"form","message":"Select a name",
                "requestedSchema":{"type":"object",
                    "properties":{"name":{"type":"string"}},"required":["name"]}},
            "on":{"accept":[{"text":"hello {{elicitation.name}}"}],
                "decline":[{"text":"declined"}],"cancel":[{"text":"cancelled"}]}
        }]},
        {"match":"display","steps":[
            {"notice":{"severity":"info","title":"transient"}},
            {"update":{"sessionUpdate":"compaction_update","compactionId":"c","status":"completed"}},
            {"update":{"sessionUpdate":"config_option_update", "configOptions":[
                {"id":"confirm","name":"Confirm","type":"boolean","currentValue":true}
            ]}},
            {"text":"done"}
        ]}
    ]}));
    let host = Running::start(&f.paths, "1.0", cfg, fast());
    (f, host)
}

fn capable(f: &Fixture) -> Client {
    let mut client = Client::dial(&f.paths, "1.0", "");
    client.ok("initialize", json!({
        "protocolVersion":1,
        "clientCapabilities":{
            "fs":{"writeTextFile":true},"terminal":true,
            "auth":{"terminal":true},
            "elicitation":{"form":{"_meta":{"untrusted":1}},"url":{}},
            "session":{"compaction":{},"notices":{},"configOptions":{"boolean":{}}},
            "_meta":{"com.subagent/session":{"version":1},"com.subagent/background":{"version":1}}
        }
    }));
    client
}

fn plain(f: &Fixture) -> Client {
    let mut c = Client::dial(&f.paths, "1.0", "");
    c.init(true);
    c
}

fn load(c: &mut Client, f: &Fixture, id: &str) -> Value {
    c.ok(
        "session/load",
        json!({"sessionId":id,"cwd":f.ws,"mcpServers":[]}),
    )
}

fn status(c: &mut Client, id: &str) -> Value {
    c.ok("_com.subagent/session/status", json!({"sessionId":id}))
}

fn form(c: &mut Client, id: &str) -> Value {
    let v = c.take("elicitation request or turn ending", |v| {
        is_request(v, "elicitation/create")
            || v["params"]["update"]["content"]["text"] == "cancelled"
    });
    assert_eq!(
        v["method"], "elicitation/create",
        "form-capable terminal got no form"
    );
    assert_eq!(v["params"]["sessionId"], id);
    assert_eq!(v["params"]["mode"], "form");
    v["id"].clone()
}

#[test]
fn a_form_survives_background_detach_and_is_only_reissued_to_capable_terminals() {
    let (f, _r) = launch();
    let mut a = capable(&f);
    let id = a.new_session(&f.ws);
    a.send_prompt(&id, "ask");
    let old = form(&mut a, &id);
    let st = status(&mut a, &id);
    assert_eq!(st["activity"], "waiting");
    a.ok("_com.subagent/session/background", json!({
        "sessionId":id,"generation":st["generation"],"taskId":st["activeTaskId"],"operationId":"grant"
    }));
    a.answer(&old, json!({"action":"accept","content":{"name":"stale"}}));
    a.hang_up();
    let mut b = plain(&f);
    load(&mut b, &f, &id);
    assert_eq!(status(&mut b, &id)["pendingInteractions"], json!([]));
    assert!(!b.seen.iter().any(|v| is_request(v, "elicitation/create")));
    let mut c = capable(&f);
    load(&mut c, &f, &id);
    let request = form(&mut c, &id);
    c.answer(
        &request,
        json!({"action":"accept","content":{"name":"Ada"}}),
    );
    b.wait_text("hello Ada");
    wait_for("end", || status(&mut b, &id)["activity"] == "idle");
    assert_eq!(status(&mut b, &id)["background"], false);
}

#[test]
fn an_invalid_form_response_does_not_consume_another_terminals_question() {
    let (f, _r) = launch();
    let mut a = capable(&f);
    let id = a.new_session(&f.ws);
    let mut b = capable(&f);
    load(&mut b, &f, &id);
    let p = a.send_prompt(&id, "ask");
    let first = form(&mut a, &id);
    let second = form(&mut b, &id);
    a.answer(
        &first,
        json!({"action":"accept","content":{"unrequested":"untrusted"}}),
    );
    assert_eq!(status(&mut a, &id)["activity"], "waiting");
    assert_eq!(status(&mut b, &id)["pendingInteractions"], json!([second]));
    b.answer(&second, json!({"action":"decline"}));
    a.reply(p).unwrap();
    assert_eq!(a.text(), "declined");
}

#[test]
fn forms_are_not_offered_when_the_opening_terminal_does_not_support_them() {
    let (f, _r) = launch();
    let mut a = plain(&f);
    let id = a.new_session(&f.ws);
    a.prompt(&id, "ask");
    assert_eq!(a.text(), "cancelled");
    assert!(!a.seen.iter().any(|v| is_request(v, "elicitation/create")));
}

fn updates(c: &Client) -> Vec<String> {
    c.seen
        .iter()
        .filter_map(|v| {
            let update = &v["params"]["update"];
            match update["sessionUpdate"].as_str()? {
                "notice" => Some("notice".to_string()),
                "compaction_update" => Some("compaction".to_string()),
                "config_option_update" if has_boolean(update) => Some("boolean".to_string()),
                _ => None,
            }
        })
        .collect()
}

fn has_boolean(v: &Value) -> bool {
    v["configOptions"]
        .as_array()
        .is_some_and(|options| options.iter().any(|o| o["type"] == "boolean"))
}

#[test]
fn display_capabilities_follow_each_subscription_for_live_output_and_replay() {
    let (f, _r) = launch();
    let mut a = capable(&f);
    let new = a.ok("session/new", json!({"cwd":f.ws,"mcpServers":[]}));
    assert!(has_boolean(&new), "{new}");
    let id = new["sessionId"].as_str().unwrap();
    let mut b = plain(&f);
    assert!(!has_boolean(&load(&mut b, &f, id)));
    a.prompt(id, "display");
    assert_eq!(status(&mut b, id)["activity"], "idle");
    assert_eq!(updates(&a), ["notice", "compaction", "boolean"]);
    assert!(updates(&b).is_empty());
    let mut late = capable(&f);
    assert!(has_boolean(&load(&mut late, &f, id)));
    assert_eq!(
        updates(&late),
        ["compaction", "boolean"],
        "notices are transient"
    );
    let mut other = plain(&f);
    assert!(!has_boolean(&load(&mut other, &f, id)));
    assert!(updates(&other).is_empty());
}

#[test]
fn form_replies_are_scoped_and_a_sibling_closes_on_first_valid_answer() {
    let (f, _r) = launch();
    let mut a = capable(&f);
    let id = a.new_session(&f.ws);
    let mut b = capable(&f);
    load(&mut b, &f, &id);
    let p = a.send_prompt(&id, "ask");
    let first = form(&mut a, &id);
    let second = form(&mut b, &id);
    a.answer(
        &first,
        json!({"action":"accept","content":{"name":"First"}}),
    );
    let cancel = b.take("withdrawn form", |v| v["method"] == "$/cancel_request");
    assert_eq!(cancel["params"]["requestId"], second);
    b.answer(
        &second,
        json!({"action":"accept","content":{"name":"Second"}}),
    );
    a.reply(p).unwrap();
    assert_eq!(a.text(), "hello First");
    assert_eq!(status(&mut b, &id)["pendingInteractions"], json!([]));
}

#[test]
fn a_connection_cannot_change_its_declared_capabilities_mid_session() {
    let (f, _r) = launch();
    let mut a = plain(&f);
    let id = a.new_session(&f.ws);
    let error = a.err(
        "initialize",
        json!({"protocolVersion":1,"clientCapabilities":{"elicitation":{"form":{}}}}),
    );
    assert_eq!(error["code"], -32600);
    a.prompt(&id, "ask");
    assert_eq!(a.text(), "cancelled");
}

#[test]
fn an_unadvertised_boolean_option_cannot_be_changed_by_a_late_joiner() {
    let (f, _r) = launch();
    let mut a = capable(&f);
    let id = a.new_session(&f.ws);
    let mut b = plain(&f);
    assert!(!has_boolean(&load(&mut b, &f, &id)));
    let change = json!({"sessionId":id,"configId":"auto_approve","type":"boolean","value":true});
    assert_eq!(
        b.err("session/set_config_option", change.clone())["code"],
        -32602
    );
    let select = json!({"sessionId":id,"configId":"model","value":"mock-smart"});
    let result = b.ok("session/set_config_option", select);
    assert!(!has_boolean(&result));
    assert!(has_boolean(&a.ok("session/set_config_option", change)));
    b.prompt(&id, "display");
    assert!(updates(&b).is_empty());
}

#[cfg(unix)]
#[test]
fn only_the_active_session_may_ask_an_advertised_form() {
    let f = Fixture::new();
    let mut cfg = f.mock_config(echo());
    cfg.local.agents[0].command = vec!["/bin/sh".into(),"-c".into(),r#"
        read -r init
        echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
        read -r new
        echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"native"}}'
        echo '{"jsonrpc":"2.0","id":"idle","method":"elicitation/create","params":{"sessionId":"native","mode":"form","message":"outside","requestedSchema":{"type":"object"}}}'
        echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"native","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"idle form sent"}}}}'
        read -r input
        case "$input" in
            *'"method":"session/prompt"'*) ;;
            *) read -r prompt ;;
        esac
        echo '{"jsonrpc":"2.0","id":"url","method":"elicitation/create","params":{"sessionId":"native","mode":"url","message":"open","url":"https://example.invalid","elicitationId":"link"}}'
        echo '{"jsonrpc":"2.0","id":"request","method":"elicitation/create","params":{"requestId":3,"mode":"form","message":"other","requestedSchema":{"type":"object"}}}'
        echo '{"jsonrpc":"2.0","id":"conflict","method":"elicitation/create","params":{"sessionId":"native","requestId":3,"mode":"form","message":"other","requestedSchema":{"type":"object"}}}'
        echo '{"jsonrpc":"2.0","id":"foreign","method":"elicitation/create","params":{"sessionId":"different","mode":"form","message":"other","requestedSchema":{"type":"object"}}}'
        echo '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
        cat >/dev/null
    "#.into()];
    let _r = Running::start(&f.paths, "1.0", cfg, fast());
    let mut a = capable(&f);
    let id = a.new_session(&f.ws);
    a.wait_text("idle form sent");
    a.prompt(&id, "go");
    assert!(
        !a.seen.iter().any(|v| is_request(v, "elicitation/create")),
        "{:?}",
        a.seen
    );
}
