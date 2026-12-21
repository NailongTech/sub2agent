//! Paths for `@` completion: an index of the folder, read in the background
//! as git sees it, and the entries of one folder for paths typed in full.

use std::ops::Range;
use std::path::{Path, PathBuf};

/// Enough for large repositories; beyond it the list is incomplete.
const MOST: usize = 100_000;
/// Rows offered at a time.
const SHOWN: usize = 50;

/// A file or folder, relative to where the search began.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub path: String,
    pub folder: bool,
}

/// The files and folders below `root`, without what git ignores. Slow in
/// large folders: call it on a thread of its own.
pub fn index(root: &Path) -> Vec<Found> {
    let mut found = Vec::new();
    let walk = ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .follow_links(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build();
    for entry in walk.flatten() {
        if entry.depth() == 0 {
            continue;
        }
        let Ok(relative) = entry.path().strip_prefix(root) else {
            continue;
        };
        let Some(path) = relative.to_str().filter(|path| shown(path)) else {
            continue;
        };
        let folder = entry.file_type().is_some_and(|kind| kind.is_dir());
        found.push(Found {
            path: path.replace('\\', "/"),
            folder,
        });
        if found.len() == MOST {
            break;
        }
    }
    found
}

/// Names with control characters could change the screen.
fn shown(path: &str) -> bool {
    !path.is_empty() && !path.chars().any(char::is_control)
}

/// The best matches for `query` among `all`: a name that starts with it,
/// then a name that holds it, then a path that holds it, then one that holds
/// its letters in order; shorter paths first among equals.
pub fn rank(all: &[Found], query: &str) -> Vec<Found> {
    let query = query.to_lowercase();
    let mut ranked: Vec<(usize, usize, &Found)> = all
        .iter()
        .filter_map(|found| {
            let path = found.path.to_lowercase();
            let name = path.rsplit('/').next().unwrap_or(&path);
            let rank = if query.is_empty() {
                // Without a query, the top of the folder first.
                path.matches('/').count()
            } else if name.starts_with(&query) {
                0
            } else if name.contains(&query) {
                1
            } else if path.contains(&query) {
                2
            } else if in_order(&path, &query) {
                3
            } else {
                return None;
            };
            Some((rank, path.len(), found))
        })
        .collect();
    ranked.sort_by(|a, b| (a.0, a.1, &a.2.path).cmp(&(b.0, b.1, &b.2.path)));
    ranked
        .into_iter()
        .take(SHOWN)
        .map(|(_, _, found)| found.clone())
        .collect()
}

fn in_order(text: &str, letters: &str) -> bool {
    let mut text = text.chars();
    letters.chars().all(|letter| text.any(|c| c == letter))
}

/// A path typed from somewhere other than this folder: `~/`, `/`, `./` or
/// `../`. Returns the folder to list and the start of a name in it.
pub fn typed_folder(query: &str, cwd: &Path) -> Option<(PathBuf, String, String)> {
    let outside = ["~/", "/", "./", "../"]
        .iter()
        .any(|start| query.starts_with(start));
    if !outside {
        return None;
    }
    let (folder, name) = match query.rfind('/') {
        Some(at) => (&query[..=at], &query[at + 1..]),
        None => return None,
    };
    let path = match folder.strip_prefix("~/") {
        Some(rest) => std::env::home_dir()?.join(rest),
        None => cwd.join(folder),
    };
    Some((path, folder.to_string(), name.to_string()))
}

/// The entries of `folder` whose names start with `name`, as `shown` plus
/// the name. Reads one folder only, so it is quick enough to do at once.
pub fn list(folder: &Path, shown_as: &str, name: &str) -> Vec<Found> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let name = name.to_lowercase();
    let mut found: Vec<Found> = entries
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name().into_string().ok()?;
            let hidden = file.starts_with('.') && !name.starts_with('.');
            if hidden || !shown(&file) || !file.to_lowercase().starts_with(&name) {
                return None;
            }
            // Followed here: a link to a folder is opened like one.
            let folder = entry.path().is_dir();
            Some(Found {
                path: format!("{shown_as}{file}"),
                folder,
            })
        })
        .collect();
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found.truncate(SHOWN);
    found
}

/// The word at the cursor that is being completed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// The bytes to replace, `@` included.
    pub range: Range<usize>,
    pub query: String,
}

/// An `@` mention under the cursor, quoted or not.
pub fn mention(text: &str, cursor: usize) -> Option<Token> {
    let before = text.get(..cursor)?;
    // A quoted mention may hold spaces.
    if let Some(at) = before.rfind("@\"")
        && starts_word(before, at)
        && !before[at + 2..].contains(['"', '\n'])
    {
        let end = text[cursor..]
            .find('"')
            .map_or(cursor, |quote| cursor + quote + 1);
        return Some(Token {
            range: at..end,
            query: before[at + 2..].to_string(),
        });
    }
    let start = word_start(before);
    let word = &before[start..];
    let query = word.strip_prefix('@')?;
    Some(Token {
        range: start..word_end(text, cursor),
        query: query.to_string(),
    })
}

