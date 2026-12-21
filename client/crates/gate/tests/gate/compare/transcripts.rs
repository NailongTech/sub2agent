//! Names, project files and transcripts.

use std::io::Read;
use std::path::Path;

use base64::Engine;
use serde_json::{Value, json};
use sub_gate::*;

use super::go::{self, Go};
use super::random;
use super::tree::Tree;

#[test]
fn names_and_paths_are_judged_as_in_go() {
    let Some(mut go) = go::start() else { return };
    let mut r = random(10);
    const PARTS: [&str; 30] = [
        "a",
        "B",
        "9",
        ".",
        "..",
        "/",
        "/",
        "-",
        "_",
        "_",
        " ",
        "ü",
        "文",
        "\0",
        "\n",
        "\\",
        ":",
        "*",
        "**/",
        "?",
        "[a-c]",
        "[^a]",
        "[",
        "]",
        ".jsonl",
        ".json",
        "subagents/",
        ".ssh",
        "/home/u",
        "~",
    ];
    for i in 0..20_000 {
        let (a, b) = (r.text(&PARTS, 5), r.text(&PARTS, 5));
        let long = a.repeat(1 + 60 * usize::from(i % 50 == 0));
        let mut ask = |op: &str, a: &str, b: &str| go.ask(&json!({"op": op, "a": a, "b": b}));
        assert_eq!(
            ask("session_id", &long, ""),
            valid_session_id(&long),
            "{long:?}"
        );
        assert_eq!(ask("subpath", &long, ""), valid_subpath(&long), "{long:?}");
        assert_eq!(
            ask("sanitize", &long, ""),
            sanitize_tool_name(&long),
            "{long:?}"
        );
        assert_eq!(ask("match", &a, &b), glob_match(&a, &b), "{a:?} {b:?}");
        let (root, home) = (format!("/{a}"), Path::new("/home/u"));
        for b in [b.clone(), format!("/{a}/{b}"), format!("/{b}")] {
            let go = ask("inside", &root, &b);
            assert_eq!(
                go,
                inside_dir(Path::new(&root), Path::new(&b)),
                "{root:?} {b:?}"
            );
        }
        let target = format!(
            "/home/u/{}",
            r.pick(&[".ssh", ".aws", ".gnupgx", ".config/sub2agent"])
        );
        for t in [
            format!("{target}{b}"),
            format!("{target}/{b}"),
            format!("/{a}/{b}"),
        ] {
            let go = ask("sensitive", "/home/u", &t);
            assert_eq!(go, sensitive_path(home, Path::new(&t)), "{t:?}");
        }
    }
}

#[test]
fn project_keys_and_titles_are_those_of_go() {
    let Some(mut go) = go::start() else { return };
    let t = Tree::new();
    let long = "ü/long name.".repeat(30);
    for p in [
        t.ws.clone(),
        t.ws.join("srcl"),
        t.ws.join("sp ace"),
        t.ws.join("not-there"),
        t.ws.join(&long),
        "/a/文 b".into(),
    ] {
        let key = go.ask(&json!({"op": "project_key", "a": p}));
        assert_eq!(key, claude_project_key(&p), "{p:?}");
    }
    let mut r = random(11);
    const LINES: [&str; 14] = [
        r#"{"type":"user","message":{"content":"first  question\n ü"}}"#,
        r#"{"type":"user","message":{"content":[{"type":"image"},{"type":"text","text":"in parts"}]}}"#,
        r#"{"type":"user","message":{"content":[{"type":"image"}]}}"#,
        r#"{"type":"user","message":{"content":[]}}"#,
        r#"{"type":"user","message":{"content":[5]}}"#,
        r#"{"type":"user","message":{"content":null}}"#,
        r#"{"type":"user"}"#,
        r#"{"type":"user","isMeta":true,"message":{"content":"meta"}}"#,
        r#"{"type":"user","isMeta":"x","message":{"content":"odd"}}"#,
        r#"{"type":"user","message":{"content":"<command>"}}"#,
        r#"{"type":"user","message":{"content":"  "}}"#,
        r#"{"type":"assistant","message":{"content":"answer"}}"#,
        "not json",
        "",
    ];
    let file = t.ws.join("t.jsonl");
    for _ in 0..500 {
        let text: Vec<&str> = (0..5).map(|_| r.pick(&LINES)).collect();
        std::fs::write(&file, text.join("\n")).unwrap();
        for max in [1, 5, 60] {
            let title = go.ask(&json!({"op": "title", "a": file, "n": max}));
            let ours = transcript_title(&file, max).unwrap_or_default();
            assert_eq!(title, ours, "{max} {text:?}");
        }
    }
    assert_eq!(transcript_title(&t.ws.join("none"), 5), None);
}

