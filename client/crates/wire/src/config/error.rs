use std::io;
use std::path::PathBuf;

/// Why the configuration could not be read or written. Never holds a line or
/// a value of the file that could be a secret.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{path}: {source}", path = path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("client config {path}: {source}", path = path.display())]
    File {
        path: PathBuf,
        source: Box<ConfigError>,
    },
    #[error("line {line}: {message}")]
    Syntax { line: usize, message: String },
    #[error("unknown key(s): {0}")]
    UnknownKeys(String),
    #[error("{0}")]
    Invalid(String),
    #[error("{0} is not valid Unicode")]
    NotUnicode(&'static str),
    #[error("no home directory: set HOME, or SUB2AGENT_CONFIG to the config file")]
    NoHome,
}
