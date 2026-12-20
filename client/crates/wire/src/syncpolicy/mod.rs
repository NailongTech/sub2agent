//! What of a project may be sent to the server's shadow workspace.
//!
//! What arrives there is read by a CLI running next to the leased account
//! credential, so the rules are allowlists: unknown paths, settings keys and
//! frontmatter keys are dropped, and syntax that makes the CLI read files or
//! run commands is defused. The server applies the same rules to whatever
//! arrives; these copies decide what the client sends.

mod bundle;
mod paths;
mod sanitize;
mod settings;

pub use bundle::{
    INSTRUCTION_NAMES, MAX_EXTRA_FILES, MAX_GIT_STATUS_BYTES, MAX_INSTRUCTIONS,
    MAX_SKILL_FILES_LISTED, MAX_SKILLS, instruction_allowed, sanitize_bundle,
};
pub use paths::{SKILL_ROOTS, extra_file_allowed, extra_file_dirs, skill_dir_allowed};
pub use sanitize::{neutralize_imports, sanitize_instructions, sanitize_prompt_file};
pub use settings::{filter_safe_settings, safe_setting_keys};

/// Bounds every synced file on both sides.
pub const MAX_FILE_BYTES: usize = 512 << 10;
