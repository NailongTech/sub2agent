//! Every identifier that crosses the wire and later becomes part of a file
//! path or a command line must pass one of these checks. Bad input is refused,
//! never repaired: a repaired identifier still names something the peer did
//! not ask for. Both sides run them; neither trusts the other's checks.

use thiserror::Error;

/// Bounds nested transcript files (`<sid>/subagents/x.jsonl`).
pub const MAX_SUBPATH_ELEMS: usize = 4;
const MAX_SUBPATH_LEN: usize = 512;
/// Bounds the client paths in a hello.
pub const MAX_CLIENT_PATH_LEN: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum InvalidName {
    #[error("invalid session id {0}")]
    SessionId(String),
    #[error("invalid model {0}")]
    Model(String),
    #[error("invalid agent name {0}")]
    Agent(String),
    #[error("invalid transcript subpath {0}: {1}")]
    Subpath(String, &'static str),
    #[error("invalid path {0}: {1}")]
    Path(String, &'static str),
}

/// At most `max` characters: `first`, then any number of `rest`.
fn shaped(s: &str, max: usize, first: fn(u8) -> bool, rest: fn(u8) -> bool) -> bool {
    match s.as_bytes() {
        [head, tail @ ..] => s.len() <= max && first(*head) && tail.iter().all(|&b| rest(b)),
        [] => false,
    }
}

/// Session IDs and path elements. Starting with a letter or digit, one never
/// reads as a flag or a hidden file.
fn plain_name(s: &str) -> bool {
    let rest = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
    shaped(s, 128, |b| b.is_ascii_alphanumeric(), rest) && !s.contains("..")
}

/// Vendor session and resume IDs: UUIDs, hex, slugs.
pub fn valid_session_id(s: &str) -> Result<(), InvalidName> {
    if plain_name(s) {
        Ok(())
    } else {
        Err(InvalidName::SessionId(quote_short(s)))
    }
}

/// Vendor model names such as `claude-opus-4-6[1m]`,
/// `us.anthropic.claude-sonnet-4-5:0` or `openai/gpt-5`.
pub fn valid_model(s: &str) -> Result<(), InvalidName> {
    let rest = |b: u8| b.is_ascii_alphanumeric() || b"._:/@+[]-".contains(&b);
    if shaped(s, 200, |b| b.is_ascii_alphanumeric(), rest) && !s.contains("..") {
        Ok(())
    } else {
        Err(InvalidName::Model(quote_short(s)))
    }
}

/// Lowercase agent names: `claude`, `my-agent`.
pub fn valid_agent_name(s: &str) -> Result<(), InvalidName> {
    let rest = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b);
    if shaped(s, 32, |b| b.is_ascii_lowercase(), rest) {
        Ok(())
    } else {
        Err(InvalidName::Agent(quote_short(s)))
    }
}

/// A relative, slash-separated transcript path below a session folder, such
/// as `subagents/agent-a1b2.jsonl`.
pub fn valid_subpath(s: &str) -> Result<(), InvalidName> {
    let why = if s.is_empty() {
        "empty"
    } else if s.len() > MAX_SUBPATH_LEN {
        "too long"
    } else if s.split('/').count() > MAX_SUBPATH_ELEMS {
        "too deep"
    } else if !s.split('/').all(plain_name) {
        // Covers absolute paths, backslashes, and "", "." and ".." elements.
        "bad element"
    } else if !(s.ends_with(".jsonl") || s.ends_with(".json")) {
        "not a transcript file"
    } else {
        return Ok(());
    };
    Err(InvalidName::Subpath(quote_short(s), why))
}

/// An absolute path as the client reports it (hello's cwd and home). Says only
/// that it is well formed: Unix or Windows, bounded, no control characters.
pub fn valid_client_path(p: &str) -> Result<(), InvalidName> {
    let why = if p.is_empty() {
        "empty"
    } else if p.len() > MAX_CLIENT_PATH_LEN {
        "too long"
    } else if p.chars().any(|c| c.is_ascii_control()) {
        "contains control characters"
    } else if !(p.starts_with('/') || is_windows_abs(p)) {
        "not absolute"
    } else {
        return Ok(());
    };
    Err(InvalidName::Path(quote_short(p), why))
}

fn is_windows_abs(p: &str) -> bool {
    p.starts_with(r"\\")
        || matches!(p.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
}

/// `s` quoted for an error message, cut after 80 bytes.
pub(super) fn quote_short(s: &str) -> String {
    if s.len() <= 80 {
        return format!("{s:?}");
    }
    let mut end = 80;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{:?}", format!("{}…", s.get(..end).unwrap_or_default()))
}
