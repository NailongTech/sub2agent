//! The agents `/agent` offers: those of config.toml that can start here,
//! each run through the Local Host as `sub-next acp local:<id>`, as Go's
//! `sub acpc` lists them.

use std::path::Path;
use std::sync::Arc;

use acp_client::AgentCommand;
use sub_host::agents::{Look, local_agents};
use sub_tui::AgentChoice;

/// The default agent first. None without a config file.
pub fn choices(config: &Path) -> Vec<AgentChoice> {
    let (Ok(cfg), Ok(exe), Ok(config)) = (
        sub_wire::config::load_client(config),
        std::env::current_exe(),
        std::path::absolute(config),
    ) else {
        return Vec::new();
    };
    let look: Look = Arc::new(sub_host::look::look_path);
    let mut agents: Vec<_> = local_agents(&cfg.local, &look)
        .into_iter()
        .filter(|agent| agent.available)
        .collect();
    let default = format!("local:{}", cfg.default_agent);
    // Stable: the rest keep their order by id.
    agents.sort_by_key(|agent| agent.id != default);
    agents
        .into_iter()
        .map(|agent| AgentChoice {
            name: agent.name,
            command: AgentCommand {
                command: exe.to_string_lossy().into_owned(),
                args: vec![
                    "acp".into(),
                    agent.id,
                    "--config".into(),
                    config.to_string_lossy().into_owned(),
                ],
                ..AgentCommand::default()
            },
        })
        .collect()
}
