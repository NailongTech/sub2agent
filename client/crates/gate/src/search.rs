//! `Glob`, `Grep` and `list_dir`. A search starts in an allowed folder, but
//! that folder may hold denied ones, so every hit is checked by itself.

use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use base64::Engine;
use serde::Deserialize;

use crate::gate::Gate;
use crate::gopath::{glob_match, to_slash};
use crate::locate::{Access, Flow, Kind, Last, Located, Visit, locate, walk};
use crate::proc::find_program;
use crate::runtime::Cancel;
use crate::text::{Clip, clip, failed, lossy, reason};
use crate::{MAX_GLOB_RESULTS, MAX_OUTPUT_CHARS};

const NO_MATCHES: &str = "(no matches)";
/// The most hits, and the largest file, of the search without ripgrep.
const MAX_PLAIN_HITS: usize = 200;
const MAX_PLAIN_FILE: u64 = 2 << 20;
/// The longest record read from ripgrep.
const MAX_RECORD: u64 = 64 << 20;

fn skipped(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n == ".git" || n == "node_modules")
}

/// Visits the allowed files, links and devices below `base`, or `base`
/// itself when it is not a folder. Links are never followed.
fn each_file(
    gate: &Gate,
    base: &Path,
    cancel: &Cancel,
    visit: &mut dyn FnMut(&Path, &str, Option<&Visit>) -> Flow,
) -> Result<(), String> {
    let denied = gate.denied().map_err(|e| e.to_string())?;
    let loc = locate(base, Last::Keep).map_err(|e| failed("lstat", base, &e))?;
    match loc.kind {
        Kind::Missing => return Ok(()),
        Kind::Dir => {}
        _ => {
            visit(base, ".", None);
            return Ok(());
        }
    }
    if skipped(base) {
        return Ok(());
    }
    let dir = loc.dir().map_err(|e| failed("open", base, &e))?;
    walk(&dir, &mut |v| {
        if cancel.is_cancelled() {
            return Flow::Stop;
        }
        let path = base.join(&v.rel);
        if (v.kind == Kind::Dir && skipped(&path)) || denied.has_entry(&path, v.dir, v.name) {
            return Flow::Skip;
        }
        if v.kind == Kind::Dir {
            Flow::Continue
        } else {
            visit(&path, &to_slash(&v.rel), Some(v))
        }
    });
    if cancel.is_cancelled() {
        Err("cancelled".into())
    } else {
        Ok(())
    }
}

pub fn glob(gate: &Gate, base: &str, pattern: &str, cancel: &Cancel) -> Result<String, String> {
    let base = gate.resolve(base).map_err(|e| e.to_string())?;
    gate.read(&base).map_err(|e| e.to_string())?;
    if pattern.is_empty() {
        return Err("pattern is required".into());
    }
    let pattern = if cfg!(windows) {
        pattern.replace('\\', "/")
    } else {
        pattern.to_string()
    };
    let short = pattern.strip_prefix("**/").unwrap_or(&pattern);
    let mut found = Vec::new();
    each_file(gate, &base, cancel, &mut |path, rel, _| {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        if glob_match(&pattern, name) || glob_match(short, rel) || glob_match(short, name) {
            found.push(path.as_os_str().to_os_string());
        }
        if found.len() < MAX_GLOB_RESULTS {
            Flow::Continue
        } else {
            Flow::Stop
        }
    })?;
    if found.is_empty() {
        return Ok(NO_MATCHES.into());
    }
    found.sort();
    let found: Vec<String> = found.iter().map(|p| lossy(p.as_encoded_bytes())).collect();
    Ok(found.join("\n"))
}

