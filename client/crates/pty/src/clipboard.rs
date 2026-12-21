//! Reads the clipboard of this computer with the programs the system has for
//! it. Windows has none that reads a picture, so there it is always empty.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::MAX_ATTACHMENT_BYTES;

/// The owner of the clipboard may hang.
const TIMEOUT: Duration = Duration::from_secs(10);

pub struct Clip {
    pub mime: &'static str,
    pub data: Vec<u8>,
}

/// The picture on the clipboard if one of `types` is an image type, else its
/// text. `None` when it is empty, too large or out of reach.
pub async fn read_clipboard(types: &[String]) -> Option<Clip> {
    let image = types.iter().any(|t| t.starts_with("image/"));
    tokio::time::timeout(TIMEOUT, read(image)).await.ok()?
}

async fn read(image: bool) -> Option<Clip> {
    if image && let Some(data) = picture().await {
        return Some(Clip {
            mime: "image/png",
            data,
        });
    }
    let data = text().await?;
    Some(Clip {
        mime: "text/plain",
        data,
    })
}

#[cfg(target_os = "macos")]
async fn picture() -> Option<Vec<u8>> {
    const SCRIPT: &str = "on run argv
  set img to the clipboard as «class PNGf»
  set fh to open for access (POSIX file (item 1 of argv)) with write permission
  set eof fh to 0
  write img to fh
  close access fh
end run";
    let file = tempfile::NamedTempFile::new().ok()?;
    let status = Command::new("/usr/bin/osascript")
        .args(["-e", SCRIPT])
        .arg(file.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status();
    if !status.await.ok()?.success() {
        return None;
    }
    let size = file.as_file().metadata().ok()?.len();
    if size == 0 || size > MAX_ATTACHMENT_BYTES {
        return None;
    }
    std::fs::read(file.path()).ok()
}

#[cfg(target_os = "macos")]
async fn text() -> Option<Vec<u8>> {
    output(Path::new("/usr/bin/pbpaste"), &[]).await
}

#[cfg(not(target_os = "macos"))]
async fn picture() -> Option<Vec<u8>> {
    let wayland = run("wl-paste", &["--no-newline", "--type", "image/png"]).await;
    if wayland.is_some() {
        return wayland;
    }
    let x11 = ["-selection", "clipboard", "-t", "image/png", "-o"];
    run("xclip", &x11).await
}

#[cfg(not(target_os = "macos"))]
async fn text() -> Option<Vec<u8>> {
    let wayland = run("wl-paste", &["--no-newline"]).await;
    if wayland.is_some() {
        return wayland;
    }
    run("xclip", &["-selection", "clipboard", "-o"]).await
}

#[cfg(not(target_os = "macos"))]
async fn run(program: &str, args: &[&str]) -> Option<Vec<u8>> {
    output(&sub_gate::find_program(program)?, args).await
}

async fn output(program: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut data = Vec::new();
    let stdout = child.stdout.take()?;
    let mut limited = stdout.take(MAX_ATTACHMENT_BYTES + 1);
    limited.read_to_end(&mut data).await.ok()?;
    if data.is_empty() || data.len() as u64 > MAX_ATTACHMENT_BYTES {
        return None;
    }
    child.wait().await.ok()?.success().then_some(data)
}
