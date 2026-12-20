//! The session index `sessions.json`, in the format of the Go Host.

use std::collections::BTreeMap;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A file of another version is refused rather than rewritten.
const VERSION: u32 = 1;

/// One session (spec §13.3). It never holds credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: String,
    pub workspace: String,
    pub source: String,
    pub agent: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub harness: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(serialize_with = "write_time", deserialize_with = "read_time")]
    pub created: DateTime<Utc>,
    #[serde(serialize_with = "write_time", deserialize_with = "read_time")]
    pub updated: DateTime<Utc>,
    /// The harness's own session id, once it gave one.
    #[serde(default, rename = "nativeId", skip_serializing_if = "String::is_empty")]
    pub native_id: String,
    /// How the last task ended: an ACP stop reason, `failed`, or
    /// `interrupted` when the runtime went away during it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub outcome: String,
}

#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    #[error("session index {path}: {why}")]
    Bad { path: PathBuf, why: String },
    #[error("native session {native} is already indexed as {id}")]
    Conflict { native: String, id: String },
    #[error("session index {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
}

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    #[serde(default)]
    sessions: Vec<SessionRecord>,
}

/// The sessions of one configuration, saved whole after every change.
pub struct Index {
    /// None: nothing is saved.
    path: Option<PathBuf>,
    rows: BTreeMap<String, SessionRecord>,
}

impl Index {
    /// An index that lives only as long as the Host.
    pub fn in_memory() -> Self {
        Self {
            path: None,
            rows: BTreeMap::new(),
        }
    }

    /// Reads `path`, or starts empty when there is no such file.
    pub fn open(path: &Path) -> Result<Self, IndexError> {
        let bad = |why: String| IndexError::Bad {
            path: path.into(),
            why,
        };
        let mut rows = BTreeMap::new();
        match std::fs::read(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(IndexError::Io {
                    path: path.into(),
                    source,
                });
            }
            Ok(text) => {
                // The version first: another one may have other fields.
                #[derive(Deserialize)]
                struct Head {
                    version: u32,
                }
                let head: Head = serde_json::from_slice(&text).map_err(|e| bad(e.to_string()))?;
                if head.version != VERSION {
                    let why = format!("version {}, this sub reads {VERSION}", head.version);
                    return Err(bad(why));
                }
                let file: File = serde_json::from_slice(&text).map_err(|e| bad(e.to_string()))?;
                for row in file.sessions {
                    if row.id.is_empty() || row.workspace.is_empty() {
                        return Err(bad("a session without id or workspace".into()));
                    }
                    if let Some(twice) = rows.insert(row.id.clone(), row) {
                        return Err(bad(format!("session {} appears twice", twice.id)));
                    }
                }
            }
        }
        Ok(Self {
            path: Some(path.into()),
            rows,
        })
    }

    pub fn get(&self, id: &str) -> Option<&SessionRecord> {
        self.rows.get(id)
    }

    /// Adds or replaces a session and saves. A native id held by another
    /// session of the same agent is a conflict.
    pub fn put(&mut self, row: SessionRecord) -> Result<(), IndexError> {
        let same = |o: &&SessionRecord| {
            !row.native_id.is_empty()
                && o.id != row.id
                && (&o.source, &o.agent, &o.native_id) == (&row.source, &row.agent, &row.native_id)
        };
        if let Some(other) = self.rows.values().find(same) {
            return Err(IndexError::Conflict {
                native: row.native_id.clone(),
                id: other.id.clone(),
            });
        }
        let id = row.id.clone();
        let old = self.rows.insert(id.clone(), row);
        self.save().inspect_err(|_| {
            match old {
                Some(old) => self.rows.insert(id, old),
                None => self.rows.remove(&id),
            };
        })
    }

    /// The sessions of a workspace, or all of them, last changed first.
    pub fn list(&self, workspace: Option<&str>) -> Vec<&SessionRecord> {
        let mut out: Vec<_> = self
            .rows
            .values()
            .filter(|r| workspace.is_none_or(|w| r.workspace == w))
            .collect();
        // Stable, so equal times stay sorted by id.
        out.sort_by_key(|r| std::cmp::Reverse(r.updated));
        out
    }

    fn save(&self) -> Result<(), IndexError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let file = File {
            version: VERSION,
            sessions: self.rows.values().cloned().collect(),
        };
        write(path, &file).map_err(|source| IndexError::Io {
            path: path.clone(),
            source,
        })
    }
}