/// A word under the cursor in shell mode that looks like a path.
pub fn shell_path(text: &str, cursor: usize) -> Option<Token> {
    let before = text.get(..cursor)?;
    let start = word_start(before);
    let word = &before[start..];
    word.contains('/').then(|| Token {
        range: start..word_end(text, cursor),
        query: word.to_string(),
    })
}

/// A `/command` started after a space, for commands mid-prompt.
pub fn slash(text: &str, cursor: usize) -> Option<Token> {
    let before = text.get(..cursor)?;
    let start = word_start(before);
    let query = before[start..].strip_prefix('/')?;
    let fits = start > 0
        && query
            .chars()
            .all(|c| c.is_alphanumeric() || "-_:".contains(c));
    fits.then(|| Token {
        range: start..word_end(text, cursor),
        query: query.to_string(),
    })
}

fn starts_word(text: &str, at: usize) -> bool {
    text[..at]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace)
}

fn word_start(before: &str) -> usize {
    before
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(at, c)| at + c.len_utf8())
}

fn word_end(text: &str, cursor: usize) -> usize {
    text[cursor..]
        .find(char::is_whitespace)
        .map_or(text.len(), |at| cursor + at)
}

/// How a path is written after `@`.
pub fn mention_text(path: &str) -> String {
    if path.contains(char::is_whitespace) {
        format!("@\"{path}\"")
    } else {
        format!("@{path}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(path: &str) -> Found {
        Found {
            path: path.to_string(),
            folder: false,
        }
    }

    fn paths(found: &[Found]) -> Vec<&str> {
        found.iter().map(|f| f.path.as_str()).collect()
    }

    #[test]
    fn names_beat_paths_and_letters_in_order_come_last() {
        let all = [
            "src/app.rs",
            "docs/apple/x.md",
            "a/p/p.rs",
            "lib/map.rs",
            "app",
        ]
        .map(found);
        assert_eq!(
            paths(&rank(&all, "app")),
            ["app", "src/app.rs", "docs/apple/x.md", "a/p/p.rs"]
        );
        assert_eq!(paths(&rank(&all, "zz")), Vec::<&str>::new());
    }

    #[test]
    fn the_index_leaves_out_what_git_ignores() {
        let dir = tempfile::tempdir().expect("dir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/deep")).expect("dirs");
        std::fs::create_dir_all(root.join("target/debug")).expect("dirs");
        std::fs::create_dir_all(root.join(".git")).expect("dirs");
        for file in [
            "src/deep/a.rs",
            "target/debug/b",
            ".git/HEAD",
            ".env.example",
        ] {
            std::fs::write(root.join(file), "").expect("file");
        }
        std::fs::write(root.join(".gitignore"), "target/\n").expect("ignore");
        let mut all = paths(&index(root)).join(" ");
        all.push(' ');
        assert!(
            all.contains("src/deep/a.rs ") && all.contains(".env.example "),
            "{all}"
        );
        assert!(!all.contains("target") && !all.contains(".git/"), "{all}");
        assert!(index(root).iter().any(|f| f.path == "src/deep" && f.folder));
    }

    #[test]
    fn mentions_are_found_under_the_cursor() {
        let token = mention("see @src/ma now", 11).expect("token");
        assert_eq!((token.range, token.query.as_str()), (4..11, "src/ma"));
        let token = mention("see @\"my fo", 11).expect("quoted");
        assert_eq!((token.range, token.query.as_str()), (4..11, "my fo"));
        assert!(mention("mail a@b", 8).is_none());
        assert!(mention("plain", 5).is_none());
    }

    #[test]
    fn slashes_mid_prompt_need_a_space_before() {
        assert_eq!(
            slash("do /rev", 7).map(|t| t.query),
            Some("rev".to_string())
        );
        assert!(slash("/rev", 4).is_none());
        assert!(slash("a /usr/bin", 10).is_none());
    }

    #[test]
    fn typed_folders_are_listed() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::create_dir(dir.path().join("sub")).expect("dir");
        std::fs::write(dir.path().join("sub/notes.txt"), "").expect("file");
        let (folder, shown_as, name) = typed_folder("./sub/no", dir.path()).expect("folder");
        assert_eq!((shown_as.as_str(), name.as_str()), ("./sub/", "no"));
        assert_eq!(paths(&list(&folder, &shown_as, &name)), ["./sub/notes.txt"]);
        assert!(typed_folder("sub/no", dir.path()).is_none());
    }
}
