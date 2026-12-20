//! The full-screen terminal interface. No network or security decisions here.

use acp_client::AgentCommand;

/// Runs the interface against one ACP agent until the user quits.
pub async fn run(agent: AgentCommand, cwd: std::path::PathBuf) -> anyhow::Result<()> {
    let _ = (agent, cwd);
    anyhow::bail!("the interface is not built yet")
}