pub fn list_dir(gate: &Gate, base: &str) -> Result<String, String> {
    let base = gate.resolve(base).map_err(|e| e.to_string())?;
    let loc = gate.read(&base).map_err(|e| e.to_string())?;
    if loc.kind == Kind::Missing && !loc.under_file {
        return Err(failed("open", &base, &io::Error::from_raw_os_error(2)));
    }
    let entries = loc
        .dir()
        .and_then(|d| d.entries())
        .map_err(|e| failed("open", &base, &e))?;
    let names: Vec<String> = entries
        .iter()
        .map(|e| lossy(e.name.as_encoded_bytes()) + if e.kind == Kind::Dir { "/" } else { "" })
        .collect();
    Ok(names.join("\n"))
}

pub fn grep(
    gate: &Gate,
    base: &str,
    pattern: &str,
    filter: &str,
    cancel: &Cancel,
) -> Result<String, String> {
    let base = gate.resolve(base).map_err(|e| e.to_string())?;
    let loc = gate.read(&base).map_err(|e| e.to_string())?;
    if pattern.is_empty() {
        return Err("pattern is required".into());
    }
    // Both backends must distinguish an invalid search root from no hits.
    if loc.kind == Kind::Missing {
        let errno = if loc.under_file { 20 } else { 2 };
        return Err(failed("stat", &base, &io::Error::from_raw_os_error(errno)));
    }
    if loc.kind == Kind::Other {
        return Err(format!("{} is not a regular file", base.display()));
    }
    match find_program("rg") {
        Some(rg) => ripgrep(gate, &rg, &base, &loc, pattern, filter, cancel),
        None => plain_grep(gate, &base, &loc, pattern, cancel),
    }
}

/// One line of `rg --json`.
#[derive(Deserialize)]
struct Record {
    #[serde(rename = "type")]
    kind: String,
    data: Data,
}

