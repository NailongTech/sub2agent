//! Newline-delimited JSON-RPC 2.0. Payloads stay raw text, so what one side
//! sent reaches the other unchanged.

use std::collections::BTreeMap;
use std::io::{self, BufRead};

use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::value::RawValue;

/// A 20 MiB item takes nearly 27 MiB in base64. Reserve room for
/// the remaining fields under the remote transport's 32 MiB limit.
pub const MAX_MESSAGE_BYTES: usize = 30 << 20;

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL: i64 = -32603;
pub const CANCELLED: i64 = -32800;
pub const AUTH_REQUIRED: i64 = -32000;
pub const NOT_FOUND: i64 = -32002;
/// Failures of the `com.subagent` extensions; `data.reason` says which.
pub const EXTENSION: i64 = -32090;

/// One JSON value as it was written.
pub type Raw = Box<RawValue>;

/// A JSON object whose values are kept as written.
pub type Object = BTreeMap<String, Raw>;

/// One message. A request has an id and a method, a notification only a
/// method, a response an id with a result or an error. No `Debug`: it holds
/// prompts and files.
#[derive(Clone, Serialize, Deserialize)]
pub struct Msg {
    jsonrpc: Version,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "present")]
    pub id: Option<Raw>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Raw>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "present")]
    pub result: Option<Raw>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

#[derive(Clone, Serialize, Deserialize, thiserror::Error)]
#[error("{message} ({code})")]
pub struct RpcError {
    pub code: i64,
    #[serde(default)]
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Raw>,
}

/// Leaves out `data`, which an agent may fill with anything.
impl std::fmt::Debug for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RpcError({self})")
    }
}

#[derive(Clone)]
struct Version;

impl Serialize for Version {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str("2.0")
    }
}

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if String::deserialize(d)? == "2.0" {
            Ok(Self)
        } else {
            Err(D::Error::custom("not JSON-RPC 2.0"))
        }
    }
}

/// Keeps a `null` apart from a missing member.
fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Raw>, D::Error> {
    Raw::deserialize(d).map(Some)
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    /// An extension error with its reason (spec §13.6).
    pub fn extension(reason: &str, message: impl Into<String>) -> Self {
        Self {
            data: Some(raw(&serde_json::json!({ "reason": reason }))),
            ..Self::new(EXTENSION, message)
        }
    }

    /// The `data.reason` of an extension error.
    pub fn reason(&self) -> Option<String> {
        decode::<Object>(self.data.as_deref())?
            .get("reason")
            .and_then(|r| decode(Some(r)))
    }
}

impl Msg {
    fn empty() -> Self {
        Self {
            jsonrpc: Version,
            id: None,
            method: String::new(),
            params: None,
            result: None,
            error: None,
        }
    }

    pub fn request(id: Raw, method: &str, params: Raw) -> Self {
        Self {
            id: Some(id),
            ..Self::notification(method, params)
        }
    }

    pub fn notification(method: &str, params: Raw) -> Self {
        Self {
            method: method.into(),
            params: Some(params),
            ..Self::empty()
        }
    }

    /// The answer to the request `id`.
    pub fn answer(id: Raw, outcome: Result<Raw, RpcError>) -> Self {
        let (result, error) = match outcome {
            Ok(result) => (Some(result), None),
            Err(error) => (None, Some(error)),
        };
        Self {
            id: Some(id),
            result,
            error,
            ..Self::empty()
        }
    }

    /// Reads one message and checks that it is a request, a notification or
    /// a response.
    pub fn parse(line: &[u8]) -> Result<Self, String> {
        if line.len() > MAX_MESSAGE_BYTES {
            return Err(format!("message exceeds {MAX_MESSAGE_BYTES} bytes"));
        }
        let msg: Self = serde_json::from_slice(line).map_err(|e| e.to_string())?;
        match &msg.id {
            Some(id) if !valid_id(id) => Err("id must be a string or a number".into()),
            None if msg.method.is_empty() => Err("message has neither method nor id".into()),
            _ => Ok(msg),
        }
    }

