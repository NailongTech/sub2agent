//! Strings that must not reach logs, errors or a debugger's output.

use std::fmt;

use base64::Engine as _;
use base64::alphabet;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, STANDARD};
use serde::{Deserialize, Serialize};

/// A token, key or password. `Debug` never shows it; reading it takes an
/// explicit [`Secret::expose`].
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.is_empty() {
            "\"\""
        } else {
            "[redacted]"
        })
    }
}

/// Bytes sent as standard base64. They are terminal input, clipboard or file
/// contents, so `Debug` shows only their size. The text is kept as received:
/// like the Go peers, a frame with bad base64 parses and fails at `decode`.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Base64(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid base64")]
pub struct Base64Error;

impl Base64 {
    pub fn encode(bytes: impl AsRef<[u8]>) -> Self {
        Self(STANDARD.encode(bytes))
    }

    /// Wraps text that should already be base64.
    pub fn from_text(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn decode(&self) -> Result<Vec<u8>, Base64Error> {
        decode_base64(&self.0)
    }
}

impl fmt::Debug for Base64 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Base64({} chars)", self.0.len())
    }
}

/// Go's `base64.StdEncoding`: padding required, line breaks skipped, unused
/// trailing bits not checked.
pub(crate) fn decode_base64(text: &str) -> Result<Vec<u8>, Base64Error> {
    const GO_STD: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
    );
    let decoded = if text.contains(['\r', '\n']) {
        GO_STD.decode(text.replace(['\r', '\n'], ""))
    } else {
        GO_STD.decode(text)
    };
    // The library's error names the offending byte; leave it out.
    decoded.map_err(|_| Base64Error)
}
