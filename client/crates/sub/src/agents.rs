//! The agents `/agent` offers: those of config.toml that can start here,
//! each run through the Local Host as `sub-next acp local:<id>`, as Go's
//! `sub acpc` lists them, and those of the server, run as `sub-next acp
//! cloud:<name>`, which the interface asks the server for.

use std::path::Path;
use std::sync::Arc;

use acp_client::AgentCommand;
use sub_host::agents::{Look, local_agents};
use sub_tui::{AgentChoice, Agents, CloudCommand};

/// Nothing without a config file that loads.
pub fn choices(config: &Path) -> Agents {
    let (Ok(cfg), Ok(exe), Ok(config)) = (
        sub_wire::config::load_client(config),
        std::env::current_exe(),
        std::path::absolute(config),
    ) else {
        return Agents::default();
    };
    let (exe, config) = (
        exe.to_string_lossy().into_owned(),
        config.to_string_lossy().into_owned(),
    );
    let command = move |id: &str| AgentCommand {
        command: exe.clone(),
        args: vec!["acp".into(), id.into(), "--config".into(), config.clone()],
        ..AgentCommand::default()
    };
    let look: Look = Arc::new(sub_host::look::look_path);
    let local = local_agents(&cfg.local, &look)
        .into_iter()
        .filter(|agent| agent.available)
        .map(|agent| AgentChoice {
            command: command(&agent.id),
            id: agent.id,
            name: agent.name,
            cloud: false,
            unavailable: None,
        })
        .collect();
    let cloud: CloudCommand = Arc::new(move |id| command(&format!("cloud:{id}")));
    let server = !cfg.server.trim().is_empty() && !cfg.token.is_empty();
    Agents::new(local, Some(cloud), server, cfg.default_agent)
}
