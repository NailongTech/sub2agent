//! What the user types beyond plain text: shell mode, pastes and images,
//! the history, the stash, the external editor and suspending.

use std::path::{Path, PathBuf};
use std::time::Instant;

use base64::Engine;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use sub_core::{Message, Phase, Queued, ShellState};

use super::{App, HINT_TIME, Task};
use crate::attach::Image;
use crate::history::{self, Entry};
use crate::outside::{Back, Outside};
use crate::search::Search;
use crate::shell::{self, Running};
use crate::theme;
use crate::vim::{Done, Mode, Ui, Vim};

/// Leaves headroom for base64 and JSON in the 30 MiB ACP message.
const MAX_IMAGE: usize = 20 * 1024 * 1024;
const IMAGE_TYPES: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

/// What the input features add to [`Task`].
pub enum InputTask {
    ShellOutput(u64),
    ShellEnded(u64, ShellState),
    History(Vec<Entry>),
    Image(Option<String>, Result<Image, String>),
    Files(Vec<crate::files::Found>),
}

impl App {
    /// Reads the history in the background.
    pub(crate) fn load_history(&mut self) {
        let Some(file) = self.composer.file.clone() else {
            return;
        };
        let tasks = self.tasks.clone();
        std::thread::spawn(move || {
            let _ = tasks.send(Task::Input(InputTask::History(history::load(&file))));
        });
    }

    pub(super) fn input_task(&mut self, task: InputTask, now: Instant) {
        match task {
            InputTask::History(entries) => self.composer.loaded(entries),
            InputTask::ShellOutput(id) => {
                if let Some(running) = self.shell.as_ref().filter(|r| r.id == id) {
                    let text = running.output();
                    if let Some(session) = &mut self.session {
                        session.shell_output(&text);
                    }
                }
            }
            InputTask::ShellEnded(id, state) => {
                if self.shell.as_ref().is_none_or(|running| running.id != id) {
                    return;
                }
                let running = self.shell.take();
                let Some(session) = &mut self.session else {
                    return;
                };
                if let Some(running) = running {
                    session.shell_output(&running.output());
                }
                let report = session
                    .shell()
                    .map(|shell| shell::report(shell, &state, &self.cwd))
                    .unwrap_or_default();
                let effects = session.shell_finished(state, report);
                let quiet = effects.is_empty();
                self.execute(effects, now);
                if quiet {
                    self.say(
                        "The output goes with your next message · enter sends it now",
                        theme::DIM,
                        now,
                        HINT_TIME,
                    );
                }
            }
            InputTask::Image(owner, Ok(image)) => {
                if owner.as_deref() != self.session.as_ref().map(|s| s.session_id().0.as_ref()) {
                    if let Some(owner) = owner {
                        self.pending_images.entry(owner).or_default().push(image);
                    }
                    return;
                }
                self.composer.add_image(image);
            }
            InputTask::Image(owner, Err(error)) => {
                if owner.as_deref() == self.session.as_ref().map(|s| s.session_id().0.as_ref()) {
                    self.warn(error, now)
                }
            }
            InputTask::Files(found) => self.files_read(found),
        }
    }

    /// Runs a command of the user that the session let through.
    pub(super) fn run_shell(&mut self, command: &str, now: Instant) {
        self.shells += 1;
        let tasks = self.tasks.clone();
        match Running::start(self.shells, command, &self.cwd, tasks) {
            Ok(running) => {
                self.since = now;
                self.shell = Some(running);
            }
            Err(error) => {
                if let Some(session) = &mut self.session {
                    let effects = session.shell_finished(ShellState::Failed(error), String::new());
                    self.execute(effects, now);
                }
            }
        }
    }

    /// Esc and Ctrl+C stop a running command first.
    pub(super) fn stop_shell(&mut self) -> bool {
        match &mut self.shell {
            Some(running) => {
                running.stop();
                true
            }
            None => false,
        }
    }

    pub fn shell_running(&self) -> bool {
        self.shell.is_some()
    }

