//! The terminal is given back whatever ends the session. This test program
//! runs itself in a real PTY as the session (`child` below).
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead, Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use sub_pty::{Input, Terminal};

const SCENARIO: &str = "SUB_PTY_TEST_SCENARIO";
const TIMEOUT: Duration = Duration::from_secs(10);

/// The session side. Does nothing unless a test below started it.
#[test]
fn child() {
    let Ok(scenario) = std::env::var(SCENARIO) else {
        return;
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(session(&scenario));
    if scenario == "exit" {
        // Stands in for whatever reads the terminal next, like the launcher.
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line).unwrap();
        println!("next reader got {:?}", line.trim());
    }
}

async fn session(_scenario: &str) {
    let mut terminal = Terminal::open().unwrap();
    let mut input = Input::stdin().unwrap();
    let mut term =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).unwrap();
    let remote = "\x1b[?1049h\x1b[?2004hremote";
    terminal.observe(remote.as_bytes());
    let (cols, rows) = terminal.size();
    print!("{remote} size {cols}x{rows} ready\r\n");
    std::io::stdout().flush().unwrap();
    loop {
        tokio::select! {
            key = input.next() => match key.as_deref() {
                Some(b"q") => return,
                Some(b"p") => panic!("on purpose"),
                Some(b"b") => {
                    let _ = std::thread::spawn(|| panic!("in the background")).join();
                    print!("background panicked\r\n");
                    std::io::stdout().flush().unwrap();
                }
                _ => {}
            },
            (cols, rows) = terminal.resized() => {
                print!("resized {cols}x{rows}\r\n");
                std::io::stdout().flush().unwrap();
            }
            _ = term.recv() => sub_pty::restore_and_exit(143),
        }
    }
}

struct Session {
    master: Box<dyn MasterPty + Send>,
    input: Box<dyn Write + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    output: Arc<Mutex<Vec<u8>>>,
    settings: String,
}

impl Session {
    fn start(scenario: &str) -> Self {
        let pty = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                ..PtySize::default()
            })
            .unwrap();
        let mut command = CommandBuilder::new(std::env::current_exe().unwrap());
        command.args(["--exact", "child", "--nocapture", "--test-threads=1"]);
        command.env(SCENARIO, scenario);
        let settings = settings(&*pty.master);
        let mut reader = pty.master.try_clone_reader().unwrap();
        let output = Arc::new(Mutex::new(Vec::new()));
        let shared = output.clone();
        std::thread::spawn(move || {
            let mut bytes = [0; 4096];
            while let Ok(count @ 1..) = reader.read(&mut bytes) {
                shared.lock().unwrap().extend_from_slice(&bytes[..count]);
            }
        });
        let child = pty.slave.spawn_command(command).unwrap();
        // Keeps the terminal alive after the child, to read its settings.
        std::mem::forget(pty.slave);
        let input = pty.master.take_writer().unwrap();
        let session = Self {
            master: pty.master,
            input,
            child,
            output,
            settings,
        };
        session.see("ready");
        session
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned()
    }

    #[track_caller]
    fn see(&self, text: &str) {
        let start = Instant::now();
        while !self.text().contains(text) {
            assert!(
                start.elapsed() < TIMEOUT,
                "never saw {text:?} in {:?}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn send(&mut self, keys: &str) {
        self.input.write_all(keys.as_bytes()).unwrap();
        self.input.flush().unwrap();
    }

    /// Waits for the end, and checks that the settings are the ones before.
    #[track_caller]
    fn ends_restored(&mut self) -> u32 {
        let start = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(start.elapsed() < TIMEOUT, "still runs: {:?}", self.text());
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(settings(&*self.master), self.settings);
        status.exit_code()
    }

    /// The output after the session restored the terminal.
    #[track_caller]
    fn after_reset(&self) -> String {
        let text = self.text();
        let at = text.rfind("\x1b[?2004l").expect("no reset written");
        let rest = &text[at..];
        assert!(
            rest.contains("\x1b[?1049l"),
            "the alternate screen was not left"
        );
        rest.to_string()
    }
}

fn settings(master: &dyn MasterPty) -> String {
    format!("{:?}", master.get_termios().unwrap())
}

/// Go: TestSessionEndLeavesNextKeystrokeOnTerminal. A key typed after the
/// session belongs to the next reader of the terminal, in cooked mode.
#[test]
fn session_end_leaves_next_keystroke_on_terminal() {
    let mut session = Session::start("exit");
    session.send("q");
    session.see("\x1b[?1049l");
    session.send("x\n");
    session.see("next reader got \"x\"");
    assert_eq!(session.ends_restored(), 0);
    session.after_reset();
}

#[test]
fn panic_restores_terminal_before_its_message() {
    let mut session = Session::start("panic");
    session.send("p");
    assert_ne!(session.ends_restored(), 0);
    session.see("on purpose");
    assert!(session.after_reset().contains("on purpose"));
}

/// A panic of another thread must not restore the terminal under the session.
#[test]
fn background_panic_is_kept_for_later() {
    let mut session = Session::start("panic");
    session.send("b");
    session.see("background panicked");
    assert!(!session.text().contains("in the background"));
    assert!(!session.text().contains("\x1b[?2004l"));
    session.send("q");
    assert_eq!(session.ends_restored(), 0);
}

#[test]
fn terminate_signal_restores_terminal() {
    let mut session = Session::start("signal");
    let pid = session.child.process_id().unwrap();
    let status = std::process::Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status();
    assert!(status.unwrap().success());
    assert_eq!(session.ends_restored(), 143);
    session.after_reset();
}

#[test]
fn resize_is_reported_once_per_new_size() {
    let mut session = Session::start("resize");
    session.see("size 80x24");
    let size = |cols, rows| PtySize {
        rows,
        cols,
        ..PtySize::default()
    };
    session.master.resize(size(100, 30)).unwrap();
    session.see("resized 100x30");
    session.master.resize(size(100, 30)).unwrap();
    session.master.resize(size(60, 20)).unwrap();
    session.see("resized 60x20");
    assert_eq!(session.text().matches("resized").count(), 2);
    session.send("q");
    assert_eq!(session.ends_restored(), 0);
}
