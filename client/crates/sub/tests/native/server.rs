//! A real `sub2agentd` on loopback with one user, as in the tests of crate
//! `remote`.

use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use tempfile::TempDir;

pub struct Server {
    pub address: String,
    pub key: String,
    pub dir: TempDir,
    child: Child,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The server's program, or `None` after saying so when there is no Go.
fn binary() -> Option<&'static Path> {
    static BUILT: OnceLock<Option<PathBuf>> = OnceLock::new();
    BUILT.get_or_init(build).as_deref()
}

fn build() -> Option<PathBuf> {
    if let Err(e) = Command::new("go").arg("version").output() {
        let message = format!("cannot run `go` ({e}): nothing was tested against the server");
        assert!(
            std::env::var("CI").as_deref() != Ok("true"),
            "{message}; install Go in this CI job"
        );
        // Past the test harness, which hides the output of passing tests.
        let text = format!("\nWARNING: {message}\n");
        std::io::stderr().write_all(text.as_bytes()).unwrap();
        return None;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let exe = Path::new(env!("CARGO_TARGET_TMPDIR")).join("sub2agentd");
    let built = Command::new("go")
        .current_dir(root)
        .args(["build", "-o"])
        .arg(&exe)
        .arg("./cmd/sub2agentd")
        .status()
        .unwrap();
    assert!(built.success(), "sub2agentd does not build");
    Some(exe)
}

impl Server {
    /// Serves the vendor CLI `agent`, a Python script in which `DIR` stands
    /// for the server's folder as a Python string.
    pub fn start(agent: &str, script: &str) -> Option<Server> {
        let program = binary()?;
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        let script = script.replace("DIR", &format!("{:?}", dir.path()));
        let file = at(agent);
        std::fs::write(&file, format!("#!/usr/bin/env python3\n{script}")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();

        let address = free_port();
        let config = format!(
            "listen = {address:?}\ndata_dir = {:?}\n\
             keepalive = \"100ms\"\nquota_after_use = \"off\"\n\
             [admin]\nlisten = \"\"\n[database]\ndriver = \"sqlite\"\ndsn = {:?}\n\
             [security]\nmaster_key_file = {:?}\n[sandbox]\nengine = \"none\"\n\
             [binaries]\n{agent} = {file:?}\n",
            at("data"),
            at("db.sqlite"),
            at("master.key"),
        );
        std::fs::write(at("server.toml"), config).unwrap();
        std::fs::create_dir(at("server-home")).unwrap();
        let command = |args: &[&str]| {
            let mut command = Command::new(program);
            command
                .args(args)
                .arg("--config")
                .arg(at("server.toml"))
                .env("HOME", at("server-home"))
                .env_remove("XDG_CONFIG_HOME")
                .env_remove("XDG_DATA_HOME");
            command
        };
        let account = format!("{agent}-1");
        run(
            command(&["account", "add", "--agent", agent, "--name", &account])
                .args(["--concurrency", "4"]),
        );
        let made = run(command(&["user", "create", "--name", "tester"])
            .args(["--agents", agent, "--budget", "10"])
            .args(["--email", "tester@example.com"]));
        let made = String::from_utf8(made.stdout).unwrap();
        let key = made
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with("sub_k_"));

        let log = std::fs::File::create(at("server.log")).unwrap();
        let child = command(&["serve"])
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        let server = Server {
            key: key.unwrap().into(),
            address,
            dir,
            child,
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        while std::net::TcpStream::connect(&server.address).is_err() {
            assert!(Instant::now() < deadline, "sub2agentd does not listen");
            std::thread::sleep(Duration::from_millis(20));
        }
        Some(server)
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
}

fn free_port() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().to_string()
}

fn run(command: &mut Command) -> Output {
    let output = command.output().unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{command:?}: {error}");
    output
}
