//! Where a Local Host lives (spec §13.2), the same as the Go client: the
//! socket and startup lock in a private runtime folder, the state beside
//! the config.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::ipc::IpcError;

/// The paths of one Host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub run_dir: PathBuf,
    pub socket: PathBuf,
    pub lock: PathBuf,
    pub state: PathBuf,
}

/// Room under the smallest `sun_path` (104 on macOS; 108 on Windows less
/// the terminator).
const MAX_SOCKET_PATH: usize = if cfg!(windows) { 107 } else { 100 };

impl Paths {
    /// The Host of a client config: each resolved config path has its own.
    pub fn for_config(config: &Path) -> io::Result<Self> {
        Self::in_run_dir(config, run_dir()?)
    }

    /// [`for_config`](Self::for_config) with another runtime folder than
    /// the user's.
    pub fn in_run_dir(config: &Path, run_dir: PathBuf) -> io::Result<Self> {
        let abs = sub_gate::clean_path(&std::path::absolute(config)?);
        let text = abs.to_str().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "expected a UTF-8 config path")
        })?;
        let sum = Sha256::digest(text.as_bytes());
        let name: String = sum[..8].iter().map(|b| format!("{b:02x}")).collect();
        let state = sub_wire::config::client_state_dir(&abs)?.join("host");
        let paths = Self {
            socket: run_dir.join(format!("{name}.sock")),
            lock: run_dir.join(format!("{name}.lock")),
            run_dir,
            state,
        };
        let len = paths.socket.as_os_str().len();
        if len > MAX_SOCKET_PATH {
            return Err(io::Error::other(format!(
                "Local Host socket path {} is longer than {MAX_SOCKET_PATH} bytes: set XDG_RUNTIME_DIR to a shorter directory",
                paths.socket.display()
            )));
        }
        Ok(paths)
    }

    /// The session index of this Host.
    pub fn index(&self) -> PathBuf {
        self.state.join("sessions.json")
    }

    /// Where an auto-started Host writes its log.
    pub fn log(&self) -> PathBuf {
        self.state.join("host.log")
    }
}

/// `$XDG_RUNTIME_DIR/sub2agent`, or a per-user folder in /tmp.
#[cfg(unix)]
fn run_dir() -> io::Result<PathBuf> {
    match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        Some(x) if x.is_absolute() => Ok(x.join("sub2agent")),
        _ => Ok(PathBuf::from(format!(
            "/tmp/sub2agent-{}",
            rustix::process::getuid().as_raw()
        ))),
    }
}

/// `%LOCALAPPDATA%\sub2agent\run`, private to the user's profile.
#[cfg(windows)]
fn run_dir() -> io::Result<PathBuf> {
    match std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        Some(base) => Ok(PathBuf::from(base).join("sub2agent").join("run")),
        None => Err(io::Error::other("LOCALAPPDATA is not set")),
    }
}

/// Creates the runtime folder if needed and checks it is private.
pub fn private_run_dir(dir: &Path) -> Result<(), IpcError> {
    crate::private::create_dir(dir)?;
    check_run_dir(dir)
}

/// Refuses a runtime folder another user could reach: a link, a folder
/// owned by someone else, or one open to others.
#[cfg(unix)]
pub fn check_run_dir(dir: &Path) -> Result<(), IpcError> {
    use std::os::unix::fs::MetadataExt;
    let meta = match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(IpcError::NotRunning),
        other => other?,
    };
    let shown = dir.display();
    if !meta.is_dir() {
        return Err(IpcError::Other(format!("{shown} is not a directory")));
    }
    if meta.uid() != rustix::process::getuid().as_raw() {
        let why = format!("{shown} is not owned by you: refusing to use it");
        return Err(IpcError::Other(why));
    }
    let perm = meta.mode() & 0o777;
    if perm & 0o077 != 0 {
        let why = format!("{shown} is open to other users (mode {perm:o}): run chmod 700 {shown}");
        return Err(IpcError::Other(why));
    }
    Ok(())
}

/// Refuses a reparse point or a non-folder; the profile's ACL keeps
/// other users out.
#[cfg(windows)]
pub fn check_run_dir(dir: &Path) -> Result<(), IpcError> {
    let meta = match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(IpcError::NotRunning),
        other => other?,
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        let why = format!("{} is not a plain directory", dir.display());
        return Err(IpcError::Other(why));
    }
    Ok(())
}

/// Whether what sits at the socket path may be a socket.
pub fn is_socket(meta: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        meta.file_type().is_socket()
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        // Never unlink an ordinary file or a symlink as a stale socket.
        !meta.is_dir()
            && !meta.file_type().is_symlink()
            && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
}
