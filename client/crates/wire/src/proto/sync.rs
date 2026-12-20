//! What the client ships of the project at session start.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::empty;

/// One project instruction, command or agent file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncFile {
    pub rel_path: String,
    pub content: String,
}

/// A project skill: its SKILL.md and the names of the files next to it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncSkill {
    pub dir: String,
    pub skill_md: String,
    #[serde(skip_serializing_if = "empty")]
    pub files: Vec<String>,
}

/// Project instructions, skills, commands and allowlisted settings for the
/// server's shadow directory. Build it with [`crate::syncpolicy`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncBundlePayload {
    #[serde(skip_serializing_if = "empty")]
    pub instructions: Vec<SyncFile>,
    #[serde(skip_serializing_if = "empty")]
    pub skills: Vec<SyncSkill>,
    #[serde(skip_serializing_if = "empty")]
    pub extra_files: Vec<SyncFile>,
    #[serde(skip_serializing_if = "empty")]
    pub safe_settings: BTreeMap<String, Value>,
    #[serde(skip_serializing_if = "empty")]
    pub git_status: String,
}
