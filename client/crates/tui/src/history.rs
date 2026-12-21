//! What the user has sent, kept for the next start. One file for all
//! folders, readable by its owner only.

use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::attach::{Paste, without_images};
use sub_wire::privacy::likely_secret;

/// Beyond this size the older half goes.
const MAX_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub cwd: PathBuf,
    /// As shown in the composer; commands for the shell start with `!`.
    pub text: String,
    /// Seconds since 1970.
    #[serde(default)]
    pub time: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pastes: Vec<Paste>,
    /// Written since this program started.
    #[serde(skip)]
    pub fresh: bool,
}

impl Entry {
    pub fn new(cwd: &Path, text: String, pastes: Vec<Paste>) -> Self {
        Self {
            cwd: cwd.to_path_buf(),
            text,
            time: now(),
            pastes,
            fresh: true,
        }
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

/// The folder for what this interface remembers, beside the configuration.
pub fn state_dir() -> Option<PathBuf> {
    let config = sub_wire::config::default_client_path().ok()?;
    Some(
        sub_wire::config::client_state_dir(&config)
            .ok()?
            .join("tui"),
    )
}

/// Opens a file in the state folder that only its owner can read.
pub fn open_private(path: &Path) -> io::Result<File> {
    if let Some(dir) = path.parent() {
        let mut builder = DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(dir)?;
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if file.metadata()?.permissions().mode() & 0o077 != 0 {
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
    }
    Ok(file)
}

/// All entries, oldest first. Lines nobody can read are skipped: another
/// version may have written them.
pub fn load(path: &Path) -> Vec<Entry> {
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

pub fn append(path: &Path, entry: &Entry) -> io::Result<()> {
    // Skip the whole entry. A collapsed paste is serialized separately
    // and can contain material absent from the visible prompt.
    if likely_secret(&entry.text) || entry.pastes.iter().any(|p| likely_secret(&p.text)) {
        return Ok(());
    }
    let mut entry = entry.clone();
    // An image cannot be sent again by a later program.
    entry.text = without_images(&entry.text);
    if entry.text.trim().is_empty() {
        return Ok(());
    }
    let mut line = serde_json::to_vec(&entry)?;
    line.push(b'\n');
    let mut file = open_private(path)?;
    file.lock()?;
    if file.metadata()?.len() > MAX_BYTES {
        trim(&mut file)?;
    }
    file.seek(SeekFrom::End(0))?;
    file.write_all(&line)
}

fn trim(file: &mut File) -> io::Result<()> {
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let half = bytes.len() / 2;
    let from = bytes[half..]
        .iter()
        .position(|byte| *byte == b'\n')
        .map_or(bytes.len(), |at| half + at + 1);
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&bytes[from..])?;
    file.set_len((bytes.len() - from) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_in_prompts_commands_and_collapsed_pastes_never_reach_disk() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("history.jsonl");
        let entry = |text: &str| Entry::new(Path::new("/w"), text.into(), Vec::new());
        append(&path, &entry("ordinary question")).expect("save");
        for private in [
            "review this\nAuthorization: Bearer private-value",
            "!sub init --token private-value",
            "check https://user:private-value@example.com/",
            "GITHUB_TOKEN=private-value",
            "-----BEGIN OPENSSH PRIVATE KEY-----\nprivate-value",
            "密码：private-value",
            "sub_k_private-value",
            "sk-ant-private-value",
        ] {
            append(&path, &entry(private)).expect("skip");
        }
        let mut pasted = entry("inspect [Pasted text #2]");
        pasted.pastes.push(Paste {
            number: 2,
            text: "first line\nAPI_KEY=private-value".into(),
        });
        append(&path, &pasted).expect("skip paste");
        let saved = std::fs::read_to_string(&path).expect("history");
        assert!(saved.contains("ordinary question"));
        assert!(!saved.contains("private-value"));
        assert_eq!(saved.lines().count(), 1);
    }

    #[test]
    fn entries_survive_and_a_big_file_loses_its_older_half() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("new/history.jsonl");
        let entry = |text: &str| Entry::new(Path::new("/w"), text.into(), Vec::new());
        append(&path, &entry("first\nline")).expect("append");
        append(&path, &entry("[Image #1] ")).expect("append");
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .and_then(|mut file| file.write_all(b"{broken\n"))
            .expect("write");
        append(&path, &entry("second")).expect("append");
        let texts = |path: &Path| -> Vec<String> {
            load(path).into_iter().map(|entry| entry.text).collect()
        };
        assert_eq!(texts(&path), ["first\nline", "second"]);

        for n in 0..7 {
            append(&path, &entry(&format!("{n}{}", "x".repeat(1 << 20)))).expect("append");
        }
        append(&path, &entry("last")).expect("append");
        let kept = texts(&path);
        assert!(kept.len() < 8 && !kept.contains(&"second".to_string()));
        assert_eq!(kept.last().map(String::as_str), Some("last"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| path.metadata().expect("file").permissions().mode() & 0o777;
            assert_eq!(mode(&path), 0o600);
            assert_eq!(mode(path.parent().expect("dir")), 0o700);
        }
    }
}