fn git(ws: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(ws)
        .env("GIT_AUTHOR_DATE", "2020-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2020-01-01T00:00:00Z")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn the_same_project_files_are_sent_as_in_go() {
    let Some(mut go) = go::start() else { return };
    let t = Tree::new();
    let settings = r#"{"model":"opus","effortLevel":"high","language":"de","outputStyle":"a b",
        "alwaysThinkingEnabled":true,"env":{"A":"1"},"hooks":{},"permissions":{"allow":["Bash"]}}"#;
    for (f, text) in [
        ("CLAUDE.md", "rules\n"),
        ("AGENTS.md", "rules\n"),
        ("GEMINI.md", "other ü\n"),
        ("CLAUDE.local.md", "  \n"),
        (".claude/CLAUDE.md", "nested\n"),
        (".claude/commands/b.md", "b"),
        (".claude/commands/a.md", "a"),
        (".claude/commands/sub/c.md", "c"),
        (".claude/commands/run.sh", "no"),
        (".claude/agents/x.md", "x"),
        (".claude/rules/.hidden.md", "h"),
        (".gemini/commands/g.toml", "g"),
        (".gemini/commands/g.md", "no"),
        (".claude/skills/one/SKILL.md", "skill one"),
        (".claude/skills/one/z/run.py", "x"),
        (".claude/skills/one/a.txt", "x"),
        (".claude/skills/one/.git/config", "x"),
        (".claude/skills/none/readme", "x"),
        (".claude/skills/file", "x"),
        (".agents/skills/two ü/SKILL.md", "skill two"),
        (".claude/settings.json", settings),
        (
            ".claude/settings.local.json",
            r#"{"model":"sonnet","language":"a\nb"}"#,
        ),
        (
            ".codex/config.toml",
            "model = \"gpt-5\"\nmodel_verbosity = \"loud\"\nweb_search = \"live\"\n\
             project_doc_max_bytes = 100\nproject_doc_fallback_filenames = [\"A.md\"]\n\
             notify = [\"sh\"]\n[mcp_servers.x]\ncommand = \"sh\"\n",
        ),
    ] {
        t.put(&format!("ws/{f}"), text);
    }
    t.put("ws/.claude/commands/big.md", "x".repeat((512 << 10) + 1));
    t.put("ws/.claude/commands/latin.md", b"caf\xe9\xff");
    for i in 0..40 {
        t.put(&format!("ws/.claude/skills/many/f{i:02}"), "x");
    }
    t.put("ws/.claude/skills/many/SKILL.md", "many");
    let link = |to: &str, at: &str| {
        std::fs::create_dir_all(t.ws.join(at).parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(to, t.ws.join(at)).unwrap();
    };
    link("../.ssh/id_rsa", "AGENTS.override.md");
    link("../../../.ssh/id_rsa", ".claude/commands/key.md");
    link("../../../.ssh", ".claude/commands/keys");
    link("../../../.ssh/id_rsa", ".claude/skills/one/key");
    link("one", ".claude/skills/linked");
    link("../../.ssh", ".codex/skills");

    let policy = Policy {
        shell: Shell::Deny,
        deny_paths: vec!["src/deny.txt".into(), ".claude/agents".into()],
        add_dirs: vec![],
    };
    let gate = Gate::new(&t.ws, Some(&t.home), policy).unwrap();
    let mut check = |expect: &str| {
        for agent in ["claude", "codex", "gemini"] {
            for parts in [
                [true; 3],
                [true, false, false],
                [false, true, false],
                [false; 3],
            ] {
                let theirs =
                    go.ask(&json!({"op": "sync", "root": t.ws, "home": t.home, "deny": ["src/deny.txt", ".claude/agents"], "agent": agent, "parts": parts}));
                let [instructions, skills, safe_settings] = parts;
                let parts = ProjectSync {
                    instructions,
                    skills,
                    safe_settings,
                };
                let ours = collect_project_sync(&gate, agent, parts).unwrap();
                let ours = serde_json::to_value(ours).unwrap();
                assert_eq!(theirs, ours, "{agent} {parts:?}");
                assert!(ours.to_string().contains(expect));
                assert!(!ours.to_string().contains(super::tree::KEY));
            }
        }
    };
    std::fs::remove_dir_all(t.ws.join(".git")).unwrap();
    check("");
    git(&t.ws, &["init", "-q", "-b", "main"]);
    check("No commits yet on main");
    git(&t.ws, &["add", "a.txt", "src/main.rs"]);
    git(&t.ws, &["commit", "-q", "-m", "first ü"]);
    t.put("ws/a.txt", "changed");
    check("first ü");
}

fn sha(b: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(b)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The frames with their data unpacked: compressors may differ.
fn unpacked(frames: Value) -> Value {
    let Value::Array(mut frames) = frames else {
        panic!("{frames}")
    };
    for f in &mut frames {
        let Some(data) = f.get("data_b64").and_then(Value::as_str) else {
            continue;
        };
        let mut data = base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap();
        if f["encoding"] == "gzip" {
            let packed = std::mem::take(&mut data);
            flate2::read::GzDecoder::new(&*packed)
                .read_to_end(&mut data)
                .unwrap();
        }
        f["data_b64"] = json!([data.len(), sha(&data)]);
    }
    frames.into()
}

/// Without digits: a new codex file is named by the time.
fn no_digits(s: &str) -> String {
    s.chars().filter(|c| !c.is_ascii_digit()).collect()
}

fn append_both(go: &mut Go, trees: [&Tree; 2], m: &TranscriptMirror, p: &Value) {
    let theirs = go.ask(&json!({"op": "append", "append": p}));
    let ours = m.append(&serde_json::from_value(p.clone()).unwrap());
    let path = theirs["path"].as_str().unwrap();
    match &ours {
        Ok(at) => {
            let path = trees[0].plain(&path.into());
            let at = trees[1].plain(&at.to_str().unwrap().into());
            assert_eq!(
                no_digits(path.as_str().unwrap()),
                no_digits(at.as_str().unwrap())
            );
        }
        Err(e) => {
            assert_ne!(theirs["error"], "", "{p}: {e}");
            let diverged = matches!(e, TranscriptError::Diverged(_));
            assert_eq!(theirs["diverged"], diverged, "{p}: {theirs} {e}");
        }
    }
    // Go leaves an empty file behind when the server would continue one that
    // is not here.
    let text = |k: &str| p[k].as_str().unwrap().to_string();
    let at = m.native_path(&text("agent"), &text("session_id"), &text("subpath"));
    let left = Path::new(path);
    if ours.is_err() && at.is_ok_and(|at| !at.exists()) && left.exists() {
        assert_eq!(std::fs::read(left).unwrap(), b"");
        std::fs::remove_file(left).unwrap();
        let mut dirs = left.ancestors().skip(1);
        while dirs.next().is_some_and(|d| std::fs::remove_dir(d).is_ok()) {}
    }
    let [a, b] = trees.map(|t| {
        t.state()
            .into_iter()
            .map(|(k, v)| (no_digits(&k), v))
            .collect::<Vec<_>>()
    });
    let odd = a.iter().zip(&b).find(|(a, b)| a != b);
    let odd = format!("{odd:?}").chars().take(400).collect::<String>();
    assert!(a == b, "{theirs} {ours:?} {odd}");
}

#[test]
fn transcripts_are_written_and_sent_as_in_go() {
    let Some(mut go) = go::start() else { return };
    let mut r = random(12);
    for agent in ["claude", "codex", "pi", "a/b", ""] {
        for gzip in [false, true] {
            let trees = [Tree::new(), Tree::new()];
            let [theirs, ours] = &trees;
            for t in &trees {
                // A codex session that was already here.
                let old = ".codex/sessions/2020/01/02/rollout-2020-01-02T03-04-05-old.jsonl";
                t.put(old, "{\"n\":0}\n");
            }
            go.ask(
                &json!({"op": "mirror", "home": theirs.home, "root": theirs.ws,
                "agent": agent, "gzip": gzip}),
            );
            let mut m = TranscriptMirror::new(&ours.home, &ours.ws, agent);
            m.gzip = gzip;
            let place = |sid: &str, sub: &str| {
                m.native_path(agent, sid, sub)
                    .ok()
                    .and_then(|p| std::fs::read(p).ok())
                    .unwrap_or_default()
            };
            const SIDS: [&str; 8] = ["s1", "s1", "s1", "old", "..", "a/b", "", ".x"];
            const SUBS: [&str; 8] = [
                "",
                "",
                "",
                "subagents/agent-1.jsonl",
                "subagents/agent-1.jsonl",
                "../x.jsonl",
                "x",
                "/etc/x.jsonl",
            ];
            let huge = "y".repeat(700_000);
            let lines = ["{\"a\":1}", "ü", "", "two\nin one", &huge];
            for i in 0..60 {
                let (sid, sub) = (r.pick(&SIDS), r.pick(&SUBS));
                let have = place(sid, sub);
                let offset = match r.below(6) {
                    0 => 0,
                    1 => have.len() as i64 - 1,
                    2 => have.len() as i64 + 1,
                    _ => have.len() as i64,
                };
                let known = &have[..have.len().min(offset.max(0) as usize)];
                let hash = [sha(known), sha(known), String::new(), sha(b"other")];
                let hash = &hash[r.below(4)];
                let n = r.below(4);
                let lines: Vec<&str> = (0..n).map(|_| r.pick(&lines)).collect();
                let from = if i % 15 == 0 { "other" } else { agent };
                let p = json!({"agent": from, "session_id": sid, "subpath": sub,
                    "offset": offset, "prefix_sha256": hash, "lines": lines});
                append_both(&mut go, [theirs, ours], &m, &p);

                // And back: the server has some of it. The last line may be
                // unfinished.
                if i % 10 == 0 {
                    for t in &trees {
                        for f in [".claude/projects", ".local/share", ".codex/sessions/2020"] {
                            cut_lines(&t.home.join(f));
                        }
                    }
                }
                let have = place(sid, sub);
                let offset = [0, have.len() / 2, have.len(), have.len() + 1][r.below(4)];
                let hash = [sha(&have[..offset.min(have.len())]), String::new()];
                let need = json!({"session_id": sid, "subpath": sub, "offset": offset,
                    "prefix_sha256": hash[usize::from(r.below(5) == 0)]});
                send_both(&mut go, &m, &need);
            }
            same_times(theirs, ours);
            for limit in [0, 1, 10] {
                let mut lists = [(); 2].map(|()| Value::Null);
                lists[0] = go.ask(
                    &json!({"op": "local", "home": theirs.home, "root": theirs.ws,
                    "agent": agent, "n": limit}),
                );
                lists[1] = json!(local_transcripts(&ours.home, agent, &ours.ws, limit));
                for l in &mut lists {
                    if l.is_null() {
                        *l = json!([]);
                    }
                    for f in l.as_array_mut().unwrap() {
                        f["mtime"] = 0.into(); // written a moment apart
                    }
                }
                assert_eq!(lists[0], lists[1], "{agent} {limit}");
            }
        }
    }
}

/// Gives every file of our tree the time of the same file in Go's. The two
/// trees are written a moment apart, sometimes on both sides of a second,
/// and the listings order sessions by time.
fn same_times(theirs: &Tree, ours: &Tree) {
    let keys = [&theirs.ws, &ours.ws].map(|ws| claude_project_key(ws));
    copy_times(&theirs.home, &ours.home, &keys);
}

/// Claude's folder for a project is named after the project's path, which
/// differs between the trees.
fn copy_times(from: &Path, to: &Path, keys: &[String; 2]) {
    let Ok(entries) = std::fs::read_dir(from) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let target = if name.to_str() == Some(keys[0].as_str()) {
            to.join(&keys[1])
        } else {
            to.join(&name)
        };
        let source = entry.path();
        let Ok(md) = std::fs::symlink_metadata(&source) else {
            continue;
        };
        if md.is_dir() {
            copy_times(&source, &target, keys);
        } else if md.is_file() {
            let file = std::fs::File::options().append(true).open(&target);
            if let (Ok(file), Ok(time)) = (file, md.modified()) {
                file.set_modified(time).unwrap();
            }
        }
    }
}

/// The two trees were written on both sides of a second, so the newest
/// session differed and the listings did too.
#[test]
fn listings_are_compared_at_equal_times() {
    let Some(mut go) = go::start() else { return };
    let trees = [Tree::new(), Tree::new()];
    let [theirs, ours] = &trees;
    let start = std::time::SystemTime::now() - std::time::Duration::from_secs(100);
    for (tree, newest) in [(theirs, "s1"), (ours, "old")] {
        let m = TranscriptMirror::new(&tree.home, &tree.ws, "claude");
        for sid in ["s1", "old"] {
            let path = m.native_path("claude", sid, "").unwrap();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "{}\n").unwrap();
            let age = if sid == newest { 0 } else { 10 };
            let time = start - std::time::Duration::from_secs(age);
            std::fs::File::options()
                .append(true)
                .open(&path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        }
    }
    same_times(theirs, ours);
    let go_list = go.ask(
        &json!({"op": "local", "home": theirs.home, "root": theirs.ws, "agent": "claude", "n": 1}),
    );
    let mut lists = [
        go_list,
        json!(local_transcripts(&ours.home, "claude", &ours.ws, 1)),
    ];
    for l in &mut lists {
        for f in l.as_array_mut().unwrap() {
            f["mtime"] = 0.into();
        }
    }
    assert_eq!(lists[0], lists[1]);
    assert_eq!(lists[0][0]["session_id"], "s1");
}

/// Adds an unfinished line to every file.
fn cut_lines(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries {
        let path = e.unwrap().path();
        if path.is_dir() {
            cut_lines(&path);
        } else {
            let mut text = std::fs::read(&path).unwrap();
            text.extend(b"{\"unfinished\":");
            std::fs::write(&path, text).unwrap();
        }
    }
}

fn send_both(go: &mut Go, m: &TranscriptMirror, need: &Value) {
    let theirs = go.ask(&json!({"op": "upload", "need": need}));
    let want: TranscriptNeed = serde_json::from_value(need.clone()).unwrap();
    let mut frames = Vec::new();
    let ours = m.upload(&want, &mut |f| {
        frames.push(serde_json::to_value(f).unwrap());
        Ok(())
    });
    assert_eq!(theirs["failed"], ours.is_err(), "{need}: {ours:?}");
    let frames = unpacked(frames.into());
    assert_eq!(unpacked(theirs["frames"].clone()), frames, "{need}");

    for how in ["", "short", "fail"] {
        let theirs = go.ask(&json!({"op": "push", "need": need, "a": how}));
        let (mut posts, mut progress) = (Vec::new(), Vec::new());
        let ours = m.push(
            &want,
            &mut |at, data| {
                let data_b64 = base64::engine::general_purpose::STANDARD.encode(data);
                posts.push(json!({"offset": at, "data": data_b64}));
                match how {
                    "short" => Ok(at),
                    "fail" => Err(std::io::Error::other("post failed")),
                    _ => Ok(at + data.len() as i64),
                }
            },
            &mut |n| progress.push(n),
        );
        // Go says null for none.
        let none = posts.is_empty() && theirs["posts"].is_null();
        assert!(
            none || theirs["posts"] == json!(posts),
            "{need}: other chunks"
        );
        assert_eq!(theirs["progress"], json!(progress), "{need}");
        assert_eq!(
            theirs["error"] != "",
            ours.is_err(),
            "{need}: {theirs} {ours:?}"
        );
        let diverged = matches!(ours, Err(TranscriptError::Diverged(_)));
        assert_eq!(theirs["diverged"], diverged, "{need}: {theirs} {ours:?}");
    }
}

/// An agent name that leads out of the folder for transcripts. The name is the
/// client's own, so in Go this is no way in for the server.
#[test]
fn transcripts_of_an_agent_named_by_dots_are_refused_unlike_in_go() {
    let Some(mut go) = go::start() else { return };
    let t = Tree::new();
    go.ask(&json!({"op": "mirror", "home": t.home, "root": t.ws, "agent": ".."}));
    let p = json!({"agent": "..", "session_id": "s", "offset": 0, "lines": ["x"]});
    let theirs = go.ask(&json!({"op": "append", "append": p}));
    assert_eq!(theirs["error"], "");
    let m = TranscriptMirror::new(&t.home, &t.ws, "..");
    let ours = m.append(&serde_json::from_value(p).unwrap());
    assert!(matches!(ours, Err(TranscriptError::Refused(_))), "{ours:?}");
}

/// Chunk sizes and the limit for one line.
#[test]
fn large_transcripts_are_cut_as_in_go() {
    let Some(mut go) = go::start() else { return };
    let t = Tree::new();
    go.ask(&json!({"op": "mirror", "home": t.home, "root": t.ws, "agent": "pi"}));
    let m = TranscriptMirror::new(&t.home, &t.ws, "pi");
    let need = json!({"session_id": "big", "offset": 0});
    for sizes in [
        vec![5 << 20, 10, 3 << 20],
        vec![(16 << 20) - 1, 1],
        vec![16 << 20],
        vec![100; 60_000],
    ] {
        let text: String = sizes.iter().map(|n| "z".repeat(*n) + "\n").collect();
        t.put(".local/share/sub2agent/sessions/pi/big.jsonl", text);
        send_both(&mut go, &m, &need);
    }
}
