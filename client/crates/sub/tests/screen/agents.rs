//! `/agent`: switching to another agent of config.toml, through the Local
//! Host, with or without the conversation.

use std::process::Command;

use serde_json::{Value, json};

use crate::harness::{App, Setup, mock_agent};

/// A config with two mock agents, and the first agent's scenario.
fn setup(dir: &tempfile::TempDir) -> Setup {
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).expect("config dir");
    let second = dir.path().join("second.json");
    let scenario = json!({"turns": [
        {"match": "pineapple", "steps": [{"text": "Handed over"}]},
        {"match": "", "steps": [{"text": "Second here"}]},
    ]});
    std::fs::write(&second, scenario.to_string()).expect("scenario");
    let agent = |scenario: &std::path::Path| {
        let command = [
            mock_agent().display().to_string(),
            "--scenario".into(),
            scenario.display().to_string(),
        ];
        serde_json::to_string(&command).expect("json")
    };
    let text = format!(
        "[[local.agents]]\nid = \"second\"\nname = \"Second\"\ncommand = {}\n",
        agent(&second)
    );
    std::fs::write(config.join("config.toml"), text).expect("config");
    let mut setup =
        Setup::new(json!({"turns": [{"match": "", "steps": [{"text": "First here"}]}]}));
    setup.env = vec![
        ("HOME".into(), dir.path().display().to_string()),
        (
            "XDG_RUNTIME_DIR".into(),
            dir.path().join("run").display().to_string(),
        ),
    ];
    setup
}

/// Quits, which ends the agent's session, then stops the Local Host the
/// switch started.
fn stop_host(mut app: App) {
    app.send("/exit");
    assert!(app.ended(), "sub-next failed");
    let output = Command::new(env!("CARGO_BIN_EXE_sub-next"))
        .args(["host", "stop", "--config"])
        .arg(app.dir.path().join("config/config.toml"))
        .env("HOME", app.dir.path())
        .env("XDG_RUNTIME_DIR", app.dir.path().join("run"))
        .output()
        .expect("sub-next host stop");
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "host stop: {text}");
}

fn switch(app: &mut App, handover: &str) {
    app.send("pineapple");
    app.see("First here");
    app.send("/agent");
    app.see("Second");
    app.keys("Second");
    app.keys("\r");
    app.see("Hand over this conversation");
    app.keys(handover);
    app.keys("\r");
    app.see("Switching to Second");
}

#[test]
fn agent_switches_and_hands_over_the_conversation() {
    let dir = tempfile::tempdir().expect("dir");
    let mut app = setup(&dir).start_in(dir);
    app.see("Mock Fast");
    switch(&mut app, "Hand");
    app.gone("First here");
    app.send("next question");
    app.see("Handed over");
    app.gone("pineapple");
    stop_host(app);
}

#[test]
fn agent_switches_without_the_conversation() {
    let dir = tempfile::tempdir().expect("dir");
    let mut app = setup(&dir).start_in(dir);
    app.see("Mock Fast");
    switch(&mut app, "fresh");
    app.send("next question");
    app.see("Second here");
    stop_host(app);
}

#[test]
fn agent_is_hidden_without_other_agents() {
    // No config, and no agent program on PATH.
    let mut setup = Setup::new(Value::Null);
    setup.env = vec![("PATH".into(), "/usr/bin:/bin".into())];
    let mut app = setup.start();
    app.see("Mock Fast");
    app.keys("/");
    app.see("/settings");
    app.keys("agen");
    app.see("❯ /agen");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!app.text().contains("/agent"), "{}", app.text());
}

/// A client killed outright must not leave its Host relay behind: the relay
/// would keep the session attached, and the Host would never stop or idle.
#[test]
fn a_killed_client_leaves_no_session_attached() {
    let dir = tempfile::tempdir().expect("dir");
    let mut app = setup(&dir).start_in(dir);
    app.see("Mock Fast");
    switch(&mut app, "fresh");
    app.send("next question");
    app.see("Second here");
    crate::harness::signal("KILL", app.pid());
    assert!(!app.ended(), "sub-next exited on its own");
    let start = std::time::Instant::now();
    loop {
        let output = Command::new(env!("CARGO_BIN_EXE_sub-next"))
            .args(["host", "stop", "--config"])
            .arg(app.dir.path().join("config/config.toml"))
            .env("HOME", app.dir.path())
            .env("XDG_RUNTIME_DIR", app.dir.path().join("run"))
            .output()
            .expect("sub-next host stop");
        if output.status.success() {
            break;
        }
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(start.elapsed().as_secs() < 10, "host stop: {text}");
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}
