//! What of a project may be sent to the server. The server applies the same
//! rules again, so sending more would only leak it.

use serde_json::{Map, Value};

pub const MAX_FILE_BYTES: u64 = 512 << 10;
pub const MAX_INSTRUCTIONS: usize = 8;
pub const MAX_EXTRA_FILES: usize = 256;
pub const MAX_SKILLS: usize = 64;
pub const MAX_SKILL_FILES_LISTED: usize = 30;
pub const MAX_GIT_STATUS_BYTES: usize = 16 << 10;

pub const INSTRUCTION_NAMES: [&str; 6] = [
    "CLAUDE.md",
    "CLAUDE.local.md",
    ".claude/CLAUDE.md",
    "AGENTS.md",
    "AGENTS.override.md",
    "GEMINI.md",
];

/// Folders of prompt files, with the extension each may hold.
pub const PROMPT_DIRS: [(&str, &str); 5] = [
    (".claude/commands", ".md"),
    (".claude/agents", ".md"),
    (".claude/rules", ".md"),
    (".codex/prompts", ".md"),
    (".gemini/commands", ".toml"),
];

pub const SKILL_ROOTS: [&str; 3] = [".claude/skills", ".agents/skills", ".codex/skills"];

/// A relative slash path that goes neither up nor anywhere else.
fn clean_rel(rel: &str) -> bool {
    !rel.is_empty()
        && rel.len() <= 512
        && !rel.contains(|c: char| c == '\\' || c.is_control())
        && rel.split('/').all(|s| !matches!(s, "" | "." | ".."))
}

pub fn extra_file_allowed(rel: &str) -> bool {
    clean_rel(rel)
        && rel.matches('/').count() <= 8
        && PROMPT_DIRS.iter().any(|(dir, ext)| {
            let name = rel
                .strip_prefix(dir)
                .and_then(|r| r.strip_prefix('/'))
                .and_then(|r| r.strip_suffix(ext));
            name.is_some_and(|n| !n.is_empty())
        })
}

pub fn skill_dir_allowed(dir: &str) -> bool {
    clean_rel(dir)
        && SKILL_ROOTS.iter().any(|root| {
            let name = dir.strip_prefix(root).and_then(|r| r.strip_prefix('/'));
            name.is_some_and(|n| !n.contains('/'))
        })
}

fn name_of(s: &str, max: usize, more: &str) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || more.contains(c))
}

fn model(s: &str) -> bool {
    name_of(s, 200, "._:/@+[]-") && s.as_bytes()[0].is_ascii_alphanumeric() && !s.contains("..")
}

/// Keeps the settings that only change how the model behaves. Whatever runs
/// commands, sets the environment or widens permissions is not listed.
pub fn filter_safe_settings(agent: &str, raw: &Map<String, Value>) -> Map<String, Value> {
    let keep = |(k, v): (&String, &Value)| {
        let one_of = |list: &[&str]| v.as_str().filter(|s| list.contains(s)).map(Value::from);
        let text = |ok: fn(&str) -> bool| v.as_str().filter(|s| ok(s)).map(Value::from);
        let v = match (agent, k.as_str()) {
            ("claude" | "codex", "model") => text(model),
            ("claude", "effortLevel") => one_of(&["low", "medium", "high", "xhigh", "max"]),
            ("claude", "alwaysThinkingEnabled") => v.as_bool().map(Value::from),
            ("claude", "outputStyle") => text(|s| name_of(s, 64, " _.-")),
            ("claude", "language") => {
                text(|s| !s.is_empty() && s.len() <= 64 && !s.contains(char::is_control))
            }
            ("codex", "model_reasoning_effort") => one_of(&[
                "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
            ]),
            ("codex", "model_verbosity") => one_of(&["low", "medium", "high"]),
            ("codex", "web_search") => one_of(&["disabled", "cached", "live"]),
            ("codex", "project_doc_max_bytes") => v
                .as_i64()
                .or_else(|| v.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
                .filter(|n| (0..=MAX_FILE_BYTES as i64).contains(n))
                .map(Value::from),
            ("codex", "project_doc_fallback_filenames") => v
                .as_array()
                .filter(|l| {
                    l.len() <= 8
                        && l.iter()
                            .all(|n| n.as_str().is_some_and(|n| name_of(n, 64, "._-")))
                })
                .map(|_| v.clone()),
            _ => None,
        };
        v.map(|v| (k.clone(), v))
    };
    raw.iter().filter_map(keep).collect()
}
