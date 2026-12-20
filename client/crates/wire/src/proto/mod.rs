//! The multiplexed WebSocket protocol between `sub` and the server, and the
//! bodies of the HTTP endpoints the client calls.
//!
//! Every type reads what Go's `encoding/json` would accept for it (use
//! [`crate::json`], not `serde_json`) and writes the same bytes. Fields that
//! are empty on the wire are empty here, never an error: checking values is
//! the job of the `valid_*` functions.

mod account;
mod channels;
mod frame;
mod payload;
mod quota;
mod session;
mod sync;
mod transcripts;
mod validate;

pub use account::*;
pub use channels::*;
pub use frame::*;
pub use payload::Payload;
pub use quota::*;
pub use session::*;
pub use sync::*;
pub use transcripts::*;
pub use validate::*;

/// The protocol version in every envelope.
pub const VERSION: i64 = 1;

/// Go's `omitempty`.
fn empty<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// A string type with known values. Others are kept, so that a newer peer's
/// value survives and the caller can refuse it by name.
macro_rules! string_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident = $text:literal),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$vmeta])* $variant,)*
            /// A value this version does not know, or an empty one.
            Other(String),
        }

        impl $name {
            /// The values this version knows.
            pub const KNOWN: &[Self] = &[$(Self::$variant),*];

            pub fn as_str(&self) -> &str {
                match self {
                    $(Self::$variant => $text,)*
                    Self::Other(s) => s,
                }
            }
        }

        impl From<&str> for $name {
            fn from(text: &str) -> Self {
                match text {
                    $($text => Self::$variant,)*
                    other => Self::Other(other.to_owned()),
                }
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::Other(String::new())
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                String::deserialize(d).map(|s| Self::from(s.as_str()))
            }
        }
    };
}
use string_enum;
