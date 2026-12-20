//! Shared sessions (spec §13, plan-v0.2 M2): two terminals on one session,
//! approvals that take effect once, work that outlives its terminal, and
//! retries that never run twice.

// clippy.toml allows these in test functions only, not in their helpers.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::Duration;

use common::*;
use serde_json::{Value, json};

/// `slow` takes a while and counts its runs in the text; `ask` asks first.
fn scenario() -> Value {
    json!({ "turns": [
        { "match": "slow", "steps": [{ "sleep_ms": 800 }, { "text": "ran:{{prompt}}" }] },
        { "match": "ask", "steps": [{ "permission": {
            "tool_call": { "toolCallId": "t1", "title": "Deploy", "kind": "execute" },
            "options": [
                { "optionId": "allow", "name": "Allow", "kind": "allow_once" },
                { "optionId": "deny", "name": "Deny", "kind": "reject_once" }
            ],
            "on": { "allow": [{ "text": "allowed" }], "deny": [{ "text": "denied" }], "cancelled": [{ "text": "aborted" }] }
        } }] },
        { "match": "", "steps": [{ "text": "echo:{{prompt}}" }] }
    ] })
}

fn host(timers: sub_host::Timers) -> (Fixture, Running) {
    let f = Fixture::new();
    let r = Running::start(&f.paths, "1.0", f.mock_config(scenario()), timers);
    (f, r)
}

fn terminal(f: &Fixture) -> Client {
    let mut c = Client::dial(&f.paths, "1.0", "");
    c.init(true);
    c
}

fn load(c: &mut Client, f: &Fixture, id: &str) -> Value {
    c.ok(
        "session/load",
        json!({ "sessionId": id, "cwd": f.ws, "mcpServers": [] }),
    )
}

fn status(c: &mut Client, id: &str) -> Value {
    c.ok("_com.subagent/session/status", json!({ "sessionId": id }))
}

/// A prompt a terminal may retry after reconnecting.
fn prompt_once(id: &str, generation: &Value, op: &str, text: &str) -> Value {
    let mut p = prompt_params(id, text);
    p["_meta"] = json!({ "com.subagent/operationId": op, "com.subagent/generation": generation });
    p
}

fn code(e: &Value) -> &str {
    e["data"]["reason"].as_str().unwrap_or_default()
}

#[test]
fn two_terminals_share_one_session() {
    let (f, _r) = host(fast());
    let mut a = terminal(&f);
    let id = a.new_session(&f.ws);
    let mut b = terminal(&f);
    load(&mut b, &f, &id);
    assert_eq!(status(&mut b, &id)["attachments"], 2);
    a.prompt(&id, "hi");
    assert_eq!(a.text(), "echo:hi");
    b.wait_text("echo:hi");
    b.prompt(&id, "back");
    a.wait_text("echo:back");
    assert_eq!(list_ids(&mut a, &f.ws), [id]);
}

#[test]
fn approval_answered_by_two_terminals_takes_effect_once() {
    let (f, _r) = host(fast());
    let mut a = terminal(&f);
    let id = a.new_session(&f.ws);
    let mut b = terminal(&f);
    load(&mut b, &f, &id);
    let p = a.send_prompt(&id, "ask");
    let asked_a = a.take("ask in a", |v| is_request(v, "session/request_permission"));
    let asked_b = b.take("ask in b", |v| is_request(v, "session/request_permission"));
    a.answer(
        &asked_a["id"],
        json!({ "outcome": { "outcome": "selected", "optionId": "allow" } }),
    );
    let withdrawn = b.take("withdrawn ask", |v| v["method"] == "$/cancel_request");
    assert_eq!(withdrawn["params"]["requestId"], asked_b["id"]);
    b.answer(
        &asked_b["id"],
        json!({ "outcome": { "outcome": "selected", "optionId": "deny" } }),
    );
    a.reply(p).expect("prompt");
    assert_eq!(a.text(), "allowed");
    // A late answer changes nothing: the next turn runs normally.
    a.prompt(&id, "next");
    assert_eq!(a.text(), "echo:next");
    b.wait_text("echo:next");
    assert!(!b.text().contains("denied"));
}

#[test]
fn a_terminal_joining_late_gets_the_open_ask() {
    let (f, _r) = host(fast());
    let mut a = terminal(&f);
    let id = a.new_session(&f.ws);
    let p = a.send_prompt(&id, "ask");
    a.take("ask", |v| is_request(v, "session/request_permission"));
    let mut b = terminal(&f);
    load(&mut b, &f, &id);
    let asked = b.take("reissued ask", |v| {
        is_request(v, "session/request_permission")
    });
    let pending = status(&mut b, &id)["pendingInteractions"].clone();
    assert_eq!(pending, json!([asked["id"]]));
    b.answer(
        &asked["id"],
        json!({ "outcome": { "outcome": "selected", "optionId": "deny" } }),
    );
    a.reply(p).expect("prompt");
    assert_eq!(a.text(), "denied");
}

#[test]
fn work_goes_on_after_the_terminal_leaves() {
    let (f, _r) = host(fast());
    let mut a = terminal(&f);
    let id = a.new_session(&f.ws);
    a.send_prompt(&id, "slow one");
    a.hang_up();
    // Back within the reconnect grace: the turn finished meanwhile.
    let mut b = terminal(&f);
    load(&mut b, &f, &id);
    b.wait_text("ran:slow one");
    wait_for("the turn to end", || {
        status(&mut b, &id)["activity"] == "idle"
    });
    assert_eq!(status(&mut b, &id)["lastOutcome"], "end_turn");
}

