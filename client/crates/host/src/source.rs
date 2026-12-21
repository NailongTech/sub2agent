//! Where agents come from. Local Host runs the user's own agents; crate
//! `remote` adds cloud agents by implementing [`Source`].

use std::sync::Arc;

use sub_wire::config::ClientConfig;

use crate::agents::{Agent, Look, SOURCE_LOCAL, local_agents};
use crate::runtime::{Link, Log, Runtime, Sink};

/// A kind of agent the Host can start.
pub trait Source: Send + Sync {
    /// The `source` of its agents, such as `local`.
    fn name(&self) -> &str;
    /// Every agent of the config, available or not.
    fn agents(&self, cfg: &ClientConfig) -> Vec<Agent>;
    /// Resolve one id without waiting for a remote service while the Host
    /// lock is held. A source discovered by the client can resolve an id
    /// here without publishing a stale list of remote agents.
    fn resolve(&self, cfg: &ClientConfig, id: &str) -> Option<Agent> {
        self.agents(cfg)
            .into_iter()
            .find(|a| a.id == id || a.id.strip_prefix("local:") == Some(id))
    }

    /// Starts `agent` for a session in `workspace`. `sink` gets what the
    /// agent sends, in ACP, and finally its exit.
    fn start(
        &self,
        agent: &Agent,
        workspace: &str,
        version: &str,
        log: Log,
        sink: Sink,
    ) -> Result<Box<dyn Link>, String>;
}

/// The agents of `[[local.agents]]` and the built-ins, as processes here.
pub struct Local {
    pub look: Look,
}

impl Local {
    pub fn new() -> Self {
        Self {
            look: Arc::new(crate::look::look_path),
        }
    }
}

impl Default for Local {
    fn default() -> Self {
        Self::new()
    }
}

impl Source for Local {
    fn name(&self) -> &str {
        SOURCE_LOCAL
    }

    fn agents(&self, cfg: &ClientConfig) -> Vec<Agent> {
        local_agents(&cfg.local, &self.look)
    }

    fn start(
        &self,
        agent: &Agent,
        workspace: &str,
        version: &str,
        log: Log,
        sink: Sink,
    ) -> Result<Box<dyn Link>, String> {
        Ok(Box::new(Runtime::start(
            agent, workspace, version, log, sink,
        )?))
    }
}
