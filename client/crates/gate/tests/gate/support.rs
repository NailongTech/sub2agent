use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sub_gate::{Cancel, Policy, Runtime, Shell, ToolCall};

/// A home directory with a workspace `proj` in it.
pub struct Home {
    _dir: tempfile::TempDir,
    pub path: PathBuf,
    pub ws: PathBuf,
}

impl Home {
    pub fn new(files: &[(&str, &str)]) -> Home {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        let path = dir.path().canonicalize().unwrap();
        // canonicalize produces a verbatim device path on Windows. The
        // gate deliberately refuses that spelling from an agent.
        #[cfg(windows)]
        let path = dir.path().to_path_buf();
        let ws = path.join("proj");
        std::fs::create_dir(&ws).unwrap();
        let home = Home {
            _dir: dir,
            path,
            ws,
        };
        for (file, text) in files {
            home.put(file, text);
        }
        home
    }

    pub fn put(&self, file: &str, text: &str) -> PathBuf {
        let path = self.path.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    #[cfg(unix)]
    pub fn link(&self, link: &str, target: impl AsRef<Path>) {
        let link = self.path.join(link);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    pub fn runtime(&self, shell: Shell) -> Runtime {
        self.with(policy(shell))
    }

    pub fn with(&self, policy: Policy) -> Runtime {
        Runtime::new(&self.ws, Some(&self.path), "claude", "claude", policy).unwrap()
    }
}

pub fn policy(shell: Shell) -> Policy {
    Policy {
        shell,
        deny_paths: vec![],
        add_dirs: vec![],
    }
}

pub fn call(name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        call_id: "1".into(),
        name: name.into(),
        arguments,
    }
}

/// The text a tool returns, as `Err` when it is an error.
pub fn run(rt: &Runtime, name: &str, arguments: Value) -> Result<String, String> {
    let r = rt.execute(&call(name, arguments), &Cancel::default());
    let text = match r.content[0]["text"].as_str() {
        Some(t) => t.to_string(),
        None => r.content.to_string(),
    };
    if r.is_error { Err(text) } else { Ok(text) }
}

pub fn read(rt: &Runtime, path: impl AsRef<Path>) -> Result<String, String> {
    run(rt, "Read", json!({"file_path": path.as_ref()}))
}

pub fn write(rt: &Runtime, path: impl AsRef<Path>, text: &str) -> Result<String, String> {
    run(
        rt,
        "Write",
        json!({"file_path": path.as_ref(), "content": text}),
    )
}
