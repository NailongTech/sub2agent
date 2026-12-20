/// The only places a synced workflow file may land, with the extension each
/// accepts. Settings files, MCP configs, hooks and plugins are absent on
/// purpose: the server writes those itself.
const PROMPT_DIRS: [(&str, &str); 5] = [
    (".claude/commands", ".md"),
    (".claude/agents", ".md"),
    (".claude/rules", ".md"),
    (".codex/prompts", ".md"),
    (".gemini/commands", ".toml"),
];

/// The directories whose immediate children may be skills.
pub const SKILL_ROOTS: &[&str] = &[".claude/skills", ".agents/skills", ".codex/skills"];

/// The directories to collect workflow files from.
pub fn extra_file_dirs() -> impl Iterator<Item = &'static str> {
    PROMPT_DIRS.iter().map(|(dir, _)| *dir)
}

/// Whether `rel` is a clean slash path that stays inside its root: relative,
/// no traversal, backslash, control character or empty segment.
pub(super) fn is_clean_rel(rel: &str) -> bool {
    (1..=512).contains(&rel.len())
        && !rel.contains(|c: char| c == '\\' || c.is_control())
        && rel.split('/').all(|seg| !matches!(seg, "" | "." | ".."))
}

/// The part of `path` below directory `dir`.
fn below<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    path.strip_prefix(dir)?.strip_prefix('/')
}

/// Whether a synced workflow file may be written to `rel` in the shadow.
pub fn extra_file_allowed(rel: &str) -> bool {
    is_clean_rel(rel)
        && rel.matches('/').count() <= 8
        && PROMPT_DIRS.iter().any(|(dir, ext)| {
            below(rel, dir)
                .and_then(|name| name.strip_suffix(ext))
                .is_some_and(|stem| !stem.is_empty())
        })
}

/// Whether `dir` names one skill directly under a skill root, such as
/// `.claude/skills/review`.
pub fn skill_dir_allowed(dir: &str) -> bool {
    is_clean_rel(dir)
        && SKILL_ROOTS
            .iter()
            .any(|root| below(dir, root).is_some_and(|name| !name.contains('/')))
}
