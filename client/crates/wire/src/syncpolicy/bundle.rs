use std::collections::BTreeSet;

use super::paths::is_clean_rel;
use super::{
    MAX_FILE_BYTES, extra_file_allowed, filter_safe_settings, sanitize_instructions,
    sanitize_prompt_file, skill_dir_allowed,
};
use crate::proto::{SyncBundlePayload, SyncFile, SyncSkill};

pub const MAX_INSTRUCTIONS: usize = 8;
pub const MAX_EXTRA_FILES: usize = 256;
pub const MAX_SKILLS: usize = 64;
pub const MAX_SKILL_FILES_LISTED: usize = 30;
pub const MAX_GIT_STATUS_BYTES: usize = 16 << 10;

/// The project memory files a client may sync, below the project root, in the
/// order to collect them.
pub const INSTRUCTION_NAMES: &[&str] = &[
    "CLAUDE.md",
    "CLAUDE.local.md",
    ".claude/CLAUDE.md",
    "AGENTS.md",
    "AGENTS.override.md",
    "GEMINI.md",
];

pub fn instruction_allowed(rel: &str) -> bool {
    INSTRUCTION_NAMES.contains(&rel)
}

/// Applies the sync policy: what may reach the shadow, sanitized, and a note
/// for every item dropped.
pub fn sanitize_bundle(
    agent: &str,
    bundle: &SyncBundlePayload,
) -> (SyncBundlePayload, Vec<String>) {
    let mut out = SyncBundlePayload::default();
    let mut dropped = Vec::new();

    for SyncFile { rel_path, content } in &bundle.instructions {
        let mut drop = |why: String| dropped.push(format!("instruction {rel_path:?}: {why}"));
        if !instruction_allowed(rel_path) {
            drop("not a known instruction file".into());
        } else if content.len() > MAX_FILE_BYTES {
            drop(format!("larger than {MAX_FILE_BYTES} bytes"));
        } else if out.instructions.len() >= MAX_INSTRUCTIONS {
            drop(format!("more than {MAX_INSTRUCTIONS} instruction files"));
        } else {
            out.instructions.push(SyncFile {
                rel_path: rel_path.clone(),
                content: sanitize_instructions(content),
            });
        }
    }

    let mut seen = BTreeSet::new();
    for SyncFile { rel_path, content } in &bundle.extra_files {
        let mut drop = |why: String| dropped.push(format!("file {rel_path:?}: {why}"));
        if !extra_file_allowed(rel_path) {
            drop("not an allowed workflow file".into());
        } else if seen.contains(rel_path) {
            drop("duplicate".into());
        } else if content.len() > MAX_FILE_BYTES {
            drop(format!("larger than {MAX_FILE_BYTES} bytes"));
        } else if out.extra_files.len() >= MAX_EXTRA_FILES {
            drop(format!("more than {MAX_EXTRA_FILES} workflow files"));
        } else {
            seen.insert(rel_path);
            out.extra_files.push(SyncFile {
                rel_path: rel_path.clone(),
                content: sanitize_prompt_file(rel_path, content),
            });
        }
    }

    for skill in &bundle.skills {
        let dir = &skill.dir;
        let mut drop = |why: String| dropped.push(format!("skill {dir:?}: {why}"));
        if !skill_dir_allowed(dir) {
            drop("not under a skill root".into());
        } else if seen.contains(dir) {
            drop("duplicate".into());
        } else if skill.skill_md.len() > MAX_FILE_BYTES {
            drop(format!("SKILL.md larger than {MAX_FILE_BYTES} bytes"));
        } else if out.skills.len() >= MAX_SKILLS {
            drop(format!("more than {MAX_SKILLS} skills"));
        } else {
            seen.insert(dir);
            let files = skill.files.iter().filter(|f| is_clean_rel(f));
            out.skills.push(SyncSkill {
                dir: dir.clone(),
                skill_md: sanitize_prompt_file("SKILL.md", &skill.skill_md),
                files: files.take(MAX_SKILL_FILES_LISTED).cloned().collect(),
            });
        }
    }

    out.safe_settings = filter_safe_settings(agent, &bundle.safe_settings);
    for key in bundle.safe_settings.keys() {
        if !out.safe_settings.contains_key(key) {
            dropped.push(format!("setting {key:?}: not an allowed {agent} setting"));
        }
    }

    let mut status = bundle.git_status.as_str();
    if status.len() > MAX_GIT_STATUS_BYTES {
        let mut end = MAX_GIT_STATUS_BYTES;
        while !status.is_char_boundary(end) {
            end -= 1;
        }
        status = status.get(..end).unwrap_or_default();
        dropped.push(format!(
            "git status: truncated to {MAX_GIT_STATUS_BYTES} bytes"
        ));
    }
    out.git_status = sanitize_instructions(status);
    (out, dropped)
}
