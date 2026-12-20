//! A serde deserializer with Go's `json.Unmarshal` rules: `null` and missing
//! fields give the zero value, field names match ignoring case, unknown
//! fields are skipped, and every number in a free-form value is a float.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use serde::de::value::StrDeserializer;
use serde::de::{
    DeserializeSeed, Deserializer, Error, Expected, MapAccess, SeqAccess, Unexpected, Visitor,
};
use serde::forward_to_deserialize_any;

use super::JsonError;
use super::raw::RAW_NAME;
use super::scan::{skip_space, string_end, unquote, value_end};
use crate::fold::same_key;

/// How deep free-form values may nest; reading them recurses.
const MAX_FREE_DEPTH: usize = 128;

impl Error for JsonError {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self::new(message.to_string())
    }

    // The default texts quote the value, which may be secret.
    fn invalid_type(_: Unexpected<'_>, expected: &dyn Expected) -> Self {
        Self::new(format!("wrong type, want {expected}"))
    }

    fn invalid_value(_: Unexpected<'_>, expected: &dyn Expected) -> Self {
        Self::new(format!("bad value, want {expected}"))
    }
}

/// One checked JSON value, without space around it.
#[derive(Clone, Copy)]
pub(super) struct Node<'a> {
    raw: &'a str,
    depth: usize,
}

impl<'a> Node<'a> {
    /// Checks that `text` is exactly one value.
    pub(super) fn document(text: &'a str) -> Result<Self, JsonError> {
        let bytes = text.as_bytes();
        let start = skip_space(bytes, 0);
        let end = value_end(bytes, start)?;
        let rest = skip_space(bytes, end);
        if rest != bytes.len() {
            return Err(JsonError::syntax(rest));
        }
        Self { raw: "", depth: 0 }.slice(text, start, end)
    }

    fn slice(self, text: &'a str, start: usize, end: usize) -> Result<Self, JsonError> {
        let raw = text
            .get(start..end)
            .ok_or_else(|| JsonError::syntax(start))?;
        Ok(Self {
            raw,
            depth: self.depth,
        })
    }

    fn first(self) -> u8 {
        self.raw.as_bytes().first().copied().unwrap_or(b'n')
    }

    fn is_null(self) -> bool {
        self.first() == b'n'
    }

    fn wrong_type(self, want: &str) -> JsonError {
        let found = match self.first() {
            b'{' => "an object",
            b'[' => "a list",
            b'"' => "a string",
            b't' | b'f' => "a boolean",
            b'n' => "null",
            _ => "a number",
        };
        JsonError::new(format!("want {want}, found {found}"))
    }

    fn string(self) -> Result<Cow<'a, str>, JsonError> {
        match self.first() {
            b'"' => Ok(unquote(self.raw)),
            b'n' => Ok(Cow::Borrowed("")),
            _ => Err(self.wrong_type("a string")),
        }
    }

    /// The numbers Go reads into an integer: no fraction, no exponent.
    fn integer<T: std::str::FromStr + Default>(self) -> Result<T, JsonError> {
        match self.first() {
            b'n' => Ok(T::default()),
            b'-' | b'0'..=b'9' => self
                .raw
                .parse()
                .map_err(|_| JsonError::new("number is not an integer in range")),
            _ => Err(self.wrong_type("a number")),
        }
    }

    fn float(self) -> Result<f64, JsonError> {
        match self.first() {
            b'n' => Ok(0.0),
            b'-' | b'0'..=b'9' => match self.raw.parse::<f64>() {
                Ok(f) if f.is_finite() => Ok(f),
                _ => Err(JsonError::new("number out of range")),
            },
            _ => Err(self.wrong_type("a number")),
        }
    }

    fn items(self) -> Result<Vec<Self>, JsonError> {
        let mut out = Vec::new();
        if self.is_null() {
            return Ok(out);
        }
        if self.first() != b'[' {
            return Err(self.wrong_type("a list"));
        }
        let text = self.raw.as_bytes();
        let mut pos = skip_space(text, 1);
        while text.get(pos) != Some(&b']') {
            let end = value_end(text, pos)?;
            out.push(self.slice(self.raw, pos, end)?);
            pos = skip_space(text, end);
            if text.get(pos) == Some(&b',') {
                pos = skip_space(text, pos + 1);
            }
        }
        Ok(out)
    }

    fn entries(self) -> Result<Vec<(Cow<'a, str>, Self)>, JsonError> {
        let mut out = Vec::new();
        if self.is_null() {
            return Ok(out);
        }
        if self.first() != b'{' {
            return Err(self.wrong_type("an object"));
        }
        let text = self.raw.as_bytes();
        let mut pos = skip_space(text, 1);
        while text.get(pos) != Some(&b'}') {
            let key_end = string_end(text, pos)?;
            let key = self.slice(self.raw, pos, key_end)?;
            let start = skip_space(text, skip_space(text, key_end) + 1);
            let end = value_end(text, start)?;
            out.push((unquote(key.raw), self.slice(self.raw, start, end)?));
            pos = skip_space(text, end);
            if text.get(pos) == Some(&b',') {
                pos = skip_space(text, pos + 1);
            }
        }
        Ok(out)
    }
}

