//! Local path and command checks, and the tools a remote agent may run here.
//!
//! Nothing a server sends is trusted. Anything that cannot be parsed or
//! verified is refused. No UI and no network code belongs in this crate.