#[derive(Default, Deserialize)]
struct Data {
    path: Option<Text>,
    lines: Option<Text>,
    line_number: Option<u64>,
    binary_offset: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Text {
    Text(String),
    Bytes(String),
}

impl Text {
    fn bytes(self) -> Vec<u8> {
        match self {
            Text::Text(s) => s.into_bytes(),
            // Not base64 cannot happen; an empty path is refused later.
            Text::Bytes(b) => base64::engine::general_purpose::STANDARD
                .decode(b)
                .unwrap_or_default(),
        }
    }
}

fn ripgrep(
    gate: &Gate,
    rg: &Path,
    base: &Path,
    loc: &Located,
    pattern: &str,
    filter: &str,
    cancel: &Cancel,
) -> Result<String, String> {
    let mut cmd = Command::new(rg);
    // The user's ripgrep settings could make it follow links or run programs.
    cmd.args(["--no-config", "--line-number", "--color=never"]);
    if !filter.is_empty() {
        cmd.arg(format!("--glob={filter}"));
    }
    let folder = loc.kind == Kind::Dir;
    if folder {
        // The resolved folder: a path like /proc/self/cwd means another one
        // in ripgrep's process.
        cmd.args(["--json", "--no-messages", "--", pattern])
            .arg(&loc.real)
            .stdin(Stdio::null());
    } else {
        // The file that was checked, not whatever has its name by now.
        let f = loc
            .open(Access::Read)
            .map_err(|e| failed("open", base, &e))?;
        cmd.args(["--no-heading", "--", pattern, "-"]).stdin(f);
    }
    cmd.current_dir(gate.root());
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| failed("fork/exec", rg, &e))?;
    let (Some(mut stdout), Some(mut stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err("ripgrep has no output".into());
    };
    let mut out = Clip::trimmed();
    let mut problem = None;
    let (mut err_text, killed) = (Vec::new(), std::sync::atomic::AtomicBool::new(false));
    let status = std::thread::scope(|s| {
        let errors = s.spawn(move || {
            let mut text = Vec::new();
            let _ = stderr
                .by_ref()
                .take(MAX_OUTPUT_CHARS as u64)
                .read_to_end(&mut text);
            let _ = io::copy(&mut stderr, &mut io::sink());
            text
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let (out, problem) = (&mut out, &mut problem);
        s.spawn(move || {
            let r = if folder {
                checked_hits(gate, base, &loc.real, stdout, out)
            } else {
                copy(&mut stdout, out)
            };
            if let Err(e) = r {
                *problem = Some(reason(&e));
            }
            let _ = tx.send(());
        });
        // Dropping the reader above closes the pipe, which ends ripgrep.
        while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
            rx.recv_timeout(Duration::from_millis(20))
        {
            if cancel.is_cancelled() {
                let _ = child.kill();
                killed.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        let status = child.wait();
        err_text = errors.join().unwrap_or_default();
        status
    });
    if killed.into_inner() {
        return Err("signal: killed".into());
    }
    if let Some(why) = problem {
        return Err(why);
    }
    if !out.is_empty() {
        return Ok(out.text());
    }
    out.push(&err_text);
    match status.map(|s| s.code()) {
        Ok(Some(0 | 1)) => Ok(NO_MATCHES.into()),
        _ if !out.is_empty() => Err(out.text()),
        Ok(Some(n)) => Err(format!("exit status {n}")),
        Ok(None) => Err("signal: killed".into()),
        Err(e) => Err(reason(&e)),
    }
}

fn copy(from: &mut impl Read, out: &mut Clip) -> io::Result<()> {
    let mut buf = vec![0; 64 << 10];
    loop {
        match from.read(&mut buf)? {
            0 => return Ok(()),
            n => out.push(&buf[..n]),
        }
    }
}

/// Rebuilds ripgrep's `path:line:text` from its records, leaving out files
/// the agent may not read. It is not told about them: a count would answer
/// questions about their content.
fn checked_hits(
    gate: &Gate,
    base: &Path,
    real: &Path,
    from: impl Read,
    out: &mut Clip,
) -> io::Result<()> {
    let mut from = BufReader::new(from);
    let mut line = Vec::new();
    let (mut file, mut hits) = (None::<PathBuf>, false);
    loop {
        line.clear();
        if from
            .by_ref()
            .take(MAX_RECORD)
            .read_until(b'\n', &mut line)?
            == 0
        {
            return Ok(());
        }
        if line.last() != Some(&b'\n') {
            return Err(io::Error::other("a matching line is too long to return"));
        }
        let rec: Record = serde_json::from_slice(&line).map_err(io::Error::other)?;
        match rec.kind.as_str() {
            "begin" => {
                let path = rec.data.path.map(Text::bytes).and_then(to_path);
                file = path.and_then(|p| {
                    let shown = base.join(p.strip_prefix(real).ok()?);
                    let loc = gate.read(&shown).ok()?;
                    (loc.kind == Kind::File && loc.real == p).then_some(shown)
                });
                hits = false;
            }
            "match" => {
                let (Some(f), Some(text)) = (&file, rec.data.lines) else {
                    continue;
                };
                hits = true;
                out.push(f.as_os_str().as_encoded_bytes());
                out.push(format!(":{}:", rec.data.line_number.unwrap_or(0)).as_bytes());
                let text = text.bytes();
                out.push(&text);
                if text.last() != Some(&b'\n') {
                    out.push(b"\n");
                }
            }
            "end" => {
                if let (Some(f), Some(at), true) = (&file, rec.data.binary_offset, hits) {
                    out.push(f.as_os_str().as_encoded_bytes());
                    out.push(b": WARNING: stopped searching binary file after match ");
                    out.push(format!("(found \"\\0\" byte around offset {at})\n").as_bytes());
                }
                file = None;
            }
            _ => {}
        }
    }
}

#[cfg(unix)]
fn to_path(b: Vec<u8>) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    Some(std::ffi::OsString::from_vec(b).into())
}

#[cfg(windows)]
fn to_path(b: Vec<u8>) -> Option<PathBuf> {
    String::from_utf8(b).ok().map(PathBuf::from)
}

/// Finds plain text when ripgrep is not installed.
fn plain_grep(
    gate: &Gate,
    base: &Path,
    loc: &Located,
    pattern: &str,
    cancel: &Cancel,
) -> Result<String, String> {
    let mut hits = Vec::new();
    let mut search = |path: &Path, f: io::Result<std::fs::File>| {
        let mut raw = Vec::new();
        let Ok(f) = f else { return Flow::Continue };
        if f.take(MAX_PLAIN_FILE + 1).read_to_end(&mut raw).is_err()
            || raw.len() as u64 > MAX_PLAIN_FILE
        {
            return Flow::Continue;
        }
        for (i, line) in raw.split(|b| *b == b'\n').enumerate() {
            if memchr::memmem::find(line, pattern.as_bytes()).is_some() {
                hits.push(format!(
                    "{}:{}:{}",
                    lossy(path.as_os_str().as_encoded_bytes()),
                    i + 1,
                    lossy(line)
                ));
                if hits.len() == MAX_PLAIN_HITS {
                    return Flow::Stop;
                }
            }
        }
        Flow::Continue
    };
    if loc.kind == Kind::File {
        search(base, loc.open(Access::Read));
    } else {
        each_file(gate, base, cancel, &mut |path, _, v| match v {
            Some(v) if v.kind == Kind::File => search(path, v.dir.open_file(v.name)),
            _ => Flow::Continue,
        })?;
    }
    if hits.is_empty() {
        return Ok(NO_MATCHES.into());
    }
    Ok(clip(&hits.join("\n")))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::gate::{Policy, Shell};

    #[test]
    fn grep_missing_base_is_an_error_with_or_without_ripgrep() {
        let home = tempfile::tempdir().unwrap();
        let ws = home.path().join("ws");
        std::fs::create_dir(&ws).unwrap();
        std::fs::write(ws.join("file"), "one").unwrap();
        let policy = Policy {
            shell: Shell::Deny,
            deny_paths: vec![],
            add_dirs: vec![],
        };
        let gate = Gate::new(&ws, Some(home.path()), policy).unwrap();
        for path in ["not-there", "file/child"] {
            let base = ws.join(path);
            let expected = failed("stat", &base, &std::fs::metadata(&base).unwrap_err());
            let err = grep(&gate, path, "one", "", &Cancel::default()).unwrap_err();
            assert_eq!(err, expected);
        }
    }

    /// The search used when ripgrep is missing must keep the same secrets.
    #[test]
    fn plain_grep_skips_denied_files() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path().canonicalize().unwrap();
        let ws = home.join("ws");
        for (f, text) in [
            (".ssh/id", "KEY"),
            ("ws/secrets/a", "KEY"),
            ("ws/ok", "x\nKEY 1\n"),
            ("ws/.git/x", "KEY"),
        ] {
            std::fs::create_dir_all(home.join(f).parent().unwrap()).unwrap();
            std::fs::write(home.join(f), text).unwrap();
        }
        std::os::unix::fs::symlink(home.join(".ssh/id"), ws.join("link")).unwrap();
        let policy = Policy {
            shell: Shell::Deny,
            deny_paths: vec!["secrets".into()],
            add_dirs: vec![],
        };
        let gate = Gate::new(&ws, Some(&home), policy).unwrap();
        for base in [&home, &ws] {
            let loc = gate.read(base).unwrap();
            let got = plain_grep(&gate, base, &loc, "KEY", &Cancel::default()).unwrap();
            assert_eq!(got, format!("{}/ok:2:KEY 1", ws.display()));
        }
        let f = ws.join("ok");
        let got = plain_grep(
            &gate,
            &f,
            &gate.read(&f).unwrap(),
            "KEY",
            &Cancel::default(),
        )
        .unwrap();
        assert_eq!(got, format!("{}:2:KEY 1", f.display()));
    }
}
