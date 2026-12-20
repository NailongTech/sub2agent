//! JSON with the exact reading and writing rules of Go's `encoding/json`,
//! which is what the server runs.
//!
//! Plain `serde_json` differs where it matters on the wire: it refuses `null`
//! for a string or list, lone surrogates and duplicate keys, matches field
//! names by case, and writes `<`, `>`, `&` and floats differently.
//!
//! Differences that remain, all outside what either peer sends:
//! - a key given twice: the last value wins whole, where Go merges objects;
//! - free-form values (`annotations`, `safe_settings`) nest at most 128 deep,
//!   where Go allows 10000;
//! - an empty list is written `[]`, where Go writes `null` for a nil slice;
//! - bytes that are not UTF-8 in raw JSON (`payload`, `arguments`) become
//!   U+FFFD, where Go copies them.

mod de;
mod raw;
mod scan;
mod ser;

pub use raw::RawJson;

use std::fmt;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Why JSON could not be read or written. It names fields and offsets, never
/// the values, which may be secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonError(String);

impl JsonError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    fn syntax(offset: usize) -> Self {
        Self(format!("invalid JSON at byte {offset}"))
    }

    fn in_field(self, field: &str) -> Self {
        Self(format!("{field}: {}", self.0))
    }
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for JsonError {}

/// Reads one JSON document.
pub fn from_slice<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, JsonError> {
    from_str(&scan::to_valid_utf8(bytes))
}

/// Reads one JSON document.
pub fn from_str<T: DeserializeOwned>(text: &str) -> Result<T, JsonError> {
    T::deserialize(de::Node::document(text)?)
}

/// Writes `value` as Go's `json.Marshal` does.
pub fn to_string<T: Serialize + ?Sized>(value: &T) -> Result<String, JsonError> {
    ser::to_string(value)
}
