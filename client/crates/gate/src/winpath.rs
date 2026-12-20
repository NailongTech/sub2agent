//! Windows path spellings that reach a file under another name. The rules
//! are plain text checks, built and tested on every system.

use std::path::{Path, PathBuf};

/// Why a path must be refused on Windows, or `None` when its spelling is
/// safe to resolve.
///
/// Refused: device and verbatim paths (`\\.\`, `\\?\`, `\??\`), which skip
/// the usual name rules; network paths, which also send the user's login
/// hash to the named host; paths relative to a drive (`C:x`) or to the
/// current drive (`\x`); alternate streams (`file:stream`,
/// `.ssh::$INDEX_ALLOCATION`); names Windows shortens (`.ssh.`, `.ssh `);
/// and reserved device names (`CON`, `nul.txt`).
pub fn refuse_windows_path(p: &str) -> Option<&'static str> {
    let s = p.replace('/', "\\");
    if s.starts_with("\\??\\") || s.starts_with("\\\\?\\") || s.starts_with("\\\\.\\") {
        return Some("device paths are not allowed");
    }
    if s.starts_with("\\\\") {
        return Some("network paths are not allowed");
    }
    if s.starts_with('\\') {
        return Some("the path has no drive");
    }
    let b = s.as_bytes();
    let rest = if b.len() >= 2 && b[1] == b':' {
        if !b[0].is_ascii_alphabetic() || b.get(2) != Some(&b'\\') {
            return Some("the path is relative to a drive");
        }
        &s[3..]
    } else {
        &s[..]
    };
    for name in rest.split('\\') {
        if name.is_empty() || name == "." || name == ".." {
            continue;
        }
        if name.contains(|c: char| (c as u32) < 0x20 || "<>:\"|?*".contains(c)) {
            return Some("a name has a character Windows does not allow");
        }
        if name.ends_with(['.', ' ']) {
            return Some("a name ends in a dot or space");
        }
        if reserved(name) {
            return Some("a name is a reserved device");
        }
    }
    None
}

fn reserved(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    if matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) {
        return true;
    }
    let Some(n) = base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
    else {
        return false;
    };
    let mut c = n.chars();
    matches!(
        (c.next(), c.next()),
        (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None)
    )
}

/// Drops the `\\?\` prefix of a resolved path, so it compares with a path
/// as a user writes it.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn plain(p: &Path) -> PathBuf {
    let Some(s) = p.to_str() else {
        return p.to_path_buf();
    };
    if let Some(r) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{r}"));
    }
    match s.strip_prefix(r"\\?\") {
        Some(r) if r.as_bytes().get(1) == Some(&b':') => PathBuf::from(r),
        _ => p.to_path_buf(),
    }
}

/// Whether `path` is `dir` or below it when letter case does not count.
pub fn same_or_below(dir: &Path, path: &Path) -> bool {
    let mut p = path.components();
    dir.components().all(|d| {
        p.next()
            .is_some_and(|c| fold(d.as_os_str()) == fold(c.as_os_str()))
    })
}

/// Upper case first, so letters that only share an upper case (`ſ` and `s`)
/// become equal, as they do on macOS disks.
fn fold(s: &std::ffi::OsStr) -> String {
    s.to_string_lossy().to_uppercase().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_spellings_that_hide_a_file_are_refused() {
        for p in [
            r"\\?\C:\Users\me\.ssh\id_rsa",
            r"\\.\C:\Users\me\.ssh\id_rsa",
            r"\??\C:\Users\me\.ssh\id_rsa",
            "//?/C:/Users/me/.ssh/id_rsa",
            r"\\.\PhysicalDrive0",
            r"\\.\pipe\x",
            r"\\localhost\C$\Users\me\.ssh\id_rsa",
            r"\\evil.example\share\x",
            "//evil.example/share/x",
            r"\Users\me\.ssh\id_rsa",
            "/Users/me/.ssh/id_rsa",
            "C:secret.txt",
            "C:",
            "1:\\x",
            "notes.txt:hidden",
            r"C:\Users\me\.ssh::$INDEX_ALLOCATION\id_rsa",
            r"C:\Users\me\.ssh.\id_rsa",
            r"C:\Users\me\.ssh \id_rsa",
            r"C:\x\...",
            "CON",
            "nul.txt",
            r"a\COM1",
            "lpt9.log",
            "COM\u{b9}",
            "aux .txt",
            "CONOUT$",
            "a\u{1}b",
            "a*b",
            "a\0b",
        ] {
            assert!(refuse_windows_path(p).is_some(), "{p:?} was accepted");
        }
        for p in [
            r"C:\Users\me\proj\main.rs",
            "C:/Users/me/proj/main.rs",
            r"src\main.rs",
            r"..\other\x",
            ".",
            "",
            ".env",
            "console.log",
            "common.rs",
            "COM10",
            "日本語.txt",
        ] {
            assert_eq!(refuse_windows_path(p), None, "{p:?} was refused");
        }
    }

    #[test]
    fn plain_drops_only_the_prefix() {
        assert_eq!(plain(Path::new(r"\\?\C:\a")), PathBuf::from(r"C:\a"));
        assert_eq!(
            plain(Path::new(r"\\?\UNC\h\s\a")),
            PathBuf::from(r"\\h\s\a")
        );
        assert_eq!(
            plain(Path::new(r"\\?\Volume{1}\a")),
            PathBuf::from(r"\\?\Volume{1}\a")
        );
    }

    #[test]
    fn letter_case_never_hides_a_denied_directory() {
        let d = Path::new("/h/.ssh");
        for p in ["/h/.ssh", "/h/.SSH/id_rsa", "/H/.\u{17f}\u{17f}h/x"] {
            assert!(same_or_below(d, Path::new(p)), "{p}");
        }
        for p in ["/h/.sshx", "/h", "/h/ssh/x"] {
            assert!(!same_or_below(d, Path::new(p)), "{p}");
        }
    }
}