macro_rules! integers {
    ($($method:ident => $visit:ident),*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, JsonError> {
            visitor.$visit(self.integer()?)
        }
    )*};
}

impl<'de> Deserializer<'de> for Node<'de> {
    type Error = JsonError;

    /// Free-form values, as Go's `any`.
    fn deserialize_any<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, JsonError> {
        self.depth += 1;
        if self.depth > MAX_FREE_DEPTH {
            return Err(JsonError::new("JSON nests too deep"));
        }
        match self.first() {
            b'n' => visitor.visit_unit(),
            b't' => visitor.visit_bool(true),
            b'f' => visitor.visit_bool(false),
            b'"' => visitor.visit_string(self.string()?.into_owned()),
            b'[' => self.deserialize_seq(visitor),
            b'{' => self.deserialize_map(visitor),
            _ => visitor.visit_f64(self.float()?),
        }
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, JsonError> {
        match self.first() {
            b't' => visitor.visit_bool(true),
            b'f' | b'n' => visitor.visit_bool(false),
            _ => Err(self.wrong_type("a boolean")),
        }
    }

    integers! {
        deserialize_i8 => visit_i8, deserialize_i16 => visit_i16,
        deserialize_i32 => visit_i32, deserialize_i64 => visit_i64,
        deserialize_u8 => visit_u8, deserialize_u16 => visit_u16,
        deserialize_u32 => visit_u32, deserialize_u64 => visit_u64
    }

    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, JsonError> {
        visitor.visit_f64(self.float()?)
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, JsonError> {
        visitor.visit_string(self.string()?.into_owned())
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, JsonError> {
        self.deserialize_str(visitor)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, JsonError> {
        if self.is_null() {
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, JsonError> {
        if name == RAW_NAME {
            visitor.visit_borrowed_str(self.raw)
        } else {
            visitor.visit_newtype_struct(self)
        }
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, JsonError> {
        visitor.visit_seq(Items(self.items()?.into_iter()))
    }

    /// Keys come sorted, the order Go writes maps in.
    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, JsonError> {
        let entries: BTreeMap<_, _> = self.entries()?.into_iter().collect();
        visitor.visit_map(Entries {
            entries: entries.into_iter(),
            value: None,
        })
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, JsonError> {
        let mut found: BTreeMap<Cow<'de, str>, Node<'de>> = BTreeMap::new();
        for (key, value) in self.entries()? {
            let field = fields
                .iter()
                .find(|f| **f == key)
                .or_else(|| fields.iter().find(|f| same_key(f, &key)));
            if let Some(field) = field {
                found.insert(Cow::Borrowed(field), value);
            }
        }
        visitor.visit_map(Entries {
            entries: found.into_iter(),
            value: None,
        })
    }

    forward_to_deserialize_any! {
        i128 u128 f32 char bytes byte_buf unit unit_struct tuple tuple_struct
        enum identifier ignored_any
    }
}

struct Items<'de>(std::vec::IntoIter<Node<'de>>);

impl<'de> SeqAccess<'de> for Items<'de> {
    type Error = JsonError;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, JsonError> {
        self.0.next().map(|n| seed.deserialize(n)).transpose()
    }
}

struct Entries<'de, I> {
    entries: I,
    value: Option<(Cow<'de, str>, Node<'de>)>,
}

impl<'de, I: Iterator<Item = (Cow<'de, str>, Node<'de>)>> MapAccess<'de> for Entries<'de, I> {
    type Error = JsonError;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, JsonError> {
        self.value = self.entries.next();
        self.value
            .as_ref()
            .map(|(key, _)| seed.deserialize(StrDeserializer::new(key)))
            .transpose()
    }

    fn next_value_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<T::Value, JsonError> {
        let (key, node) = self
            .value
            .take()
            .ok_or_else(|| JsonError::new("value read before its key"))?;
        // A borrowed key is one of our field names or a plain map key.
        seed.deserialize(node).map_err(|e| e.in_field(&key))
    }
}
