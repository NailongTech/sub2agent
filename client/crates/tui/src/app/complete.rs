//! Completing the word at the cursor: `@` paths, `/commands` mid-prompt and
//! paths in shell mode.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sub_core::Session;

use super::{App, InputTask, Task};
use crate::files::{self, Found, Token};
use crate::menu::{self, Entry, Pick};

/// An index older than this is read again when `@` is typed anew.
const FRESH: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Files {
    index: Option<Arc<Vec<Found>>>,
    reading: bool,
    read_at: Option<Instant>,
    /// The text, cursor and index generation the entries were found for.
    last: Option<(String, usize, u64, Vec<Entry>, usize)>,
    generation: u64,
}

impl App {
    pub(super) fn completion(&mut self) -> Option<(Vec<Entry>, usize)> {
        let text = self.composer.editor.text().to_string();
        let cursor = self.composer.editor.position();
        let generation = self.files.generation;
        let cached = self
            .files
            .last
            .as_ref()
            .filter(|(t, c, g, ..)| *t == text && *c == cursor && *g == generation);
        let (entries, start) = match cached {
            Some((.., entries, start)) => (entries.clone(), *start),
            None => {
                let (entries, start) = self.find(&text, cursor);
                self.files.last = Some((text.clone(), cursor, generation, entries.clone(), start));
                (entries, start)
            }
        };
        self.menu.follow(&text, entries, start)
    }

    fn find(&mut self, text: &str, cursor: usize) -> (Vec<Entry>, usize) {
        if self.composer.shell {
            let entries = files::shell_path(text, cursor)
                .map(|token| paths(&token, &self.cwd, false))
                .unwrap_or_default();
            return (entries, 0);
        }
        if let Some(token) = files::mention(text, cursor) {
            if files::typed_folder(&token.query, &self.cwd).is_some() {
                return (paths(&token, &self.cwd, true), 0);
            }
            self.read_files();
            let Some(index) = &self.files.index else {
                return (Vec::new(), 0);
            };
            let entries = files::rank(index, &token.query)
                .iter()
                .map(|found| mention(&token, found))
                .collect();
            return (entries, 0);
        }
        if let Some(token) = files::slash(text, cursor) {
            return (commands(self.session.as_ref(), &token), menu::NONE);
        }
        (Vec::new(), 0)
    }

    /// Reads the folder's files on a thread, unless that was just done.
    fn read_files(&mut self) {
        let fresh = self.files.read_at.is_some_and(|at| at.elapsed() < FRESH);
        if self.files.reading || fresh {
            return;
        }
        self.files.reading = true;
        let root = self.cwd.clone();
        self.background(move || Task::Input(InputTask::Files(files::index(&root))));
    }

    pub(super) fn files_read(&mut self, found: Vec<Found>) {
        self.files.index = Some(Arc::new(found));
        self.files.reading = false;
        self.files.read_at = Some(Instant::now());
        self.files.generation += 1;
    }
}

fn mention(token: &Token, found: &Found) -> Entry {
    let (label, drill) = if found.folder {
        let path = format!("{}/", found.path);
        // An open quote lets the path go on after Tab.
        let drill = match files::mention_text(&path).strip_suffix('"') {
            Some(open) => open.to_string(),
            None => files::mention_text(&path),
        };
        (path, Some(drill))
    } else {
        (found.path.clone(), None)
    };
    let text = files::mention_text(&label);
    Entry {
        label,
        about: String::new(),
        current: false,
        pick: Pick::Insert {
            range: token.range.clone(),
            text,
            drill,
        },
    }
}

/// The entries of the folder that a typed path names.
fn paths(token: &Token, cwd: &Path, at: bool) -> Vec<Entry> {
    let (folder, shown_as, name) = match files::typed_folder(&token.query, cwd) {
        Some(found) => found,
        None => match token.query.rsplit_once('/') {
            Some((folder, name)) => (cwd.join(folder), format!("{folder}/"), name.to_string()),
            None => return Vec::new(),
        },
    };
    files::list(&folder, &shown_as, &name)
        .iter()
        .map(|found| {
            if at {
                return mention(token, found);
            }
            let label = if found.folder {
                format!("{}/", found.path)
            } else {
                found.path.clone()
            };
            // Quoted, so the shell sees one word.
            let quoted = if label.contains(|c: char| c.is_whitespace() || "'\"$`\\".contains(c)) {
                format!("'{}'", label.replace('\'', "'\\''"))
            } else {
                label.clone()
            };
            Entry {
                label,
                about: String::new(),
                current: false,
                pick: Pick::Insert {
                    range: token.range.clone(),
                    text: quoted.clone(),
                    drill: found.folder.then_some(quoted),
                },
            }
        })
        .collect()
}

/// The agent's commands that start with what was typed after `/`.
fn commands(session: Option<&Session>, token: &Token) -> Vec<Entry> {
    let typed = token.query.to_lowercase();
    session
        .map(Session::commands)
        .unwrap_or_default()
        .iter()
        .filter(|command| command.name.to_lowercase().starts_with(&typed))
        .map(|command| Entry {
            label: format!("/{}", command.name),
            about: command.description.clone(),
            current: false,
            pick: Pick::Insert {
                range: token.range.clone(),
                text: format!("/{}", command.name),
                drill: None,
            },
        })
        .collect()
}