#[test]
fn background_work_outlives_every_terminal() {
    let mut timers = fast();
    timers.reconnect = Duration::from_millis(100);
    let (f, r) = host(timers);
    let mut a = terminal(&f);
    let id = a.new_session(&f.ws);
    a.send_prompt(&id, "slow job");
    let st = status(&mut a, &id);
    let task = st["activeTaskId"].clone();
    let grant = json!({
        "sessionId": id, "generation": st["generation"], "taskId": task, "operationId": "bg1"
    });
    let done = a.ok("_com.subagent/session/background", grant.clone());
    assert_eq!(done["disposition"], "background");
    a.hang_up();
    wait_for("the job to finish", || r.host.busy_count() == 0);
    let mut b = terminal(&f);
    load(&mut b, &f, &id);
    assert!(
        b.text().contains("ran:slow job"),
        "the job was not cut short"
    );
    assert_eq!(status(&mut b, &id)["lastOutcome"], "end_turn");
}

#[test]
fn leaving_without_background_cancels_after_the_grace() {
    let mut timers = fast();
    timers.reconnect = Duration::from_millis(100);
    let f = Fixture::new();
    let wait = json!({ "turns": [{ "match": "", "steps": [{ "wait_for_cancel": true }] }] });
    let r = Running::start(&f.paths, "1.0", f.mock_config(wait), timers);
    let mut a = terminal(&f);
    let id = a.new_session(&f.ws);
    a.send_prompt(&id, "forever");
    a.hang_up();
    wait_for("the turn to be cancelled", || r.host.busy_count() == 0);
    let mut b = terminal(&f);
    assert_eq!(status(&mut b, &id)["lastOutcome"], "cancelled");
}

#[test]
fn reconnect_retry_never_runs_a_prompt_twice() {
    let (f, r) = host(fast());
    let mut a = terminal(&f);
    let id = a.new_session(&f.ws);
    let generation = status(&mut a, &id)["generation"].clone();
    let params = prompt_once(&id, &generation, "op1", "slow once");
    a.call("session/prompt", params.clone());
    a.hang_up();

    // The terminal comes back mid-turn and retries.
    let mut b = terminal(&f);
    load(&mut b, &f, &id);
    let retry = b.call("session/prompt", params.clone());
    let first = b.reply(retry).expect("retry");
    assert_eq!(first["stopReason"], "end_turn");
    // And once more after the turn ended: the recorded outcome.
    let again = b.call("session/prompt", params);
    assert_eq!(b.reply(again).expect("again"), first);
    // Other input under the same operation is refused.
    let other = prompt_once(&id, &generation, "op1", "slow other");
    assert_eq!(code(&b.err("session/prompt", other)), "conflict");
    b.hang_up();
    wait_for("the session to unload", || r.host.live_count() == 0);

    let mut c = terminal(&f);
    load(&mut c, &f, &id);
    assert_eq!(c.text().matches("ran:slow once").count(), 1, "ran once");
}

#[test]
fn stale_generation_is_refused() {
    let (f, _r) = host(fast());
    let mut a = terminal(&f);
    let id = a.new_session(&f.ws);
    let stale = prompt_once(&id, &json!("g_old"), "op1", "hi");
    assert_eq!(code(&a.err("session/prompt", stale)), "staleGeneration");
}

#[test]
fn detach_while_work_runs_needs_a_decision() {
    let (f, _r) = host(fast());
    let mut a = terminal(&f);
    let id = a.new_session(&f.ws);
    a.send_prompt(&id, "slow first");
    a.send_prompt(&id, "slow second");
    let st = status(&mut a, &id);
    assert_eq!(st["queued"], 1);
    let detach = json!({ "sessionId": id, "generation": st["generation"], "operationId": "d1" });
    assert_eq!(
        code(&a.err("_com.subagent/session/detach", detach)),
        "decisionRequired"
    );
    let mut grant = json!({
        "sessionId": id, "generation": st["generation"],
        "taskId": st["activeTaskId"], "operationId": "bg1"
    });
    let e = a.err("_com.subagent/session/background", grant.clone());
    assert_eq!(
        code(&e),
        "decisionRequired",
        "queued prompts never inherit the grant"
    );
    grant["queued"] = json!("discard");
    grant["operationId"] = json!("bg2");
    let done = a.ok("_com.subagent/session/background", grant);
    assert_eq!(done["discarded"], 1);
    let stale = json!({
        "sessionId": id, "generation": st["generation"], "taskId": "t_gone", "operationId": "bg3"
    });
    let mut b = terminal(&f);
    load(&mut b, &f, &id);
    assert_eq!(
        code(&b.err("_com.subagent/session/background", stale)),
        "staleTask"
    );
}

#[test]
fn queued_prompts_run_in_order() {
    let (f, _r) = host(fast());
    let mut a = terminal(&f);
    let id = a.new_session(&f.ws);
    let first = a.send_prompt(&id, "slow 1");
    let second = a.send_prompt(&id, "two");
    a.reply(first).expect("first");
    a.reply(second).expect("second");
    let text = a.text();
    assert_eq!(text, "ran:slow 1echo:two", "{text}");
}
