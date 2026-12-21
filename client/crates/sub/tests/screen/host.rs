//! What the Local Host adds when the interface talks to it through
//! `sub-next acp`: the exit dialog of a running turn, and `/attach`.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::harness::{App, Setup, mock_agent};

/// `slow` runs for a while; anything else is answered at once.
fn scenario() -> Value {
    json!({"turns": [
        {"match": "slow", "steps": [{"sleep_ms": 3000}, {"text": "Slow work done"}]},
        {"match": "", "steps": [{"text": "Quick answer"}]},
    ]})
}

fn config(dir: &Path) -> std::path::PathBuf {
    dir.join("config/config.toml")
}

/// A config whose only agent is the mock, and how to start the interface
/// on it through the Local Host.
fn setup(dir: &Path) -> (Setup, Vec<String>) {
    std::fs::create_dir_all(dir.join("config")).expect("config dir");
    let scenario_path = dir.join("host-scenario.json");
    std::fs::write(&scenario_path, scenario().to_string()).expect("scenario");
    let command = [
        mock_agent().display().to_string(),
        "--scenario".into(),
        scenario_path.display().to_string(),
    ];
    let text = format!(
        "[[local.agents]]\nid = \"mock\"\nname = \"Mock\"\ncommand = {}\n",
        serde_json::to_string(&command).expect("json")
    );
    std::fs::write(config(dir), text).expect("config");
    let mut setup = Setup::new(Value::Null);
    setup.env = vec![
        ("HOME".into(), dir.display().to_string()),
        (
            "XDG_RUNTIME_DIR".into(),
            dir.join("run").display().to_string(),
        ),
    ];
    let agent = vec![
        env!("CARGO_BIN_EXE_sub-next").to_string(),
        "acp".into(),
        "local:mock".into(),
        "--config".into(),
        config(dir).display().to_string(),
    ];
    (setup, agent)
}

fn start(dir: tempfile::TempDir) -> App {
    let (setup, agent) = setup(dir.path());
    let app = setup.run(dir, &agent);
    // Connected, and the session is open.
    app.see("Local Host");
    app.see("Mock Fast");
    app
}

fn host(dir: &Path, op: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_sub-next"))
        .args(["host", op, "--config"])
        .arg(config(dir))
        .env("HOME", dir)
        .env("XDG_RUNTIME_DIR", dir.join("run"))
        .env_remove("SUB2AGENT_CONFIG")
        .output()
        .expect("sub-next host")
}

