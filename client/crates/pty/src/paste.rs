//! Pasting or dropping a picture or PDF from this computer: terminals send
//! its path as a bracketed paste. The file is copied to the server, and the
//! path there takes the place of the local one.

use std::ops::Range;
use std::path::PathBuf;

use crate::MAX_ATTACHMENT_BYTES;

const START: &str = "\x1b[200~";
const END: &str = "\x1b[201~";
const EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "pdf"];

/// A file whose path was pasted.
#[derive(Debug, PartialEq, Eq)]
pub struct Attachment {
    pub path: PathBuf,
    /// Where the path is in the typed bytes.
    at: Range<usize>,
}

/// The existing local picture or PDF that `typed` is a paste of.
pub fn find_attachment(typed: &[u8]) -> Option<Attachment> {
    let typed = str::from_utf8(typed).ok()?;
    let start = typed.find(START)? + START.len();
    let end = start + typed[start..].find(END)?;
    let path = unescape(typed[start..end].trim());
    let (_, extension) = path.rsplit_once('.')?;
    if !EXTENSIONS.contains(&extension.to_lowercase().as_str()) {
        return None;
    }
    let path = PathBuf::from(path);
    let file = std::fs::metadata(&path).ok()?;
    (file.is_file() && file.len() <= MAX_ATTACHMENT_BYTES).then_some(Attachment {
        path,
        at: start..end,
    })
}

impl Attachment {
    /// `typed` with the path on the server instead.
    pub fn replace(&self, typed: &[u8], remote: &str) -> Vec<u8> {
        [
            &typed[..self.at.start],
            remote.as_bytes(),
            &typed[self.at.end..],
        ]
        .concat()
    }
}

/// Terminals quote a dropped path, or put a backslash before its spaces.
fn unescape(path: &str) -> String {
    ['\'', '"']
        .iter()
        .find_map(|&quote| path.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(path)
        .replace("\\ ", " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paste(text: &str) -> Vec<u8> {
        format!("a{START}{text}{END}b").into_bytes()
    }

    #[test]
    fn pasted_path_becomes_the_remote_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my shot.PNG");
        std::fs::write(&path, "x").unwrap();
        let plain = path.to_str().unwrap();
        for text in [
            plain.to_string(),
            format!(" {plain}\n"),
            format!("'{plain}'"),
            format!("\"{plain}\""),
            plain.replace(' ', "\\ "),
        ] {
            let typed = paste(&text);
            let found = find_attachment(&typed).expect(&text);
            assert_eq!(found.path, path);
            assert_eq!(
                found.replace(&typed, "/srv/x.png"),
                paste("/srv/x.png"),
                "{text}"
            );
        }
    }

    #[test]
    fn other_input_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name).to_str().unwrap().to_string();
        std::fs::write(at("notes.txt"), "x").unwrap();
        std::fs::write(at("a.png"), "x").unwrap();
        std::fs::create_dir(at("dir.png")).unwrap();
        for typed in [
            paste(&at("notes.txt")),
            paste(&at("dir.png")),
            paste(&at("missing.png")),
            paste("'"),
            paste(""),
            at("a.png").into_bytes(),
            format!("{END}{}{START}", at("a.png")).into_bytes(),
            b"\x1b[200~\xff.png\x1b[201~".to_vec(),
        ] {
            assert_eq!(find_attachment(&typed), None);
        }
    }

    /// Base64 made the frame larger than the server reads, and it dropped the
    /// connection.
    #[test]
    fn attachment_too_large_for_a_frame_is_not_staged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.png");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(49 << 19).unwrap(); // 24.5 MiB
        assert_eq!(find_attachment(&paste(path.to_str().unwrap())), None);
        file.set_len(MAX_ATTACHMENT_BYTES).unwrap();
        assert!(find_attachment(&paste(path.to_str().unwrap())).is_some());
    }
}
