//! Names the server chooses that become part of a local file path. A bad
//! one is refused, never repaired.

const MAX_SUBPATH_PARTS: usize = 4;
const MAX_SUBPATH_LEN: usize = 512;

/// Letters, digits, `.`, `_` and `-`, starting with a letter or digit, so it
/// is never a flag, a hidden file or a way up.
fn valid_name(s: &str) -> bool {
    s.len() <= 128
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !s.contains("..")
}

/// Whether `s` may name a session.
pub fn valid_session_id(s: &str) -> bool {
    valid_name(s)
}

/// Whether `s` may name a transcript below a session's folder, such as
/// `subagents/agent-a1.jsonl`.
pub fn valid_subpath(s: &str) -> bool {
    s.len() <= MAX_SUBPATH_LEN
        && s.split('/').count() <= MAX_SUBPATH_PARTS
        && s.split('/').all(valid_name)
        && (s.ends_with(".jsonl") || s.ends_with(".json"))
}