/// Stops the Host the interface started; it refuses while work goes on.
pub(super) fn stop_host(dir: &Path) {
    let start = Instant::now();
    loop {
        let output = host(dir, "stop");
        if output.status.success() {
            return;
        }
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(
            start.elapsed() < Duration::from_secs(90),
            "host stop: {text}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Starts a slow turn and asks to quit while it runs.
fn quit_while_running(app: &mut App) {
    app.send("slow job");
    app.see("slow job");
    std::thread::sleep(Duration::from_millis(300));
    app.send("/exit");
    app.see("A turn is still running");
    app.see("Continue in background");
}

/// Picks the answer at `at` in the exit dialog.
fn pick(app: &mut App, at: usize) {
    app.keys(&crate::DOWN.repeat(at));
    app.keys("\r");
}

/// A second terminal joins the conversation through `/attach`.
fn attach(dir: tempfile::TempDir) -> App {
    let mut app = start(dir);
    app.send("/attach");
    app.see("Live work");
    app.see("local:mock");
    app.keys("\r");
    app
}

#[test]
fn background_keeps_the_turn_going_after_the_terminal_leaves() {
    let dir = tempfile::tempdir().expect("dir");
    let mut app = start(dir);
    quit_while_running(&mut app);
    pick(&mut app, 1);
    assert!(app.ended(), "sub-next failed:\n{}", app.text());
    let dir = app.take_dir();
    // The turn was not cancelled: it ends on its own and shows in a new
    // terminal that joins.
    let mut other = attach(dir);
    other.see("Slow work done");
    other.send("/exit");
    assert!(other.ended(), "sub-next failed");
    let dir = other.take_dir();
    stop_host(dir.path());
}

#[test]
fn stop_and_exit_cancels_the_turn() {
    let dir = tempfile::tempdir().expect("dir");
    let mut app = start(dir);
    quit_while_running(&mut app);
    pick(&mut app, 0);
    assert!(app.ended(), "sub-next failed:\n{}", app.text());
    let dir = app.take_dir();
    let mut other = attach(dir);
    other.see("slow job");
    // Longer than the turn would have taken.
    std::thread::sleep(Duration::from_secs(4));
    assert!(!other.text().contains("Slow work done"), "{}", other.text());
    other.send("/exit");
    assert!(other.ended(), "sub-next failed");
    let dir = other.take_dir();
    stop_host(dir.path());
}

#[test]
fn cancel_in_the_exit_dialog_stays() {
    let dir = tempfile::tempdir().expect("dir");
    let mut app = start(dir);
    quit_while_running(&mut app);
    pick(&mut app, 2);
    app.gone("A turn is still running");
    app.see("Slow work done");
    app.gone("esc to interrupt");
    // The Host echoes the message to every terminal, this one too.
    assert_eq!(app.text().matches("slow job").count(), 1, "{}", app.text());
    // Idle now: quitting asks nothing.
    app.send("/exit");
    assert!(app.ended(), "sub-next failed");
    let dir = app.take_dir();
    stop_host(dir.path());
}

/// An agent that is not the Local Host cannot keep a turn going: quitting
/// asks nothing, and `/attach` is not offered.
#[test]
fn without_the_host_quitting_asks_nothing() {
    let mut app = App::mock(scenario());
    app.send("slow job");
    app.see("slow job");
    app.keys("/atta");
    app.see("❯ /atta");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!app.text().contains("/attach"), "{}", app.text());
    app.keys(&"\x7f".repeat(5));
    app.send("/exit");
    assert!(app.ended(), "sub-next failed");
}

/// The final prompt event used to dismiss the exit picker and then wait
/// forever for another key before the TUI would actually quit.
#[test]
fn exit_dialog_end_of_turn_does_not_need_an_extra_key() {
    let dir = tempfile::tempdir().expect("dir");
    let mut app = start(dir);
    quit_while_running(&mut app);
    assert!(app.ended(), "sub-next failed:\n{}", app.text());
    app.assert_restored();
    stop_host(app.dir.path());
}

/// Two independently managed agents, both using the same local directory.
fn managed(dir: tempfile::TempDir, args: &[&str]) -> App {
    let (setup, _) = setup(dir.path());
    let other = dir.path().join("other.json");
    let script = json!({"turns":[{"match":"","steps":[{"text":"Second answered"}]}]});
    std::fs::write(&other, script.to_string()).expect("second script");
    let local = serde_json::to_string(&[
        mock_agent().display().to_string(),
        "--scenario".into(),
        other.display().to_string(),
    ])
    .expect("command");
    use std::io::Write;
    let mut cfg = std::fs::OpenOptions::new()
        .append(true)
        .open(config(dir.path()))
        .expect("config");
    writeln!(
        cfg,
        "\n[[local.agents]]\nid = \"second\"\nname = \"Second\"\ncommand = {local}"
    )
    .expect("config");
    writeln!(
        cfg,
        "\n[[local.agents]]\nid = \"broken\"\nname = \"Broken\"\ncommand = [\"/bin/false\"]"
    )
    .expect("config");
    setup.args(args).start_bare(dir)
}

#[test]
fn switching_agents_keeps_the_old_task_and_reattaches_without_a_duplicate_prompt() {
    let mut app = managed(
        tempfile::tempdir().expect("dir"),
        &["--agent", "local:mock"],
    );
    app.see("Mock Fast");
    app.send("slow job");
    app.see("Working");
    app.send("/agent");
    app.see("Second");
    app.keys("Second\r");
    app.see("A turn is still running");
    app.keys("background\r");
    app.see("Second · local");
    app.send("new job");
    app.see("Second answered");
    app.gone("slow job");
    app.send("/attach");
    app.see("local:mock");
    app.see("slow job");
    app.keys("\r");
    app.see("Slow work done");
    app.gone("Second answered");
    assert_eq!(
        app.text().matches("❯ slow job").count(),
        1,
        "{}",
        app.text()
    );
    app.send("again");
    app.see("Quick answer");
    app.send("/exit");
    assert!(app.ended());
    app.see("--resume=s_");
    let mut more = managed(app.take_dir(), &["-c"]);
    more.see("Quick answer");
    more.send("/exit");
    assert!(more.ended());
    stop_host(more.dir.path());
}

#[test]
fn failed_agent_switch_leaves_source_ready_and_never_sends_the_target_draft() {
    let mut app = managed(
        tempfile::tempdir().expect("dir"),
        &["--agent", "local:mock"],
    );
    app.see("Mock Fast");
    app.send("source job");
    app.see("Quick answer");
    app.gone("esc to interrupt");
    app.send("/agent");
    app.see("Broken");
    app.keys("Broken\r");
    app.see("Start fresh");
    app.keys("\r");
    app.see("Could not switch");
    app.see("source job");
    app.send("another");
    app.until("second reply", |s| {
        s.contents().matches("Quick answer").count() == 2
    });
    app.send("/exit");
    assert!(app.ended());
    stop_host(app.dir.path());
}

#[test]
fn bg_returns_to_agent_picker_and_alt_s_joins_live_work() {
    let mut app = managed(
        tempfile::tempdir().expect("dir"),
        &["--agent", "local:mock"],
    );
    app.see("Mock Fast");
    app.send("slow job");
    app.see("Working");
    app.send("/bg");
    app.see("Second");
    app.keys("\x1bs");
    app.see("Resume a conversation");
    app.see("local:mock");
    app.keys("\r");
    app.see("Slow work done");
    app.send("/exit");
    assert!(app.ended());
    stop_host(app.dir.path());
}

/// A real terminal closes, an approval arrives with no client, another
/// terminal attaches to the original job. No background grant or replay
/// may answer the question for the user.
#[test]
fn a_detached_turn_returns_with_its_unanswered_permission() {
    let dir = tempfile::tempdir().expect("dir");
    let (setup, _) = setup(dir.path());
    let delayed = json!({"turns":[
        {"match":"asked", "steps":[
            {"text":"DETACH NOW"},
            {"sleep_ms":2200},
            {"permission":{
                "tool_call":{"toolCallId":"t1","title":"Review a file","kind":"execute"},
                "options":[
                    {"optionId":"a","name":"Allow once","kind":"allow_once"},
                    {"optionId":"d","name":"Deny","kind":"reject_once"}
                ],
                "on":{
                    "a":[{"text":"ALLOWED"}],
                    "d":[{"text":"DENIED"}],
                    "cancelled":[{"text":"CANCELLED"}]
                }
            }}
        ]},
        {"match":"","steps":[{"text":"normal turn"}]}
    ]});
    std::fs::write(dir.path().join("host-scenario.json"), delayed.to_string()).expect("scenario");
    let mut resume = Setup::new(Value::Null).args(&["-c"]);
    resume.env.clone_from(&setup.env);
    let mut app = setup.args(&["--agent", "local:mock"]).start_bare(dir);
    app.see("Mock Fast");
    app.send("asked");
    app.see("DETACH NOW");
    app.send("/exit");
    app.see("Continue in background");
    pick(&mut app, 1);
    assert!(app.ended(), "sub exited unexpectedly:\n{}", app.text());
    app.assert_restored();
    let dir = app.take_dir();
    drop(app);
    // Wait past the 15 second unattended grace. The turn must still be waiting.
    std::thread::sleep(Duration::from_secs(17));
    let mut other = resume.start_bare(dir);
    other.question("Do you want to run this command?");
    other.see("Review a file");
    other.keys("2");
    other.see("DENIED");
    assert!(
        !other.text().contains("ALLOWED") && !other.text().contains("CANCELLED"),
        "{}",
        other.text()
    );
    assert_eq!(
        other.text().matches("DETACH NOW").count(),
        1,
        "{}",
        other.text()
    );
    other.send("another turn");
    other.see("normal turn");
    other.send("/exit");
    assert!(other.ended());
    let dir = other.take_dir();
    stop_host(dir.path());
}

/// A selected ACP process may never answer initialize. The user must be
/// able to leave the TUI without waiting for this process to respond.
#[test]
fn an_unresponsive_agent_does_not_trap_the_terminal_during_a_switch() {
    use std::io::Write;
    let dir = tempfile::tempdir().expect("dir");
    let (setup, _) = setup(dir.path());
    let mut cfg = std::fs::OpenOptions::new()
        .append(true)
        .open(config(dir.path()))
        .expect("config");
    writeln!(cfg, "\n[[local.agents]]\nid = \"stalled\"\nname = \"Stalled\"\ncommand = [\"/bin/sh\", \"-c\", \"exec sleep 25\"]").expect("config");
    let mut app = setup.args(&["--agent", "local:mock"]).start_bare(dir);
    app.see("Mock Fast");
    app.send("/agent");
    app.see("Stalled");
    app.keys("Stalled\r");
    app.see("Starting");
    app.keys(crate::CTRL_C);
    app.see("again to exit");
    app.keys(crate::CTRL_C);
    assert!(app.ended(), "{}", app.text());
    app.assert_restored();
    stop_host(app.dir.path());
}

#[test]
fn escape_during_switch_restores_source_and_unsent_target_input() {
    use std::io::Write;
    let dir = tempfile::tempdir().expect("dir");
    let (setup, _) = setup(dir.path());
    let mut cfg = std::fs::OpenOptions::new()
        .append(true)
        .open(config(dir.path()))
        .expect("config");
    writeln!(cfg, "\n[[local.agents]]\nid = \"stalled\"\nname = \"Stalled\"\ncommand = [\"/bin/sh\", \"-c\", \"exec sleep 25\"]").expect("config");
    let mut app = setup.args(&["--agent", "local:mock"]).start_bare(dir);
    app.see("Mock Fast");
    app.send("/agent");
    app.see("Stalled");
    app.keys("Stalled\r");
    app.see("Starting");
    app.send("private draft");
    app.keys(crate::ESC);
    app.see("Switch cancelled");
    app.see("Mock Fast");
    app.see("❯ private draft");
    assert!(!app.text().contains("Quick answer"), "{}", app.text());
    app.keys("\x15");
    app.send("source");
    app.see("Quick answer");
    app.send("/exit");
    assert!(app.ended());
    stop_host(app.dir.path());
}

#[test]
fn renamed_live_session_is_searchable_across_agents() {
    let mut app = managed(
        tempfile::tempdir().expect("dir"),
        &["--agent", "local:mock"],
    );
    app.see("Mock Fast");
    app.send("first question");
    app.see("Quick answer");
    app.send("/rename 原生终端");
    app.see("Conversation renamed");
    app.see("原生终端");
    app.send("/new");
    app.gone("Quick answer");
    app.see("Mock Fast");
    app.send("/resume 原生");
    app.see("local:mock");
    app.see("原生终端");
    app.keys("\r");
    app.see("Quick answer");
    app.send("/exit");
    assert!(app.ended());
    stop_host(app.dir.path());
}
/// A scripted follow-up must not reply to the interactive turn's previous
/// permission or print text from the other turn as part of its own output.
#[test]
fn print_continue_does_not_answer_an_existing_interactive_permission() {
    let dir = tempfile::tempdir().expect("dir");
    let (setup, _) = setup(dir.path());
    let scenario = json!({"turns":[
        {"match":"human", "steps":[{"permission":{
            "tool_call":{"toolCallId":"edit","title":"Edit a file","kind":"edit"},
            "on":{
                "reject_once":[{"text":"human rejected"}],
                "allow_once":[{"text":"human allowed"}],
                "cancelled":[{"text":"human cancelled"}]
            }
        }}]},
        {"match":"","steps":[{"text":"script started"}]}
    ]});
    std::fs::write(dir.path().join("host-scenario.json"), scenario.to_string()).expect("scenario");
    let mut app = setup.args(&["--agent", "local:mock"]).start_bare(dir);
    app.see("Mock Fast");
    app.send("human");
    app.question("Do you want to make this change?");
    let mut script = Command::new(env!("CARGO_BIN_EXE_sub-next"))
        .args(["-c", "-p", "script"])
        .current_dir(app.dir.path())
        .env("HOME", app.dir.path())
        .env("XDG_RUNTIME_DIR", app.dir.path().join("run"))
        .env("SUB2AGENT_CONFIG", config(app.dir.path()))
        .env_remove("SUB2AGENT_SERVER")
        .env_remove("SUB2AGENT_TOKEN")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("script");
    let deadline = Instant::now() + Duration::from_secs(10);
    while script.try_wait().expect("poll").is_none() {
        if Instant::now() >= deadline {
            let _ = script.kill();
            let _ = script.wait();
            panic!("a script must fail promptly if a human approval is pending");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let result = script.wait_with_output().expect("script");

    let out = String::from_utf8_lossy(&result.stdout);
    assert!(out.is_empty() && !result.status.success(), "{result:?}");
    app.see("Do you want to make this change?");
    app.keys("1");
    app.see("human allowed");
    app.gone("esc to interrupt");
    app.send("/exit");
    assert!(app.ended());
    stop_host(app.dir.path());
}

/// A real TUI and Host relay must preserve session-scoped forms through
/// initialization, route answers to the correct turn, and allow cancellation.
#[test]
fn host_routes_form_answers_and_cancellation_to_the_agent() {
    let dir = tempfile::tempdir().expect("dir");
    let (setup, agent) = setup(dir.path());
    let forms = json!({"turns":[{"match":"", "steps":[{
        "elicitation":{"mode":"form","message":"Pick a name",
          "requestedSchema":{"type":"object","properties":{"name":{"type":"string"}},"required":["name"]}},
        "on":{"accept":[{"text":"welcome {{elicitation.name}}"}],
              "cancel":[{"text":"form cancelled"}]}
    }]}]});
    std::fs::write(dir.path().join("host-scenario.json"), forms.to_string()).expect("scenario");
    let mut app = setup.run(dir, &agent);
    app.see("Mock Fast");
    app.send("first");
    app.question("Pick a name");
    app.keys("李雷\t\r");
    app.see("welcome 李雷");
    app.send("second");
    app.question("Pick a name");
    app.keys(crate::ESC);
    app.see("form cancelled");
    app.gone("Working…");
    app.send("/exit");
    assert!(app.ended());
    stop_host(app.dir.path());
}

#[test]
fn a_pending_permission_can_be_left_and_safely_rejoined_in_one_terminal() {
    let dir = tempfile::tempdir().expect("dir");
    let (setup, _) = setup(dir.path());
    let scenario = json!({"turns":[
        {"match":"ask before editing","steps":[{"permission":{
            "tool_call":{"toolCallId":"edit","title":"Review before editing","kind":"edit"},
            "on":{"reject_once":[{"text":"rejected by user"}],"allow_once":[{"text":"unexpected approval"}],"cancelled":[{"text":"unexpected cancellation"}]}
        }}]},
        {"match":"","steps":[{"text":"other reply"}]}
    ]});
    std::fs::write(dir.path().join("host-scenario.json"), scenario.to_string()).expect("scenario");
    let mut app = setup.args(&["--agent", "local:mock"]).start_bare(dir);
    app.see("Mock Fast");
    app.send("first conversation");
    app.see("other reply");
    app.gone("esc to interrupt");
    app.send("/new");
    app.gone("other reply");
    app.see("Mock Fast");
    app.send("ask before editing");
    app.question("Do you want to make this change?");
    app.keys("\x1bs");
    app.see("Resume a conversation");
    app.see("first conversation");
    app.keys(crate::ESC);
    app.question("Do you want to make this change?");
    app.keys("\x1bs");
    app.see("first conversation");
    app.keys("first conversation\r");
    app.see("Continue in background");
    app.keys("background\r");
    app.see("other reply");
    app.send("/attach");
    app.see("waiting");
    app.keys("\r");
    app.question("Do you want to make this change?");
    app.keys("3");
    app.see("rejected by user");
    assert!(!app.text().contains("unexpected"), "{}", app.text());
    app.send("/exit");
    assert!(app.ended());
    stop_host(app.dir.path());
}

#[test]
fn agent_picker_reports_running_turns_and_reopens_the_same_session() {
    let mut app = managed(
        tempfile::tempdir().expect("directory"),
        &["--agent", "local:mock"],
    );
    app.see("Mock Fast");
    app.send("slow job");
    app.see("Working");
    app.send("/bg");
    app.see("1 running");
    app.keys("\x1bs");
    app.see("local:mock");
    app.keys("\r");
    app.see("Slow work done");
    app.send("/exit");
    assert!(app.ended());
    stop_host(app.dir.path());
}