/// Replaces the file in one step, so a crash leaves the old or the new one.
fn write(path: &Path, file: &File) -> io::Result<()> {
    let mut text = serde_json::to_string_pretty(file)?;
    // Go escapes these, and they only occur inside strings.
    for (c, escaped) in [
        ('<', "\\u003c"),
        ('>', "\\u003e"),
        ('&', "\\u0026"),
        ('\u{2028}', "\\u2028"),
        ('\u{2029}', "\\u2029"),
    ] {
        text = text.replace(c, escaped);
    }
    text.push('\n');
    let dir = path.parent().unwrap_or(Path::new("."));
    crate::private::create_dir(dir)?;
    // The library creates its files 0600.
    let mut temp = tempfile::Builder::new()
        .prefix(".sessions.json.")
        .tempfile_in(dir)?;
    temp.write_all(text.as_bytes())?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// Go's RFC3339Nano: no trailing zeros in the fraction.
fn write_time<S: Serializer>(time: &DateTime<Utc>, s: S) -> Result<S::Ok, S::Error> {
    let text = time.to_rfc3339_opts(SecondsFormat::Nanos, false);
    let text = text.strip_suffix("+00:00").unwrap_or(&text);
    let text = text.trim_end_matches('0').trim_end_matches('.');
    s.collect_str(&format_args!("{text}Z"))
}

fn read_time<'de, D: Deserializer<'de>>(d: D) -> Result<DateTime<Utc>, D::Error> {
    let text = String::deserialize(d)?;
    DateTime::parse_from_rfc3339(&text)
        .map(|t| t.to_utc())
        .map_err(serde::de::Error::custom)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, native: &str, updated: &str) -> SessionRecord {
        let time = DateTime::parse_from_rfc3339(updated).unwrap().to_utc();
        SessionRecord {
            id: id.into(),
            workspace: "/w".into(),
            source: "local".into(),
            agent: "local:mock".into(),
            harness: "mock".into(),
            title: "a <b> & c".into(),
            created: time,
            updated: time,
            native_id: native.into(),
            outcome: String::new(),
        }
    }

    #[test]
    fn writes_times_and_text_as_go_does() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("host").join("sessions.json");
        let mut index = Index::open(&path).unwrap();
        index
            .put(row("s_1", "n", "2026-12-12T10:00:00.120Z"))
            .unwrap();
        index.put(row("s_2", "", "2026-12-12T10:00:00Z")).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with(
                "{\n  \"version\": 1,\n  \"sessions\": [\n    {\n      \"id\": \"s_1\",\n"
            ),
            "{text}"
        );
        assert!(
            text.contains(r#""created": "2026-12-12T10:00:00.12Z""#),
            "{text}"
        );
        assert!(
            text.contains(r#""created": "2026-12-12T10:00:00Z""#),
            "{text}"
        );
        assert!(text.contains(r"a \u003cb\u003e \u0026 c"), "{text}");
        assert!(text.ends_with("}\n"));
        let again = Index::open(&path).unwrap();
        assert_eq!(again.rows, index.rows);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |p: &Path| p.metadata().unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&path), 0o600);
            assert_eq!(mode(path.parent().unwrap()), 0o700);
        }
    }

    #[test]
    fn refuses_another_version_and_broken_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sessions.json");
        let row = r#"{"id":"s","workspace":"/w","source":"local","agent":"a","created":"2026-12-12T10:00:00Z","updated":"2026-12-12T10:00:00Z"}"#;
        for (text, why) in [
            (r#"{"version":2,"sessions":7}"#.into(), "version 2"),
            ("{".into(), "EOF"),
            (
                format!(r#"{{"version":1,"sessions":[{row},{row}]}}"#),
                "appears twice",
            ),
            (
                format!(
                    r#"{{"version":1,"sessions":[{}]}}"#,
                    row.replace("\"/w\"", "\"\"")
                ),
                "without id or workspace",
            ),
        ] {
            std::fs::write(&path, &text).unwrap();
            let err = Index::open(&path).err().unwrap().to_string();
            assert!(err.contains(why), "{err}");
        }
    }

    #[test]
    fn lists_last_changed_first_and_refuses_a_shared_native_id() {
        let mut index = Index::in_memory();
        index.put(row("s_b", "1", "2026-12-12T10:00:00Z")).unwrap();
        index.put(row("s_a", "2", "2026-12-12T10:00:00Z")).unwrap();
        index.put(row("s_c", "3", "2026-12-12T11:00:00Z")).unwrap();
        let ids: Vec<_> = index.list(Some("/w")).iter().map(|r| &r.id).collect();
        assert_eq!(ids, ["s_c", "s_a", "s_b"]);
        assert!(index.list(Some("/w/child")).is_empty());
        let clash = index.put(row("s_d", "1", "2026-12-12T10:00:00Z"));
        assert!(matches!(clash, Err(IndexError::Conflict { .. })));
        assert!(index.get("s_d").is_none());
    }
}