    /// Keys of the input features; true if the key was taken.
    pub(super) fn input_key(&mut self, key: &KeyEvent, now: Instant) -> bool {
        let ctrl = key.modifiers == KeyModifiers::CONTROL;
        let alt = key.modifiers == KeyModifiers::ALT;
        let chord = std::mem::take(&mut self.chord);
        let empty = self.composer.editor.is_empty();
        match key.code {
            KeyCode::Char('e') if ctrl && chord => self.open_editor(),
            KeyCode::Char('s') if ctrl && chord => self.send_now(now),
            KeyCode::Char('x') if ctrl => self.chord = true,
            KeyCode::Char('g') if ctrl => self.open_editor(),
            KeyCode::Char('r') if ctrl => {
                self.search = Some(Search::new(self.composer.full()));
                self.show_match();
            }
            KeyCode::Char('s') if ctrl => {
                let had = !empty || self.composer.shell;
                if self.composer.stash() && had {
                    self.say(
                        "Stashed · ctrl+s on an empty prompt brings it back",
                        theme::DIM,
                        now,
                        HINT_TIME,
                    );
                }
            }
            KeyCode::Char('z') if ctrl && cfg!(unix) => self.outside = Some(Outside::Suspend),
            KeyCode::Char('v') if ctrl || alt => self.paste_image(now),
            KeyCode::Char('p') if alt => self.model_menu(),
            KeyCode::Enter if key.modifiers.contains(KeyModifiers::CONTROL) => self.send_now(now),
            KeyCode::Char('!') if empty && !self.composer.shell && key.modifiers.is_empty() => {
                self.composer.shell = true;
            }
            KeyCode::Backspace | KeyCode::Char('u' | 'h')
                if empty && self.composer.shell && (key.code == KeyCode::Backspace || ctrl) =>
            {
                self.composer.shell = false;
            }
            KeyCode::Tab
                if self.composer.shell
                    && key.modifiers.is_empty()
                    && self.menu_entries().is_none() =>
            {
                if !self.composer.complete_command() {
                    self.say("No earlier command starts so", theme::DIM, now, HINT_TIME);
                }
            }
            _ => return false,
        }
        true
    }

