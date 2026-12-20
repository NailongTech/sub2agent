//! Test agent that writes raw lines, so that it can send what no ACP library
//! would: `raw_agent <file>` answers every prompt with the lines of the file
//! and then ends the turn. Used by `tests/agent.rs`.

use std::io::{BufRead, Write};

use serde_json::{Value, json};

fn main() -> std::io::Result<()> {
    let script = std::fs::read_to_string(std::env::args().nth(1).unwrap_or_default())?;
    let mut out = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let message: Value = serde_json::from_str(&line?)?;
        let result = match message["method"].as_str() {
            Some("initialize") => json!({"protocolVersion": 1}),
            Some("session/prompt") => {
                out.write_all(script.as_bytes())?;
                json!({"stopReason": "end_turn"})
            }
            _ => continue,
        };
        let answer = json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
        writeln!(out, "{answer}")?;
        out.flush()?;
    }
    Ok(())
}
