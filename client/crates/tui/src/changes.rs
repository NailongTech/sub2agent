//! `/diff`: what changed in the git working tree, untracked files included.

use std::path::{Component, Path, PathBuf};

use tokio::process::Command;

use crate::page::Action;
use crate::picker::{Item, Picker};
use crate::reader::Reader;
use crate::theme;

/// Larger files are not shown.
const MOST: u64 = 1 << 20;

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    /// From the top of the repository.
    pub path: String,
    pub what: &'static str,
    pub added: Option<u64>,
    pub removed: Option<u64>,
}

/// Runs git without the settings of the repository that run programs: the
/// folder may not be trusted.
fn git(root: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(["-c", "core.fsmonitor=false", "-c", "diff.external="])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    command
}

async fn output(mut command: Command) -> Result<Vec<u8>, String> {
    let out = command
        .output()
        .await
        .map_err(|error| format!("git cannot be run: {error}"))?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        let first = text.lines().next().unwrap_or("git failed");
        return Err(crate::choices::one_line(first));
    }
    Ok(out.stdout)
}

/// The top of the repository and its changes.
pub async fn list(cwd: PathBuf) -> Result<(PathBuf, Vec<Change>), String> {
    let mut top = git(&cwd);
    top.args(["rev-parse", "--show-toplevel"]);
    let top = output(top)
        .await
        .map_err(|_| "This folder is not in a git repository".to_string())?;
    let root = PathBuf::from(String::from_utf8_lossy(&top).trim_end_matches('\n'));
    let mut status = git(&root);
    status.args(["status", "--porcelain=v1", "-z", "--untracked-files=all"]);
    let status = output(status).await?;
    let mut numbers = git(&root);
    numbers.args([
        "diff",
        "HEAD",
        "--numstat",
        "-z",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
    ]);
    // A repository without commits has no HEAD: no numbers then.
    let numbers = output(numbers).await.unwrap_or_default();
    let mut changes = parse_status(&status);
    let counts = parse_numstat(&numbers);
    for change in &mut changes {
        if let Some((added, removed)) = counts
            .iter()
            .find(|(path, ..)| *path == change.path)
            .map(|c| (c.1, c.2))
        {
            change.added = added;
            change.removed = removed;
        } else if change.what == "new" {
            change.added = lines_in(&root, &change.path);
            change.removed = Some(0);
        }
    }
    Ok((root, changes))
}

fn parse_status(out: &[u8]) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut fields = out.split(|b| *b == 0).filter(|f| !f.is_empty());
    while let Some(field) = fields.next() {
        let Some((code, path)) = field.split_at_checked(3) else {
            continue;
        };
        let what = match code {
            [b'?', b'?', _] => "new",
            [b'U', ..] | [_, b'U', _] | [b'A', b'A', _] | [b'D', b'D', _] => "conflict",
            [b'R', ..] | [_, b'R', _] => {
                // The old name follows.
                fields.next();
                "renamed"
            }
            [b'D', ..] | [_, b'D', _] => "deleted",
            [b'A', ..] => "new",
            _ => "changed",
        };
        changes.push(Change {
            path: String::from_utf8_lossy(path).into_owned(),
            what,
            added: None,
            removed: None,
        });
    }
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    changes
}

type Count = (String, Option<u64>, Option<u64>);

fn parse_numstat(out: &[u8]) -> Vec<Count> {
    let text = String::from_utf8_lossy(out);
    text.split('\0')
        .filter_map(|record| {
            let mut parts = record.splitn(3, '\t');
            let added = parts.next()?;
            let removed = parts.next()?;
            let path = parts.next()?;
            // Binary files have "-" for both.
            Some((path.to_string(), added.parse().ok(), removed.parse().ok()))
        })
        .collect()
}

/// The path below `root`, if it stays there.
fn inside(root: &Path, path: &str) -> Option<PathBuf> {
    let relative = Path::new(path);
    let plain = relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    plain.then(|| root.join(relative))
}

fn lines_in(root: &Path, path: &str) -> Option<u64> {
    let text = read_new(root, path).ok()?;
    Some(text.lines().count() as u64)
}

