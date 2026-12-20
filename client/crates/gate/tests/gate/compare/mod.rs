//! The Go gate and this one on the same input.
//!
//! What Go refuses must be refused here. What Go allows must be allowed here
//! with the same output and the same files afterwards, except for the cases
//! named in [`Stricter`].

mod go;
mod tools;
mod transcripts;
mod tree;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use sub_gate::{Cancel, Policy, Runtime, Shell, ToolCall};

use go::{Go, Random};
use tree::Tree;

const DENY: [&str; 3] = ["secrets", "~/private", "src/deny.txt"];
const ADD: [&str; 1] = ["~/add"];

/// Where this gate refuses what the Go gate allowed. Nothing else may differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Stricter {
    /// `.SSH` is the same folder as `.ssh` on many file systems.
    LetterCase,
    /// Text arguments of a wrong type or missing were taken as empty.
    Arguments,
    /// Deleting the (empty) workspace folder itself.
    DeletedWorkspace,
}

/// A tool call's answer.
#[derive(Clone, Debug, PartialEq)]
struct Answer {
    content: Value,
    error: bool,
}

impl Answer {
    fn text(&self) -> &str {
        self.content[0]["text"].as_str().unwrap_or("")
    }

    fn denied(&self) -> bool {
        self.error && self.text().starts_with("denied by local policy")
    }
}

struct Pair {
    go: Go,
    go_tree: Tree,
    tree: Tree,
    rt: Runtime,
    seen: BTreeMap<Stricter, usize>,
}

impl Pair {
    /// `None` when there is no Go to compare with.
    fn new(shell: &'static str, profile: &str) -> Option<Pair> {
        let mut go = go::start()?;
        let (go_tree, tree) = (Tree::new(), Tree::new());
        assert_eq!(go_tree.base().len(), tree.base().len());
        let defs = go.ask(&json!({
            "op": "runtime", "root": go_tree.ws, "home": go_tree.home, "agent": "claude",
            "profile": profile, "shell": shell, "deny": DENY, "add": ADD,
        }));
        let policy = Policy {
            shell: shell.parse::<Shell>().unwrap(),
            deny_paths: DENY.map(String::from).into(),
            add_dirs: ADD.map(String::from).into(),
        };
        let rt = Runtime::new(&tree.ws, Some(&tree.home), "claude", profile, policy).unwrap();
        assert_eq!(serde_json::to_value(rt.tool_defs()).unwrap(), defs);
        Some(Pair {
            go,
            go_tree,
            tree,
            rt,
            seen: BTreeMap::new(),
        })
    }

