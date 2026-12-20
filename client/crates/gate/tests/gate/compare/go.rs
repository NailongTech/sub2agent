//! Runs the Go helper (`tests/go`) and asks it questions.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::OnceLock;

use serde_json::Value;

pub struct Go {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

/// Starts the helper, or returns `None` after saying so when there is no Go.
pub fn start() -> Option<Go> {
    static HELPER: OnceLock<Option<PathBuf>> = OnceLock::new();
    let mut child = Command::new(HELPER.get_or_init(build).as_deref()?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // The Rust gate ignores the user's ripgrep settings.
        .env_remove("RIPGREP_CONFIG_PATH")
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    let stdout = BufReader::new(child.stdout.take().unwrap());
    Some(Go {
        child,
        stdin,
        stdout,
    })
}

fn build() -> Option<PathBuf> {
    if let Err(e) = Command::new("go").arg("version").output() {
        let message = format!("cannot run `go` ({e}): the Go and Rust gates were NOT compared");
        assert!(
            std::env::var("CI").as_deref() != Ok("true"),
            "{message}; install Go in this CI job"
        );
        // Past the test harness, which hides the output of passing tests.
        let line = "=".repeat(72);
        let text = format!("\n{line}\nWARNING: {message}\n{line}\n");
        std::io::stderr().write_all(text.as_bytes()).unwrap();
        return None;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let exe = Path::new(env!("CARGO_TARGET_TMPDIR")).join("compare-gate-go-helper");
    let status = Command::new("go")
        .current_dir(root)
        .arg("build")
        .arg("-o")
        .arg(&exe)
        .arg("./client/crates/gate/tests/go")
        .status()
        .unwrap();
    assert!(status.success(), "the Go helper does not build");
    Some(exe)
}

impl Go {
    pub fn ask(&mut self, request: &Value) -> Value {
        self.stdin
            .write_all(format!("{request}\n").as_bytes())
            .unwrap();
        let mut answer = String::new();
        self.stdout.read_line(&mut answer).unwrap();
        serde_json::from_str(&answer).unwrap_or_else(|e| panic!("the Go helper died: {e}"))
    }
}

impl Drop for Go {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Repeatable pseudo-random numbers (xorshift64*).
pub struct Random(pub u64);

impl Random {
    pub fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let x = self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33;
        usize::try_from(x).unwrap() % n
    }

    pub fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }

    /// One to `max` pieces in a row.
    pub fn text(&mut self, from: &[&str], max: usize) -> String {
        (0..=self.below(max)).map(|_| self.pick(from)).collect()
    }
}
