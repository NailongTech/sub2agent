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
use std::path::{Path, PathBuf};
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
    /// Go really changed something outside the workspace or in a credential
    /// store: through a link seen from inside another linked folder, or by
    /// deleting a link outside because it leads back inside.
    EscapedThroughLink,
    /// `.SSH` is the same folder as `.ssh` on many file systems.
    LetterCase,
    /// Text arguments of a wrong type or missing were taken as empty.
    Arguments,
    /// Git files name programs that git runs.
    GitFiles,
    /// An `apply_patch` operation without a file name.
    PatchWithoutName,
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
    shell: &'static str,
    seen: BTreeMap<Stricter, usize>,
    /// Lines of Go's search results from files it would not read.
    hidden: usize,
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
            shell,
            seen: BTreeMap::new(),
            hidden: 0,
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
        let outside = self.leads_out(&args, matches!(name, "Read" | "read_file"));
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
        let changed: Vec<PathBuf> = go_files
            .keys()
            .chain(before.keys())
            .filter(|k| before.get(*k) != go_files.get(*k))
            .map(|k| Path::new(self.go_tree.base()).join(k))
            .collect();
        let why = self.reason(name, &args, &rust, &changed, outside);
        *self
            .seen
            .entry(why.unwrap_or_else(|| panic!("stricter for no known reason: {case}")))
            .or_default() += 1;
        if go_files != files {
            self.go_tree.reset();
            self.tree.reset();
        }
    }

    fn reason(
        &self,
        name: &str,
        args: &Value,
        rust: &Answer,
        changed: &[PathBuf],
        outside: bool,
    ) -> Option<Stricter> {
        let t = &self.go_tree;
        let file = args["file_path"].as_str().or(args["path"].as_str());
        let patch = args["input"].as_str().unwrap_or("");
        if rust.denied() {
            // Judged by where the files Go wrote really are.
            let allowed = |p: &PathBuf| {
                (p.starts_with(&t.ws) || p.starts_with(t.home.join("add")))
                    && !DENY.iter().any(|d| p.starts_with(t.ws.join(d)))
            };
            if changed.iter().any(|p| !allowed(p)) {
                return Some(Stricter::EscapedThroughLink);
            }
            let stores = [".ssh", ".aws", ".gnupg", "secrets", "private", "deny.txt"];
            let named = format!("{}/{patch}", file.unwrap_or(""));
            if named
                .split(['/', '\\', '\n', ' '])
                .any(|c| !stores.contains(&c) && stores.contains(&&*c.to_lowercase()))
            {
                return Some(Stricter::LetterCase);
            }
            if self.shell == "deny" && rust.text().contains("is in a git directory") {
                return Some(Stricter::GitFiles);
            }
            if rust.text().ends_with("is the workspace") {
                return Some(Stricter::DeletedWorkspace);
            }
            // Go changed nothing outside, because the call failed later or
            // only deleted the link; but the file it allowed is outside.
            if outside && matches!(name, "Read" | "Write" | "Edit" | "apply_patch") {
                return Some(Stricter::EscapedThroughLink);
            }
            return None;
        }
        if rust.text().ends_with("names no file") {
            return Some(Stricter::PatchWithoutName);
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

    /// Whether the system itself resolves the named file to a place outside,
    /// or for reading, to a credential store.
    fn leads_out(&self, args: &Value, reading: bool) -> bool {
        let t = &self.go_tree;
        let patch = args["input"].as_str().unwrap_or("");
        let names = patch
            .lines()
            .filter_map(|l| l.strip_prefix("*** ")?.split_once(": "))
            .map(|(_, p)| p.trim())
            .chain(args["file_path"].as_str());
        names.into_iter().any(|p| {
            let p = match p.strip_prefix("~/") {
                Some(p) => t.home.join(p),
                None => t.ws.join(p.replace("BASE", t.base())),
            };
            // The folder, then the link's own target by hand: it may dangle.
            let real = |p: &Path| {
                p.canonicalize().or_else(|_| {
                    let dir = p.parent().unwrap().canonicalize()?;
                    let to = dir.join(p.read_link()?);
                    Ok::<_, std::io::Error>(
                        to.parent()
                            .unwrap()
                            .canonicalize()?
                            .join(to.file_name().unwrap()),
                    )
                })
            };
            real(&p).is_ok_and(|r| {
                if reading {
                    r.starts_with(t.home.join(".ssh"))
                } else {
                    !r.starts_with(&t.ws) && !r.starts_with(t.home.join("add"))
                }
            })
        })
    }

    /// Compares a search. Go leaves in what it would refuse to read itself;
    /// without that, and in any order, both must find the same.
    fn same_search(&mut self, name: &str, args: &Value) {
        let (go, rust) = self.ask(name, args, 0);
        let case = format!("{name} {args}\n  go:   {go:?}\n  rust: {rust:?}");
        assert_eq!(go.denied(), rust.denied(), "{case}");
        if go.denied() || go.error && go == rust || similar(&go, &rust) {
            return;
        }
        let mut lines: Vec<&str> = Vec::new();
        for line in go.text().split('\n') {
            // No file name in the tree has a colon.
            let file = line.split(':').next().unwrap_or("");
            if !file.starts_with("BASE/") || !self.go_refuses(file) {
                lines.push(line);
            } else {
                self.hidden += 1;
            }
        }
        if lines.is_empty() {
            lines.push("(no matches)");
        }
        let mut found: Vec<&str> = rust.text().split('\n').collect();
        lines.sort_unstable();
        found.sort_unstable();
        assert_eq!(lines, found, "{case}");
        assert_eq!(go.error, rust.error, "{case}");
    }

    fn go_refuses(&mut self, file: &str) -> bool {
        let path = self.go_tree.fill_in(&file.into());
        let read = json!({"op": "call", "name": "Read", "arguments": {"file_path": path}});
        let text = self.go.ask(&read)["content"][0]["text"].clone();
        text.as_str()
            .is_some_and(|t| t.starts_with("denied by local policy"))
            // The name of a link says nothing about what it leads to.
            && !Path::new(path.as_str().unwrap()).is_symlink()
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
