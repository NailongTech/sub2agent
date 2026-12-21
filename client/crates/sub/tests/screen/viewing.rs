//! Reading, selecting and copying.

use std::os::unix::fs::PermissionsExt;

use serde_json::{Value, json};

use crate::harness::{App, Setup};
use crate::{DOWN, ESC, PAGE_UP};

const CTRL_O: &str = "\x0f";
const CTRL_T: &str = "\x14";

fn reply(text: &str) -> Value {
    json!({"turns": [{"match": "", "steps": [{"text": text}]}]})
}

/// Stand-ins for the clipboard tool and the browser, which write down what
/// they were given.
fn desktop(scenario: Value) -> (App, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("dir");
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).expect("bin");
    let out = dir.path().display().to_string();
    for (name, script) in [
        (
            "wl-copy",
            format!(
                "#!/bin/sh\ncat > '{out}/copied.tmp' && mv '{out}/copied.tmp' '{out}/copied'\n"
            ),
        ),
        (
            "xdg-open",
            format!("#!/bin/sh\nprintf %s \"$1\" > '{out}/opened'\n"),
        ),
    ] {
        let path = bin.join(name);
        std::fs::write(&path, script).expect("script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("mode");
    }
    let path = format!(
        "{}:{}",
        bin.display(),
        crate::harness::path_without_agents().to_string_lossy()
    );
    let mut setup = Setup::new(scenario);
    setup.env = vec![
        ("PATH".to_string(), path),
        ("WAYLAND_DISPLAY".to_string(), "test".to_string()),
    ];
    let keep = tempfile::tempdir().expect("dir");
    let app = setup.start_in(dir);
    (app, keep)
}

fn written(app: &App, name: &str) -> String {
    let path = app.dir.path().join(name);
    app.until(&format!("{name} to be written"), |_| path.exists());
    std::fs::read_to_string(path).expect("read")
}

/// Screen position (1-based, as the mouse reports it) of `text`.
fn place(app: &App, text: &str) -> (usize, usize) {
    app.with(|s| {
        let lines: Vec<_> = s.contents().lines().map(str::to_string).collect();
        let Some(row) = lines.iter().position(|l| l.contains(text)) else {
            panic!("no {text:?} in\n{}", lines.join("\n"));
        };
        let byte = lines[row].find(text).expect("text");
        (lines[row][..byte].chars().count() + 1, row + 1)
    })
}

#[test]
fn dragging_copies_what_is_selected() {
    let (mut app, _keep) = desktop(Value::Null);
    app.send("hello wide world");
    app.see("You said: hello wide world");
    let (x, y) = place(&app, "said: hello");
    let end = x + "said: hello wide".chars().count() - 1;
    app.keys(&format!(
        "\x1b[<0;{x};{y}M\x1b[<32;{};{y}M\x1b[<32;{end};{y}M\x1b[<0;{end};{y}m",
        x + 3
    ));
    app.see("Copied 16 characters");
    assert_eq!(written(&app, "copied"), "said: hello wide");
}

#[test]
fn a_double_click_copies_a_word() {
    let (mut app, _keep) = desktop(Value::Null);
    app.send("pick wonderful words");
    app.see("You said: pick wonderful words");
    let (x, y) = place(&app, "wonderful words");
    let click = format!("\x1b[<0;{};{y}M\x1b[<0;{};{y}m", x + 2, x + 2);
    app.keys(&click.repeat(2));
    app.see("Copied 9 characters");
    assert_eq!(written(&app, "copied"), "wonderful");
}

#[test]
fn a_ctrl_click_opens_only_web_links() {
    let (mut app, _keep) = desktop(reply(
        "See https://example.com/docs?a=1, or file:///etc/passwd.",
    ));
    app.send("where?");
    app.see("passwd.");
    let (x, y) = place(&app, "file:///etc");
    app.keys(&format!("\x1b[<16;{x};{y}M\x1b[<16;{x};{y}m"));
    let (x, y) = place(&app, "example.com");
    app.keys(&format!("\x1b[<16;{x};{y}M\x1b[<16;{x};{y}m"));
    assert_eq!(written(&app, "opened"), "https://example.com/docs?a=1");
}

#[test]
fn copy_offers_the_code_of_a_reply() {
    let (mut app, _keep) = desktop(reply("Run this:\n\n```sh\nmake check\n```\n\nThen this."));
    app.send("how?");
    app.see("Then this.");
    app.keys("/copy\r");
    app.see("The whole reply");
    app.see("make check");
    app.keys(DOWN);
    app.keys("\r");
    app.see("Copied 11 characters");
    assert_eq!(written(&app, "copied"), "make check\n");
    app.keys("/copy 9\r");
    app.see("There is no such reply");
}

