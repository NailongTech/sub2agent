//! Finding programs on `PATH`, as Go's exec.LookPath does, but only in
//! absolute folders.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Finds `name`. A name with a folder in it must be absolute: a relative one
/// would depend on the folder the Host was started from.
pub fn look_path(name: &str) -> Option<PathBuf> {
    look_in(name, std::env::var_os("PATH"), std::env::var_os("PATHEXT"))
}

fn look_in(name: &str, path: Option<OsString>, pathext: Option<OsString>) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    let candidates = |p: PathBuf| with_extensions(p, pathext.clone());
    if name.contains('/') || name.contains(std::path::MAIN_SEPARATOR) {
        let p = Path::new(name);
        return p
            .is_absolute()
            .then(|| candidates(p.into()).into_iter().find(|c| runnable(c)))
            .flatten();
    }
    std::env::split_paths(&path?)
        .filter(|d| d.is_absolute())
        .flat_map(|d| candidates(d.join(name)))
        .find(|c| runnable(c))
}

/// On Windows a program may be named without its extension (npm installs
/// `.cmd` shims); elsewhere the name is the file.
fn with_extensions(p: PathBuf, pathext: Option<OsString>) -> Vec<PathBuf> {
    if !cfg!(windows) || p.extension().is_some() {
        return vec![p];
    }
    let exts = pathext
        .and_then(|e| e.into_string().ok())
        .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());
    exts.split(';')
        .filter(|e| e.starts_with('.'))
        .map(|e| {
            let mut s = p.clone().into_os_string();
            s.push(e);
            PathBuf::from(s)
        })
        .collect()
}

#[cfg(unix)]
fn runnable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn runnable(p: &Path) -> bool {
    p.is_file()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn finds_programs_only_in_absolute_folders() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("tool");
        std::fs::write(&tool, "").unwrap();
        std::fs::write(dir.path().join("plain"), "").unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::join_paths(["rel", dir.path().to_str().unwrap()]).unwrap();
        assert_eq!(
            look_in("tool", Some(path.clone()), None),
            Some(tool.clone())
        );
        assert_eq!(look_in("plain", Some(path.clone()), None), None);
        assert_eq!(look_in(tool.to_str().unwrap(), None, None), Some(tool));
        assert_eq!(look_in("./tool", Some(path), None), None);
    }
}
