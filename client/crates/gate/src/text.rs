//! Text as the agent expects it: the wording of the Go client's errors and
//! its way of cutting long output.

use std::io;
use std::path::Path;

/// Every byte that is not valid UTF-8 becomes one U+FFFD.
pub fn lossy(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        out.push_str(chunk.valid());
        out.extend(chunk.invalid().iter().map(|_| char::REPLACEMENT_CHARACTER));
    }
    out
}

/// `permission denied` rather than `Permission denied (os error 13)`.
pub fn reason(err: &io::Error) -> String {
    let s = err.to_string();
    if err.raw_os_error().is_none() {
        return s;
    }
    let s = s.split(" (os error").next().unwrap_or(&s);
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_lowercase().chain(c).collect())
        .unwrap_or_default()
}

pub fn failed(op: &str, path: &Path, err: &io::Error) -> String {
    format!("{op} {}: {}", path.display(), reason(err))
}

/// `1.5s`, `2m0s`.
pub fn seconds(ms: u64) -> String {
    let (min, ms) = (ms / 60_000, ms % 60_000);
    let mut s = (ms / 1000).to_string();
    if !ms.is_multiple_of(1000) {
        s = format!("{s}.{:03}", ms % 1000)
            .trim_end_matches('0')
            .to_string();
    }
    if min > 0 {
        format!("{min}m{s}s")
    } else {
        format!("{s}s")
    }
}

const TAIL: usize = crate::MAX_OUTPUT_CHARS / 3;

/// Output of any length in little memory: the start and the end are kept.
pub struct Clip {
    head: Vec<u8>,
    tail: Vec<u8>,
    total: usize,
    /// Newlines not added yet: they are dropped if nothing follows.
    newlines: usize,
    keep_newlines: bool,
}

impl Clip {
    /// Drops newlines at the end.
    pub fn trimmed() -> Self {
        Clip {
            head: Vec::new(),
            tail: Vec::new(),
            total: 0,
            newlines: 0,
            keep_newlines: false,
        }
    }

    pub fn whole() -> Self {
        Clip {
            keep_newlines: true,
            ..Clip::trimmed()
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        if self.keep_newlines {
            return self.add(bytes);
        }
        let Some(last) = bytes.iter().rposition(|b| *b != b'\n') else {
            self.newlines += bytes.len();
            return;
        };
        while self.newlines > 0 {
            let n = self.newlines.min(4096);
            self.add(&[b'\n'; 4096][..n]);
            self.newlines -= n;
        }
        self.add(&bytes[..=last]);
        self.newlines = bytes.len() - last - 1;
    }

    fn add(&mut self, bytes: &[u8]) {
        self.total += bytes.len();
        let room = (crate::MAX_OUTPUT_CHARS - self.head.len()).min(bytes.len());
        self.head.extend_from_slice(&bytes[..room]);
        self.tail
            .extend_from_slice(&bytes[bytes.len().saturating_sub(TAIL)..]);
        if self.tail.len() > 4 * TAIL {
            self.tail.drain(..self.tail.len() - TAIL);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.total == 0
    }

    pub fn text(&self) -> String {
        if self.total <= crate::MAX_OUTPUT_CHARS {
            return lossy(&self.head);
        }
        let head = crate::MAX_OUTPUT_CHARS * 2 / 3;
        format!(
            "{}\n\n[... {} bytes omitted ...]\n\n{}",
            lossy(&self.head[..head]),
            self.total - head - TAIL,
            lossy(&self.tail[self.tail.len() - TAIL..])
        )
    }
}

pub fn clip(s: &str) -> String {
    let mut c = Clip::whole();
    c.push(s.as_bytes());
    c.text()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_gives_the_same_text_however_the_output_arrives() {
        let data: Vec<u8> = (0..70_000u32)
            .map(|i| {
                if i % 70 == 0 {
                    b'\n'
                } else {
                    b'a' + (i % 23) as u8
                }
            })
            .collect();
        let mut data = data;
        data.extend([b'\n'; 9000]);
        data.extend(b"end\n\n\n");
        let full = &data[..data.len() - 3];
        let want = format!(
            "{}\n\n[... {} bytes omitted ...]\n\n{}",
            lossy(&full[..20_000]),
            full.len() - 30_000,
            lossy(&full[full.len() - 10_000..])
        );
        for size in [1, 7, 4096, 50_000, data.len()] {
            let mut c = Clip::trimmed();
            data.chunks(size).for_each(|b| c.push(b));
            assert_eq!(c.text(), want, "chunks of {size}");
        }
    }

    #[test]
    fn durations_read_like_go() {
        for (ms, want) in [
            (1000, "1s"),
            (1500, "1.5s"),
            (1001, "1.001s"),
            (120_000, "2m0s"),
            (90_500, "1m30.5s"),
        ] {
            assert_eq!(seconds(ms), want);
        }
    }
}