#[test]
fn export_saves_markdown_and_never_overwrites() {
    let mut app = App::mock(Value::Null);
    app.send("keep this");
    app.see("You said: keep this");
    app.keys("/export notes.md\r");
    app.see("Saved");
    let text = std::fs::read_to_string(app.dir.path().join("notes.md")).expect("file");
    assert!(text.contains("## You\n\nkeep this"), "{text}");
    assert!(text.contains("You said: keep this"), "{text}");
    app.keys("/export notes.md\r");
    app.see("Not saved");
    app.keys("/export\r");
    app.see("Copy to the clipboard");
    app.see("Save as conversation-");
    app.keys(ESC);
    app.gone("Copy to the clipboard");
}

#[test]
fn the_transcript_mode_searches_and_goes_back() {
    let mut app = App::mock(Value::Null);
    for word in [
        "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf",
    ] {
        app.send(word);
        app.see(&format!("You said: {word}"));
    }
    app.keys(CTRL_O);
    app.see("Transcript · / search");
    app.keys("/bravo\r");
    app.see("\"bravo\" · n next");
    app.until("the match on top", |s| {
        s.contents()
            .lines()
            .nth(1)
            .is_some_and(|l| l.contains("bravo"))
    });
    app.keys("n");
    app.until("the answer next", |s| {
        s.contents()
            .lines()
            .nth(1)
            .is_some_and(|l| l.contains("The user said \"bravo\""))
    });
    app.keys("n");
    app.until("the reply next", |s| {
        s.contents()
            .lines()
            .nth(1)
            .is_some_and(|l| l.contains("You said: bravo"))
    });
    // From the last match back to the first.
    app.keys("n");
    app.until("the first match again", |s| {
        s.contents()
            .lines()
            .nth(1)
            .is_some_and(|l| l.contains("❯ bravo"))
    });
    app.keys("/zulu\r");
    app.see("Not found: \"zulu\"");
    app.keys("q");
    app.see("for shortcuts");
}

#[test]
fn the_prompt_stays_on_top_and_new_messages_are_counted() {
    let long: String = (1..=40).map(|n| format!("line {n}\n\n")).collect();
    let mut app = App::mock(json!({"turns": [{"match": "", "steps": [
        {"text": long},
        {"sleep_ms": 1500},
        {"update": {"sessionUpdate": "tool_call", "toolCallId": "t", "title": "Late tool",
                    "kind": "read", "status": "completed"}},
        {"update": {"sessionUpdate": "tool_call", "toolCallId": "u", "title": "Later tool",
                    "kind": "read", "status": "completed"}}
    ]}]}));
    app.send("long please");
    app.see("line 40");
    app.keys(PAGE_UP);
    app.until("the prompt on top", |s| {
        s.contents()
            .lines()
            .next()
            .is_some_and(|l| l.starts_with("❯ long please"))
    });
    app.see("2 new messages");
    app.gone("Late tool");
    // A click on the prompt goes to it.
    app.keys("\x1b[<0;3;1M\x1b[<0;3;1m");
    app.until("the prompt in its place", |s| {
        let lines: Vec<_> = s.contents().lines().map(str::to_string).collect();
        lines[0].starts_with("❯ long please") && lines[2].contains("line 1")
    });
}

#[test]
fn ctrl_t_shows_the_checklist() {
    let mut app = App::mock(json!({"turns": [{"match": "", "steps": [
        {"update": {"sessionUpdate": "plan", "entries": [
            {"content": "write the tests", "priority": "high", "status": "in_progress"}]}},
        {"text": "on it"}
    ]}]}));
    app.send("plan");
    app.see("on it");
    app.keys(CTRL_T);
    app.until("two checklists", |s| {
        s.contents().matches("write the tests").count() == 2
    });
    app.keys(CTRL_T);
    app.until("one checklist", |s| {
        s.contents().matches("write the tests").count() == 1
    });
}

#[test]
fn a_click_answers_a_question() {
    let mut app = App::mock(json!({"turns": [{"match": "", "steps": [
        {"permission": {
            "tool_call": {"toolCallId": "t", "title": "Wipe the disk", "kind": "execute"},
            "options": [{"optionId": "yes", "name": "Yes", "kind": "allow_once"},
                        {"optionId": "no", "name": "No", "kind": "reject_once"}],
            "on": {"yes": [{"text": "WIPED"}], "no": [{"text": "kept"}]}
        }}
    ]}]}));
    app.send("go");
    app.question("Do you want to run this command?");
    let (x, y) = place(&app, "2. No");
    app.keys(&format!("\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m"));
    app.see("kept");
}
