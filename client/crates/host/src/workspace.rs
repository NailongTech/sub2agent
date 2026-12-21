//! The identity of a launch folder (spec §13.3).

use std::path::Path;

/// The cleaned absolute path as spelled, with symlinks and case kept, so
/// parent, child and worktree folders stay apart. The folder must exist and
/// be readable.
pub fn workspace(dir: &str) -> Result<String, String> {
    if !Path::new(dir).is_absolute() {
        return Err(format!("cwd {dir:?} must be an absolute path"));
    }
    let clean = sub_gate::clean_path(Path::new(dir));
    let id = clean
        .to_str()
        .ok_or("cwd is not valid Unicode")?
        .to_string();
    let real = clean.canonicalize().map_err(|e| format!("cwd {id}: {e}"))?;
    if !real.is_dir() {
        return Err(format!("cwd {id} is not a directory"));
    }
    std::fs::read_dir(&real).map_err(|e| format!("cwd {id}: {e}"))?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_spelling_and_refuses_what_is_no_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        std::fs::create_dir(dir.path().join("a")).unwrap();
        std::fs::write(dir.path().join("file"), "").unwrap();
        assert_eq!(
            workspace(&format!("{root}/a/../a/")).unwrap(),
            dir.path().join("a").to_str().unwrap()
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("a"), dir.path().join("link")).unwrap();
            let link = format!("{root}/link");
            assert_eq!(workspace(&link).unwrap(), link);
        }
        for bad in ["", "rel", &format!("{root}/none"), &format!("{root}/file")] {
            assert!(workspace(bad).is_err(), "{bad}");
        }
    }
}
