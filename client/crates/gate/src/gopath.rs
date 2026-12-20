//! Path and pattern rules with the results the agent already knows from the
//! Go client (`filepath.Clean`, `filepath.Match`).

use std::path::{Component, Path, PathBuf};

/// Removes `.`, `..` and doubled separators by text alone.
pub fn clean(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => out.push(".."),
            },
            c => out.push(c),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// A path below a start directory with `/` between its parts.
pub fn to_slash(rel: &Path) -> String {
    let parts: Vec<_> = rel.iter().map(|c| c.to_string_lossy()).collect();
    parts.join("/")
}

/// Whether `name` matches a shell pattern, as Go's `filepath.Match` decides:
/// `*` and `?` stop at `/`, and a malformed pattern matches nothing.
pub fn glob_match(pattern: &str, name: &str) -> bool {
    let mut pattern = pattern.as_bytes();
    let mut name = name.as_bytes();
    'pattern: while !pattern.is_empty() {
        let (star, chunk, rest) = scan_chunk(pattern);
        pattern = rest;
        if star && chunk.is_empty() {
            return !name.contains(&b'/');
        }
        let last = pattern.is_empty();
        if let Some(t) = match_chunk(chunk, name)
            && (t.is_empty() || !last)
        {
            name = t;
            continue;
        }
        if star {
            for i in 0..name.len() {
                if name[i] == b'/' {
                    break;
                }
                if let Some(t) = match_chunk(chunk, &name[i + 1..])
                    && (t.is_empty() || !last)
                {
                    name = t;
                    continue 'pattern;
                }
            }
        }
        return false;
    }
    name.is_empty()
}

/// Splits off leading stars and the part up to the next star.
fn scan_chunk(mut p: &[u8]) -> (bool, &[u8], &[u8]) {
    let mut star = false;
    while let [b'*', rest @ ..] = p {
        p = rest;
        star = true;
    }
    let mut in_class = false;
    let mut i = 0;
    while i < p.len() {
        match p[i] {
            b'\\' if i + 1 < p.len() => i += 1,
            b'[' => in_class = true,
            b']' => in_class = false,
            b'*' if !in_class => break,
            _ => {}
        }
        i += 1;
    }
    (star, &p[..i], &p[i..])
}

/// Matches `chunk` at the start of `s` and returns what is left of `s`.
fn match_chunk<'a>(mut chunk: &[u8], mut s: &'a [u8]) -> Option<&'a [u8]> {
    while let Some((&c, rest)) = chunk.split_first() {
        match c {
            b'[' => {
                let (r, n) = rune(s)?;
                s = &s[n..];
                chunk = rest;
                let negated = chunk.first() == Some(&b'^');
                if negated {
                    chunk = &chunk[1..];
                }
                let (mut hit, mut ranges) = (false, 0);
                loop {
                    if ranges > 0
                        && let [b']', rest @ ..] = chunk
                    {
                        chunk = rest;
                        break;
                    }
                    let (lo, rest) = class_char(chunk)?;
                    chunk = rest;
                    let mut hi = lo;
                    if let [b'-', rest @ ..] = chunk {
                        (hi, chunk) = class_char(rest)?;
                    }
                    hit |= lo <= r && r <= hi;
                    ranges += 1;
                }
                if hit == negated {
                    return None;
                }
            }
            b'?' => {
                let (r, n) = rune(s)?;
                if r == '/' {
                    return None;
                }
                s = &s[n..];
                chunk = rest;
            }
            _ => {
                let (c, rest) = if c == b'\\' {
                    rest.split_first()?
                } else {
                    (&chunk[0], rest)
                };
                s = s.strip_prefix(&[*c])?;
                chunk = rest;
            }
        }
    }
    Some(s)
}

/// One character inside `[...]`, which must be followed by something.
fn class_char(p: &[u8]) -> Option<(char, &[u8])> {
    let p = match p {
        [] | [b'-' | b']', ..] => return None,
        [b'\\', rest @ ..] => rest,
        p => p,
    };
    let (r, n) = rune(p)?;
    if p.len() == n {
        None
    } else {
        Some((r, &p[n..]))
    }
}

/// The first character of `s`, which is cut from valid UTF-8 at a place a
/// byte-wise match may have left inside a character.
fn rune(s: &[u8]) -> Option<(char, usize)> {
    let chunk = s.utf8_chunks().next()?;
    match chunk.valid().chars().next() {
        Some(c) => Some((c, c.len_utf8())),
        None => Some((char::REPLACEMENT_CHARACTER, 1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_matches_go() {
        for (p, want) in [
            ("/a/./b//c/", "/a/b/c"),
            ("/a/../../b", "/b"),
            ("/", "/"),
            ("/..", "/"),
            ("", "."),
            ("a/..", "."),
            ("../../a", "../../a"),
            ("a/../../b", "../b"),
        ] {
            assert_eq!(clean(Path::new(p)), Path::new(want), "{p}");
        }
    }

    #[test]
    fn glob_match_follows_go() {
        for (p, n, want) in [
            ("*.rs", "a.rs", true),
            ("*.rs", "a/b.rs", false),
            ("a*b*c", "axxbyyc", true),
            ("a*b?c*x", "abxbbxdbxebxczzx", true),
            ("[a-c]x", "bx", true),
            ("[^a-c]x", "bx", false),
            ("[]a]", "]", false),
            ("[-]", "-", false),
            ("[a", "a", false),
            ("\\*", "*", true),
            ("a\\", "a", false),
            ("?", "\u{e9}", true),
            ("?", "/", false),
            ("*", "", true),
            ("", "", true),
            ("a[^x]b", "a/b", true),
        ] {
            assert_eq!(glob_match(p, n), want, "{p:?} {n:?}");
        }
    }
}
