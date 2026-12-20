//! JSON carried through unread, as Go's `json.RawMessage`.

use std::fmt;

use serde::de::{DeserializeOwned, Deserializer, Error as _, Visitor};
use serde::ser::{Error as _, Serializer};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::de::Node;
use super::{JsonError, from_str, ser, to_string};

/// Tells our deserializer to hand over the value's text.
pub(super) const RAW_NAME: &str = "$sub_wire::RawJson";

/// One JSON value kept as text. `Debug` shows only its size: it may hold a
/// prompt, a file or a key. Written without the space between tokens.
#[derive(Clone, PartialEq, Eq)]
pub struct RawJson(String);

impl RawJson {
    /// Checks that `text` is one JSON value.
    pub fn parse(text: impl Into<String>) -> Result<Self, JsonError> {
        let text = text.into();
        Node::document(&text)?;
        Ok(Self(text))
    }

    /// The JSON text of `value`.
    pub fn of<T: Serialize + ?Sized>(value: &T) -> Result<Self, JsonError> {
        to_string(value).map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Reads the value.
    pub fn decode<T: DeserializeOwned>(&self) -> Result<T, JsonError> {
        from_str(&self.0)
    }
}

/// `null`, which is also what Go writes for a raw message never set.
impl Default for RawJson {
    fn default() -> Self {
        Self("null".into())
    }
}

impl fmt::Debug for RawJson {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RawJson({} bytes)", self.0.len())
    }
}

impl Serialize for RawJson {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        RawValue::from_string(ser::compact(&self.0))
            .map_err(|_| S::Error::custom("raw value is not JSON"))?
            .serialize(serializer)
    }
}

/// Works with this crate's [`from_str`](super::from_str) only.
impl<'de> Deserialize<'de> for RawJson {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RawVisitor;
        impl Visitor<'_> for RawVisitor {
            type Value = RawJson;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a raw JSON value")
            }

            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<RawJson, E> {
                RawJson::parse(text).map_err(E::custom)
            }
        }
        deserializer
            .deserialize_newtype_struct(RAW_NAME, RawVisitor)
            .map_err(D::Error::custom)
    }
}