    /// Keys while Ctrl+R searches: the composer shows the selected match.
    pub(super) fn search_key(&mut self, key: &KeyEvent) {
        let Some(search) = &mut self.search else {
            return;
        };
        let ctrl = key.modifiers == KeyModifiers::CONTROL;
        match key.code {
            KeyCode::Esc | KeyCode::Char('c' | 'g') if key.code == KeyCode::Esc || ctrl => {
                let draft = std::mem::take(&mut search.draft);
                self.search = None;
                self.composer.show(&draft);
                return;
            }
            KeyCode::Enter | KeyCode::Tab => {
                self.search = None;
                return;
            }
            KeyCode::Char('s') if ctrl => search.cycle(),
            // Ctrl+R again goes on to an older match, as in a shell.
            KeyCode::Up | KeyCode::Char('r') if key.code == KeyCode::Up || ctrl => {
                search.at += 1;
            }
            KeyCode::Down => search.at = search.at.saturating_sub(1),
            KeyCode::Backspace => search.back(),
            KeyCode::Char(c) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                search.type_char(c);
            }
            _ => return,
        }
        self.show_match();
    }

    /// Puts the selected match in the composer, or the draft if none fits.
    fn show_match(&mut self) {
        let Some(search) = &mut self.search else {
            return;
        };
        let matches = search.matches(&self.composer.history, &self.composer.cwd);
        search.at = search.at.min(matches.len().saturating_sub(1));
        match matches.get(search.at) {
            Some(&index) => self.composer.recall(index),
            None => {
                let draft = search.draft.clone();
                self.composer.show(&draft);
            }
        }
    }

    pub fn search_lines(&self, width: u16, rows: usize) -> Vec<ratatui::text::Line<'static>> {
        let Some(search) = &self.search else {
            return Vec::new();
        };
        let history = &self.composer.history;
        let matches = search.matches(history, &self.composer.cwd);
        search.lines(history, &matches, width, rows)
    }

    /// Vim keys come first; None when vim used the key.
    pub(super) fn vim_key(&mut self, key: KeyEvent) -> Option<KeyEvent> {
        if self.vim.is_none() || self.dialog.is_some() || self.page.is_some() || self.help {
            return Some(key);
        }
        // Esc first closes a list or stops a command, as without vim.
        let busy = self.shell.is_some() || self.menu_entries().is_some();
        let vim = self.vim.as_mut()?;
        if busy && key.code == KeyCode::Esc && vim.mode == Mode::Insert {
            return Some(key);
        }
        match vim.key(&mut self.composer.editor, &key) {
            Done::Taken => None,
            Done::Pass => Some(key),
            Done::As(code) => Some(KeyEvent::new(code, KeyModifiers::NONE)),
        }
    }

    pub(super) fn toggle_vim(&mut self, now: Instant) {
        let _ = self.composer.submit();
        self.vim = self.vim.is_none().then(Vim::default);
        let on = self.vim.is_some();
        if let Err(error) = (Ui { vim: on }).save() {
            self.warn(format!("Could not keep the setting: {error}"), now);
            return;
        }
        let text = if on {
            "Vim keys on · esc for normal mode"
        } else {
            "Vim keys off"
        };
        self.say(text, theme::DIM, now, HINT_TIME);
    }

    /// Pasted text: a placeholder if it is long, an image if it names one.
    pub(super) fn paste(&mut self, text: &str, now: Instant) {
        let hidden = sub_render::count_hidden(text);
        if hidden > 0 {
            self.warn(
                format!("Removed {hidden} invisible characters · review your prompt"),
                now,
            );
        }
        let text = crate::editor::clean(text);
        if self.composer.editor.is_empty() && !self.composer.shell {
            if let Some(command) = text.strip_prefix('!') {
                self.composer.shell = true;
                self.composer.editor.insert(command);
                return;
            }
            if let Some(path) = image_path(&text, &self.cwd) {
                return self.attach_file(path, now);
            }
        } else if !self.composer.shell
            && let Some(path) = image_path(&text, &self.cwd)
        {
            return self.attach_file(path, now);
        }
        let shown = if self.composer.shell {
            text
        } else {
            self.composer.attachments.paste(text)
        };
        self.composer.editor.insert(&shown);
    }

    fn takes_images(&mut self, now: Instant) -> bool {
        let Some(connection) = &self.connection else {
            self.warn("Images can be added once the agent has started", now);
            return false;
        };
        let takes = connection.caps().prompt_image();
        if !takes {
            self.warn("This agent does not take images", now);
        }
        takes
    }

    fn attach_file(&mut self, path: PathBuf, now: Instant) {
        if !self.takes_images(now) {
            self.composer.editor.insert(&path.display().to_string());
            return;
        }
        let owner = self.session.as_ref().map(|s| s.session_id().to_string());
        self.background(move || Task::Input(InputTask::Image(owner, read_image(&path))));
    }

    fn paste_image(&mut self, now: Instant) {
        if self.takes_images(now) {
            let owner = self.session.as_ref().map(|s| s.session_id().to_string());
            self.background(move || Task::Input(InputTask::Image(owner, clipboard_image())));
        }
    }

    /// Runs blocking work on a thread of its own; the program does not wait
    /// for it to end.
    pub(super) fn background(&self, work: impl FnOnce() -> Task + Send + 'static) {
        let tasks = self.tasks.clone();
        std::thread::spawn(move || {
            let _ = tasks.send(work());
        });
    }

    fn open_editor(&mut self) {
        let text = self.composer.attachments.expand(&self.composer.full());
        self.outside = Some(Outside::Edit(text));
    }

    /// The other program has given the terminal back.
    pub fn came_back(&mut self, back: Back, now: Instant) {
        self.redraw = true;
        match back {
            Back::Edited(Ok(text)) => {
                let full = self.composer.full();
                let pastes = self.composer.attachments.pastes(&full);
                let text = self.composer.attachments.fold(&text, &pastes);
                self.composer.show(&text);
            }
            Back::Edited(Err(error)) => self.warn(error, now),
            Back::Resumed => {}
            Back::End => self.quit = true,
        }
    }

    /// Alt+P: the list of models, with the draft kept for later.
    fn model_menu(&mut self) {
        let draft = self.composer.full();
        self.composer.shell = false;
        self.composer.editor.set_text("/model ");
        if !draft.trim().is_empty() {
            self.model_draft = Some(draft);
        }
    }

    /// Brings the draft back once the list of models is done with.
    pub(super) fn restore_model_draft(&mut self) {
        if self.composer.editor.text().starts_with("/model ") && !self.composer.shell {
            return;
        }
        if let Some(draft) = self.model_draft.take()
            && self.composer.editor.is_empty()
        {
            self.composer.show(&draft);
        }
    }

    /// Ctrl+Enter: what is queued and the draft go now, interrupting the
    /// turn.
    fn send_now(&mut self, now: Instant) {
        if self.composer.shell {
            // A command waits for the turn either way.
            return self.send(now);
        }
        let Some(session) = &mut self.session else {
            return self.send(now);
        };
        if session.phase() != Phase::Running {
            return self.send(now);
        }
        let mut texts = Vec::new();
        let mut commands = Vec::new();
        for entry in session.take_back() {
            match entry {
                Queued::Message(message) => texts.push(message.text),
                Queued::Shell(command) => commands.push(command),
            }
        }
        let draft = self.composer.full();
        if !draft.trim().is_empty() {
            texts.push(draft);
        }
        if texts.is_empty() {
            // Only a command was taken back: it waits as before.
            for command in commands {
                let _ = session.submit_shell(command);
            }
            return;
        }
        self.composer.show(&texts.join("\n"));
        let (Queued::Message(message), error) = self.composer.submit() else {
            return;
        };
        let mut effects = session_first(self, message);
        if let Some(session) = &mut self.session {
            effects.extend(session.cancel());
        }
        self.execute(effects, now);
        if let Some(error) = error {
            self.warn(error, now);
        }
    }

    /// Enter without text sends what commands have printed.
    pub(super) fn send_reports(&mut self, now: Instant) -> bool {
        let Some(session) = &mut self.session else {
            return false;
        };
        if !session.has_reports() || session.queue_paused() {
            return false;
        }
        let effects = session.submit(Message::default());
        self.execute(effects, now);
        true
    }
}