/// The file as it is now. A link is shown as where it points, as git does.
fn read_new(root: &Path, path: &str) -> Result<String, String> {
    let full = inside(root, path).ok_or("This path is not shown")?;
    let meta = match std::fs::symlink_metadata(&full) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(error) => return Err(error.to_string()),
    };
    if meta.is_symlink() {
        let target = std::fs::read_link(&full).map_err(|error| error.to_string())?;
        return Ok(format!("{}\n", target.display()));
    }
    if !meta.is_file() {
        return Err("Not a file".to_string());
    }
    if meta.len() > MOST {
        return Err("Too large to show".to_string());
    }
    text(std::fs::read(&full).map_err(|error| error.to_string())?)
}

fn text(bytes: Vec<u8>) -> Result<String, String> {
    if bytes.contains(&0) {
        return Err("A binary file".to_string());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The file as of the last commit; `None` if it is new.
async fn read_old(root: &Path, path: &str) -> Result<Option<String>, String> {
    let mut size = git(root);
    size.args(["cat-file", "-s", &format!("HEAD:{path}")]);
    let Ok(size) = output(size).await else {
        return Ok(None);
    };
    let size: u64 = String::from_utf8_lossy(&size)
        .trim()
        .parse()
        .unwrap_or(u64::MAX);
    if size > MOST {
        return Err("Too large to show".to_string());
    }
    let mut blob = git(root);
    blob.args(["cat-file", "blob", &format!("HEAD:{path}")]);
    text(output(blob).await?).map(Some)
}

/// Both sides of one file.
pub async fn sides(root: PathBuf, path: String) -> Result<(Option<String>, String), String> {
    if inside(&root, &path).is_none() {
        return Err("This path is not shown".to_string());
    }
    let old = read_old(&root, &path).await?;
    let new = read_new(&root, &path)?;
    Ok((old, new))
}

pub fn picker() -> Picker {
    Picker::new("Changes", "show", Vec::new()).note("Looking at the changes…")
}

/// Fills the list of `/diff`.
pub fn answer(picker: &mut Picker, result: Result<(PathBuf, Vec<Change>), String>) {
    match result {
        Ok((root, changes)) => picker.fill(items(&root, changes), "Nothing has changed"),
        Err(error) => picker.fail(error),
    }
}

fn items(root: &Path, changes: Vec<Change>) -> Vec<Item> {
    changes
        .into_iter()
        .map(|change| {
            let count = |n: Option<u64>, sign| n.map_or(String::new(), |n| format!("{sign}{n}"));
            let numbers = [count(change.added, '+'), count(change.removed, '-')].join(" ");
            Item {
                label: change.path.clone(),
                detail: format!("{} {}", change.what, numbers.trim()),
                hidden: String::new(),
                current: false,
                action: Action::Diff(root.to_path_buf(), change.path),
            }
        })
        .collect()
}

pub fn reader(path: &str, sides: Result<(Option<String>, String), String>) -> Reader {
    let title = crate::choices::one_line(path);
    match sides {
        Ok((old, new)) => {
            let path = path.to_string();
            Reader::new(
                title,
                Box::new(move |width| sub_render::diff(&path, old.as_deref(), &new, width)),
            )
        }
        Err(error) => Reader::fixed(
            title,
            vec![ratatui::text::Line::styled(format!(" {error}"), theme::DIM)],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_output_is_read() {
        let status = b"?? new.txt\0 M src/a.rs\0R  b.rs\0old.rs\0 D gone.rs\0";
        let changes = parse_status(status);
        let names: Vec<_> = changes.iter().map(|c| (c.path.as_str(), c.what)).collect();
        assert_eq!(
            names,
            [
                ("b.rs", "renamed"),
                ("gone.rs", "deleted"),
                ("new.txt", "new"),
                ("src/a.rs", "changed")
            ]
        );
        let counts = parse_numstat(b"3\t1\tsrc/a.rs\0-\t-\tpic.png\0");
        assert_eq!(counts[0], ("src/a.rs".to_string(), Some(3), Some(1)));
        assert_eq!(counts[1], ("pic.png".to_string(), None, None));
    }

    #[test]
    fn paths_stay_in_the_repository() {
        let root = Path::new("/repo");
        assert!(inside(root, "src/a.rs").is_some());
        assert!(inside(root, "../etc/passwd").is_none());
        assert!(inside(root, "/etc/passwd").is_none());
        assert!(inside(root, "a/../../b").is_none());
    }
}
