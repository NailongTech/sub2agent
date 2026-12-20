use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use sub_wire::Base64;

#[derive(Default, Serialize)]
pub struct Request<'a> {
    pub op: &'a str,
    pub kind: &'a str,
    pub data: Base64,
    pub key: Base64,
    pub extra: Base64,
    pub path: &'a str,
    pub out: &'a str,
    pub env: std::collections::BTreeMap<&'a str, &'a str>,
}

#[derive(Debug, Default, Deserialize)]
pub struct Answer {
    #[serde(default)]
    pub error: String,
    pub data: Option<Base64>,
    #[serde(default)]
    pub list: Vec<String>,
    pub int: i64,
}

/// The running Go helper.
pub struct Go {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

/// Starts the helper, or returns `None` after saying so when there is no Go.
pub fn start() -> Option<Go> {
    let mut child = Command::new(helper()?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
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

fn helper() -> Option<&'static Path> {
    static HELPER: OnceLock<Option<PathBuf>> = OnceLock::new();
    HELPER.get_or_init(build).as_deref()
}

fn build() -> Option<PathBuf> {
    if let Err(e) = Command::new("go").arg("version").output() {
        let message = format!("cannot run `go` ({e}): the Go and Rust wire code were NOT compared");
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
    let exe = format!("compare-go-helper{}", std::env::consts::EXE_SUFFIX);
    let exe = Path::new(env!("CARGO_TARGET_TMPDIR")).join(exe);
    let status = Command::new("go")
        .current_dir(root)
        .arg("build")
        .arg("-o")
        .arg(&exe)
        .arg("./client/crates/wire/tests/go")
        .status()
        .unwrap();
    assert!(status.success(), "the Go helper does not build");
    Some(exe)
}

impl Go {
    pub fn ask(&mut self, request: &Request<'_>) -> Result<Answer, String> {
        let mut line = serde_json::to_string(request).unwrap();
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).unwrap();
        let mut answer = String::new();
        self.stdout.read_line(&mut answer).unwrap();
        let answer: Answer = serde_json::from_str(&answer).expect("the Go helper died");
        if answer.error.is_empty() {
            Ok(answer)
        } else {
            Err(answer.error)
        }
    }

    /// Runs `op` on `data` and returns the resulting bytes.
    pub fn run(&mut self, op: &str, kind: &str, data: &[u8]) -> Result<Vec<u8>, String> {
        self.ask(&Request {
            op,
            kind,
            data: Base64::encode(data),
            ..Request::default()
        })
        .map(Answer::bytes)
    }

    pub fn text(&mut self, op: &str, kind: &str, data: &str) -> Result<String, String> {
        self.run(op, kind, data.as_bytes())
            .map(|b| String::from_utf8(b).unwrap())
    }
}

impl Answer {
    pub fn bytes(self) -> Vec<u8> {
        self.data.unwrap_or_default().decode().unwrap()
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

    /// Up to `max` pieces in a row.
    pub fn text(&mut self, from: &[&str], max: usize) -> String {
        (0..=self.below(max)).map(|_| self.pick(from)).collect()
    }
}
