use sha2::{Digest, Sha256};

/// Claude Code allows 64 characters, of which `mcp__remote__` takes 13
/// (adapted from yetone/magpie).
pub const MAX_TOOL_NAME_LEN: usize = 51;

/// Turns any tool name into one Claude Code accepts. Names that had to be
/// changed get a hash of the original, so two of them never collide.
pub fn sanitize_tool_name(raw: &str) -> String {
    let clean: String = raw
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
                char::from(b)
            } else {
                '_'
            }
        })
        .collect();
    if clean == raw
        && !clean.is_empty()
        && clean.len() <= MAX_TOOL_NAME_LEN
        && !has_hash_suffix(&clean)
    {
        return clean;
    }
    let suffix = format!("_{}", &hex(&Sha256::digest(raw.as_bytes()))[..12]);
    let prefix = if clean.is_empty() { "tool" } else { &clean };
    let keep = prefix.len().min(MAX_TOOL_NAME_LEN - suffix.len());
    format!("{}{suffix}", &prefix[..keep])
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn has_hash_suffix(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 13
        && b[b.len() - 13] == b'_'
        && b[b.len() - 12..]
            .iter()
            .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitize_tool_name() {
        assert_eq!(sanitize_tool_name("Read"), "Read");
        assert_eq!(sanitize_tool_name("mcp_tool-1"), "mcp_tool-1");
        let (dot, slash, under) = (
            sanitize_tool_name("fs.read"),
            sanitize_tool_name("fs/read"),
            sanitize_tool_name("fs_read"),
        );
        assert!(dot != slash && dot != under && slash != under);
        let long = sanitize_tool_name(&"a".repeat(80));
        assert!(long.len() <= MAX_TOOL_NAME_LEN);
        assert_eq!(long, sanitize_tool_name(&"a".repeat(80)));
    }
}
