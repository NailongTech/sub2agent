//! Opening a web page in the user's browser.

use std::io;
use std::process::Stdio;

/// `url` must have passed [`crate::dialog::is_web_address`].
pub fn open(url: &str) -> io::Result<()> {
    // Never through a shell: `&` and friends are part of many addresses.
    let (program, args): (&str, &[&str]) = if cfg!(windows) {
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else if cfg!(target_os = "macos") {
        ("open", &[])
    } else {
        ("xdg-open", &[])
    };
    let mut child = tokio::process::Command::new(program)
        .args(args)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    tokio::spawn(async move { child.wait().await });
    Ok(())
}
