//! `apply_patch`: Codex's V4A patches.

use memchr::memmem;

use crate::files::{get, put};
use crate::gate::Gate;
use crate::locate::{Kind, Last};
use crate::text::failed;

const ADD: &str = "*** Add File: ";
const UPDATE: &str = "*** Update File: ";
const DELETE: &str = "*** Delete File: ";
const MOVE: &str = "*** Move to: ";

/// Every path the patch names.
fn paths(patch: &str) -> Result<Vec<&str>, String> {
    let mut out = Vec::new();
    for line in patch.split('\n') {
        if let Some(p) = [ADD, UPDATE, DELETE, MOVE]
            .iter()
            .find_map(|pre| line.strip_prefix(pre))
        {
            let p = p.trim();
            if p.is_empty() {
                // It would otherwise stand for the workspace itself.
                return Err("apply_patch: a file operation names no file".into());
            }
            out.push(p);
        }
    }
    if out.is_empty() {
        return Err("apply_patch: no file operations found".into());
    }
    Ok(out)
}

pub fn apply(gate: &Gate, patch: &str) -> Result<String, String> {
    // All or nothing as far as permission goes: one refused path stops the
    // patch before it changes anything.
    for p in paths(patch)? {
        let path = gate.resolve(p).map_err(|e| e.to_string())?;
        gate.write(&path, Last::Follow).map_err(|e| e.to_string())?;
    }
    let patch = patch.replace("\r\n", "\n");
    let lines: Vec<&str> = patch.split('\n').collect();
    let mut changed = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        if let Some(rel) = line.strip_prefix(ADD) {
            let rel = rel.trim();
            let mut body = Vec::new();
            while i < lines.len() && !lines[i].starts_with("*** ") {
                body.extend(lines[i].strip_prefix('+'));
                i += 1;
            }
            let path = gate.resolve(rel).map_err(|e| e.to_string())?;
            let loc = gate.write(&path, Last::Follow).map_err(|e| e.to_string())?;
            put(&path, &loc, (body.join("\n") + "\n").as_bytes())?;
            changed.push(format!("A {rel}"));
        } else if let Some(rel) = line.strip_prefix(DELETE) {
            delete(gate, rel.trim())?;
            changed.push(format!("D {}", rel.trim()));
        } else if let Some(rel) = line.strip_prefix(UPDATE) {
            let rel = rel.trim();
            let path = gate.resolve(rel).map_err(|e| e.to_string())?;
            let loc = gate.write(&path, Last::Follow).map_err(|e| e.to_string())?;
            let mut content =
                get(&path, &loc).map_err(|e| format!("apply_patch read {rel}: {e}"))?;
            while i < lines.len() && !lines[i].starts_with("*** ") {
                i += usize::from(lines[i].starts_with("@@"));
                let (mut old, mut new) = (Vec::new(), Vec::new());
                while i < lines.len()
                    && !lines[i].starts_with("@@")
                    && !lines[i].starts_with("*** ")
                {
                    let l = lines[i];
                    i += 1;
                    if let Some(l) = l.strip_prefix(' ') {
                        old.push(l);
                        new.push(l);
                    } else if let Some(l) = l.strip_prefix('-') {
                        old.push(l);
                    } else if let Some(l) = l.strip_prefix('+') {
                        new.push(l);
                    }
                }
                if old.is_empty() {
                    continue;
                }
                let old = old.join("\n");
                let Some(at) = memmem::find(&content, old.as_bytes()) else {
                    return Err(format!("apply_patch hunk not found in {rel}"));
                };
                content.splice(at..at + old.len(), new.join("\n").into_bytes());
            }
            put(&path, &loc, &content)?;
            changed.push(format!("M {rel}"));
        }
    }
    Ok(format!("Applied patch:\n{}", changed.join("\n")))
}

fn delete(gate: &Gate, rel: &str) -> Result<(), String> {
    let path = gate.resolve(rel).map_err(|e| e.to_string())?;
    if gate.is_base(&path) {
        return Err(format!(
            "denied by local policy: {} is the workspace",
            path.display()
        ));
    }
    // The link is removed, not what it points to, but only if that could be
    // written too.
    gate.write(&path, Last::Follow).map_err(|e| e.to_string())?;
    let loc = gate.write(&path, Last::Keep).map_err(|e| e.to_string())?;
    match loc.kind {
        Kind::Missing if loc.under_file => {
            Err(format!("remove {}: not a directory", path.display()))
        }
        Kind::Missing => Ok(()),
        _ => loc.remove().map_err(|e| failed("remove", &path, &e)),
    }
}
