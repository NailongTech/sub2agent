//! Finding and checking JSON values in text, without recursion: raw messages
//! may nest as deep as Go allows.

use std::borrow::Cow;

use super::JsonError;

/// Go's `maxNestingDepth`.
const MAX_DEPTH: usize = 10_000;

/// Replaces every byte that is not part of valid UTF-8 with U+FFFD, one for
/// each byte as Go does (`from_utf8_lossy` joins some).
pub(super) fn to_valid_utf8(mut bytes: &[u8]) -> Cow<'_, str> {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(bytes) {
            Ok(rest) if out.is_empty() => return Cow::Borrowed(rest),
            Ok(rest) => {
                out.push_str(rest);
                return Cow::Owned(out);
            }
            Err(e) => {
                let (good, bad) = bytes.split_at(e.valid_up_to());
                out.push_str(&String::from_utf8_lossy(good));
                out.push('\u{fffd}');
                bytes = bad.get(1..).unwrap_or_default();
            }
        }
    }
}

pub(super) fn skip_space(text: &[u8], mut pos: usize) -> usize {
    while matches!(text.get(pos), Some(b' ' | b'\t' | b'\n' | b'\r')) {
        pos += 1;
    }
    pos
}

/// Checks the value that starts at `pos` and returns where it ends.
pub(super) fn value_end(text: &[u8], mut pos: usize) -> Result<usize, JsonError> {
    let mut open: Vec<u8> = Vec::new();
    loop {
        // A value is due here.
        pos = skip_space(text, pos);
        match text.get(pos) {
            Some(&c @ (b'{' | b'[')) => {
                open.push(c);
                if open.len() > MAX_DEPTH {
                    return Err(JsonError::new("JSON nests too deep"));
                }
                let inner = skip_space(text, pos + 1);
                if text.get(inner) == Some(&closer(c)) {
                    open.pop();
                    pos = inner + 1;
                } else {
                    pos = if c == b'{' {
                        key_end(text, inner)?
                    } else {
                        inner
                    };
                    continue;
                }
            }
            Some(b'"') => pos = string_end(text, pos)?,
            Some(b'-' | b'0'..=b'9') => pos = number_end(text, pos)?,
            _ => pos = word_end(text, pos)?,
        }
        // A value just ended: close what ends here, or go to the next one.
        loop {
            let Some(&c) = open.last() else {
                return Ok(pos);
            };
            pos = skip_space(text, pos);
            match text.get(pos) {
                Some(b',') if c == b'{' => {
                    pos = key_end(text, skip_space(text, pos + 1))?;
                    break;
                }
                Some(b',') => {
                    pos += 1;
                    break;
                }
                Some(&end) if end == closer(c) => {
                    open.pop();
                    pos += 1;
                }
                _ => return Err(JsonError::syntax(pos)),
            }
        }
    }
}

fn closer(open: u8) -> u8 {
    if open == b'{' { b'}' } else { b']' }
}

/// Passes an object key and its colon.
fn key_end(text: &[u8], pos: usize) -> Result<usize, JsonError> {
    let pos = skip_space(text, string_end(text, pos)?);
    if text.get(pos) != Some(&b':') {
        return Err(JsonError::syntax(pos));
    }
    Ok(pos + 1)
}

pub(super) fn string_end(text: &[u8], start: usize) -> Result<usize, JsonError> {
    if text.get(start) != Some(&b'"') {
        return Err(JsonError::syntax(start));
    }
    let mut pos = start + 1;
    loop {
        match text.get(pos) {
            Some(b'"') => return Ok(pos + 1),
            Some(b'\\') => match text.get(pos + 1) {
                Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => pos += 2,
                Some(b'u')
                    if text
                        .get(pos + 2..pos + 6)
                        .is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit)) =>
                {
                    pos += 6;
                }
                _ => return Err(JsonError::syntax(pos)),
            },
            Some(0x20..) => pos += 1,
            _ => return Err(JsonError::syntax(pos)),
        }
    }
}

fn number_end(text: &[u8], start: usize) -> Result<usize, JsonError> {
    let digits = |mut pos: usize| {
        let from = pos;
        while text.get(pos).is_some_and(u8::is_ascii_digit) {
            pos += 1;
        }
        if pos == from {
            Err(JsonError::syntax(pos))
        } else {
            Ok(pos)
        }
    };
    let mut pos = start;
    if text.get(pos) == Some(&b'-') {
        pos += 1;
    }
    pos = if text.get(pos) == Some(&b'0') {
        pos + 1
    } else {
        digits(pos)?
    };
    if text.get(pos) == Some(&b'.') {
        pos = digits(pos + 1)?;
    }
    if matches!(text.get(pos), Some(b'e' | b'E')) {
        pos += 1;
        if matches!(text.get(pos), Some(b'+' | b'-')) {
            pos += 1;
        }
        pos = digits(pos)?;
    }
    Ok(pos)
}

fn word_end(text: &[u8], pos: usize) -> Result<usize, JsonError> {
    ["true", "false", "null"]
        .iter()
        .find(|w| text.get(pos..).is_some_and(|t| t.starts_with(w.as_bytes())))
        .map(|w| pos + w.len())
        .ok_or_else(|| JsonError::syntax(pos))
}

/// The text of a checked string literal, quotes included. A lone surrogate
/// becomes U+FFFD.
pub(super) fn unquote(literal: &str) -> Cow<'_, str> {
    let body = literal
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or_default();
    if !body.contains('\\') {
        return Cow::Borrowed(body);
    }
    let hex4 = |at: usize| {
        body.get(at..at + 4)
            .and_then(|h| u32::from_str_radix(h, 16).ok())
    };
    let mut out = String::with_capacity(body.len());
    let mut rest = 0;
    while let Some(found) = body.get(rest..).and_then(|s| s.find('\\')) {
        let at = rest + found;
        out.push_str(body.get(rest..at).unwrap_or_default());
        rest = at + 2;
        match body.as_bytes().get(at + 1) {
            Some(b'b') => out.push('\u{8}'),
            Some(b'f') => out.push('\u{c}'),
            Some(b'n') => out.push('\n'),
            Some(b'r') => out.push('\r'),
            Some(b't') => out.push('\t'),
            Some(b'u') => {
                let mut code = hex4(at + 2).unwrap_or(0xfffd);
                rest = at + 6;
                if (0xd800..0xdc00).contains(&code)
                    && body.get(rest..rest + 2) == Some("\\u")
                    && let Some(low @ 0xdc00..0xe000) = hex4(rest + 2)
                {
                    code = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
                    rest += 6;
                }
                out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
            }
            Some(&c) => out.push(char::from(c)), // " \ /
            None => break,
        }
    }
    out.push_str(body.get(rest..).unwrap_or_default());
    Cow::Owned(out)
}