    /// Both answers, with `BASE` for each side's own folder.
    fn ask(&mut self, name: &str, args: &Value, cancel_ms: u64) -> (Answer, Answer) {
        let go = self.go.ask(&json!({
            "op": "call", "name": name, "arguments": self.go_tree.fill_in(args),
            "cancel_ms": cancel_ms,
        }));
        let go = Answer {
            content: self.go_tree.plain(&go["content"]),
            error: go["is_error"] == true,
        };
        let cancel = Cancel::default();
        if cancel_ms > 0 {
            let cancel = cancel.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(cancel_ms));
                cancel.cancel();
            });
        }
        let call = ToolCall {
            call_id: "1".into(),
            name: name.into(),
            arguments: self.tree.fill_in(args),
        };
        let r = self.rt.execute(&call, &cancel);
        let rust = Answer {
            content: self.tree.plain(&r.content),
            error: r.is_error,
        };
        (go, rust)
    }

    /// Compares one call and what it did to the files.
    fn same(&mut self, name: &str, args: Value) {
        let before = self.go_tree.state();
        let (mut go, mut rust) = self.ask(name, &args, 0);
        // The two ends of a pipe may write in either order.
        let piped = args["command"].as_str().is_some_and(|c| c.contains('|'));
        for _ in 0..20 {
            if go == rust || !piped {
                break;
            }
            (go, rust) = self.ask(name, &args, 0);
        }
        let (go_files, files) = (self.go_tree.state(), self.tree.state());
        let case = format!("{name} {args}\n  go:   {go:?}\n  rust: {rust:?}");
        assert!(!go.denied() || rust.error, "Go refuses this: {case}");
        let same = go.denied() && rust.denied() || go == rust || similar(&go, &rust);
        if same && go_files == files {
            return;
        }
        // A difference: allowed only if it is this side that refused, and
        // for a known reason.
        assert!(rust.error, "differs: {case}");
        assert_eq!(before, files, "refused but changed files: {case}");
        let why = reason(name, &args, &rust);
        *self
            .seen
            .entry(why.unwrap_or_else(|| panic!("stricter for no known reason: {case}")))
            .or_default() += 1;
        if go_files != files {
            self.go_tree.reset();
            self.tree.reset();
        }
    }

    /// Compares a search: in any order, both must find the same.
    fn same_search(&mut self, name: &str, args: &Value) {
        let (go, rust) = self.ask(name, args, 0);
        let case = format!("{name} {args}\n  go:   {go:?}\n  rust: {rust:?}");
        assert_eq!(go.denied(), rust.denied(), "{case}");
        if go.denied() || go.error && go == rust || similar(&go, &rust) {
            return;
        }
        let mut lines: Vec<&str> = go.text().split('\n').collect();
        // Go leaves out a link that leads to a secret. Its own name is none.
        let mut found: Vec<&str> = Vec::new();
        for line in rust.text().split('\n') {
            let path = self.go_tree.fill_in(&line.into());
            let link = Path::new(path.as_str().unwrap()).is_symlink();
            if !(link && self.go_refuses(&path)) {
                found.push(line);
            }
        }
        if found.is_empty() {
            found.push("(no matches)");
        }
        lines.sort_unstable();
        found.sort_unstable();
        assert_eq!(lines, found, "{case}");
        assert_eq!(go.error, rust.error, "{case}");
    }

    fn go_refuses(&mut self, path: &Value) -> bool {
        let read = json!({"op": "call", "name": "Read", "arguments": {"file_path": path}});
        let text = self.go.ask(&read)["content"][0]["text"].clone();
        text.as_str()
            .is_some_and(|t| t.starts_with("denied by local policy"))
    }

    /// Nothing but these may have been refused only here.
    fn finish(self, expected: &[Stricter]) {
        for why in self.seen.keys() {
            assert!(expected.contains(why), "{:?}", self.seen);
        }
    }
}

/// A seed for the generated cases: always the same, unless one is given to
/// look further.
fn random(fixed: u64) -> Random {
    let given = std::env::var("SUB_GATE_SEED").ok();
    let given: u64 = given.map_or(0, |s| s.parse().unwrap());
    Random(fixed + (given << 32))
}

/// Both failed in the system, which Go and Rust say in their own words.
fn similar(go: &Answer, rust: &Answer) -> bool {
    let system = |a: &Answer| {
        let t = a.text();
        let t = t
            .strip_prefix("apply_patch read ")
            .map_or(t, |t| t.split_once(": ").map_or(t, |(_, why)| why));
        let op = t.split(' ').next().unwrap_or("");
        a.error
            && [
                "open",
                "read",
                "mkdir",
                "remove",
                "lstat",
                "chdir",
                "fork/exec",
            ]
            .contains(&op)
    };
    system(go) && system(rust)
}

/// Why only this side refused, if for a known reason.
fn reason(name: &str, args: &Value, rust: &Answer) -> Option<Stricter> {
    let file = args["file_path"].as_str().or(args["path"].as_str());
    let patch = args["input"].as_str().unwrap_or("");
    if rust.denied() {
        let stores = [".ssh", ".aws", ".gnupg", "secrets", "private", "deny.txt"];
        let named = format!("{}/{patch}", file.unwrap_or(""));
        if named
            .split(['/', '\\', '\n', ' '])
            .any(|c| !stores.contains(&c) && stores.contains(&&*c.to_lowercase()))
        {
            return Some(Stricter::LetterCase);
        }
        if rust.text().ends_with("is the workspace") {
            return Some(Stricter::DeletedWorkspace);
        }
        return None;
    }
    let needed: &[&str] = match name {
        "Read" | "read_file" => &["file_path"],
        "Write" => &["file_path", "content"],
        "Edit" => &["file_path", "old_string", "new_string"],
        _ => &[],
    };
    let wrong = !args.is_object()
        || needed
            .iter()
            .any(|k| !args[*k].is_string() || (*k == "file_path" && args[*k] == ""))
        || [
            "path", "glob", "pattern", "input", "command", "cmd", "workdir", "job_id",
        ]
        .iter()
        .any(|k| !args[*k].is_null() && !args[*k].is_string());
    wrong.then_some(Stricter::Arguments)
}