    /// The message as one line, without its end.
    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }

    /// A response's outcome. Neither a result nor an error counts as `null`.
    pub fn outcome(self) -> Result<Raw, RpcError> {
        match self.error {
            Some(error) => Err(error),
            None => Ok(self.result.unwrap_or_else(null)),
        }
    }
}

fn valid_id(id: &RawValue) -> bool {
    matches!(id.get().as_bytes().first(), Some(b'"' | b'-' | b'0'..=b'9'))
}

/// An id as a map key: `"1"` and `1` differ, spellings of a string do not.
pub fn id_key(id: &RawValue) -> String {
    match serde_json::from_str::<String>(id.get()) {
        Ok(text) => format!("s:{text}"),
        Err(_) => format!("n:{}", id.get()),
    }
}

/// Plain data always has a JSON form; `null` stands in should it not.
pub fn encode<T: Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_vec(value).unwrap_or_else(|_| b"null".into())
}

pub fn raw<T: Serialize>(value: &T) -> Raw {
    serde_json::value::to_raw_value(value).unwrap_or_else(|_| null())
}

pub fn null() -> Raw {
    RawValue::NULL.to_owned()
}

/// Reads a value, or `None` when it is missing or of another shape.
pub fn decode<T: DeserializeOwned>(value: Option<&RawValue>) -> Option<T> {
    serde_json::from_str(value?.get()).ok()
}

/// Reads one line of at most `max` bytes, without its end. At the end of the
/// stream it returns what is left, then `None`.
pub fn read_line(reader: &mut impl BufRead, max: usize) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let chunk = match reader.fill_buf() {
            Ok(chunk) => chunk,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if chunk.is_empty() {
            return Ok((!line.is_empty()).then_some(line));
        }
        let end = chunk.iter().position(|b| *b == b'\n');
        let taken = end.unwrap_or(chunk.len());
        if line.len() + taken > max {
            let message = format!("line exceeds {max} bytes");
            return Err(io::Error::new(io::ErrorKind::InvalidData, message));
        }
        line.extend_from_slice(chunk.get(..taken).unwrap_or_default());
        reader.consume(taken + usize::from(end.is_some()));
        if end.is_some() {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return Ok(Some(line));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_result_survives_and_null_id_is_refused() {
        let msg = Msg::parse(br#"{"jsonrpc":"2.0","id":1,"result":null}"#).unwrap();
        assert_eq!(
            msg.encode(),
            br#"{"jsonrpc":"2.0","id":1,"result":null}"#.to_vec()
        );
        for bad in [
            r#"{"jsonrpc":"2.0","id":null,"method":"x"}"#,
            r#"{"jsonrpc":"2.0"}"#,
            r#"{"jsonrpc":"1.0","id":1}"#,
            r#"{"id":1,"result":1}"#,
            r#"{"jsonrpc":"2.0","id":{},"method":"x"}"#,
        ] {
            assert!(Msg::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn big_numbers_pass_unchanged() {
        let line = r#"{"jsonrpc":"2.0","id":123456789012345678901234567890,"method":"m","params":{"n":1.10}}"#;
        assert_eq!(
            Msg::parse(line.as_bytes()).unwrap().encode(),
            line.as_bytes()
        );
    }

    #[test]
    fn lines_are_bounded() {
        let mut input = io::BufReader::with_capacity(4, &b"abcdef\r\n\nrest"[..]);
        assert_eq!(read_line(&mut input, 10).unwrap().unwrap(), b"abcdef");
        assert_eq!(read_line(&mut input, 10).unwrap().unwrap(), b"");
        assert_eq!(read_line(&mut input, 10).unwrap().unwrap(), b"rest");
        assert!(read_line(&mut input, 10).unwrap().is_none());
        let mut long = io::BufReader::with_capacity(4, &b"abcdefghijkl\n"[..]);
        assert!(read_line(&mut long, 8).is_err());
    }
}