/// Queues `message`; it goes as soon as the cancelled turn ends.
fn session_first(app: &mut App, message: Message) -> Vec<sub_core::Effect> {
    app.session
        .as_mut()
        .map_or_else(Vec::new, |session| session.submit(message))
}

/// A pasted text that names an image file.
fn image_path(text: &str, cwd: &Path) -> Option<PathBuf> {
    let text = text.trim();
    if text.contains('\n') || text.is_empty() {
        return None;
    }
    let unquoted = text
        .strip_prefix('\'')
        .and_then(|t| t.strip_suffix('\''))
        .or_else(|| text.strip_prefix('"').and_then(|t| t.strip_suffix('"')))
        .map_or_else(|| text.replace("\\ ", " "), str::to_string);
    let unquoted = unquoted.strip_prefix("file://").unwrap_or(&unquoted);
    let path = match unquoted.strip_prefix("~/") {
        Some(rest) => std::env::home_dir()?.join(rest),
        None => cwd.join(unquoted),
    };
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    (IMAGE_TYPES.contains(&extension.as_str()) && path.is_file()).then_some(path)
}

fn read_image(path: &Path) -> Result<Image, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_IMAGE as u64 + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("The image cannot be read: {error}"))?;
    image(&bytes)
}

fn image(bytes: &[u8]) -> Result<Image, String> {
    if bytes.len() > MAX_IMAGE {
        return Err("The image is larger than 20 MiB".to_string());
    }
    let mime = match bytes {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "image/webp",
        _ => return Err("That is not a PNG, JPEG, GIF or WebP image".to_string()),
    };
    Ok(Image {
        data: base64::engine::general_purpose::STANDARD.encode(bytes),
        mime,
    })
}

/// The image on the clipboard, read with the system's own tools.
fn clipboard_image() -> Result<Image, String> {
    let none = || "There is no image on the clipboard".to_string();
    let run = |program: &str, args: &[&str]| -> Option<Vec<u8>> {
        let output = std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        (output.status.success() && !output.stdout.is_empty()).then_some(output.stdout)
    };
    let bytes = if cfg!(target_os = "macos") {
        let script =
            "try\nset d to the clipboard as «class PNGf»\non error\nreturn \"\"\nend try\nreturn d";
        let out = run("osascript", &["-e", script]).ok_or_else(none)?;
        // «data PNGf89504E…»
        let text = String::from_utf8_lossy(&out);
        let hex = text
            .trim()
            .strip_prefix("«data PNGf")
            .and_then(|t| t.strip_suffix('»'))
            .ok_or_else(none)?;
        if !hex.is_ascii() || !hex.len().is_multiple_of(2) {
            return Err(none());
        }
        (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| none())?
    } else if cfg!(windows) {
        let script = "Add-Type -AssemblyName System.Windows.Forms; \
            $i = [Windows.Forms.Clipboard]::GetImage(); if ($i) { \
            $m = New-Object IO.MemoryStream; $i.Save($m, 'Png'); \
            [Convert]::ToBase64String($m.ToArray()) }";
        let out =
            run("powershell", &["-NoProfile", "-STA", "-Command", script]).ok_or_else(none)?;
        base64::engine::general_purpose::STANDARD
            .decode(String::from_utf8_lossy(&out).trim())
            .map_err(|_| none())?
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        run("wl-paste", &["--no-newline", "--type", "image/png"]).ok_or_else(none)?
    } else {
        run(
            "xclip",
            &["-selection", "clipboard", "-t", "image/png", "-o"],
        )
        .ok_or_else(none)?
    };
    image(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_twenty_mib_attachment_is_accepted_and_one_byte_more_is_refused() {
        let mut bytes = vec![0; 20 * 1024 * 1024];
        bytes[..4].copy_from_slice(b"\x89PNG");
        assert!(image(&bytes).is_ok());
        bytes.push(0);
        assert!(image(&bytes).is_err());
    }

    #[test]
    fn images_are_known_by_their_bytes() {
        assert_eq!(image(b"\x89PNG....").map(|i| i.mime), Ok("image/png"));
        assert!(image(b"<svg>").is_err());
    }

    #[test]
    fn pasted_paths_may_be_quoted() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(dir.path().join("a b.png"), b"x").expect("file");
        for text in ["a b.png", "'a b.png'", "a\\ b.png", " \"a b.png\"\n"] {
            assert!(image_path(text, dir.path()).is_some(), "{text}");
        }
        assert!(image_path("a.png", dir.path()).is_none());
        assert!(image_path("a b.png\nmore", dir.path()).is_none());
    }
}
